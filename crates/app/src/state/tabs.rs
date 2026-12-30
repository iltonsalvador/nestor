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

//! Gestão multi-abas em memória (`T01`, `T02`, `T09`, `T10`, `T20`, `T21`, `T23`, `T33`).
//!
//! A aba ativa fica projetada diretamente nos campos vivos de `EditorApp` (`document`,
//! `view`, `view_cache`, `layout`, `scroll_x/y`, `active_target`, `anchor_memory`,
//! `active_level_filter`) enquanto as abas inativas permanecem estacionadas em
//! `self.sheets[i].parked`. Abas nunca visitadas mantêm `runtime: None` (*lazy view*),
//! evitando qualquer custo de CPU/memória de `ViewCache` e `LayoutEngine` até o primeiro acesso.

use super::*;
use nestor_core::{
    clone_sheet_deterministic, next_duplicate_sheet_name, sanitize_sheet_name, validate_sheet_name,
    SheetEntry, SheetId, SheetKind, SheetMeta, SheetNameError, Workbook, WorkbookMetaOp,
    WorkbookMetaOutcome, MAX_SHEET_NAME_CHARS,
};

pub struct ParkedSheetRuntime {
    pub view_cache: ViewCache,
    pub layout: LayoutEngine,
    pub scroll_x: f32,
    pub scroll_y: f64,
    pub active_target: Option<GridTarget>,
    pub anchor_memory: AnchorMemory,
    pub active_level_filter: Option<usize>,
}

pub enum ParkedSheetStorage {
    Loaded(std::sync::Arc<Document>),
    /// Aba aberta em modo preguiçoso (`T35`): schema em memória, registros permanecem no `.eda`.
    Unloaded {
        schema: nestor_core::Schema,
        record_count: usize,
    },
}

pub struct ParkedSheet {
    pub storage: ParkedSheetStorage,
    pub view: ViewState,
    /// `None` enquanto a aba ainda não foi visitada nesta sessão (*lazy view* — `T33`).
    pub runtime: Option<ParkedSheetRuntime>,
}

impl ParkedSheet {
    pub fn loaded(
        doc: std::sync::Arc<Document>,
        view: ViewState,
        runtime: Option<ParkedSheetRuntime>,
    ) -> Self {
        Self {
            storage: ParkedSheetStorage::Loaded(doc),
            view,
            runtime,
        }
    }

    pub fn unloaded(schema: nestor_core::Schema, record_count: usize, view: ViewState) -> Self {
        Self {
            storage: ParkedSheetStorage::Unloaded {
                schema,
                record_count,
            },
            view,
            runtime: None,
        }
    }

    #[must_use]
    pub fn doc(&self) -> Option<&std::sync::Arc<Document>> {
        match &self.storage {
            ParkedSheetStorage::Loaded(d) => Some(d),
            ParkedSheetStorage::Unloaded { .. } => None,
        }
    }

    pub fn doc_mut(&mut self) -> Option<&mut std::sync::Arc<Document>> {
        match &mut self.storage {
            ParkedSheetStorage::Loaded(d) => Some(d),
            ParkedSheetStorage::Unloaded { .. } => None,
        }
    }

    #[cfg(test)]
    #[must_use]
    pub fn is_unloaded(&self) -> bool {
        matches!(self.storage, ParkedSheetStorage::Unloaded { .. })
    }

    #[must_use]
    pub fn schema(&self) -> &nestor_core::Schema {
        match &self.storage {
            ParkedSheetStorage::Loaded(d) => &d.schema,
            ParkedSheetStorage::Unloaded { schema, .. } => schema,
        }
    }

    #[must_use]
    pub fn record_count(&self) -> usize {
        match &self.storage {
            ParkedSheetStorage::Loaded(d) => d.total_records(),
            ParkedSheetStorage::Unloaded { record_count, .. } => *record_count,
        }
    }
}

pub struct SheetTabSlot {
    pub meta: SheetMeta,
    pub dashboard: Option<nestor_core::DashboardDef>,
    /// `None` para a aba ativa (projetada diretamente em `EditorApp`); `Some` para abas inativas.
    pub parked: Option<ParkedSheet>,
}

#[derive(Clone, Debug)]
pub struct TabRenameSession {
    pub sheet_id: SheetId,
    pub buffer: String,
    pub error_msg: Option<String>,
    pub request_focus: bool,
    pub select_all: bool,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum TabContextSubmenu {
    Duplicate,
    Color,
    Icon,
}

#[derive(Clone, Debug)]
pub struct TabContextMenuState {
    pub sheet_id: SheetId,
    pub pos: egui::Pos2,
    pub tab_rect: egui::Rect,
    pub just_opened: bool,
    pub nav: crate::menu::MenuNavState,
    pub active_submenu: Option<TabContextSubmenu>,
    pub custom_hex: String,
    pub show_custom_hex: bool,
}

#[derive(Clone, Debug)]
pub struct AffectedDashboardWidget {
    #[allow(dead_code)]
    pub dashboard_sheet_id: SheetId,
    pub dashboard_sheet_name: String,
    #[allow(dead_code)]
    pub widget_id: nestor_core::WidgetId,
    pub widget_label: String,
}

#[derive(Clone, Debug)]
pub struct TabDeleteConfirmState {
    pub sheet_id: SheetId,
    pub sheet_name: String,
    pub record_count: usize,
    pub has_dashboard: bool,
    pub affected_formulas: Vec<String>,
    pub affected_dashboard_widgets: Vec<AffectedDashboardWidget>,
    pub rebind_candidates: Vec<(SheetId, String)>,
    pub rebind_target_sheet: Option<SheetId>,
    pub anchor_rect: egui::Rect,
    pub just_opened: bool,
}

#[derive(Clone, Debug)]
pub struct TabListPopoverState {
    pub anchor_pos: egui::Pos2,
    pub search_text: String,
    pub just_opened: bool,
    pub request_focus: bool,
}

#[derive(Clone, Debug)]
pub struct TabDragState {
    pub sheet_id: SheetId,
    pub origin_index: usize,
    pub start_x: f32,
    pub current_x: f32,
    pub active: bool,
}

pub(super) struct SheetArcSnap {
    pub(super) meta: SheetMeta,
    pub(super) doc: std::sync::Arc<Document>,
    pub(super) view: ViewState,
    pub(super) dashboard: Option<nestor_core::DashboardDef>,
}

pub(super) struct WorkbookArcSnapshot {
    pub(super) title: String,
    pub(super) active_sheet_id: SheetId,
    pub(super) sheets: Vec<SheetArcSnap>,
    pub(super) unloaded_sheet_ids: HashSet<SheetId>,
    pub(super) source_path: Option<PathBuf>,
    pub(super) custom_formats: Vec<CustomFormatDef>,
    pub(super) import_profiles: Vec<nestor_core::ImportProfileRecord>,
    pub(super) import_history: Vec<nestor_core::ImportHistoryEntry>,
    pub(super) cross_sheet_deps: Vec<nestor_core::CrossSheetDep>,
}

impl WorkbookArcSnapshot {
    pub(super) fn into_workbook_and_views(self) -> (Workbook, HashMap<SheetId, ViewState>) {
        let mut sheets = Vec::with_capacity(self.sheets.len());
        let mut views = HashMap::with_capacity(self.sheets.len());
        for s in self.sheets {
            let sid = s.meta.id;
            let doc = std::sync::Arc::try_unwrap(s.doc).unwrap_or_else(|arc| (*arc).clone());
            views.insert(sid, s.view);
            sheets.push(SheetEntry {
                meta: s.meta,
                doc,
                dashboard: s.dashboard,
            });
        }
        let wb = Workbook {
            title: self.title,
            active_sheet_id: self.active_sheet_id,
            sheets,
            custom_formats: self.custom_formats,
            import_profiles: self.import_profiles,
            import_history: self.import_history,
            cross_sheet_deps: self.cross_sheet_deps,
        };
        (wb, views)
    }
}

impl EditorApp {
    #[must_use]
    pub fn default_first_sheet_name_for_locale(locale: Locale) -> String {
        format!("{} 1", locale.strings().tabs.default_sheet_prefix)
    }

    #[must_use]
    pub fn sheet_name(&self, sheet_id: SheetId) -> Option<&str> {
        self.sheets
            .iter()
            .find(|s| s.meta.id == sheet_id)
            .map(|s| s.meta.name.as_str())
    }

    #[must_use]
    pub fn active_sheet_name(&self) -> &str {
        self.sheet_name(self.active_sheet_id)
            .or_else(|| self.sheets.first().map(|s| s.meta.name.as_str()))
            .unwrap_or("Planilha 1")
    }

