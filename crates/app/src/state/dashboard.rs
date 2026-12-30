// Copyright (C) 2026 Ilton Salvador
//
// This file is part of nestor.
//
// nestor is free software: you can redistribute it and/or modify
// it under the terms of the GNU General Public License as published by
// the Free Software Foundation, either version 3 of the License, or
// (at your option) any later version.
//
// nestor is distributed in the hope that it will be useful,
// but WITHOUT ANY WARRANTY; without even the implied warranty of
// MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
// GNU General Public License for more details.
//
// You should have received a copy of the GNU General Public License
// along with nestor.  If not, see <https://www.gnu.org/licenses/>.

//! Ciclo de vida da sessão de editor de dashboard no navegador (`Onda 1`–`Onda 3`).
//!
//! - Mantém no máximo 1 servidor local ativo por instância do Nestor (P5).
//! - Extrai dados em **fatias cooperativas** (`SlicedDashboardProjector`) lendo `&Document`
//!   diretamente sem jamais segurar `Arc::clone(&self.document)` fora da fatia (evitando o
//!   clone profundo de `Arc::make_mut` em 100k+ raízes).
//! - Serializa e comprime `gzip` em thread dedicada (`SnapshotCompressor`) que desperta o `egui`
//!   uma única vez ao concluir (**zero quadros ociosos** quando parado).
//! - Invalida qualquer extração em andamento diante de mudança em dados, schema, filtro,
//!   definição do dashboard, aba ativa ou qualquer aba de origem de fórmulas entre abas.
//! - Sob edições repetidas contínuas, mantém o aviso de "Dados desatualizados" sem jamais
//!   escalar para um passe único bloqueante e conclui a extração cooperativa na primeira pausa.

use super::tabs::ParkedSheet;
use super::*;
use nestor_core::{DashboardDef, SheetKind};
use nestor_dashboard::{
    compute_export_preflight, compute_multi_sheet_export_preflight, detect_available_browsers,
    encode_snapshot_gzip, export_standalone_html_atomic, launch_dashboard_browser,
    project_dashboard_data_with_eval_cache, project_multi_sheet_dashboard_data, CompressedSnapshot,
    DashboardEditorStatePayload, DashboardHostEvent, DashboardProjectionOptions,
    DashboardSchemaSummary, DashboardServer, DashboardServerConfig, DashboardSheetContext,
    DashboardSheetSchemaEntry, HtmlExportOptions, MultiSheetPlanEntry, MultiSheetSlicedProjector,
    MultiSheetSourceInput, ProjectedSnapshot, ProjectionStepResult, SlicedDashboardProjector,
    SnapshotCompressor,
};
use nestor_formulas::{CrossSheetSnapshot, EvalCache, ExternalSheetData};
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::time::{Duration, Instant};

/// Parâmetros de temporização da extração fatiada cooperativa.
#[derive(Copy, Clone, Debug)]
pub(crate) struct DashboardSyncTiming {
    /// Pausa mínima após a última edição antes de iniciar a extração fatiada.
    pub(crate) debounce: Duration,
    /// Orçamento máximo de CPU por fatia na thread de UI (nunca escala para passe único).
    pub(crate) slice_budget: Duration,
}

impl Default for DashboardSyncTiming {
    fn default() -> Self {
        Self {
            debounce: Duration::from_millis(200),
            slice_budget: Duration::from_millis(5),
        }
    }
}

/// Assinatura completa de todas as entradas que afetam a projeção do dashboard.
///
/// Qualquer alteração em dados, schema, filtro/ordenação/ocultos, definição do dashboard,
/// aba ativa, abas de origem de fórmulas entre abas, nome/título ou idioma altera esta
/// assinatura e invalida imediatamente qualquer extração em andamento.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DashboardProjectionFingerprint {
    pub(crate) bound_sheet: SheetId,
    pub(crate) active_sheet_id: SheetId,
    pub(crate) sheet_data_revision: u64,
    pub(crate) doc_revision: u64,
    pub(crate) schema_hash: u64,
    pub(crate) filter_hash: u64,
    pub(crate) dashboard_hash: u64,
    pub(crate) source_sheets: Vec<(SheetId, u64, u64)>,
    /// Em `SheetKind::Dashboard`: `(sheet_id, sheet_name, data_revision, schema_hash, filter_hash)`
    /// de cada aba de dados efetivamente usada pelo dashboard.
    pub(crate) used_data_sheets: Vec<(SheetId, String, u64, u64, u64)>,
    /// Hash dos nomes/IDs/schemas das abas de dados disponíveis (para atualizar seletor no editor multi-abas).
    pub(crate) available_data_sheets_hash: u64,
    pub(crate) locale_code: &'static str,
    pub(crate) decimal_sep: char,
    pub(crate) thousands_sep: char,
    pub(crate) sheet_name: String,
    pub(crate) doc_title: String,
}

enum ActiveProjector {
    Single(Box<SlicedDashboardProjector>),
    Multi(Box<MultiSheetSlicedProjector>),
}

type ParkedEvalCacheEntry = (u64, u64, Vec<(SheetId, u64, u64)>, EvalCache);

pub(crate) struct ActiveSlicedExtraction {
    fingerprint: DashboardProjectionFingerprint,
    projector: ActiveProjector,
}

pub(crate) struct DashboardSessionState {
    pub(crate) server: DashboardServer,
    pub(crate) compressor: SnapshotCompressor,
    pub(crate) sheet_id: SheetId,
    pub(crate) connected: bool,
    pub(crate) timing: DashboardSyncTiming,
    pub(crate) last_pushed_ctx: DashboardSheetContext,
    pub(crate) last_pushed_editor_state: Option<DashboardEditorStatePayload>,
    pub(crate) published_fp: Option<DashboardProjectionFingerprint>,
    pub(crate) last_observed_fp: Option<DashboardProjectionFingerprint>,
    pub(crate) stale_since: Option<Instant>,
    pub(crate) last_change_at: Option<Instant>,
    pub(crate) active_extraction: Option<ActiveSlicedExtraction>,
    pub(crate) latest_submitted_gen: u64,
    pub(crate) min_valid_gen: u64,
    pub(crate) in_flight_compression: Option<(u64, DashboardProjectionFingerprint)>,
    pub(crate) last_completed_snapshot: Option<(ProjectedSnapshot, CompressedSnapshot)>,
    pub(crate) parked_eval_caches: HashMap<SheetId, ParkedEvalCacheEntry>,
}

impl DashboardSessionState {
    pub(crate) fn new(
        server: DashboardServer,
        sheet_id: SheetId,
        last_pushed_ctx: DashboardSheetContext,
        on_ready: std::sync::Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        Self {
            server,
            compressor: SnapshotCompressor::spawn(on_ready),
            sheet_id,
            connected: false,
            timing: DashboardSyncTiming::default(),
            last_pushed_ctx,
            last_pushed_editor_state: None,
            published_fp: None,
            last_observed_fp: None,
            stale_since: None,
            last_change_at: None,
            active_extraction: None,
            latest_submitted_gen: 0,
            min_valid_gen: 0,
            in_flight_compression: None,
            last_completed_snapshot: None,
            parked_eval_caches: HashMap::new(),
        }
    }

    fn reset_sync_for_sheet_switch(&mut self, new_sheet: SheetId) {
        self.sheet_id = new_sheet;
        self.latest_submitted_gen = self.latest_submitted_gen.wrapping_add(1);
        self.min_valid_gen = self.latest_submitted_gen;
        let _ = self.compressor.drain_ready();
        self.server.clear_snapshot();
        self.server.set_data_stale(true);
        self.last_pushed_editor_state = None;
        self.published_fp = None;
        self.last_observed_fp = None;
        self.stale_since = None;
        self.last_change_at = None;
        self.active_extraction = None;
        self.in_flight_compression = None;
        self.last_completed_snapshot = None;
        self.parked_eval_caches.clear();
    }
}

fn hash_schema(schema: &nestor_core::Schema) -> u64 {
    let mut h = DefaultHasher::new();
    schema.root_type.0.hash(&mut h);
    for (tid, depth) in schema.preorder_types() {
        tid.0.hash(&mut h);
        depth.hash(&mut h);
        if let Some(td) = schema.type_def(tid) {
            td.name.hash(&mut h);
            for f in &td.fields {
                f.id.0.hash(&mut h);
                f.name.hash(&mut h);
                std::mem::discriminant(&f.kind).hash(&mut h);
                if let Some(sk) = f.scalar_kind() {
                    std::mem::discriminant(&sk).hash(&mut h);
                }
                f.formula.hash(&mut h);
                if let Ok(fmt_json) = serde_json::to_string(&f.format) {
                    fmt_json.hash(&mut h);
                }
            }
        }
    }
    h.finish()
}

fn hash_view_filters(view: &ViewState) -> u64 {
    let mut h = DefaultHasher::new();
    let mut fids: Vec<_> = view.filters.keys().copied().collect();
    fids.sort_by_key(|f| f.0);
    for fid in fids {
        fid.0.hash(&mut h);
        if let Some(cf) = view.filters.get(&fid) {
            if let Some(cond) = &cf.condition {
                std::mem::discriminant(&cond.op).hash(&mut h);
                cond.operand.hash(&mut h);
            }
            if let Some(allowed) = &cf.allowed_distinct {
                let mut sorted: Vec<&String> = allowed.iter().collect();
                sorted.sort();
                sorted.hash(&mut h);
            }
            cf.include_empty_in_distinct.hash(&mut h);
            cf.show_empty_parents.hash(&mut h);
        }
    }
    let mut hidden: Vec<_> = view.hidden_records.iter().copied().collect();
    hidden.sort_by_key(|r| r.0);
    hidden.len().hash(&mut h);
    for rid in hidden {
        rid.0.hash(&mut h);
    }
    let mut sort_types: Vec<_> = view.sorts.keys().copied().collect();
    sort_types.sort_by_key(|t| t.0);
    for tid in sort_types {
        tid.0.hash(&mut h);
        if let Some(s) = view.sorts.get(&tid) {
            s.field_id.0.hash(&mut h);
            std::mem::discriminant(&s.direction).hash(&mut h);
        }
    }
    h.finish()
}

fn hash_dashboard(dash: &DashboardDef) -> u64 {
    let mut h = DefaultHasher::new();
    if let Ok(json) = serde_json::to_string(dash) {
        json.hash(&mut h);
    }
    h.finish()
}

impl EditorApp {
    #[must_use]
    pub fn is_dashboard_open(&self) -> bool {
        self.dashboard_session
            .as_ref()
            .is_some_and(|s| !s.server.is_stopped())
    }

    #[must_use]
    pub fn sheet_dashboard(&self, sheet_id: SheetId) -> Option<&DashboardDef> {
        self.sheets
            .iter()
            .find(|s| s.meta.id == sheet_id)
            .and_then(|s| s.dashboard.as_ref())
    }

    /// Atualiza o dashboard vinculado a uma aba de dados ou aba `SheetKind::Dashboard`,
    /// marca o arquivo como modificado e grava `WorkbookReplayEffect::SetSheetDashboard` no `.recovery.oplog` v3.
    pub fn set_sheet_dashboard(
        &mut self,
        sheet_id: SheetId,
        dashboard: Option<DashboardDef>,
    ) -> bool {
        let Some(slot) = self.sheets.iter_mut().find(|s| s.meta.id == sheet_id) else {
            return false;
        };
        if !slot.meta.kind.is_data() && !matches!(slot.meta.kind, SheetKind::Dashboard) {
            return false;
        }
        if slot.dashboard == dashboard {
            return true;
        }
        slot.dashboard = dashboard.clone();
        self.view_dirty = true;
        self.doc_revision = self.doc_revision.wrapping_add(1);
        self.maybe_refresh_lock_heartbeat();
        if self.current_path.is_some() {
            self.append_recovery_effect_async(WorkbookReplayEffect::SetSheetDashboard {
                sheet_id,
                dashboard: dashboard.map(Box::new),
            });
        }
        true
    }

    /// Coleta os IDs (diretos e transitivos) de todas as abas de origem referenciadas por
    /// fórmulas da aba `sheet_id`.
    fn collect_formula_source_sheets(&self, sheet_id: SheetId) -> Vec<SheetId> {
        let mut needed: std::collections::HashSet<SheetId> = std::collections::HashSet::new();
        let mut queue = std::collections::VecDeque::new();
        queue.push_back(sheet_id);
        let mut visited: std::collections::HashSet<SheetId> = std::collections::HashSet::new();
        while let Some(cur) = queue.pop_front() {
            if !visited.insert(cur) {
                continue;
            }
            for dep in &self.workbook_cross_sheet_deps {
                if dep.target_sheet_id == cur
                    && dep.source_sheet_id != cur
                    && needed.insert(dep.source_sheet_id)
                {
                    queue.push_back(dep.source_sheet_id);
                }
            }
        }
        let mut sorted: Vec<SheetId> = needed.into_iter().collect();
        sorted.sort_by_key(|s| s.0);
        sorted
    }

    fn sheet_schema_hash(&self, sheet_id: SheetId) -> u64 {
        if sheet_id == self.active_sheet_id {
            return hash_schema(&self.document.schema);
        }
        let Some(slot) = self.sheets.iter().find(|s| s.meta.id == sheet_id) else {
            return 0;
        };
        match slot.parked.as_ref().map(|p| &p.storage) {
            Some(super::tabs::ParkedSheetStorage::Loaded(doc)) => hash_schema(&doc.schema),
            Some(super::tabs::ParkedSheetStorage::Unloaded { schema, .. }) => hash_schema(schema),
            None => 0,
        }
    }

    fn sheet_view_filter_hash(&self, sheet_id: SheetId) -> u64 {
        if sheet_id == self.active_sheet_id {
            return hash_view_filters(&self.view);
        }
        self.sheets
            .iter()
            .find(|s| s.meta.id == sheet_id)
            .and_then(|s| s.parked.as_ref())
            .map(|p| hash_view_filters(&p.view))
            .unwrap_or(0)
    }

    fn is_multi_sheet_dashboard(&self, sheet_id: SheetId) -> bool {
        self.sheets
            .iter()
            .find(|s| s.meta.id == sheet_id)
            .is_some_and(|s| matches!(s.meta.kind, SheetKind::Dashboard))
    }

    /// Lista abas de dados efetivamente usadas por uma aba `SheetKind::Dashboard` (preservando ordem das abas).
    fn referenced_existing_data_sheets(&self, dash: &DashboardDef) -> Vec<SheetId> {
        let ref_set: std::collections::HashSet<SheetId> =
            dash.explicit_referenced_sheets().into_iter().collect();
        self.sheets
            .iter()
            .filter(|s| s.meta.kind.is_data() && ref_set.contains(&s.meta.id))
            .map(|s| s.meta.id)
            .collect()
    }

    fn compute_available_data_sheets_hash(&self) -> u64 {
        let mut h = DefaultHasher::new();
        for s in &self.sheets {
            if !s.meta.kind.is_data() {
                continue;
            }
            s.meta.id.0.hash(&mut h);
            s.meta.name.hash(&mut h);
            self.sheet_schema_hash(s.meta.id).hash(&mut h);
        }
        h.finish()
    }

    fn compute_dashboard_fingerprint(
        &self,
        bound_sheet: SheetId,
        dash: &DashboardDef,
    ) -> DashboardProjectionFingerprint {
        let (sheet_name, sheet_data_revision) = self
            .sheets
            .iter()
            .find(|s| s.meta.id == bound_sheet)
            .map(|s| (s.meta.name.clone(), s.meta.data_revision))
            .unwrap_or_default();
        let is_multi = self.is_multi_sheet_dashboard(bound_sheet);
        let used_data_sheets: Vec<(SheetId, String, u64, u64, u64)> = if is_multi {
            self.referenced_existing_data_sheets(dash)
                .into_iter()
                .map(|sid| {
                    let (sname, rev) = self
                        .sheets
                        .iter()
                        .find(|s| s.meta.id == sid)
                        .map(|s| (s.meta.name.clone(), s.meta.data_revision))
                        .unwrap_or_default();
                    (
                        sid,
                        sname,
                        rev,
                        self.sheet_schema_hash(sid),
                        self.sheet_view_filter_hash(sid),
                    )
                })
                .collect()
        } else {
            Vec::new()
        };
        let mut source_id_set = std::collections::HashSet::new();
        if is_multi {
            for (sid, _, _, _, _) in &used_data_sheets {
                for dep_sid in self.collect_formula_source_sheets(*sid) {
                    source_id_set.insert(dep_sid);
                }
            }
        } else {
            for dep_sid in self.collect_formula_source_sheets(bound_sheet) {
                source_id_set.insert(dep_sid);
            }
        }
        let mut source_ids: Vec<SheetId> = source_id_set.into_iter().collect();
        source_ids.sort_by_key(|s| s.0);
        let source_sheets: Vec<(SheetId, u64, u64)> = source_ids
            .into_iter()
            .map(|sid| {
                let rev = self
                    .sheets
                    .iter()
                    .find(|s| s.meta.id == sid)
                    .map(|s| s.meta.data_revision)
                    .unwrap_or(0);
                (sid, rev, self.sheet_schema_hash(sid))
            })
            .collect();
        let available_data_sheets_hash = if is_multi {
            self.compute_available_data_sheets_hash()
        } else {
            0
        };
        let nl = self.number_locale();
        DashboardProjectionFingerprint {
            bound_sheet,
            active_sheet_id: self.active_sheet_id,
            sheet_data_revision,
            doc_revision: self.doc_revision,
            schema_hash: self.sheet_schema_hash(bound_sheet),
            filter_hash: self.sheet_view_filter_hash(bound_sheet),
            dashboard_hash: hash_dashboard(dash),
            source_sheets,
            used_data_sheets,
            available_data_sheets_hash,
            locale_code: self.locale.code(),
            decimal_sep: nl.decimal_sep,
            thousands_sep: nl.thousands_sep,
            sheet_name,
            doc_title: self.document.title.clone(),
        }
    }

    fn build_editor_state_payload(
        &self,
        bound_sheet: SheetId,
        dash: &DashboardDef,
        stale: bool,
    ) -> Option<DashboardEditorStatePayload> {
        if self.is_multi_sheet_dashboard(bound_sheet) {
            let mut available_sheets = Vec::new();
            let mut schemas_map: HashMap<SheetId, &nestor_core::Schema> = HashMap::new();
            for slot in &self.sheets {
                if !slot.meta.kind.is_data() {
                    continue;
                }
                let Some(sch) = self.sheet_schema(slot.meta.id) else {
                    continue;
                };
                schemas_map.insert(slot.meta.id, sch);
                available_sheets.push(DashboardSheetSchemaEntry {
                    sheet_id: slot.meta.id,
                    sheet_name: slot.meta.name.clone(),
                    schema: DashboardSchemaSummary::from_schema(sch),
                });
            }
            let primary_schema = available_sheets
                .first()
                .map(|s| s.schema.clone())
                .unwrap_or_else(|| DashboardSchemaSummary::from_schema(&self.document.schema));
            let issues = dash.validate_against_schemas(bound_sheet, &schemas_map);
            return Some(DashboardEditorStatePayload {
                sheet_id: bound_sheet,
                schema: primary_schema,
                dashboard: dash.clone(),
                palettes: self.prefs.all_dashboard_palettes(),
                issues,
                stale,
                preflight: None,
                is_multi_sheet: true,
                available_sheets,
            });
        }
        let schema: &nestor_core::Schema = self.sheet_schema(bound_sheet)?;
        let summary = DashboardSchemaSummary::from_schema(schema);
        let issues = dash.validate_against_schema(schema);
        Some(DashboardEditorStatePayload {
            sheet_id: bound_sheet,
            schema: summary,
            dashboard: dash.clone(),
            palettes: self.prefs.all_dashboard_palettes(),
            issues,
            stale,
            preflight: None,
            is_multi_sheet: false,
            available_sheets: Vec::new(),
        })
    }

    fn build_projection_options(&self, bound_sheet: SheetId) -> DashboardProjectionOptions {
        let (sheet_name, data_revision) = self
            .sheets
            .iter()
            .find(|s| s.meta.id == bound_sheet)
            .map(|s| (s.meta.name.clone(), s.meta.data_revision))
            .unwrap_or_else(|| (self.active_sheet_name().to_string(), 1));
        DashboardProjectionOptions {
            sheet_id: bound_sheet,
            sheet_name,
            doc_title: self.document.title.clone(),
            data_revision,
            locale: self.locale,
            number_locale: self.number_locale(),
        }
    }

    /// Constrói `CrossSheetSnapshot` temporário para avaliar fórmulas entre abas quando
    /// `bound_sheet` está estacionada (não ativa). Deve ser descartado logo após o `step()`
    /// para nunca manter `Arc::strong_count(&self.document) > 1` entre quadros!
    fn build_temp_cross_sheet_snapshot_for(&mut self, bound_sheet: SheetId) -> CrossSheetSnapshot {
        let source_ids = self.collect_formula_source_sheets(bound_sheet);
        for &sid in &source_ids {
            let _ = self.ensure_sheet_loaded(sid);
        }
        let mut map = HashMap::with_capacity(source_ids.len());
        for sid in source_ids {
            let Some(slot) = self.sheets.iter().find(|s| s.meta.id == sid) else {
                continue;
            };
            if sid == self.active_sheet_id {
                map.insert(
                    sid,
                    ExternalSheetData {
                        doc: std::sync::Arc::clone(&self.document),
                        data_revision: slot.meta.data_revision,
                    },
                );
            } else if let Some(d) = slot.parked.as_ref().and_then(ParkedSheet::doc) {
                map.insert(
                    sid,
                    ExternalSheetData {
                        doc: std::sync::Arc::clone(d),
                        data_revision: slot.meta.data_revision,
                    },
                );
            }
        }
        std::sync::Arc::new(map)
    }