    #[must_use]
    pub fn active_sheet_meta(&self) -> Option<&SheetMeta> {
        self.sheets
            .iter()
            .find(|s| s.meta.id == self.active_sheet_id)
            .or_else(|| self.sheets.first())
            .map(|s| &s.meta)
    }

    #[must_use]
    pub fn active_sheet_kind(&self) -> SheetKind {
        self.active_sheet_meta()
            .map(|m| m.kind.clone())
            .unwrap_or(SheetKind::Data)
    }

    /// Mantém `slot.meta.name` sincronizado somente quando uma operação de schema direta
    /// (`SchemaOp::RenameRecordType`) efetivamente alterou o nome do bloco raiz da aba ativa.
    pub(super) fn sync_active_tab_name_if_root_renamed(&mut self, old_root_name: Option<&str>) {
        let active_id = self.active_sheet_id;
        let Some(pos) = self.sheets.iter().position(|s| s.meta.id == active_id) else {
            return;
        };
        if !self.sheets[pos].meta.kind.syncs_name_with_root_block() {
            return;
        }
        let Some(root_name) = self
            .document
            .schema
            .type_def(self.document.schema.root_type)
            .map(|td| td.name.clone())
        else {
            return;
        };
        if old_root_name == Some(root_name.as_str()) || self.sheets[pos].meta.name == root_name {
            return;
        }
        if let Ok(validated) = validate_sheet_name(
            &root_name,
            self.sheets
                .iter()
                .filter(|s| s.meta.id != active_id)
                .map(|s| s.meta.name.as_str()),
        ) {
            self.sheets[pos].meta.name = validated;
        }
    }

    pub(super) fn active_root_block_name_owned(&self) -> Option<String> {
        if !self.active_sheet_kind().syncs_name_with_root_block() {
            return None;
        }
        self.document
            .schema
            .type_def(self.document.schema.root_type)
            .map(|td| td.name.clone())
    }

    #[must_use]
    pub fn next_unique_sheet_name(&self) -> String {
        let prefix = self.t().tabs.default_sheet_prefix.trim();
        let base = if prefix.is_empty() {
            "Planilha"
        } else {
            prefix
        };
        let mut n = 1usize;
        loop {
            let candidate = format!("{base} {n}");
            let norm = candidate.to_lowercase();
            if !self
                .sheets
                .iter()
                .any(|s| s.meta.name.trim().to_lowercase() == norm)
            {
                return candidate;
            }
            n += 1;
        }
    }

    /// Constrói um snapshot leve `O(abas)` (apenas `Arc::clone` nos documentos carregados;
    /// abas `Unloaded` não são instanciadas em RAM e são preservadas via `ATTACH DATABASE` — `T36`).
    pub(super) fn snapshot_workbook_arc(&self) -> WorkbookArcSnapshot {
        let mut sheets = Vec::with_capacity(self.sheets.len());
        let mut unloaded_sheet_ids = HashSet::new();
        for slot in &self.sheets {
            if slot.meta.id == self.active_sheet_id {
                sheets.push(SheetArcSnap {
                    meta: slot.meta.clone(),
                    doc: std::sync::Arc::clone(&self.document),
                    view: self.view.clone(),
                    dashboard: slot.dashboard.clone(),
                });
            } else if let Some(parked) = &slot.parked {
                match &parked.storage {
                    ParkedSheetStorage::Loaded(arc_doc) => {
                        sheets.push(SheetArcSnap {
                            meta: slot.meta.clone(),
                            doc: std::sync::Arc::clone(arc_doc),
                            view: parked.view.clone(),
                            dashboard: slot.dashboard.clone(),
                        });
                    }
                    ParkedSheetStorage::Unloaded { schema, .. } => {
                        unloaded_sheet_ids.insert(slot.meta.id);
                        sheets.push(SheetArcSnap {
                            meta: slot.meta.clone(),
                            doc: std::sync::Arc::new(Document::from_parts(
                                self.document.title.clone(),
                                schema.clone(),
                            )),
                            view: parked.view.clone(),
                            dashboard: slot.dashboard.clone(),
                        });
                    }
                }
            }
        }
        WorkbookArcSnapshot {
            title: self.document.title.clone(),
            active_sheet_id: self.active_sheet_id,
            sheets,
            unloaded_sheet_ids,
            source_path: self.current_path.clone(),
            custom_formats: self.workbook_custom_formats.clone(),
            import_profiles: self.workbook_import_profiles.clone(),
            import_history: self.workbook_import_history.clone(),
            cross_sheet_deps: self.workbook_cross_sheet_deps.clone(),
        }
    }

    /// Garante que a aba `sheet_id` tenha seus registros carregados em RAM (`T35`).
    pub fn ensure_sheet_loaded(&mut self, sheet_id: SheetId) -> bool {
        if sheet_id == self.active_sheet_id {
            return true;
        }
        let Some(pos) = self.sheets.iter().position(|s| s.meta.id == sheet_id) else {
            return false;
        };
        let schema_opt = self.sheets[pos]
            .parked
            .as_ref()
            .and_then(|p| match &p.storage {
                ParkedSheetStorage::Loaded(_) => None,
                ParkedSheetStorage::Unloaded { schema, .. } => Some(schema.clone()),
            });
        let Some(schema) = schema_opt else {
            return true;
        };
        let Some(path) = self.current_path.clone() else {
            // Sem caminho em disco: materializa documento vazio com o schema conhecido.
            let empty_doc = Document::from_parts(self.document.title.clone(), schema);
            if let Some(parked) = self.sheets[pos].parked.as_mut() {
                parked.storage = ParkedSheetStorage::Loaded(std::sync::Arc::new(empty_doc));
            }
            return true;
        };
        self.status_message = self.t().tabs.loading_sheet.clone();
        match self
            .store
            .load_sheet(&path, sheet_id, &self.document.title, schema)
        {
            Ok(doc) => {
                if let Some(parked) = self.sheets[pos].parked.as_mut() {
                    parked.storage = ParkedSheetStorage::Loaded(std::sync::Arc::new(doc));
                }
                true
            }
            Err(e) => {
                self.error_banner = Some(self.format_store_error(&e));
                false
            }
        }
    }

    /// Constrói um `(Workbook, HashMap<SheetId, ViewState>)` completo (materializando
    /// eventuais abas `Unloaded` do disco quando necessário, ex.: exportação de todas as abas).
    #[must_use]
    pub fn snapshot_workbook_and_views(&self) -> (Workbook, HashMap<SheetId, ViewState>) {
        let mut snap = self.snapshot_workbook_arc();
        if !snap.unloaded_sheet_ids.is_empty() {
            if let Some(path) = &self.current_path {
                for s in &mut snap.sheets {
                    if snap.unloaded_sheet_ids.contains(&s.meta.id) {
                        if let Ok(loaded) = self.store.load_sheet(
                            path,
                            s.meta.id,
                            &self.document.title,
                            s.doc.schema.clone(),
                        ) {
                            s.doc = std::sync::Arc::new(loaded);
                        }
                    }
                }
            }
        }
        snap.into_workbook_and_views()
    }

    /// Instala um `Workbook` completo no editor, construindo `ViewCache` e `LayoutEngine`
    /// **somente** para a aba ativa (`runtime: None` para abas inativas — `T33`).
    pub fn install_workbook(&mut self, wb: Workbook, views: HashMap<SheetId, ViewState>) {
        let lazy = nestor_store::LazyWorkbook {
            title: wb.title,
            active_sheet_id: wb.active_sheet_id,
            sheets: wb
                .sheets
                .into_iter()
                .map(|s| {
                    let record_count = s.doc.total_records();
                    let schema = s.doc.schema.clone();
                    nestor_store::LazySheetEntry {
                        meta: s.meta,
                        schema,
                        doc: Some(s.doc),
                        record_count,
                        dashboard: s.dashboard,
                    }
                })
                .collect(),
            custom_formats: wb.custom_formats,
            import_profiles: wb.import_profiles,
            import_history: wb.import_history,
            cross_sheet_deps: wb.cross_sheet_deps,
            discarded_dashboards: Vec::new(),
        };
        self.install_lazy_workbook(lazy, views);
    }

    /// Instala um `LazyWorkbook` no editor (`T35`), mantendo abas inativas sem dados em RAM
    /// (`ParkedSheetStorage::Unloaded`) até a primeira visita ou demanda explícita.
    pub fn install_lazy_workbook(
        &mut self,
        wb: nestor_store::LazyWorkbook,
        mut views: HashMap<SheetId, ViewState>,
    ) {
        self.cancel_background_view_rebuild();
        self.cancel_background_quick_summary();

        let nestor_store::LazyWorkbook {
            title,
            active_sheet_id,
            sheets,
            custom_formats,
            import_profiles,
            import_history,
            cross_sheet_deps,
            discarded_dashboards: _,
        } = wb;

        self.workbook_custom_formats = custom_formats;
        self.workbook_import_profiles = import_profiles;
        self.workbook_import_history = import_history;
        self.workbook_cross_sheet_deps = cross_sheet_deps;
        self.tab_rename = None;
        self.tab_context_menu = None;
        self.tab_delete_confirm = None;
        self.tab_list_popover = None;
        self.tab_drag = None;
        self.tab_bar_scroll_x = 0.0;
        self.scroll_active_tab_into_view = true;

        let chosen_active = if sheets.iter().any(|s| s.meta.id == active_sheet_id) {
            active_sheet_id
        } else if let Some(first) = sheets.first() {
            first.meta.id
        } else {
            let t = self.t();
            let root_name = t.schema_defaults.root_type_name.clone();
            let fallback_doc = Document::new_empty_with_root(&title, &root_name);
            let meta = SheetMeta::new(root_name);
            let sid = meta.id;
            self.active_sheet_id = sid;
            self.sheets = vec![SheetTabSlot {
                meta,
                dashboard: None,
                parked: None,
            }];
            self.document = std::sync::Arc::new(fallback_doc);
            self.view = ViewState::new();
            self.scroll_x = 0.0;
            self.scroll_y = 0.0;
            self.anchor_memory = AnchorMemory::default();
            self.active_level_filter = None;
            self.rebuild_view_and_layout();
            self.select_first_cell();
            return;
        };

        let mut new_slots = Vec::with_capacity(sheets.len());
        let mut active_doc = None;
        let mut active_view = None;

        for entry in sheets {
            let sid = entry.meta.id;
            let view = views.remove(&sid).unwrap_or_default();
            if sid == chosen_active {
                let mut doc = entry
                    .doc
                    .unwrap_or_else(|| Document::from_parts(title.clone(), entry.schema));
                doc.title = title.clone();
                active_doc = Some(doc);
                active_view = Some(view);
                new_slots.push(SheetTabSlot {
                    meta: entry.meta,
                    dashboard: entry.dashboard,
                    parked: None,
                });
            } else if let Some(mut doc) = entry.doc {
                doc.title = title.clone();
                new_slots.push(SheetTabSlot {
                    meta: entry.meta,
                    dashboard: entry.dashboard,
                    parked: Some(ParkedSheet::loaded(std::sync::Arc::new(doc), view, None)),
                });
            } else {
                new_slots.push(SheetTabSlot {
                    meta: entry.meta,
                    dashboard: entry.dashboard,
                    parked: Some(ParkedSheet::unloaded(
                        entry.schema,
                        entry.record_count,
                        view,
                    )),
                });
            }
        }

        self.active_sheet_id = chosen_active;
        self.sheets = new_slots;
        self.document = std::sync::Arc::new(active_doc.expect("active sheet present"));
        self.view = active_view.unwrap_or_default();
        self.scroll_x = 0.0;
        self.scroll_y = 0.0;
        self.anchor_memory = AnchorMemory::default();
        self.active_level_filter = None;
        self.close_transient_sheet_overlays();
        self.sync_workbook_cross_sheet_deps();
        self.rebuild_view_and_layout();
        self.sync_active_sheet_cross_sheets(true);
        self.select_first_cell();
    }

    /// Substitui todo o workbook por um único `Document` (usado por Novo Documento e
    /// importações como novo arquivo), mantendo o nome da aba igual ao nome do bloco raiz.
    pub fn replace_with_single_document(&mut self, mut doc: Document, view: ViewState) {
        let fallback = Self::default_first_sheet_name_for_locale(self.locale);
        let root_tid = doc.schema.root_type;
        let sheet_name = doc
            .schema
            .type_def(root_tid)
            .map(|td| sanitize_sheet_name(&td.name, &fallback))
            .unwrap_or(fallback);
        if let Some(root_td) = doc.schema.type_def_mut(root_tid) {
            if root_td.name != sheet_name {
                root_td.name = sheet_name.clone();
            }
        }
        let wb = Workbook::from_single_document(doc, sheet_name);
        let mut views = HashMap::new();
        views.insert(wb.active_sheet_id, view);
        self.install_workbook(wb, views);
    }

    pub(super) fn close_transient_sheet_overlays(&mut self) {
        self.filter_popover = None;
        self.agg_popover = None;
        self.context_menu = None;
        self.ribbon_popover = None;
        self.col_config_popover = None;
        self.custom_format_popover = None;
        self.cell_list_dropdown = None;
        self.tab_context_menu = None;
        self.tab_delete_confirm = None;
        self.tab_list_popover = None;
        self.tab_drag = None;
        self.header_rename = None;
        self.focused_header = None;
        self.pending_formula_removal = None;
        self.undo_toast = None;
        self.merge_highlight_cells.clear();
        self.merge_highlight_records.clear();
        self.cf_panel_field = None;
        self.cf_panel_selected = None;
        self.charts_panel_type = None;
        self.charts_panel_selected = None;
    }

    fn park_active_sheet(&mut self) {
        let active_id = self.active_sheet_id;
        let Some(slot) = self.sheets.iter_mut().find(|s| s.meta.id == active_id) else {
            return;
        };
        let doc = std::sync::Arc::clone(&self.document);
        let view = std::mem::take(&mut self.view);
        let view_cache = std::mem::take(&mut self.view_cache);
        let layout = std::mem::take(&mut self.layout);
        let runtime = ParkedSheetRuntime {
            view_cache,
            layout,
            scroll_x: self.scroll_x,
            scroll_y: self.scroll_y,
            active_target: self.active_target.take(),
            anchor_memory: std::mem::take(&mut self.anchor_memory),
            active_level_filter: self.active_level_filter.take(),
        };
        slot.parked = Some(ParkedSheet::loaded(doc, view, Some(runtime)));
    }

    fn activate_parked_sheet(&mut self, target_id: SheetId) {
        if !self.ensure_sheet_loaded(target_id) {
            return;
        }
        let Some(slot) = self.sheets.iter_mut().find(|s| s.meta.id == target_id) else {
            return;
        };
        let Some(parked) = slot.parked.take() else {
            return;
        };
        let doc = match parked.storage {
            ParkedSheetStorage::Loaded(d) => d,
            ParkedSheetStorage::Unloaded { schema, .. } => {
                std::sync::Arc::new(Document::from_parts(self.document.title.clone(), schema))
            }
        };
        self.active_sheet_id = target_id;
        self.document = doc;
        self.view = parked.view;
        self.formatted_cell_cache.clear();
        self.formula_errors_dirty = true;
        self.cached_formula_errors.clear();
        self.last_error_jump_idx = 0;

        if let Some(rt) = parked.runtime {
            self.view_cache = rt.view_cache;
            self.layout = rt.layout;
            self.scroll_x = rt.scroll_x;
            self.scroll_y = rt.scroll_y;
            self.active_target = rt.active_target;
            self.anchor_memory = rt.anchor_memory;
            self.active_level_filter = rt.active_level_filter;
            let cross_changed = self.sync_active_sheet_cross_sheets(false);
            if cross_changed {
                self.view_cache.rebuild(&self.document, &self.view);
                self.layout = LayoutEngine::build_with_collapsed_width(
                    &self.document,
                    &self.view,
                    &self.view_cache,
                    self.collapsed_block_width,
                );
                self.formatted_cell_cache.clear();
                self.formula_errors_dirty = true;
            }
            if let Some(GridTarget::Cell(addr)) = self.active_target {
                if self.document.record(addr.record_id).is_some() {
                    self.sync_address_bar_from_cell(addr);
                } else {
                    self.select_first_cell();
                }
            } else {
                self.address_bar_buffer.clear();
                self.address_bar_dirty = false;
            }
            self.update_quick_summary();
        } else {
            // Primeira visita a esta aba: constrói ViewCache e LayoutEngine sob demanda (`T33`).
            self.scroll_x = 0.0;
            self.scroll_y = 0.0;
            self.anchor_memory = AnchorMemory::default();
            self.active_level_filter = None;
            let snap = self.build_cross_sheet_snapshot_for_active();
            self.view_cache = ViewCache::default();
            self.view_cache.eval_cache.set_cross_sheets(snap);
            self.view_cache.rebuild(&self.document, &self.view);
            self.layout = LayoutEngine::build_with_collapsed_width(
                &self.document,
                &self.view,
                &self.view_cache,
                self.collapsed_block_width,
            );
            self.select_first_cell();
        }
    }