    #[must_use]
    pub fn dashboard_sheet_context(
        &self,
        sheet_id: SheetId,
        dark_mode: bool,
    ) -> DashboardSheetContext {
        let (sheet_name, data_revision) = self
            .sheets
            .iter()
            .find(|s| s.meta.id == sheet_id)
            .map(|s| (s.meta.name.clone(), s.meta.data_revision))
            .unwrap_or_else(|| (self.active_sheet_name().to_string(), 1));
        DashboardSheetContext {
            sheet_id,
            sheet_name,
            doc_title: self.document.title.clone(),
            data_revision,
            record_count: self.sheet_record_count(sheet_id),
            dark_mode,
            locale: self.locale.code().to_string(),
        }
    }

    fn effective_dark_mode(&self, ctx: &egui::Context) -> bool {
        match self.theme_mode {
            ThemeMode::System => ctx.style().visuals.dark_mode,
            ThemeMode::Light => false,
            ThemeMode::Dark => true,
        }
    }

    /// Abre o editor de dashboard da aba de dados ativa no navegador do sistema.
    ///
    /// Se já existir uma sessão aberta nesta instância (P5), atualiza o contexto para a
    /// aba ativa e solicita foco à janela existente (ou exibe o endereço copiável se ainda
    /// não houve conexão).
    pub fn open_dashboard_for_active_sheet(&mut self, ctx: &egui::Context) {
        let active_kind = self.active_sheet_kind();
        if !active_kind.is_data() && !matches!(active_kind, SheetKind::Dashboard) {
            self.error_banner = Some(self.t().dashboard.err_non_data_sheet.clone());
            return;
        }
        let target_sheet = self.active_sheet_id;
        let dark_mode = self.effective_dark_mode(ctx);
        let sheet_ctx = self.dashboard_sheet_context(target_sheet, dark_mode);

        let target_dash = self
            .sheet_dashboard(target_sheet)
            .cloned()
            .unwrap_or_else(DashboardDef::new_empty);
        let target_editor_state = self.build_editor_state_payload(target_sheet, &target_dash, true);

        if let Some(session) = self.dashboard_session.as_mut() {
            if !session.server.is_stopped() {
                let switched = session.sheet_id != target_sheet;
                if switched {
                    session.reset_sync_for_sheet_switch(target_sheet);
                }
                session.last_pushed_ctx = sheet_ctx.clone();
                session.server.update_context(sheet_ctx.clone());
                if switched {
                    if let Some(st) = target_editor_state {
                        session.last_pushed_editor_state = Some(st.clone());
                        session.server.update_editor_state(st);
                    }
                }
                if session.connected {
                    session.server.request_focus();
                    self.status_message = if switched {
                        fmt1(
                            &self.t().dashboard.status_switched_sheet,
                            &sheet_ctx.sheet_name,
                        )
                    } else {
                        fmt1(&self.t().dashboard.status_connected, &sheet_ctx.sheet_name)
                    };
                } else {
                    let url = session.server.bootstrap_url().to_string();
                    self.dialog = Some(ActiveDialog::DashboardLaunchFallback {
                        url,
                        reason: None,
                        copied: false,
                    });
                }
                ctx.request_repaint();
                return;
            }
        }
        self.dashboard_session = None;

        let repaint_ctx = ctx.clone();
        let on_event: std::sync::Arc<dyn Fn() + Send + Sync> = std::sync::Arc::new(move || {
            repaint_ctx.request_repaint();
        });
        let server = match DashboardServer::start(
            sheet_ctx.clone(),
            DashboardServerConfig::default(),
            std::sync::Arc::clone(&on_event),
        ) {
            Ok(s) => s,
            Err(err) => {
                self.error_banner = Some(fmt1(&self.t().dashboard.err_server_start, err));
                return;
            }
        };

        let url = server.bootstrap_url().to_string();
        let state_dir = crate::prefs::AppPaths::detect()
            .map(|p| p.state_dir)
            .unwrap_or_else(|| std::env::temp_dir().join("nestor-dashboard"));

        match launch_dashboard_browser(&self.prefs.dashboard_browser, &url, &state_dir) {
            Ok(outcome) => {
                self.status_message = fmt2(
                    &self.t().dashboard.status_starting,
                    &sheet_ctx.sheet_name,
                    &outcome.launched_label,
                );
                self.error_banner = None;
                self.dashboard_session = Some(DashboardSessionState::new(
                    server,
                    target_sheet,
                    sheet_ctx,
                    on_event,
                ));
                ctx.request_repaint();
            }
            Err(err) => {
                self.dashboard_session = Some(DashboardSessionState::new(
                    server,
                    target_sheet,
                    sheet_ctx,
                    on_event,
                ));
                self.dialog = Some(ActiveDialog::DashboardLaunchFallback {
                    url,
                    reason: Some(err.to_string()),
                    copied: false,
                });
                ctx.request_repaint();
            }
        }
    }

    pub(crate) fn handle_export_html_request(&mut self, bound_sheet: SheetId, dark_mode: bool) {
        if bound_sheet != self.active_sheet_id {
            let _ = self.ensure_sheet_loaded(bound_sheet);
        }
        let dash = self
            .sheet_dashboard(bound_sheet)
            .cloned()
            .unwrap_or_else(DashboardDef::new_empty);
        let sheet_name = self
            .sheet_name(bound_sheet)
            .unwrap_or("dashboard")
            .to_string();
        let default_file = format!(
            "{}-dashboard.html",
            sheet_name
                .chars()
                .map(|c| if c.is_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                })
                .collect::<String>()
        );
        let mut dialog = rfd::FileDialog::new()
            .set_file_name(&default_file)
            .add_filter("HTML", &["html", "htm"]);
        if let Some(dir) = self
            .session_state
            .last_dialog_dir
            .as_ref()
            .filter(|d| d.is_dir())
        {
            dialog = dialog.set_directory(dir);
        }
        let Some(path) = dialog.save_file() else {
            let cancel_msg = self.t().dashboard.export_cancelled.clone();
            if let Some(sess) = self.dashboard_session.as_ref() {
                sess.server
                    .notify_action_result("export", false, cancel_msg);
            }
            return;
        };
        if let Some(parent) = path.parent() {
            self.session_state.last_dialog_dir = Some(parent.to_path_buf());
        }

        // Usa projeção fresca atualizada + compressão padrão (menor arquivo final) e escrita atômica.
        let opts = self.build_projection_options(bound_sheet);
        let snap = if self.is_multi_sheet_dashboard(bound_sheet) {
            let used_ids = self.referenced_existing_data_sheets(&dash);
            for &sid in &used_ids {
                if sid != self.active_sheet_id {
                    let _ = self.ensure_sheet_loaded(sid);
                }
            }
            let mut temp_caches: HashMap<SheetId, EvalCache> = HashMap::new();
            for &sid in &used_ids {
                if sid != self.active_sheet_id {
                    let cross = self.build_temp_cross_sheet_snapshot_for(sid);
                    if let Some(doc_ref) = self.sheet_doc(sid) {
                        let ec = EvalCache::new(doc_ref);
                        ec.set_cross_sheets(cross);
                        temp_caches.insert(sid, ec);
                    }
                } else if !self.collect_formula_source_sheets(sid).is_empty() {
                    let _ = self.sync_active_sheet_cross_sheets(false);
                }
            }
            let mut sources: Vec<MultiSheetSourceInput<'_>> = Vec::with_capacity(used_ids.len());
            for &sid in &used_ids {
                let Some(slot) = self.sheets.iter().find(|s| s.meta.id == sid) else {
                    continue;
                };
                if sid == self.active_sheet_id {
                    sources.push(MultiSheetSourceInput {
                        sheet_id: sid,
                        sheet_name: slot.meta.name.clone(),
                        data_revision: slot.meta.data_revision,
                        doc: &self.document,
                        view_cache: Some(&self.view_cache),
                        eval_cache: &self.view_cache.eval_cache,
                    });
                } else if let Some(parked) = slot.parked.as_ref() {
                    if let (Some(doc_ref), Some(ec)) = (parked.doc(), temp_caches.get(&sid)) {
                        sources.push(MultiSheetSourceInput {
                            sheet_id: sid,
                            sheet_name: slot.meta.name.clone(),
                            data_revision: slot.meta.data_revision,
                            doc: doc_ref,
                            view_cache: parked.runtime.as_ref().map(|r| &r.view_cache),
                            eval_cache: ec,
                        });
                    }
                }
            }
            let out = project_multi_sheet_dashboard_data(&dash, &sources, &opts);
            for ec in temp_caches.values() {
                ec.set_cross_sheets(std::sync::Arc::new(HashMap::new()));
            }
            out
        } else if bound_sheet == self.active_sheet_id {
            project_dashboard_data_with_eval_cache(
                &self.document,
                &dash,
                Some(&self.view_cache),
                &self.view_cache.eval_cache,
                &opts,
            )
        } else {
            let cross = self.build_temp_cross_sheet_snapshot_for(bound_sheet);
            let Some(slot) = self.sheets.iter().find(|s| s.meta.id == bound_sheet) else {
                return;
            };
            let Some(parked) = slot.parked.as_ref() else {
                return;
            };
            let Some(doc_ref) = parked.doc() else {
                return;
            };
            let ec = EvalCache::new(doc_ref);
            ec.set_cross_sheets(cross);
            let res = project_dashboard_data_with_eval_cache(
                doc_ref,
                &dash,
                parked.runtime.as_ref().map(|r| &r.view_cache),
                &ec,
                &opts,
            );
            ec.set_cross_sheets(std::sync::Arc::new(HashMap::new()));
            res
        };

        let result = encode_snapshot_gzip(&snap, false).and_then(|compressed| {
            export_standalone_html_atomic(
                &path,
                &dash,
                &snap,
                &compressed,
                &HtmlExportOptions {
                    dark_mode_default: dark_mode,
                    title_override: None,
                },
            )
        });