    /// Alterna de aba durante `FormulaEditSession` para permitir clique em colunas de outra aba
    /// (`T43`), preservando a sessão de edição de fórmula aberta.
    pub fn switch_sheet_for_formula_pick(&mut self, target_id: SheetId) -> bool {
        if target_id == self.active_sheet_id {
            return true;
        }
        if !self.sheets.iter().any(|s| s.meta.id == target_id) {
            return false;
        }
        self.switch_to_sheet_unchecked(target_id);
        if let Some(session) = self.formula_edit.as_mut() {
            session.request_focus = true;
        }
        true
    }

    /// Constrói `WorkbookFormulaContext` leve sobre os schemas de todas as abas de dados (`T37`, `T38`).
    #[must_use]
    pub fn workbook_formula_context(&self) -> WorkbookFormulaContext<'_> {
        let sheets = self
            .sheets
            .iter()
            .filter(|slot| slot.meta.kind.is_data())
            .filter_map(|slot| {
                let schema = if slot.meta.id == self.active_sheet_id {
                    Some(&self.document.schema)
                } else {
                    slot.parked.as_ref().map(ParkedSheet::schema)
                }?;
                Some(SheetSchemaRef {
                    id: slot.meta.id,
                    name: slot.meta.name.as_str(),
                    schema,
                })
            })
            .collect();
        WorkbookFormulaContext {
            active_sheet_id: Some(self.active_sheet_id),
            sheets,
        }
    }

    /// Formata fórmula canônica (incluindo `@X(...)`) usando os nomes vivos das abas (`T38`).
    #[must_use]
    pub fn display_formula_canonical(
        &self,
        canonical: &str,
        context_type: TypeId,
        schema: &nestor_core::Schema,
    ) -> String {
        let wb_ctx = self.workbook_formula_context();
        canonical_to_display_in_workbook(
            canonical,
            context_type,
            schema,
            Some(&wb_ctx),
            self.formula_locale(),
        )
    }

    /// Recalcula `workbook_cross_sheet_deps` a partir das fórmulas canônicas de todas as abas
    /// para persistência em `.eda` v7 `cross_sheet_deps` e aviso de `#REF!` na exclusão (`T38`, `T39`).
    pub fn sync_workbook_cross_sheet_deps(&mut self) {
        fn collect_from_schema(
            sid: SheetId,
            schema: &nestor_core::Schema,
            seen: &mut HashSet<CrossSheetDep>,
            deps: &mut Vec<CrossSheetDep>,
        ) {
            for td in schema.types.values() {
                for f in td.scalar_fields() {
                    if let Some(canon) = &f.formula {
                        for dep in extract_cross_sheet_deps_from_canonical(canon, sid, f.id) {
                            if seen.insert(dep) {
                                deps.push(dep);
                            }
                        }
                    }
                }
            }
        }
        fn collect_from_overrides(
            sid: SheetId,
            doc: &Document,
            seen: &mut HashSet<CrossSheetDep>,
            deps: &mut Vec<CrossSheetDep>,
        ) {
            for (addr, ov) in &doc.cell_overrides {
                if let CellOverride::Formula(canon) = ov {
                    for dep in extract_cross_sheet_deps_from_canonical(canon, sid, addr.field_id) {
                        if seen.insert(dep) {
                            deps.push(dep);
                        }
                    }
                }
            }
        }
        let mut seen = HashSet::new();
        let mut deps = Vec::new();
        for slot in &self.sheets {
            if !slot.meta.kind.is_data() {
                continue;
            }
            let sid = slot.meta.id;
            if sid == self.active_sheet_id {
                collect_from_schema(sid, &self.document.schema, &mut seen, &mut deps);
                collect_from_overrides(sid, &self.document, &mut seen, &mut deps);
            } else if let Some(parked) = &slot.parked {
                collect_from_schema(sid, parked.schema(), &mut seen, &mut deps);
                if let Some(doc) = parked.doc() {
                    collect_from_overrides(sid, doc, &mut seen, &mut deps);
                }
            }
        }
        self.workbook_cross_sheet_deps = deps;
    }

    /// Coleta `CrossSheetSnapshot` contendo todas as abas externas referenciadas (direta ou
    /// transitivamente) pela aba ativa, carregando sob demanda abas `Unloaded` (`T41`).
    fn build_cross_sheet_snapshot_for_active(&mut self) -> CrossSheetSnapshot {
        let mut needed: HashSet<SheetId> = HashSet::new();
        let mut queue: std::collections::VecDeque<SheetId> = std::collections::VecDeque::new();
        queue.push_back(self.active_sheet_id);
        let mut visited: HashSet<SheetId> = HashSet::new();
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
        // Carrega sob demanda quaisquer abas externas necessárias que estejam `Unloaded` (`T41`).
        let to_load: Vec<SheetId> = needed.iter().copied().collect();
        for sid in to_load {
            let _ = self.ensure_sheet_loaded(sid);
        }
        let mut map = HashMap::with_capacity(needed.len() + 1);
        for slot in &self.sheets {
            let sid = slot.meta.id;
            if !needed.contains(&sid) && sid != self.active_sheet_id {
                continue;
            }
            if sid == self.active_sheet_id {
                if needed.contains(&sid) {
                    map.insert(
                        sid,
                        ExternalSheetData {
                            doc: std::sync::Arc::clone(&self.document),
                            data_revision: slot.meta.data_revision,
                        },
                    );
                }
            } else if let Some(doc) = slot.parked.as_ref().and_then(ParkedSheet::doc) {
                map.insert(
                    sid,
                    ExternalSheetData {
                        doc: std::sync::Arc::clone(doc),
                        data_revision: slot.meta.data_revision,
                    },
                );
            }
        }
        std::sync::Arc::new(map)
    }

    /// Sincroniza o `CrossSheetSnapshot` no `EvalCache` da aba ativa (`T41`, `T42`).
    /// Se `rebuild_if_changed` for `true` e alguma aba referenciada tiver mudado de revisão,
    /// reconstrói `ViewCache` e `LayoutEngine`.
    pub(super) fn sync_active_sheet_cross_sheets(&mut self, rebuild_if_changed: bool) -> bool {
        let snap = self.build_cross_sheet_snapshot_for_active();
        let changed = self.view_cache.eval_cache.set_cross_sheets(snap);
        if changed && rebuild_if_changed {
            self.view_cache.rebuild(&self.document, &self.view);
            self.layout = LayoutEngine::build_with_collapsed_width(
                &self.document,
                &self.view,
                &self.view_cache,
                self.collapsed_block_width,
            );
            self.formatted_cell_cache.clear();
            self.formula_errors_dirty = true;
            self.update_quick_summary();
        }
        changed
    }

    /// Tenta confirmar qualquer edição ativa (renomeação de aba, célula, cabeçalho ou fórmula)
    /// antes de trocar de aba (`T22`). Se alguma validação falhar, retorna `false` mantendo o
    /// editor aberto na aba atual com o erro visível.
    pub fn try_commit_active_edits_for_tab_switch(&mut self) -> bool {
        if self.tab_rename.is_some() && !self.commit_tab_rename() {
            return false;
        }
        if self.edit_session.is_some() && !self.commit_cell_edit() {
            return false;
        }
        if self.header_rename.is_some() && !self.commit_inline_header_edit(false) {
            return false;
        }
        if self.formula_edit.is_some() && !self.commit_formula_edit() {
            return false;
        }
        true
    }

    /// Alterna para a aba `target_id` preservando o estado visual/seleção/rolagem de cada aba
    /// (`T20`), sem sujar o estado `Salvo` (`T21`), confirmando edições em andamento (`T22`).
    pub fn switch_to_sheet(&mut self, target_id: SheetId) -> bool {
        if target_id == self.active_sheet_id {
            return true;
        }
        if !self.sheets.iter().any(|s| s.meta.id == target_id) {
            return false;
        }
        if !self.try_commit_active_edits_for_tab_switch() {
            return false;
        }
        self.switch_to_sheet_unchecked(target_id);
        true
    }

    /// Alterna para a aba anterior (`Ctrl+PageUp`), parando na primeira aba sem dar volta (`T19`).
    pub fn switch_to_prev_sheet(&mut self) -> bool {
        let Some(idx) = self
            .sheets
            .iter()
            .position(|s| s.meta.id == self.active_sheet_id)
        else {
            return false;
        };
        if idx == 0 {
            return false;
        }
        let target = self.sheets[idx - 1].meta.id;
        self.switch_to_sheet(target)
    }

    /// Alterna para a próxima aba (`Ctrl+PageDown`), parando na última aba sem dar volta (`T19`).
    pub fn switch_to_next_sheet(&mut self) -> bool {
        let Some(idx) = self
            .sheets
            .iter()
            .position(|s| s.meta.id == self.active_sheet_id)
        else {
            return false;
        };
        if idx + 1 >= self.sheets.len() {
            return false;
        }
        let target = self.sheets[idx + 1].meta.id;
        self.switch_to_sheet(target)
    }

    pub(super) fn switch_to_sheet_unchecked(&mut self, target_id: SheetId) {
        if target_id == self.active_sheet_id {
            return;
        }
        if !self.sheets.iter().any(|s| s.meta.id == target_id) {
            return;
        }
        self.cancel_background_view_rebuild();
        self.cancel_background_quick_summary();
        self.edit_session = None;
        self.close_transient_sheet_overlays();
        self.park_active_sheet();
        self.activate_parked_sheet(target_id);
        self.sync_side_panels_for_active_sheet();
        self.scroll_active_tab_into_view = true;
    }

    /// Ressincroniza painéis laterais não modais (Formatação Condicional e Gráficos) para a
    /// nova aba ativa (`T44`), evitando IDs órfãos de outra aba.
    pub(super) fn sync_side_panels_for_active_sheet(&mut self) {
        self.cf_panel_field = None;
        self.cf_panel_selected = None;
        self.cf_formula_draft.clear();
        self.cf_formula_err = None;
        if self.show_charts_panel {
            self.charts_panel_type = Some(self.document.schema.root_type);
            self.charts_panel_selected = None;
        } else {
            self.charts_panel_type = None;
            self.charts_panel_selected = None;
        }
    }

    /// Cria uma nova aba vazia ao final da barra de abas (`T09`), com nome do bloco raiz
    /// idêntico ao nome da aba, registrando no histórico global (`WorkbookHistory`) e no
    /// `.recovery.oplog`.
    pub fn create_new_sheet(&mut self) -> SheetId {
        if !self.try_commit_active_edits_for_tab_switch() {
            return self.active_sheet_id;
        }
        let sheet_id = SheetId::new();
        let name = self.next_unique_sheet_name();
        let root_type_id = TypeId::new();
        let root_type_name = name.clone();
        let insert_index = self.sheets.len();
        let lbl = self.t().tabs.op_create_sheet.clone();
        let status_msg = fmt1(&self.t().tabs.status_created_sheet, &name);
        if self.apply_workbook_meta_op(
            WorkbookMetaOp::CreateSheet {
                sheet_id,
                name,
                root_type_id,
                root_type_name,
                insert_index,
            },
            &lbl,
        ) {
            self.status_message = status_msg;
        }
        self.active_sheet_id
    }

    /// Cria uma aba do tipo `SheetKind::Dashboard` (combina dados de múltiplas abas).
    pub fn create_dashboard_sheet(&mut self) -> SheetId {
        self.create_non_data_sheet("Dashboard", SheetKind::Dashboard, None)
    }

    /// Cria uma aba não tabular (ex.: `SheetKind::Dashboard` ou `SheetKind::Custom(...)`)
    /// com nome independente (sem vínculo a bloco raiz), pronta para futuras visões.
    pub fn create_non_data_sheet(
        &mut self,
        suggested_name: &str,
        kind: SheetKind,
        kind_config_json: Option<String>,
    ) -> SheetId {
        if !self.try_commit_active_edits_for_tab_switch() {
            return self.active_sheet_id;
        }
        let cleaned = sanitize_sheet_name(suggested_name, "Dashboard");
        let norm = cleaned.to_lowercase();
        let unique_name = if self
            .sheets
            .iter()
            .any(|s| s.meta.name.trim().to_lowercase() == norm)
        {
            next_duplicate_sheet_name(&cleaned, self.sheets.iter().map(|s| s.meta.name.as_str()))
        } else {
            cleaned
        };
        let sheet_id = SheetId::new();
        let insert_index = self.sheets.len();
        let lbl = self.t().tabs.op_create_sheet.clone();
        let status_msg = fmt1(&self.t().tabs.status_created_sheet, &unique_name);
        if self.apply_workbook_meta_op(
            WorkbookMetaOp::CreateNonDataSheet {
                sheet_id,
                name: unique_name,
                kind,
                kind_config_json,
                insert_index,
            },
            &lbl,
        ) {
            self.status_message = status_msg;
        }
        self.active_sheet_id
    }

    /// Insere um `Document` importado (Excel, JSON, CSV ou outro `.eda`) como uma nova aba
    /// no arquivo atual em um único passo reversível no histórico global (`T29`, `T30`).
    pub fn insert_imported_sheet(
        &mut self,
        suggested_name: &str,
        mut doc: Document,
        _view: ViewState,
        label: &str,
    ) -> SheetId {
        let _ = self.try_commit_active_edits_for_tab_switch();
        // Sanitiza caracteres proibidos em nomes de aba (`T10`) e garante unicidade.
        let cleaned: String = suggested_name
            .chars()
            .filter(|c| !c.is_control() && !matches!(c, '!' | '[' | ']' | '\''))
            .collect::<String>()
            .trim()
            .chars()
            .take(MAX_SHEET_NAME_CHARS)
            .collect();
        let base_name = if cleaned.is_empty() {
            self.next_unique_sheet_name()
        } else {
            let norm = cleaned.to_lowercase();
            let exists = self
                .sheets
                .iter()
                .any(|s| s.meta.name.trim().to_lowercase() == norm);
            if exists {
                next_duplicate_sheet_name(
                    &cleaned,
                    self.sheets.iter().map(|s| s.meta.name.as_str()),
                )
            } else {
                cleaned
            }
        };
        let sheet_id = SheetId::new();
        doc.title = self.document.title.clone();
        let root_tid = doc.schema.root_type;
        if let Some(root_td) = doc.schema.type_def_mut(root_tid) {
            root_td.name = base_name.clone();
        }
        let entry = SheetEntry {
            meta: SheetMeta::with_id(sheet_id, base_name.clone()),
            doc,
            dashboard: None,
        };
        let payload = nestor_core::SheetSnapshotPayload::from_entry(&entry);
        let insert_index = self.sheets.len();
        let status_msg = fmt1(&self.t().tabs.status_created_sheet, &base_name);
        if self.apply_workbook_meta_op(
            WorkbookMetaOp::InsertSheet {
                payload: Box::new(payload),
                insert_index,
            },
            label,
        ) {
            self.status_message = status_msg;
        }
        self.active_sheet_id
    }

    /// Reordena uma aba para o índice `new_index` (`T11`), reversível no histórico global.
    pub fn reorder_sheet(&mut self, sheet_id: SheetId, new_index: usize) -> bool {
        let Some(old_index) = self.sheets.iter().position(|s| s.meta.id == sheet_id) else {
            return false;
        };
        let clamped = new_index.min(self.sheets.len().saturating_sub(1));
        if old_index == clamped {
            return false;
        }
        let lbl = self.t().tabs.op_reorder_sheet.clone();
        self.apply_workbook_meta_op(
            WorkbookMetaOp::ReorderSheet {
                sheet_id,
                new_index: clamped,
            },
            &lbl,
        )
    }

    pub fn move_sheet_left(&mut self, sheet_id: SheetId) -> bool {
        let Some(idx) = self.sheets.iter().position(|s| s.meta.id == sheet_id) else {
            return false;
        };
        if idx == 0 {
            return false;
        }
        self.reorder_sheet(sheet_id, idx - 1)
    }

    pub fn move_sheet_right(&mut self, sheet_id: SheetId) -> bool {
        let Some(idx) = self.sheets.iter().position(|s| s.meta.id == sheet_id) else {
            return false;
        };
        if idx + 1 >= self.sheets.len() {
            return false;
        }
        self.reorder_sheet(sheet_id, idx + 1)
    }