        match result {
            Ok(bytes) => {
                let kib = format!("{:.1}", (bytes as f64) / 1024.0);
                let msg = fmt2(&self.t().dashboard.export_success, kib, path.display());
                self.status_message = msg.clone();
                if let Some(sess) = self.dashboard_session.as_ref() {
                    sess.server.notify_action_result("export", true, msg);
                }
            }
            Err(err) => {
                let msg = fmt1(&self.t().dashboard.export_failed, err);
                self.error_banner = Some(msg.clone());
                if let Some(sess) = self.dashboard_session.as_ref() {
                    sess.server.notify_action_result("export", false, msg);
                }
            }
        }
    }

    /// Processa eventos do servidor local do dashboard, executa no máximo uma fatia cooperativa
    /// da extração (sem `Arc::clone(&self.document)`) e sincroniza resultados do worker `gzip`
    /// mantendo **zero quadros ociosos** quando parado.
    pub fn poll_dashboard_session(&mut self, ctx: &egui::Context) {
        if self.dashboard_session.is_none() {
            return;
        }

        let (events, stopped, bound_sheet, url_for_fallback, ready_compressed) = {
            let session = self.dashboard_session.as_mut().unwrap();
            (
                session.server.drain_events(),
                session.server.is_stopped(),
                session.sheet_id,
                session.server.bootstrap_url().to_string(),
                session.compressor.drain_ready(),
            )
        };

        let mut closed = stopped;
        let mut newly_connected = false;
        let mut timed_out = false;
        let mut last_ping: Option<String> = None;
        let mut updated_dash: Option<(SheetId, DashboardDef)> = None;
        let mut updated_palettes: Option<Vec<nestor_core::DashboardPalette>> = None;
        let mut save_requested = false;
        let mut export_requested = false;

        for ev in events {
            match ev {
                DashboardHostEvent::Connected => {
                    if let Some(s) = self.dashboard_session.as_mut() {
                        s.connected = true;
                    }
                    newly_connected = true;
                }
                DashboardHostEvent::ConnectionTimeout => {
                    if self
                        .dashboard_session
                        .as_ref()
                        .is_some_and(|s| !s.connected)
                    {
                        timed_out = true;
                    }
                }
                DashboardHostEvent::ClientPing { message } => {
                    last_ping = Some(message);
                }
                DashboardHostEvent::DashboardUpdated {
                    sheet_id,
                    dashboard,
                } => {
                    updated_dash = Some((sheet_id, *dashboard));
                }
                DashboardHostEvent::PalettesUpdated { palettes } => {
                    updated_palettes = Some(palettes);
                }
                DashboardHostEvent::SaveRequested => {
                    save_requested = true;
                }
                DashboardHostEvent::ExportHtmlRequested => {
                    export_requested = true;
                }
                DashboardHostEvent::ClosedByClient => {
                    closed = true;
                }
            }
        }

        if closed {
            self.dashboard_session = None;
            if matches!(
                self.dialog,
                Some(ActiveDialog::DashboardLaunchFallback { .. })
            ) {
                self.dialog = None;
            }
            self.status_message = self.t().dashboard.status_closed.clone();
            return;
        }

        if newly_connected {
            if matches!(
                self.dialog,
                Some(ActiveDialog::DashboardLaunchFallback { .. })
            ) {
                self.dialog = None;
            }
            let sname = self.sheet_name(bound_sheet).unwrap_or("").to_string();
            self.status_message = fmt1(&self.t().dashboard.status_connected, &sname);
        }

        if timed_out {
            self.dialog = Some(ActiveDialog::DashboardLaunchFallback {
                url: url_for_fallback,
                reason: None,
                copied: false,
            });
        }

        if let Some(msg) = last_ping {
            self.status_message = fmt1(&self.t().dashboard.status_ping_received, &msg);
        }

        if let Some(custom_palettes) = updated_palettes {
            self.prefs.dashboard_palettes = custom_palettes;
            self.prefs.sanitize();
            self.prefs.save();
            if let Some(sess) = self.dashboard_session.as_mut() {
                sess.last_pushed_editor_state = None;
            }
        }

        if let Some((sid, dash)) = updated_dash {
            let _ = self.set_sheet_dashboard(sid, Some(dash));
        }

        if save_requested {
            if self.current_path.is_some() {
                self.save();
            } else {
                self.save_as();
            }
            let ok = self.error_banner.is_none();
            let msg = if ok {
                self.status_message.clone()
            } else {
                self.error_banner.clone().unwrap_or_default()
            };
            if let Some(sess) = self.dashboard_session.as_ref() {
                sess.server.notify_action_result("save", ok, msg);
            }
        }

        let dark_mode = self.effective_dark_mode(ctx);
        if export_requested {
            self.handle_export_html_request(bound_sheet, dark_mode);
        }

        let is_multi_dash = self.is_multi_sheet_dashboard(bound_sheet);
        let dash = self
            .sheet_dashboard(bound_sheet)
            .cloned()
            .unwrap_or_else(DashboardDef::new_empty);

        // Garante que apenas a aba vinculada (ou as abas usadas em `SheetKind::Dashboard`)
        // estejam carregadas em memória antes de projetar — abas não usadas permanecem `Unloaded`.
        if is_multi_dash {
            let used_ids = self.referenced_existing_data_sheets(&dash);
            for sid in used_ids {
                if sid != self.active_sheet_id {
                    let _ = self.ensure_sheet_loaded(sid);
                }
            }
        } else if bound_sheet != self.active_sheet_id {
            let _ = self.ensure_sheet_loaded(bound_sheet);
        }

        let current_fp = self.compute_dashboard_fingerprint(bound_sheet, &dash);

        // 1. Publica resultados prontos do worker de compressão `gzip` em 2º plano,
        //    descartando qualquer geração obsoleta de uma aba anterior.
        let min_valid_gen = self
            .dashboard_session
            .as_ref()
            .map(|s| s.min_valid_gen)
            .unwrap_or(0);
        if let Some(latest_item) = ready_compressed
            .into_iter()
            .rfind(|item| item.generation > min_valid_gen && item.snapshot.sheet_id == bound_sheet)
        {
            let preflight = if is_multi_dash {
                let mut schemas_map: HashMap<SheetId, &nestor_core::Schema> = HashMap::new();
                for slot in &self.sheets {
                    if slot.meta.kind.is_data() {
                        if let Some(sch) = self.sheet_schema(slot.meta.id) {
                            schemas_map.insert(slot.meta.id, sch);
                        }
                    }
                }
                Some(compute_multi_sheet_export_preflight(
                    bound_sheet,
                    &schemas_map,
                    &dash,
                    &latest_item.compressed,
                ))
            } else if bound_sheet == self.active_sheet_id {
                Some(compute_export_preflight(
                    &self.document,
                    &dash,
                    &latest_item.compressed,
                ))
            } else {
                self.sheets
                    .iter()
                    .find(|s| s.meta.id == bound_sheet)
                    .and_then(|s| s.parked.as_ref())
                    .and_then(ParkedSheet::doc)
                    .map(|d| compute_export_preflight(d, &dash, &latest_item.compressed))
            };
            if let Some(session) = self.dashboard_session.as_mut() {
                let completed_fp = session
                    .in_flight_compression
                    .as_ref()
                    .and_then(|(g, fp)| (*g == latest_item.generation).then(|| fp.clone()));
                if latest_item.generation == session.latest_submitted_gen {
                    session.in_flight_compression = None;
                }
                if let Some(fp) = completed_fp {
                    session.published_fp = Some(fp.clone());
                    if fp == current_fp {
                        session.stale_since = None;
                        session.last_change_at = None;
                        session.server.set_data_stale(false);
                    }
                }
                session.last_completed_snapshot =
                    Some((latest_item.snapshot, latest_item.compressed.clone()));
                session
                    .server
                    .update_snapshot_with_preflight(latest_item.compressed, preflight);
            }
        }

        // 2. Sincroniza contexto (nome/tema/idioma/revisão) e estado estrutural do editor (schema/issues).
        let next_ctx = self.dashboard_sheet_context(bound_sheet, dark_mode);
        let is_stale_now = self
            .dashboard_session
            .as_ref()
            .is_some_and(|s| s.published_fp.as_ref() != Some(&current_fp));
        let editor_state_opt = self.build_editor_state_payload(bound_sheet, &dash, is_stale_now);

        if let Some(session) = self.dashboard_session.as_mut() {
            if session.last_pushed_ctx != next_ctx {
                session.last_pushed_ctx = next_ctx.clone();
                session.server.update_context(next_ctx);
            }
            if let Some(st) = editor_state_opt {
                let changed = session
                    .last_pushed_editor_state
                    .as_ref()
                    .is_none_or(|prev| {
                        prev.sheet_id != st.sheet_id
                            || prev.schema != st.schema
                            || prev.dashboard != st.dashboard
                            || prev.issues != st.issues
                            || prev.is_multi_sheet != st.is_multi_sheet
                            || prev.available_sheets != st.available_sheets
                    });
                if changed {
                    session.last_pushed_editor_state = Some(st.clone());
                    session.server.update_editor_state(st);
                }
            }
        }

        // 3. Máquina de estados de extração cooperativa fatiada + debounce + anti-starvation.
        let now = Instant::now();
        enum ExtractionAction {
            Idle,
            WaitDebounce(Duration),
            RunSlice { budget: Duration, start_fresh: bool },
        }

        let action = {
            let session = self.dashboard_session.as_mut().unwrap();
            if session.published_fp.as_ref() == Some(&current_fp) {
                session.active_extraction = None;
                session.stale_since = None;
                session.last_change_at = None;
                session.last_observed_fp = Some(current_fp.clone());
                session.server.set_data_stale(false);
                ExtractionAction::Idle
            } else {
                // Qualquer divergência marca dados como desatualizados e registra `stale_since` sem resetar.
                let first_stale = *session.stale_since.get_or_insert(now);
                session.server.set_data_stale(true);

                if session.last_observed_fp.as_ref() != Some(&current_fp) {
                    session.last_observed_fp = Some(current_fp.clone());
                    session.last_change_at = Some(now);
                    // Invalida imediatamente qualquer extração parcial de uma revisão antiga!
                    if session
                        .active_extraction
                        .as_ref()
                        .is_some_and(|ex| ex.fingerprint != current_fp)
                    {
                        session.active_extraction = None;
                    }
                }

                // Se já submetemos exatamente `current_fp` ao worker de compressão, aguarda passivamente.
                let already_compressing = session
                    .in_flight_compression
                    .as_ref()
                    .is_some_and(|(_, fp)| *fp == current_fp);
                if already_compressing {
                    ExtractionAction::Idle
                } else {
                    let last_change = session.last_change_at.unwrap_or(first_stale);
                    let since_last = now.duration_since(last_change);
                    let timing = session.timing;
                    let is_initial_snapshot = session.published_fp.is_none();

                    // Nunca escala para passe único (`Duration::MAX`): sob edição contínua mantém
                    // o aviso `data_stale = true` e conclui a extração cooperativa na primeira pausa.
                    if is_initial_snapshot
                        || session.active_extraction.is_some()
                        || since_last >= timing.debounce
                    {
                        let start_fresh = session.active_extraction.is_none();
                        ExtractionAction::RunSlice {
                            budget: timing.slice_budget,
                            start_fresh,
                        }
                    } else {
                        let rem_debounce = timing.debounce.saturating_sub(since_last);
                        ExtractionAction::WaitDebounce(rem_debounce)
                    }
                }
            }
        };

        match action {
            ExtractionAction::Idle => {
                // Zero quadros ociosos: não agenda repaint!
            }
            ExtractionAction::WaitDebounce(rem) => {
                ctx.request_repaint_after(rem.max(Duration::from_millis(8)));
            }
            ExtractionAction::RunSlice {
                budget,
                start_fresh,
            } => {
                let opts = self.build_projection_options(bound_sheet);
                let step_result = if is_multi_dash {
                    if start_fresh {
                        let plan: Vec<MultiSheetPlanEntry> = current_fp
                            .used_data_sheets
                            .iter()
                            .map(|(sid, sname, rev, _, _)| MultiSheetPlanEntry {
                                sheet_id: *sid,
                                sheet_name: sname.clone(),
                                data_revision: *rev,
                            })
                            .collect();
                        let multi =
                            MultiSheetSlicedProjector::new(opts, dash.respect_sheet_filter, plan);
                        let session = self.dashboard_session.as_mut().unwrap();
                        session.active_extraction = Some(ActiveSlicedExtraction {
                            fingerprint: current_fp.clone(),
                            projector: ActiveProjector::Multi(Box::new(multi)),
                        });
                    }
                    let next_sid_opt = match &self
                        .dashboard_session
                        .as_ref()
                        .unwrap()
                        .active_extraction
                        .as_ref()
                        .unwrap()
                        .projector
                    {
                        ActiveProjector::Multi(m) => m.current_sheet_id(),
                        ActiveProjector::Single(_) => None,
                    };
                    if let Some(cur_sid) = next_sid_opt {
                        if cur_sid == self.active_sheet_id {
                            if !self.collect_formula_source_sheets(cur_sid).is_empty() {
                                let _ = self.sync_active_sheet_cross_sheets(false);
                            }
                            let session = self.dashboard_session.as_mut().unwrap();
                            let ActiveProjector::Multi(m) =
                                &mut session.active_extraction.as_mut().unwrap().projector
                            else {
                                unreachable!();
                            };
                            m.step_current_sheet(
                                &dash,
                                &self.document,
                                Some(&self.view_cache),
                                &self.view_cache.eval_cache,
                                budget,
                            )
                        } else {
                            let temp_cross =
                                if !self.collect_formula_source_sheets(cur_sid).is_empty() {
                                    Some(self.build_temp_cross_sheet_snapshot_for(cur_sid))
                                } else {
                                    None
                                };
                            let Some(slot) = self.sheets.iter().find(|s| s.meta.id == cur_sid)
                            else {
                                return;
                            };
                            let Some(parked) = slot.parked.as_ref() else {
                                return;
                            };
                            let Some(doc_ref) = parked.doc() else {
                                return;
                            };
                            let vc_ref = parked.runtime.as_ref().map(|r| &r.view_cache);
                            let sh = hash_schema(&doc_ref.schema);
                            let drev = slot.meta.data_revision;
                            let session = self.dashboard_session.as_mut().unwrap();
                            let need_new_ec = session.parked_eval_caches.get(&cur_sid).is_none_or(
                                |(csh, cdrev, csrcs, _)| {
                                    *csh != sh
                                        || *cdrev != drev
                                        || *csrcs != current_fp.source_sheets
                                },
                            );
                            if need_new_ec {
                                session.parked_eval_caches.insert(
                                    cur_sid,
                                    (
                                        sh,
                                        drev,
                                        current_fp.source_sheets.clone(),
                                        EvalCache::new(doc_ref),
                                    ),
                                );
                            }
                            let ec = &session.parked_eval_caches.get(&cur_sid).unwrap().3;
                            if let Some(cross) = temp_cross {
                                ec.set_cross_sheets(cross);
                            }
                            let ActiveProjector::Multi(m) =
                                &mut session.active_extraction.as_mut().unwrap().projector
                            else {
                                unreachable!();
                            };
                            let out = m.step_current_sheet(&dash, doc_ref, vc_ref, ec, budget);
                            ec.set_cross_sheets(std::sync::Arc::new(HashMap::new()));
                            out
                        }
                    } else {
                        let session = self.dashboard_session.as_mut().unwrap();
                        let ex = session.active_extraction.take().unwrap();
                        let ActiveProjector::Multi(m) = ex.projector else {
                            unreachable!();
                        };
                        ProjectionStepResult::Finished(Box::new(m.finish_empty()))
                    }
                } else if bound_sheet == self.active_sheet_id {
                    // Garante que fórmulas entre abas da aba ativa enxerguem as revisões mais recentes.
                    if !current_fp.source_sheets.is_empty() {
                        let _ = self.sync_active_sheet_cross_sheets(false);
                    }
                    let session = self.dashboard_session.as_mut().unwrap();
                    if start_fresh {
                        session.active_extraction = Some(ActiveSlicedExtraction {
                            fingerprint: current_fp.clone(),
                            projector: ActiveProjector::Single(Box::new(
                                SlicedDashboardProjector::new(
                                    &self.document,
                                    &dash,
                                    Some(&self.view_cache),
                                    opts,
                                ),
                            )),
                        });
                    }
                    let ActiveProjector::Single(p) =
                        &mut session.active_extraction.as_mut().unwrap().projector
                    else {
                        unreachable!();
                    };
                    p.step(
                        &self.document,
                        Some(&self.view_cache),
                        &self.view_cache.eval_cache,
                        budget,
                    )
                } else {
                    // Aba vinculada está estacionada: monta CrossSheetSnapshot temporário e
                    // limpa logo após a fatia para nunca manter Arc::strong_count(&self.document) > 1!
                    let temp_cross = if !current_fp.source_sheets.is_empty() {
                        Some(self.build_temp_cross_sheet_snapshot_for(bound_sheet))
                    } else {
                        None
                    };
                    let res = {
                        let Some(slot) = self.sheets.iter().find(|s| s.meta.id == bound_sheet)
                        else {
                            return;
                        };
                        let Some(parked) = slot.parked.as_ref() else {
                            return;
                        };
                        let Some(doc_ref) = parked.doc() else {
                            return;
                        };
                        let vc_ref = parked.runtime.as_ref().map(|r| &r.view_cache);
                        let session = self.dashboard_session.as_mut().unwrap();
                        let need_new_ec = session.parked_eval_caches.get(&bound_sheet).is_none_or(
                            |(sh, drev, srcs, _)| {
                                *sh != current_fp.schema_hash
                                    || *drev != current_fp.sheet_data_revision
                                    || *srcs != current_fp.source_sheets
                            },
                        );
                        if need_new_ec {
                            session.parked_eval_caches.insert(
                                bound_sheet,
                                (
                                    current_fp.schema_hash,
                                    current_fp.sheet_data_revision,
                                    current_fp.source_sheets.clone(),
                                    EvalCache::new(doc_ref),
                                ),
                            );
                        }
                        let ec = &session.parked_eval_caches.get(&bound_sheet).unwrap().3;
                        if let Some(cross) = temp_cross {
                            ec.set_cross_sheets(cross);
                        }
                        if start_fresh {
                            session.active_extraction = Some(ActiveSlicedExtraction {
                                fingerprint: current_fp.clone(),
                                projector: ActiveProjector::Single(Box::new(
                                    SlicedDashboardProjector::new(doc_ref, &dash, vc_ref, opts),
                                )),
                            });
                        }
                        let ActiveProjector::Single(p) =
                            &mut session.active_extraction.as_mut().unwrap().projector
                        else {
                            unreachable!();
                        };
                        let out = p.step(doc_ref, vc_ref, ec, budget);
                        // Limpa qualquer Arc<Document> externo do eval_cache estacionado imediatamente!
                        ec.set_cross_sheets(std::sync::Arc::new(HashMap::new()));
                        out
                    };
                    res
                };

                match step_result {
                    ProjectionStepResult::InProgress => {
                        ctx.request_repaint();
                    }
                    ProjectionStepResult::Finished(snapshot) => {
                        let session = self.dashboard_session.as_mut().unwrap();
                        session.active_extraction = None;
                        session.latest_submitted_gen = session.latest_submitted_gen.wrapping_add(1);
                        let gen = session.latest_submitted_gen;
                        session.in_flight_compression = Some((gen, current_fp));
                        // Entrega apenas o ProjectedSnapshot ao worker gzip (zero Arc<Document>).
                        session.compressor.submit(gen, *snapshot, true);
                    }
                }
            }
        }
    }

    /// Encerra explicitamente o servidor local do dashboard (fechamento do app).
    pub fn close_dashboard_session(&mut self) {
        if let Some(session) = self.dashboard_session.take() {
            session.server.shutdown();
        }
        if matches!(
            self.dialog,
            Some(ActiveDialog::DashboardLaunchFallback { .. })
        ) {
            self.dialog = None;
        }
    }

    /// Notifica a página que a aba vinculada foi excluída e encerra o servidor local.
    pub fn close_dashboard_session_sheet_deleted(&mut self) {
        if let Some(session) = self.dashboard_session.take() {
            session.server.shutdown_sheet_deleted();
        }
        if matches!(
            self.dialog,
            Some(ActiveDialog::DashboardLaunchFallback { .. })
        ) {
            self.dialog = None;
        }
    }

    /// Abre a janela não modal de escolha de navegador do dashboard.
    pub fn open_dashboard_browser_settings(&mut self) {
        let detected = detect_available_browsers();
        let (custom_path, custom_app_mode) = match &self.prefs.dashboard_browser {
            nestor_dashboard::DashboardBrowserPref::Custom { path, app_mode } => {
                (path.display().to_string(), *app_mode)
            }
            _ => (String::new(), true),
        };
        self.dialog = Some(ActiveDialog::DashboardBrowserSettings {
            detected,
            custom_path,
            custom_app_mode,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prefs::{AppPaths, UserSettings};
    use nestor_dashboard::DashboardBrowserPref;

    #[test]
    fn user_settings_persists_dashboard_browser_pref_and_defaults_legacy_json_to_auto() {
        let ns = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = std::env::temp_dir().join(format!("nestor_dash_pref_{ns}"));
        let paths = AppPaths {
            config_dir: base.join("cfg"),
            state_dir: base.join("state"),
        };
        std::fs::create_dir_all(&paths.config_dir).unwrap();
        // JSON antigo sem campo `dashboard_browser` deve carregar como Auto.
        std::fs::write(
            paths.settings_file(),
            r#"{"version":1,"theme_mode":"dark"}"#,
        )
        .unwrap();
        let loaded_legacy = UserSettings::load_from(&paths);
        assert_eq!(loaded_legacy.dashboard_browser, DashboardBrowserPref::Auto);

        let mut updated = loaded_legacy;
        updated.dashboard_browser = DashboardBrowserPref::Detected {
            id: "firefox".to_string(),
        };
        updated.save_to(&paths);
        let reloaded = UserSettings::load_from(&paths);
        assert_eq!(
            reloaded.dashboard_browser,
            DashboardBrowserPref::Detected {
                id: "firefox".to_string()
            }
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn dashboard_session_keeps_zero_background_polling_and_closes_on_shutdown_and_sheet_delete() {
        let mut app = EditorApp::new_headless_bench(Locale::PtBr);
        let ctx = egui::Context::default();
        let sheet_id = app.active_sheet_id;
        let sheet_ctx = app.dashboard_sheet_context(sheet_id, false);
        let server = DashboardServer::start(
            sheet_ctx.clone(),
            DashboardServerConfig::default(),
            std::sync::Arc::new(|| {}),
        )
        .unwrap();
        app.dashboard_session = Some(DashboardSessionState::new(
            server,
            sheet_id,
            sheet_ctx,
            std::sync::Arc::new(|| {}),
        ));
        assert!(app.is_dashboard_open());
        // Sessão de dashboard não deve manter polling contínuo no egui (`0` quadros ociosos).
        assert!(!app.has_background_tasks());

        // Aguarda primeira projeção/compressão assentar e confirma 0 quadros ociosos quando parado.
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            app.poll_dashboard_session(&ctx);
            if app
                .dashboard_session
                .as_ref()
                .is_some_and(|s| s.published_fp.is_some() && s.stale_since.is_none())
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(app
            .dashboard_session
            .as_ref()
            .is_some_and(|s| s.published_fp.is_some() && s.active_extraction.is_none()));
        // Após estabilizar, novo poll não deve disparar nenhum repaint (zero quadros ociosos).
        let _ = ctx.run(egui::RawInput::default(), |c| {
            app.poll_dashboard_session(c);
        });
        let out_idle = ctx.run(egui::RawInput::default(), |c| {
            app.poll_dashboard_session(c);
        });
        let repaint_after = out_idle
            .viewport_output
            .values()
            .next()
            .map(|v| v.repaint_delay)
            .unwrap_or(Duration::MAX);
        assert!(
            repaint_after >= Duration::from_secs(60),
            "dashboard parado não deve agendar repaint ocioso (recebeu {repaint_after:?})"
        );
        assert_eq!(
            std::sync::Arc::strong_count(&app.document),
            1,
            "extração/compressão nunca deve manter Arc::clone(&self.document)"
        );

        app.prepare_clean_shutdown();
        assert!(!app.is_dashboard_open());

        // Agora testa exclusão da aba vinculada ao dashboard.
        let s2 = app.create_new_sheet();
        let ctx2 = app.dashboard_sheet_context(s2, false);
        let srv2 = DashboardServer::start(
            ctx2.clone(),
            DashboardServerConfig::default(),
            std::sync::Arc::new(|| {}),
        )
        .unwrap();
        app.dashboard_session = Some(DashboardSessionState::new(
            srv2,
            s2,
            ctx2,
            std::sync::Arc::new(|| {}),
        ));
        assert!(app.is_dashboard_open());
        assert!(app.delete_sheet_irreversible(s2));
        assert!(!app.is_dashboard_open());
    }

    #[test]
    fn sliced_extraction_invalidates_on_all_6_triggers_stays_stale_during_burst_and_commits_on_pause(
    ) {
        use nestor_core::{DashboardAggKind, DashboardWidget, Decimal, GridRect, WidgetId};
        use nestor_formulas::{
            compile_user_formula_in_workbook, FormulaLocale, SheetSchemaRef,
            WorkbookDependencyGraph, WorkbookFormulaContext,
        };

        let (demo_doc, ids) = nestor_core::synthetic::build_demo_document();
        let mut app = EditorApp::new_headless_bench(Locale::PtBr);
        app.replace_with_single_document(demo_doc, ViewState::new());
        let s_orders = app.active_sheet_id;

        // Cria aba de origem para testar invalidação por fórmula entre abas.
        let s_prices = app.create_new_sheet();
        let prices_sheet_name = app.sheet_name(s_prices).unwrap().to_string();
        let p_tid = app.document.schema.root_type;
        app.apply_op(
            Operation::Schema(SchemaOp::RenameRecordType {
                type_id: p_tid,
                new_name: "Tabela".into(),
            }),
            "ren_tab",
        );
        let f_prod = FieldDef::scalar("Produto", ScalarKind::Text);
        let f_prod_id = f_prod.id;
        let f_preco = FieldDef::scalar("Preco", ScalarKind::Number);
        let f_preco_id = f_preco.id;
        app.apply_op(
            Operation::Schema(SchemaOp::AddField {
                type_id: p_tid,
                field: f_prod,
                index: 0,
            }),
            "prod",
        );
        app.apply_op(
            Operation::Schema(SchemaOp::AddField {
                type_id: p_tid,
                field: f_preco,
                index: 1,
            }),
            "preco",
        );
        let p_rec = RecordId::new();
        app.apply_op(
            Operation::Data(DataOp::InsertRecord {
                record: nestor_core::RecordSubtree::new_empty(p_rec, p_tid),
                index: 0,
            }),
            "ins_p",
        );
        app.apply_op(
            Operation::Data(DataOp::SetCellValue {
                address: CellAddress::new(p_rec, f_prod_id),
                value: Value::Text("Teclado Mecânico".into()),
            }),
            "p_name",
        );
        app.apply_op(
            Operation::Data(DataOp::SetCellValue {
                address: CellAddress::new(p_rec, f_preco_id),
                value: Value::Number(Decimal::from_i64(500)),
            }),
            "p_val",
        );

        // Volta para Pedidos e instala coluna calculada com fórmula entre abas (`Precos`).
        assert!(app.switch_to_sheet(s_orders));
        let prices_schema = app
            .sheets
            .iter()
            .find(|s| s.meta.id == s_prices)
            .and_then(|s| s.parked.as_ref())
            .and_then(ParkedSheet::doc)
            .unwrap()
            .schema
            .clone();
        let wb_ctx = WorkbookFormulaContext {
            active_sheet_id: Some(s_orders),
            sheets: vec![
                SheetSchemaRef {
                    id: s_prices,
                    name: &prices_sheet_name,
                    schema: &prices_schema,
                },
                SheetSchemaRef {
                    id: s_orders,
                    name: "Pedidos",
                    schema: &app.document.schema,
                },
            ],
        };
        let wb_dag = WorkbookDependencyGraph::from_context(&wb_ctx);
        let p_root_name = prices_schema.type_def(p_tid).unwrap().name.clone();
        let formula_txt = format!(
            "=BUSCAR([Produto]; TUDO('{prices_sheet_name}'!{p_root_name}[Produto]); TUDO('{prices_sheet_name}'!{p_root_name}[Preco]))"
        );
        let compiled = compile_user_formula_in_workbook(
            &formula_txt,
            s_orders,
            ids.item_type,
            None,
            &wb_ctx,
            &wb_dag,
            FormulaLocale::PtBr,
        )
        .unwrap();
        let mut f_cross = FieldDef::scalar("PrecoTab", ScalarKind::Number);
        f_cross.formula = Some(compiled.canonical);
        let f_cross_id = f_cross.id;
        app.apply_op(
            Operation::Schema(SchemaOp::AddField {
                type_id: ids.item_type,
                field: f_cross,
                index: 3,
            }),
            "Add cross formula",
        );
        app.sync_workbook_cross_sheet_deps();
        let _ = app.sync_active_sheet_cross_sheets(true);

        let dash = DashboardDef {
            title: Some("Dash Teste".into()),
            widgets: vec![DashboardWidget::kpi(
                WidgetId::from_u128(11),
                Some("Preço Tabela".into()),
                GridRect::new(0, 0, 6, 3),
                ids.item_type,
                Some(f_cross_id),
                DashboardAggKind::Sum,
            )],
            ..DashboardDef::new_empty()
        };
        assert!(app.set_sheet_dashboard(s_orders, Some(dash.clone())));

        let ctx = egui::Context::default();
        let sheet_ctx = app.dashboard_sheet_context(s_orders, false);
        let server = DashboardServer::start(
            sheet_ctx.clone(),
            DashboardServerConfig::default(),
            std::sync::Arc::new(|| {}),
        )
        .unwrap();
        let mut sess =
            DashboardSessionState::new(server, s_orders, sheet_ctx, std::sync::Arc::new(|| {}));
        sess.timing = DashboardSyncTiming {
            debounce: Duration::from_millis(60),
            slice_budget: Duration::from_nanos(1), // força múltiplas fatias!
        };
        app.dashboard_session = Some(sess);

        let drain_until_fresh = |app: &mut EditorApp| -> u64 {
            let refs_before = std::sync::Arc::strong_count(&app.document);
            let deadline = Instant::now() + Duration::from_secs(3);
            while Instant::now() < deadline {
                app.poll_dashboard_session(&ctx);
                assert_eq!(
                    std::sync::Arc::strong_count(&app.document),
                    refs_before,
                    "extração fatiada e compressão nunca devem reter Arc::clone(&app.document)"
                );
                if app
                    .dashboard_session
                    .as_ref()
                    .is_some_and(|s| s.published_fp.is_some() && s.stale_since.is_none())
                {
                    return app.dashboard_session.as_ref().unwrap().latest_submitted_gen;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            panic!("timeout aguardando extração fatiada estabilizar");
        };

        assert_eq!(std::sync::Arc::strong_count(&app.document), 1);
        let gen0 = drain_until_fresh(&mut app);

        // Trigger 1: Dados
        let r0 = app.document.root_records[0];
        app.apply_op(
            Operation::Data(DataOp::SetCellValue {
                address: CellAddress::new(r0, ids.ped_cliente),
                value: Value::Text("Cliente-Trigger-Dados".into()),
            }),
            "t1",
        );
        let gen1 = drain_until_fresh(&mut app);
        assert!(gen1 > gen0, "mudança de dados deve disparar nova extração");

        // Trigger 2: Schema
        app.apply_op(
            Operation::Schema(SchemaOp::RenameField {
                type_id: ids.item_type,
                field_id: f_cross_id,
                new_name: "PrecoTabRenomeado".into(),
            }),
            "t2",
        );
        let gen2 = drain_until_fresh(&mut app);
        assert!(gen2 > gen1, "mudança de schema deve disparar nova extração");

        // Trigger 3: Filtro
        app.view.filters.insert(
            ids.ped_cliente,
            nestor_view::ColumnFilter {
                condition: Some(nestor_view::FilterCondition {
                    op: nestor_view::FilterOp::Contains,
                    operand: "Cliente".into(),
                }),
                ..nestor_view::ColumnFilter::default()
            },
        );
        let gen3 = drain_until_fresh(&mut app);
        assert!(gen3 > gen2, "mudança de filtro deve disparar nova extração");

        // Trigger 4: Definição do dashboard
        let mut dash2 = dash.clone();
        dash2.respect_sheet_filter = true;
        assert!(app.set_sheet_dashboard(s_orders, Some(dash2)));
        let gen4 = drain_until_fresh(&mut app);
        assert!(
            gen4 > gen3,
            "mudança de dashboard deve disparar nova extração"
        );

        // Trigger 5: Aba ativa (troca para Precos enquanto dashboard permanece vinculado a Pedidos)
        assert!(app.switch_to_sheet(s_prices));
        let gen5 = drain_until_fresh(&mut app);
        assert!(gen5 > gen4, "mudança de aba ativa deve invalidar/atualizar");

        // Trigger 6: Aba de origem de uma fórmula entre abas (`Precos` editada!)
        app.apply_op(
            Operation::Data(DataOp::SetCellValue {
                address: CellAddress::new(p_rec, f_preco_id),
                value: Value::Number(Decimal::from_i64(777)),
            }),
            "t6 source sheet",
        );
        let gen6 = drain_until_fresh(&mut app);
        assert!(
            gen6 > gen5,
            "edição na aba de origem de fórmula deve invalidar e re-extrair"
        );

        // Sob edição contínua mais rápida que o debounce (a cada 15 ms < 60 ms):
        // mantém aviso de dados desatualizados sem travar nem escalar para passe único,
        // e conclui a extração na primeira pausa após o fim das edições.
        for step_n in 1..=12i64 {
            app.apply_op(
                Operation::Data(DataOp::SetCellValue {
                    address: CellAddress::new(p_rec, f_preco_id),
                    value: Value::Number(Decimal::from_i64(800 + step_n)),
                }),
                "burst",
            );
            app.poll_dashboard_session(&ctx);
            let sess = app.dashboard_session.as_ref().unwrap();
            assert!(
                sess.stale_since.is_some(),
                "durante edição contínua o aviso de dados desatualizados deve permanecer ativo"
            );
            assert!(
                sess.active_extraction.is_none(),
                "durante digitação contínua abaixo do debounce não deve gastar fatias descartáveis"
            );
            assert_eq!(
                sess.latest_submitted_gen, gen6,
                "não deve forçar conclusão bloqueante durante rajada contínua"
            );
            std::thread::sleep(Duration::from_millis(15));
        }
        // Na primeira pausa, conclui a extração fatiada, publica a última revisão e limpa stale.
        let gen7 = drain_until_fresh(&mut app);
        assert!(
            gen7 > gen6,
            "na primeira pausa após edição contínua deve concluir e publicar o snapshot"
        );
        assert!(app
            .dashboard_session
            .as_ref()
            .unwrap()
            .stale_since
            .is_none());

        app.close_dashboard_session();
    }

    #[test]
    fn app_crash_recovery_replays_interleaved_dashboard_and_cell_edits_across_two_sheets() {
        use nestor_core::{DashboardAggKind, DashboardWidget, GridRect, WidgetId};

        let ns = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("nestor_dash_interleaved_{ns}"));
        std::fs::create_dir_all(&dir).unwrap();
        let doc_path = dir.join("interleaved.eda");

        let (demo_doc, ids) = nestor_core::synthetic::build_demo_document();
        let mut app = EditorApp::new_headless_bench(Locale::PtBr);
        app.replace_with_single_document(demo_doc, ViewState::new());
        let s1 = app.active_sheet_id;
        let s2 = app
            .duplicate_sheet(s1, true)
            .expect("duplicação determinística da aba");
        app.switch_to_sheet(s1);

        // Salva base inicial em disco.
        let (wb_init, views_init) = app.snapshot_workbook_and_views();
        app.store.save(&doc_path, &wb_init, &views_init).unwrap();
        app.open_path(doc_path.clone());
        app.flush_background_tasks();
        app.switch_to_sheet(s1);

        let r1 = app.document.root_records[0];
        let f1_cli = ids.ped_cliente;
        let dash1_v1 = DashboardDef {
            title: Some("Dash A v1".into()),
            widgets: vec![DashboardWidget::kpi(
                WidgetId::from_u128(701),
                Some("Total A".into()),
                GridRect::new(0, 0, 4, 2),
                ids.pag_type,
                Some(ids.pag_val),
                DashboardAggKind::Sum,
            )],
            ..DashboardDef::new_empty()
        };

        // 1) Edição de célula na Aba 1
        app.apply_op(
            Operation::Data(DataOp::SetCellValue {
                address: CellAddress::new(r1, f1_cli),
                value: Value::Text("Cliente-A-Intercalado-1".into()),
            }),
            "Edit A1",
        );
        // 2) Edição de dashboard na Aba 1
        assert!(app.set_sheet_dashboard(s1, Some(dash1_v1.clone())));

        // 3) Alterna para Aba 2, edita célula e edita dashboard
        assert!(app.switch_to_sheet(s2));
        let r2 = app.document.root_records[0];
        let f2_cli = app
            .document
            .schema
            .type_def(app.document.schema.root_type)
            .unwrap()
            .scalar_fields()
            .find(|f| f.name == "Cliente")
            .unwrap()
            .id;
        app.apply_op(
            Operation::Data(DataOp::SetCellValue {
                address: CellAddress::new(r2, f2_cli),
                value: Value::Text("Cliente-B-Intercalado".into()),
            }),
            "Edit B1",
        );
        let dash2 = DashboardDef {
            title: Some("Dash B Final".into()),
            respect_sheet_filter: true,
            widgets: vec![DashboardWidget::kpi(
                WidgetId::from_u128(702),
                Some("Count B".into()),
                GridRect::new(0, 0, 6, 2),
                app.document.schema.root_type,
                Some(f2_cli),
                DashboardAggKind::Count,
            )],
            ..DashboardDef::new_empty()
        };
        assert!(app.set_sheet_dashboard(s2, Some(dash2.clone())));

        // 4) Volta para Aba 1, faz mais uma edição de célula + edição final de dashboard
        assert!(app.switch_to_sheet(s1));
        app.apply_op(
            Operation::Data(DataOp::SetCellValue {
                address: CellAddress::new(r1, f1_cli),
                value: Value::Text("Cliente-A-Intercalado-Final".into()),
            }),
            "Edit A2",
        );
        let mut dash1_v2 = dash1_v1;
        dash1_v2.title = Some("Dash A Final".into());
        assert!(app.set_sheet_dashboard(s1, Some(dash1_v2.clone())));

        // Garante que o worker FIFO terminou de gravar o .recovery.oplog e simula crash (sem save nem clear_recovery).
        app.flush_background_tasks();
        app.shutdown_recovery_worker();
        if let Some(lock) = app.doc_lock.take() {
            lock.release();
        }
        // Limpa current_path antes do drop para simular encerramento abrupto sem apagar .recovery.oplog.
        app.current_path = None;
        drop(app);

        assert!(SqliteStore::has_recovery(&doc_path));
        let store = SqliteStore::new();
        let (rec_wb, _) = store.load_recovery(&doc_path).unwrap().unwrap();
        assert_eq!(
            rec_wb
                .sheet(s1)
                .unwrap()
                .doc
                .cell_value(CellAddress::new(r1, f1_cli)),
            &Value::Text("Cliente-A-Intercalado-Final".into())
        );
        assert_eq!(
            rec_wb
                .sheet(s2)
                .unwrap()
                .doc
                .cell_value(CellAddress::new(r2, f2_cli)),
            &Value::Text("Cliente-B-Intercalado".into())
        );
        assert_eq!(
            rec_wb.sheet(s1).unwrap().dashboard.as_ref(),
            Some(&dash1_v2)
        );
        assert_eq!(rec_wb.sheet(s2).unwrap().dashboard.as_ref(), Some(&dash2));

        let _ = store.clear_recovery(&doc_path);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dashboard_opened_from_second_and_third_tab_uses_tab_data_and_clears_stale_on_switch() {
        use nestor_core::{DashboardAggKind, DashboardWidget, Decimal, GridRect, WidgetId};
        use nestor_formulas::{compile_user_formula, DependencyGraph, FormulaLocale};

        let mut app = EditorApp::new_headless_bench(Locale::PtBr);
        let make_tab_data = |app: &mut EditorApp,
                             label: &str,
                             base_val: i64|
         -> (SheetId, TypeId, FieldId, FieldId, RecordId) {
            let sid = app.active_sheet_id;
            let tid = app.document.schema.root_type;
            app.apply_op(
                Operation::Schema(SchemaOp::RenameRecordType {
                    type_id: tid,
                    new_name: label.into(),
                }),
                "ren",
            );
            let f_val = FieldDef::scalar("Valor", ScalarKind::Number);
            let f_val_id = f_val.id;
            app.apply_op(
                Operation::Schema(SchemaOp::AddField {
                    type_id: tid,
                    field: f_val,
                    index: 0,
                }),
                "add_val",
            );
            let dag = DependencyGraph::from_schema(&app.document.schema);
            let comp = compile_user_formula(
                "=[Valor]*2",
                tid,
                None,
                &app.document.schema,
                &dag,
                FormulaLocale::PtBr,
            )
            .unwrap();
            let mut f_dobro = FieldDef::scalar("Dobro", ScalarKind::Number);
            f_dobro.formula = Some(comp.canonical);
            let f_dobro_id = f_dobro.id;
            app.apply_op(
                Operation::Schema(SchemaOp::AddField {
                    type_id: tid,
                    field: f_dobro,
                    index: 1,
                }),
                "add_dobro",
            );
            let rec = RecordId::new();
            app.apply_op(
                Operation::Data(DataOp::InsertRecord {
                    record: nestor_core::RecordSubtree::new_empty(rec, tid),
                    index: 0,
                }),
                "ins",
            );
            app.apply_op(
                Operation::Data(DataOp::SetCellValue {
                    address: CellAddress::new(rec, f_val_id),
                    value: Value::Number(Decimal::from_i64(base_val)),
                }),
                "set_val",
            );
            let dash = DashboardDef {
                title: Some(format!("Dash {label}")),
                widgets: vec![DashboardWidget::kpi(
                    WidgetId::new(),
                    Some(format!("KPI {label}")),
                    GridRect::new(0, 0, 4, 2),
                    tid,
                    Some(f_dobro_id),
                    DashboardAggKind::Sum,
                )],
                ..DashboardDef::new_empty()
            };
            assert!(app.set_sheet_dashboard(sid, Some(dash)));
            (sid, tid, f_val_id, f_dobro_id, rec)
        };

        let (s1, _, _, _, _) = make_tab_data(&mut app, "Aba1", 100);
        let _ = app.create_new_sheet();
        let (s2, _, f2_val, _, r2) = make_tab_data(&mut app, "Aba2", 200);
        let _ = app.create_new_sheet();
        let (s3, _, _, _, _) = make_tab_data(&mut app, "Aba3", 300);

        let ctx = egui::Context::default();
        let drain_fresh = |app: &mut EditorApp| -> ProjectedSnapshot {
            let deadline = Instant::now() + Duration::from_secs(3);
            while Instant::now() < deadline {
                app.poll_dashboard_session(&ctx);
                if app
                    .dashboard_session
                    .as_ref()
                    .is_some_and(|s| s.published_fp.is_some() && s.stale_since.is_none())
                {
                    return app
                        .dashboard_session
                        .as_ref()
                        .unwrap()
                        .last_completed_snapshot
                        .as_ref()
                        .unwrap()
                        .0
                        .clone();
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            panic!("timeout aguardando snapshot estabilizar");
        };

        // 1. Abre dashboard estando na 2ª aba (`s2`) -> deve projetar dados de `s2` (Dobro = 400).
        assert!(app.switch_to_sheet(s2));
        let ctx2 = app.dashboard_sheet_context(s2, false);
        let srv = DashboardServer::start(
            ctx2.clone(),
            DashboardServerConfig::default(),
            std::sync::Arc::new(|| {}),
        )
        .unwrap();
        let mut sess = DashboardSessionState::new(srv, s2, ctx2, std::sync::Arc::new(|| {}));
        sess.timing.debounce = Duration::from_millis(10);
        app.dashboard_session = Some(sess);

        let snap_s2 = drain_fresh(&mut app);
        assert_eq!(snap_s2.sheet_id, s2);
        assert_eq!(snap_s2.sheet_name, "Aba2");
        let get_first_mantissa = |snap: &ProjectedSnapshot| -> i128 {
            match &snap.blocks[0].columns[0].values {
                nestor_dashboard::ProjectedColumnValues::Number { mantissas, .. } => {
                    mantissas[0].as_ref().unwrap().to_i128().unwrap()
                }
                other => panic!("esperada coluna Number, veio {other:?}"),
            }
        };
        assert_eq!(
            get_first_mantissa(&snap_s2),
            400,
            "Aba 2 deve projetar 200*2 = 400"
        );

        // 2. Troca para Aba 1 no Nestor com dashboard aberto na Aba 2 -> continua projetando Aba 2 (400).
        assert!(app.switch_to_sheet(s1));
        let snap_s2_parked = drain_fresh(&mut app);
        assert_eq!(snap_s2_parked.sheet_id, s2);
        assert_eq!(get_first_mantissa(&snap_s2_parked), 400);

        // 3. Volta para Aba 2, edita Valor 200 -> 250 (mesmo schema_hash!) e troca para Aba 3 ->
        //    parked_eval_cache NÃO pode retornar o valor antigo (400), deve projetar 500!
        assert!(app.switch_to_sheet(s2));
        app.apply_op(
            Operation::Data(DataOp::SetCellValue {
                address: CellAddress::new(r2, f2_val),
                value: Value::Number(Decimal::from_i64(250)),
            }),
            "edit_s2",
        );
        assert!(app.switch_to_sheet(s3));
        let snap_s2_updated = drain_fresh(&mut app);
        assert_eq!(snap_s2_updated.sheet_id, s2);
        assert_eq!(
            get_first_mantissa(&snap_s2_updated),
            500,
            "parked_eval_cache não pode ficar obsoleto após editar Aba 2 e trocar de aba"
        );

        // 4. Troca a sessão do dashboard para a 3ª aba (`s3`) ->
        //    snapshot antigo de `s2` no servidor deve ser limpo imediatamente, e snapshot de `s2`
        //    que eventualmente chegue atrasado do compressor deve ser descartado!
        let stale_s2_snap = snap_s2_updated.clone();
        if let Some(s) = app.dashboard_session.as_mut() {
            let stale_gen = s.latest_submitted_gen;
            s.compressor.submit(stale_gen, stale_s2_snap, true);
            s.reset_sync_for_sheet_switch(s3);
            assert!(
                !s.server.has_snapshot(),
                "ao trocar o dashboard para a 3ª aba, o snapshot antigo da 2ª aba deve ser limpo no servidor"
            );
        }
        let snap_s3 = drain_fresh(&mut app);
        assert_eq!(snap_s3.sheet_id, s3);
        assert_eq!(snap_s3.sheet_name, "Aba3");
        assert_eq!(
            get_first_mantissa(&snap_s3),
            600,
            "Aba 3 deve projetar 300*2 = 600"
        );

        app.close_dashboard_session();
    }

    #[test]
    fn multi_sheet_dashboard_lazy_loads_only_used_tabs_updates_on_edit_and_rebinds_on_delete() {
        use nestor_core::{DashboardAggKind, DashboardWidget, Decimal, GridRect, WidgetId};

        let ns = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("nestor_p3_multi_{ns}"));
        std::fs::create_dir_all(&dir).unwrap();
        let doc_path = dir.join("multi.eda");

        let mut app = EditorApp::new_headless_bench(Locale::PtBr);
        let build_sheet =
            |app: &mut EditorApp, name: &str, v: i64| -> (SheetId, TypeId, FieldId, RecordId) {
                let sid = app.active_sheet_id;
                let tid = app.document.schema.root_type;
                app.apply_op(
                    Operation::Schema(SchemaOp::RenameRecordType {
                        type_id: tid,
                        new_name: name.into(),
                    }),
                    "ren",
                );
                let f_val = FieldDef::scalar("Valor", ScalarKind::Number);
                let fid = f_val.id;
                app.apply_op(
                    Operation::Schema(SchemaOp::AddField {
                        type_id: tid,
                        field: f_val,
                        index: 0,
                    }),
                    "add_f",
                );
                let rid = RecordId::new();
                app.apply_op(
                    Operation::Data(DataOp::InsertRecord {
                        record: nestor_core::RecordSubtree::new_empty(rid, tid),
                        index: 0,
                    }),
                    "ins",
                );
                app.apply_op(
                    Operation::Data(DataOp::SetCellValue {
                        address: CellAddress::new(rid, fid),
                        value: Value::Number(Decimal::from_i64(v)),
                    }),
                    "set",
                );
                (sid, tid, fid, rid)
            };

        let (s_a, tid_a, fid_a, rid_a) = build_sheet(&mut app, "AbaA", 111);
        let _ = app.create_new_sheet();
        let (s_b, tid_b, fid_b, rid_b) = build_sheet(&mut app, "AbaB", 222);
        let _ = app.create_new_sheet();
        let (s_unused, _, _, _) = build_sheet(&mut app, "AbaNaoUsada", 999);

        // Cria aba SheetKind::Dashboard usando apenas AbaA e AbaB (NÃO usa AbaNaoUsada).
        let s_dash = app.create_dashboard_sheet();
        assert_eq!(app.active_sheet_kind(), SheetKind::Dashboard);
        let dash = DashboardDef {
            title: Some("Consolidado".into()),
            widgets: vec![
                DashboardWidget::kpi(
                    WidgetId::from_u128(1),
                    Some("KPI A".into()),
                    GridRect::new(0, 0, 6, 2),
                    tid_a,
                    Some(fid_a),
                    DashboardAggKind::Sum,
                )
                .with_sheet(s_a),
                DashboardWidget::kpi(
                    WidgetId::from_u128(2),
                    Some("KPI B".into()),
                    GridRect::new(6, 0, 6, 2),
                    tid_b,
                    Some(fid_b),
                    DashboardAggKind::Sum,
                )
                .with_sheet(s_b),
            ],
            ..DashboardDef::new_empty()
        };
        assert!(app.set_sheet_dashboard(s_dash, Some(dash.clone())));

        // Salva em disco e reabre em modo preguiçoso (com s_dash ativa!)
        let (wb, views) = app.snapshot_workbook_and_views();
        app.store.save(&doc_path, &wb, &views).unwrap();
        let mut app2 = EditorApp::new_headless_bench(Locale::PtBr);
        app2.open_path(doc_path.clone());
        app2.flush_background_tasks();
        assert_eq!(app2.active_sheet_id, s_dash);
        assert_eq!(app2.active_sheet_kind(), SheetKind::Dashboard);
        assert_eq!(app2.sheet_dashboard(s_dash), Some(&dash));

        // Antes de abrir o dashboard, todas as 3 abas de dados estão `Unloaded`!
        let is_unloaded = |a: &EditorApp, sid: SheetId| -> bool {
            a.sheets
                .iter()
                .find(|s| s.meta.id == sid)
                .and_then(|s| s.parked.as_ref())
                .is_some_and(ParkedSheet::is_unloaded)
        };
        assert!(is_unloaded(&app2, s_a));
        assert!(is_unloaded(&app2, s_b));
        assert!(is_unloaded(&app2, s_unused));

        let ctx = egui::Context::default();
        let d_ctx = app2.dashboard_sheet_context(s_dash, false);
        let srv = DashboardServer::start(
            d_ctx.clone(),
            DashboardServerConfig::default(),
            std::sync::Arc::new(|| {}),
        )
        .unwrap();
        let mut sess = DashboardSessionState::new(srv, s_dash, d_ctx, std::sync::Arc::new(|| {}));
        sess.timing.debounce = Duration::from_millis(10);
        app2.dashboard_session = Some(sess);

        let drain_fresh = |a: &mut EditorApp| -> ProjectedSnapshot {
            let deadline = Instant::now() + Duration::from_secs(3);
            while Instant::now() < deadline {
                a.poll_dashboard_session(&ctx);
                if a.dashboard_session
                    .as_ref()
                    .is_some_and(|s| s.published_fp.is_some() && s.stale_since.is_none())
                {
                    return a
                        .dashboard_session
                        .as_ref()
                        .unwrap()
                        .last_completed_snapshot
                        .as_ref()
                        .unwrap()
                        .0
                        .clone();
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            panic!("timeout aguardando snapshot multi-abas");
        };

        let snap1 = drain_fresh(&mut app2);
        // Carregou SOMENTE AbaA e AbaB; AbaNaoUsada continuou `Unloaded`!
        assert!(!is_unloaded(&app2, s_a));
        assert!(!is_unloaded(&app2, s_b));
        assert!(
            is_unloaded(&app2, s_unused),
            "aba de dados não usada pelo SheetKind::Dashboard deve permanecer Unloaded"
        );
        assert_eq!(snap1.sheets.len(), 2);

        let sheet_first_val = |snap: &ProjectedSnapshot, sid: SheetId| -> i128 {
            let sd = snap.sheets.iter().find(|s| s.sheet_id == sid).unwrap();
            match &sd.blocks[0].columns[0].values {
                nestor_dashboard::ProjectedColumnValues::Number { mantissas, .. } => {
                    mantissas[0].as_ref().unwrap().to_i128().unwrap()
                }
                other => panic!("esperada coluna Number, veio {other:?}"),
            }
        };
        assert_eq!(sheet_first_val(&snap1, s_a), 111);
        assert_eq!(sheet_first_val(&snap1, s_b), 222);

        // Edita AbaA -> dashboard aberto atualiza ao vivo!
        assert!(app2.switch_to_sheet(s_a));
        app2.apply_op(
            Operation::Data(DataOp::SetCellValue {
                address: CellAddress::new(rid_a, fid_a),
                value: Value::Number(Decimal::from_i64(444)),
            }),
            "edit_a",
        );
        let snap2 = drain_fresh(&mut app2);
        assert_eq!(sheet_first_val(&snap2, s_a), 444);
        assert_eq!(sheet_first_val(&snap2, s_b), 222);

        // Edita AbaB -> dashboard aberto atualiza ao vivo!
        assert!(app2.switch_to_sheet(s_b));
        app2.apply_op(
            Operation::Data(DataOp::SetCellValue {
                address: CellAddress::new(rid_b, fid_b),
                value: Value::Number(Decimal::from_i64(555)),
            }),
            "edit_b",
        );
        let snap3 = drain_fresh(&mut app2);
        assert_eq!(sheet_first_val(&snap3, s_a), 444);
        assert_eq!(sheet_first_val(&snap3, s_b), 555);

        // Confirmação de exclusão de AbaA lista o componente afetado (`KPI A`) e permite re-vincular à AbaB!
        let affected = app2.affected_dashboard_widgets_for_delete(s_a);
        assert_eq!(affected.len(), 1);
        assert_eq!(affected[0].widget_label, "KPI A");
        assert!(app2.delete_sheet_irreversible_with_rebind(s_a, Some(s_b)));
        // Dashboard permanece aberto e re-vinculado à AbaB sem issues!
        assert!(app2.is_dashboard_open());
        let snap4 = drain_fresh(&mut app2);
        assert_eq!(snap4.sheets.len(), 1);
        assert_eq!(snap4.sheets[0].sheet_id, s_b);
        assert_eq!(
            app2.sheet_dashboard(s_dash).unwrap().widgets[0].bindings[0].sheet_id,
            Some(s_b)
        );

        app2.close_dashboard_session();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