    /// Duplica uma aba (somente estrutura ou estrutura e dados — `T12`) inserindo a cópia
    /// logo à direita da aba original, usando semente determinística `id_seed` para que a
    /// recuperação por `.recovery.oplog` gere exatamente os mesmos UUIDs.
    pub fn duplicate_sheet(
        &mut self,
        source_sheet_id: SheetId,
        include_data: bool,
    ) -> Option<SheetId> {
        if !self.try_commit_active_edits_for_tab_switch() {
            return None;
        }
        let src_idx = self
            .sheets
            .iter()
            .position(|s| s.meta.id == source_sheet_id)?;
        let src_name = self.sheets[src_idx].meta.name.clone();
        let new_name =
            next_duplicate_sheet_name(&src_name, self.sheets.iter().map(|s| s.meta.name.as_str()));
        let new_sheet_id = SheetId::new();
        let id_seed = *SheetId::new().0.as_bytes();
        let insert_position = src_idx + 1;
        let lbl = self.t().tabs.op_duplicate_sheet.clone();
        let status_msg = fmt1(&self.t().tabs.status_duplicated_sheet, &new_name);
        if self.apply_workbook_meta_op(
            WorkbookMetaOp::DuplicateSheet {
                source_sheet_id,
                new_sheet_id,
                insert_position,
                new_name,
                include_data,
                id_seed,
            },
            &lbl,
        ) {
            self.status_message = status_msg;
            Some(new_sheet_id)
        } else {
            None
        }
    }

    /// Altera cor e/ou ícone de uma aba (`T14`), reversível no histórico global.
    pub fn set_sheet_appearance(
        &mut self,
        sheet_id: SheetId,
        color: Option<ColorRgba>,
        icon: Option<String>,
    ) -> bool {
        let Some(slot) = self.sheets.iter().find(|s| s.meta.id == sheet_id) else {
            return false;
        };
        if slot.meta.color == color && slot.meta.icon == icon {
            return false;
        }
        let lbl = self.t().tabs.op_sheet_appearance.clone();
        self.apply_workbook_meta_op(
            WorkbookMetaOp::SetSheetAppearance {
                sheet_id,
                color,
                icon,
            },
            &lbl,
        )
    }

    #[must_use]
    pub fn sheet_record_count(&self, sheet_id: SheetId) -> usize {
        if sheet_id == self.active_sheet_id {
            self.document.total_records()
        } else {
            self.sheets
                .iter()
                .find(|s| s.meta.id == sheet_id)
                .and_then(|s| s.parked.as_ref())
                .map(ParkedSheet::record_count)
                .unwrap_or(0)
        }
    }

    #[must_use]
    pub fn sheet_doc(&self, sheet_id: SheetId) -> Option<&Document> {
        if sheet_id == self.active_sheet_id {
            Some(&self.document)
        } else {
            self.sheets
                .iter()
                .find(|s| s.meta.id == sheet_id)
                .and_then(|s| s.parked.as_ref())
                .and_then(ParkedSheet::doc)
                .map(std::sync::Arc::as_ref)
        }
    }

    #[must_use]
    pub fn sheet_schema(&self, sheet_id: SheetId) -> Option<&nestor_core::Schema> {
        if sheet_id == self.active_sheet_id {
            Some(&self.document.schema)
        } else {
            self.sheets
                .iter()
                .find(|s| s.meta.id == sheet_id)
                .and_then(|s| s.parked.as_ref())
                .map(ParkedSheet::schema)
        }
    }

    /// Lista rótulos `"Aba › Bloco[Coluna]"` das fórmulas de outras abas que dependem da aba
    /// `sheet_id` e passarão a exibir `#REF!` após exclusão (`T13`, `T39`).
    #[must_use]
    pub fn affected_cross_sheet_formulas_for_delete(&self, sheet_id: SheetId) -> Vec<String> {
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for dep in &self.workbook_cross_sheet_deps {
            if dep.source_sheet_id != sheet_id || dep.target_sheet_id == sheet_id {
                continue;
            }
            if !seen.insert((dep.target_sheet_id, dep.target_field_id)) {
                continue;
            }
            let sname = self
                .sheet_name(dep.target_sheet_id)
                .unwrap_or("?")
                .to_string();
            let field_label = self
                .sheet_schema(dep.target_sheet_id)
                .and_then(|schema| {
                    schema.find_field(dep.target_field_id).map(|(tid, f)| {
                        let bname = schema.type_def(tid).map(|t| t.name.as_str()).unwrap_or("?");
                        format!("{bname}[{}]", f.name)
                    })
                })
                .unwrap_or_else(|| "?".to_string());
            out.push(format!("{sname} › {field_label}"));
        }
        out.sort();
        out
    }

    /// Lista componentes de abas `SheetKind::Dashboard` que referenciam a aba de dados `sheet_id`.
    #[must_use]
    pub fn affected_dashboard_widgets_for_delete(
        &self,
        sheet_id: SheetId,
    ) -> Vec<AffectedDashboardWidget> {
        let mut out = Vec::new();
        for slot in &self.sheets {
            if slot.meta.id == sheet_id || !matches!(slot.meta.kind, SheetKind::Dashboard) {
                continue;
            }
            let Some(dash) = &slot.dashboard else {
                continue;
            };
            for (wid, title_opt, wtype) in dash.widgets_referencing_sheet(sheet_id) {
                let label = title_opt
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| wtype.clone());
                out.push(AffectedDashboardWidget {
                    dashboard_sheet_id: slot.meta.id,
                    dashboard_sheet_name: slot.meta.name.clone(),
                    widget_id: wid,
                    widget_label: label,
                });
            }
        }
        out
    }

    /// Abre o popover não modal ancorado de confirmação de exclusão de aba (`T13`, `T17`).
    pub fn open_tab_delete_confirm(&mut self, sheet_id: SheetId, anchor_rect: egui::Rect) {
        if self.sheets.len() <= 1 {
            return;
        }
        let Some(sheet_name) = self.sheet_name(sheet_id).map(str::to_string) else {
            return;
        };
        let record_count = self.sheet_record_count(sheet_id);
        let has_dashboard = self
            .sheet_dashboard(sheet_id)
            .is_some_and(|d| !d.widgets.is_empty());
        let affected_formulas = self.affected_cross_sheet_formulas_for_delete(sheet_id);
        let affected_dashboard_widgets = self.affected_dashboard_widgets_for_delete(sheet_id);
        let rebind_candidates: Vec<(SheetId, String)> = self
            .sheets
            .iter()
            .filter(|s| s.meta.id != sheet_id && s.meta.kind.is_data())
            .map(|s| (s.meta.id, s.meta.name.clone()))
            .collect();
        self.tab_context_menu = None;
        self.tab_list_popover = None;
        self.tab_delete_confirm = Some(TabDeleteConfirmState {
            sheet_id,
            sheet_name,
            record_count,
            has_dashboard,
            affected_formulas,
            affected_dashboard_widgets,
            rebind_candidates,
            rebind_target_sheet: None,
            anchor_rect,
            just_opened: true,
        });
    }

    /// Exclui definitivamente a aba `sheet_id` sem desfazer, opcionalmente re-vinculando
    /// componentes de abas `SheetKind::Dashboard` afetados para `rebind_target` antes da exclusão.
    pub fn delete_sheet_irreversible_with_rebind(
        &mut self,
        sheet_id: SheetId,
        rebind_target: Option<SheetId>,
    ) -> bool {
        if self.sheets.len() <= 1 {
            return false;
        }
        if let Some(target_sid) = rebind_target {
            if target_sid != sheet_id {
                let from_schema = self.sheet_schema(sheet_id).cloned();
                let to_schema = self.sheet_schema(target_sid).cloned();
                if let Some(to_sch) = to_schema {
                    let updates: Vec<(SheetId, nestor_core::DashboardDef)> = self
                        .sheets
                        .iter()
                        .filter(|s| {
                            s.meta.id != sheet_id && matches!(s.meta.kind, SheetKind::Dashboard)
                        })
                        .filter_map(|s| {
                            let mut d = s.dashboard.clone()?;
                            let n =
                                d.rebind_sheet(sheet_id, target_sid, from_schema.as_ref(), &to_sch);
                            (n > 0).then_some((s.meta.id, d))
                        })
                        .collect();
                    for (dash_sid, updated_dash) in updates {
                        let _ = self.set_sheet_dashboard(dash_sid, Some(updated_dash));
                    }
                }
            }
        }
        self.delete_sheet_irreversible(sheet_id)
    }

    /// Exclui definitivamente a aba `sheet_id` sem desfazer (como no Excel — `T13`), limpa
    /// o histórico global marcando o arquivo como modificado, grava `DeleteSheet` no
    /// `.recovery.oplog` e ativa a aba vizinha.
    pub fn delete_sheet_irreversible(&mut self, sheet_id: SheetId) -> bool {
        if self.sheets.len() <= 1 {
            return false;
        }
        let Some(pos) = self.sheets.iter().position(|s| s.meta.id == sheet_id) else {
            return false;
        };
        let deleted_name = self.sheets[pos].meta.name.clone();
        self.cancel_background_view_rebuild();
        self.cancel_background_quick_summary();
        self.tab_rename = None;
        self.tab_context_menu = None;
        self.tab_delete_confirm = None;
        self.tab_list_popover = None;
        self.tab_drag = None;
        self.edit_session = None;
        self.formula_edit = None;
        self.close_transient_sheet_overlays();

        if self
            .dashboard_session
            .as_ref()
            .is_some_and(|s| s.sheet_id == sheet_id)
        {
            self.close_dashboard_session_sheet_deleted();
        }
        if self
            .internal_clipboard
            .as_ref()
            .is_some_and(|cb| cb.source_sheet_id == sheet_id)
        {
            self.internal_clipboard = None;
        }

        // Remove arestas pertencentes à aba excluída (como origem ou destino).
        self.workbook_cross_sheet_deps
            .retain(|d| d.target_sheet_id != sheet_id && d.source_sheet_id != sheet_id);

        if self.active_sheet_id == sheet_id {
            self.sheets.remove(pos);
            let next_idx = if pos < self.sheets.len() {
                pos
            } else {
                self.sheets.len() - 1
            };
            let next_id = self.sheets[next_idx].meta.id;
            self.activate_parked_sheet(next_id);
            self.sync_side_panels_for_active_sheet();
        } else {
            self.sheets.remove(pos);
            // Invalida caches da aba ativa caso ela referenciasse a aba excluída (`T39` -> `#REF!`).
            self.sync_active_sheet_cross_sheets(true);
        }

        self.history.clear_irreversible();
        self.doc_revision = self.doc_revision.wrapping_add(1);
        self.scroll_active_tab_into_view = true;
        if !self.recovery_error_active {
            self.error_banner = None;
        }
        self.status_message = fmt1(&self.t().tabs.status_deleted_sheet, &deleted_name);
        self.maybe_refresh_lock_heartbeat();
        if self.current_path.is_some() {
            self.append_recovery_effect_async(WorkbookReplayEffect::DeleteSheet { sheet_id });
        }
        true
    }

    /// Aplica uma operação composta em múltiplas abas (ex.: recorte adiado da Aba A colado
    /// na Aba B — `T25`) como uma única entrada global de Desfazer/Refazer.
    pub(super) fn apply_cross_sheet_ops(
        &mut self,
        ops: Vec<(SheetId, Operation)>,
        primary_sheet: SheetId,
        label: &str,
    ) -> bool {
        self.cancel_background_view_rebuild();
        let active_id = self.active_sheet_id;
        let needed: HashSet<SheetId> = ops.iter().map(|(sid, _)| *sid).collect();
        for &sid in &needed {
            if !self.ensure_sheet_loaded(sid) {
                return false;
            }
        }
        let res = {
            let mut docs: HashMap<SheetId, &mut Document> = HashMap::with_capacity(needed.len());
            if needed.contains(&active_id) {
                docs.insert(active_id, std::sync::Arc::make_mut(&mut self.document));
            }
            for slot in &mut self.sheets {
                let sid = slot.meta.id;
                if sid != active_id && needed.contains(&sid) {
                    if let Some(parked) = slot.parked.as_mut() {
                        if let Some(arc_doc) = parked.doc_mut() {
                            docs.insert(sid, std::sync::Arc::make_mut(arc_doc));
                        }
                    }
                }
            }
            self.history
                .apply_multi_sheet_direct(ops, primary_sheet, label, &mut docs)
        };
        match res {
            Ok((invalidations, effect)) => {
                self.finish_multi_sheet_mutation(&invalidations, label, effect);
                true
            }
            Err(e) => {
                self.error_banner = Some(self.format_op_error(&e));
                false
            }
        }
    }

    pub(super) fn finish_multi_sheet_mutation(
        &mut self,
        invalidations: &[(SheetId, nestor_core::ChangeInvalidation)],
        status: &str,
        effect: WorkbookReplayEffect,
    ) {
        let active_id = self.active_sheet_id;
        let mut active_inv: Option<nestor_core::ChangeInvalidation> = None;
        let mut touched_parked: HashSet<SheetId> = HashSet::new();
        for (sid, inv) in invalidations {
            if let Some(slot) = self.sheets.iter_mut().find(|s| s.meta.id == *sid) {
                slot.meta.data_revision = slot.meta.data_revision.saturating_add(1);
            }
            if *sid == active_id {
                if let Some(acc) = active_inv.as_mut() {
                    acc.merge(inv.clone());
                } else {
                    active_inv = Some(inv.clone());
                }
            } else {
                touched_parked.insert(*sid);
            }
        }
        // Invalida o runtime das abas estacionadas tocadas (será reconstruído ao voltar à aba).
        for slot in &mut self.sheets {
            if touched_parked.contains(&slot.meta.id) {
                if let Some(parked) = slot.parked.as_mut() {
                    parked.runtime = None;
                }
            }
        }
        if let Some(inv) = active_inv {
            self.view_cache.eval_cache.refresh_volatiles();
            let report = self
                .view_cache
                .apply_invalidation(&self.document, &self.view, &inv);
            self.layout.apply_invalidation(
                &self.document,
                &self.view,
                &self.view_cache,
                &inv,
                &report,
            );
            self.formula_errors_dirty = true;
            self.formatted_cell_cache.invalidate_on_change(&inv);
            if let Some(GridTarget::Cell(addr)) = self.active_target {
                if self.document.record(addr.record_id).is_some() {
                    self.sync_address_bar_from_cell(addr);
                } else {
                    self.select_first_cell();
                }
            }
            self.update_quick_summary();
        }
        self.doc_revision = self.doc_revision.wrapping_add(1);
        if !self.recovery_error_active {
            self.error_banner = None;
        }
        self.status_message = status.to_string();
        self.maybe_refresh_lock_heartbeat();
        if self.current_path.is_some() {
            self.append_recovery_effect_async(effect);
        }
    }

    pub fn start_tab_rename(&mut self, sheet_id: SheetId) {
        let Some(current) = self.sheet_name(sheet_id).map(str::to_string) else {
            return;
        };
        self.tab_rename = Some(TabRenameSession {
            sheet_id,
            buffer: current,
            error_msg: None,
            request_focus: true,
            select_all: true,
        });
    }

    pub fn cancel_tab_rename(&mut self) {
        self.tab_rename = None;
    }

    pub fn validate_tab_rename_msg(&self, sheet_id: SheetId, raw: &str) -> Result<String, String> {
        let t = &self.t().tabs;
        validate_sheet_name(
            raw,
            self.sheets
                .iter()
                .filter(|s| s.meta.id != sheet_id)
                .map(|s| s.meta.name.as_str()),
        )
        .map_err(|err| match err {
            SheetNameError::Empty => t.rename_empty.clone(),
            SheetNameError::TooLong => fmt1(&t.rename_too_long, MAX_SHEET_NAME_CHARS),
            SheetNameError::InvalidChar(ch) => {
                let shown = match ch {
                    '\n' | '\r' => "\\n".to_string(),
                    '\t' => "\\t".to_string(),
                    other => other.to_string(),
                };
                fmt1(&t.rename_invalid_char, shown)
            }
            SheetNameError::Duplicate(name) => fmt1(&t.rename_duplicate, name),
        })
    }

    /// Confirma a renomeação inline de aba (`T10`). Retorna `false` mantendo o editor aberto
    /// com erro inline caso o nome seja inválido ou duplicado.
    pub fn commit_tab_rename(&mut self) -> bool {
        let Some(mut session) = self.tab_rename.take() else {
            return true;
        };
        let Some(old_name) = self.sheet_name(session.sheet_id).map(str::to_string) else {
            return true;
        };
        match self.validate_tab_rename_msg(session.sheet_id, &session.buffer) {
            Ok(validated) => {
                if validated == old_name {
                    return true;
                }
                let lbl = self.t().tabs.op_rename_sheet.clone();
                let status_msg = fmt1(&self.t().tabs.status_renamed_sheet, &validated);
                if self.apply_workbook_meta_op(
                    WorkbookMetaOp::RenameSheet {
                        sheet_id: session.sheet_id,
                        new_name: validated,
                    },
                    &lbl,
                ) {
                    self.status_message = status_msg;
                    true
                } else {
                    false
                }
            }
            Err(msg) => {
                session.error_msg = Some(msg);
                session.request_focus = true;
                session.select_all = false;
                self.tab_rename = Some(session);
                false
            }
        }
    }

    pub(super) fn apply_workbook_meta_op(&mut self, op: WorkbookMetaOp, label: &str) -> bool {
        self.cancel_background_view_rebuild();
        let title = self.document.title.clone();
        let mut active_id = self.active_sheet_id;
        let mut metas: Vec<SheetMeta> = self.sheets.iter().map(|s| s.meta.clone()).collect();
        match self.history.apply_meta_op_light(
            &title,
            &mut active_id,
            &mut metas,
            &mut self.workbook_custom_formats,
            op,
            label,
        ) {
            Ok((outcome, effect)) => {
                self.apply_meta_outcome(outcome);
                self.doc_revision = self.doc_revision.wrapping_add(1);
                if !self.recovery_error_active {
                    self.error_banner = None;
                }
                self.status_message = label.to_string();
                self.maybe_refresh_lock_heartbeat();
                if self.current_path.is_some() {
                    self.append_recovery_effect_async(effect);
                }
                true
            }
            Err(e) => {
                self.error_banner = Some(self.format_op_error(&e));
                false
            }
        }
    }

    pub(super) fn apply_meta_outcome(&mut self, outcome: WorkbookMetaOutcome) {
        match outcome {
            WorkbookMetaOutcome::CreatedSheet {
                insert_index,
                entry,
            } => {
                let entry = *entry;
                let new_id = entry.meta.id;
                let idx = insert_index.min(self.sheets.len());
                self.sheets.insert(
                    idx,
                    SheetTabSlot {
                        meta: entry.meta,
                        dashboard: entry.dashboard,
                        parked: Some(ParkedSheet::loaded(
                            std::sync::Arc::new(entry.doc),
                            ViewState::new(),
                            None,
                        )),
                    },
                );
                self.switch_to_sheet_unchecked(new_id);
            }
            WorkbookMetaOutcome::RemovedSheet {
                sheet_id,
                new_active_sheet_id,
            } => {
                if self.active_sheet_id == sheet_id {
                    self.cancel_background_view_rebuild();
                    self.cancel_background_quick_summary();
                    self.edit_session = None;
                    self.close_transient_sheet_overlays();
                    if let Some(pos) = self.sheets.iter().position(|s| s.meta.id == sheet_id) {
                        self.sheets.remove(pos);
                    }
                    let target = if self.sheets.iter().any(|s| s.meta.id == new_active_sheet_id) {
                        new_active_sheet_id
                    } else {
                        self.sheets[0].meta.id
                    };
                    self.activate_parked_sheet(target);
                } else if let Some(pos) = self.sheets.iter().position(|s| s.meta.id == sheet_id) {
                    self.sheets.remove(pos);
                }
            }
            WorkbookMetaOutcome::RenamedSheet { sheet_id, new_name } => {
                let mut sync_active_root = false;
                if let Some(slot) = self.sheets.iter_mut().find(|s| s.meta.id == sheet_id) {
                    slot.meta.name = new_name.clone();
                    if slot.meta.kind.syncs_name_with_root_block() {
                        if sheet_id == self.active_sheet_id {
                            sync_active_root = true;
                        } else if let Some(parked) = slot.parked.as_mut() {
                            match &mut parked.storage {
                                ParkedSheetStorage::Loaded(arc_doc) => {
                                    let doc = std::sync::Arc::make_mut(arc_doc);
                                    let root_tid = doc.schema.root_type;
                                    if let Some(root_td) = doc.schema.type_def_mut(root_tid) {
                                        root_td.name = new_name.clone();
                                    }
                                    parked.runtime = None;
                                }
                                ParkedSheetStorage::Unloaded { schema, .. } => {
                                    let root_tid = schema.root_type;
                                    if let Some(root_td) = schema.type_def_mut(root_tid) {
                                        root_td.name = new_name.clone();
                                    }
                                }
                            }
                        }
                    }
                }
                if sync_active_root {
                    let doc = std::sync::Arc::make_mut(&mut self.document);
                    let root_tid = doc.schema.root_type;
                    if let Some(root_td) = doc.schema.type_def_mut(root_tid) {
                        root_td.name = new_name;
                    }
                    self.layout = LayoutEngine::build_with_collapsed_width(
                        &self.document,
                        &self.view,
                        &self.view_cache,
                        self.collapsed_block_width,
                    );
                }
                self.formatted_cell_cache.clear();
                self.formula_errors_dirty = true;
                if let Some(GridTarget::Cell(addr)) = self.active_target {
                    if self.document.record(addr.record_id).is_some() {
                        self.sync_address_bar_from_cell(addr);
                    }
                }
            }
            WorkbookMetaOutcome::ReorderedSheet {
                sheet_id,
                new_index,
            } => {
                if let Some(old_pos) = self.sheets.iter().position(|s| s.meta.id == sheet_id) {
                    let slot = self.sheets.remove(old_pos);
                    let idx = new_index.min(self.sheets.len());
                    self.sheets.insert(idx, slot);
                    self.scroll_active_tab_into_view = true;
                }
            }
            WorkbookMetaOutcome::DuplicatedSheet {
                source_sheet_id,
                new_sheet_id,
                insert_position,
                new_name,
                include_data,
                id_seed,
            } => {
                if include_data {
                    let _ = self.ensure_sheet_loaded(source_sheet_id);
                }
                let Some(src_slot) = self.sheets.iter().find(|s| s.meta.id == source_sheet_id)
                else {
                    return;
                };
                let src_meta = src_slot.meta.clone();
                let src_dashboard = src_slot.dashboard.clone();
                let (src_doc_arc, src_view_clone) = if source_sheet_id == self.active_sheet_id {
                    (std::sync::Arc::clone(&self.document), self.view.clone())
                } else if let Some(parked) = &src_slot.parked {
                    let doc_arc = match &parked.storage {
                        ParkedSheetStorage::Loaded(d) => std::sync::Arc::clone(d),
                        ParkedSheetStorage::Unloaded { schema, .. } => std::sync::Arc::new(
                            Document::from_parts(self.document.title.clone(), schema.clone()),
                        ),
                    };
                    (doc_arc, parked.view.clone())
                } else {
                    return;
                };
                let src_entry = SheetEntry {
                    meta: src_meta,
                    doc: (*src_doc_arc).clone(),
                    dashboard: src_dashboard,
                };
                let (cloned_entry, id_map) = clone_sheet_deterministic(
                    &src_entry,
                    new_sheet_id,
                    new_name,
                    include_data,
                    id_seed,
                );
                let cloned_view = src_view_clone.remap_cloned(&id_map, include_data);
                let idx = insert_position.min(self.sheets.len());
                self.sheets.insert(
                    idx,
                    SheetTabSlot {
                        meta: cloned_entry.meta,
                        dashboard: cloned_entry.dashboard,
                        parked: Some(ParkedSheet::loaded(
                            std::sync::Arc::new(cloned_entry.doc),
                            cloned_view,
                            None,
                        )),
                    },
                );
                self.switch_to_sheet_unchecked(new_sheet_id);
            }
            WorkbookMetaOutcome::AppearanceChanged {
                sheet_id,
                color,
                icon,
            } => {
                if let Some(slot) = self.sheets.iter_mut().find(|s| s.meta.id == sheet_id) {
                    slot.meta.color = color;
                    slot.meta.icon = icon;
                }
            }
            WorkbookMetaOutcome::CustomFormatsChanged => {
                self.formatted_cell_cache.clear();
            }
        }
    }

    pub(super) fn bump_active_sheet_data_revision(&mut self) {
        if let Some(slot) = self
            .sheets
            .iter_mut()
            .find(|s| s.meta.id == self.active_sheet_id)
        {
            slot.meta.data_revision = slot.meta.data_revision.saturating_add(1);
        }
    }

    #[cfg(test)]
    #[must_use]
    pub fn inactive_sheet_has_runtime(&self, sheet_id: SheetId) -> bool {
        self.sheets
            .iter()
            .find(|s| s.meta.id == sheet_id)
            .and_then(|s| s.parked.as_ref())
            .is_some_and(|p| p.runtime.is_some())
    }

    #[cfg(test)]
    #[must_use]
    pub fn inactive_sheet_is_unloaded(&self, sheet_id: SheetId) -> bool {
        self.sheets
            .iter()
            .find(|s| s.meta.id == sheet_id)
            .and_then(|s| s.parked.as_ref())
            .is_some_and(ParkedSheet::is_unloaded)
    }
}
