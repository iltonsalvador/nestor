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

//! Assistentes modais em etapas para importação e exportação Excel (`.xlsx` / `.xlsm`).
//!
//! Executa leitura e gravação pesadas em thread dedicada (`std::thread`) com barra de
//! progresso e cancelamento cooperativo (`AtomicBool`), mantendo a janela responsiva
//! (`T07`, `T08`, `I16`–`I33`, `I107`–`I118`, `E14`–`E29`).

use crate::state::EditorApp;
use crate::theme::Palette;
use nestor_core::{Document, FieldId, RecordId, TypeId};
use nestor_i18n::{fmt1, fmt2, fmt3, ExcelStrings, Locale};
use nestor_import_export::{
    build_append_import_plan, build_append_mappings, build_export_reimport_profile,
    build_merge_column_configs, build_merge_import_plan, build_multi_append_import_plan,
    count_append_key_duplicates, export_document_to_xlsx, export_profile_json,
    export_workbook_to_xlsx, import_excel_multi_new_document, import_excel_new_document,
    import_profile_json, inspect_target_field_formula_kind, load_multi_source_previews_and_index,
    merge_diffs_to_csv_localized, preflight_excel_export, preview_excel_sheet_dirty,
    preview_excel_source, reconcile_profile_with_sheet, suggest_merge_keys,
    suggest_multi_source_relations_with_index, validate_multi_source_link_with_index,
    validation_errors_to_csv_localized, AppendColumnAction, AppendDuplicateCheck,
    AppendImportColumn, AppendImportOutcome, AppendImportSpec, DirtySheetOptions,
    ExcelColumnTypeChoice, ExcelExportOptions, ExcelExportPreflight, ExcelExportResult,
    ExcelImportReport, ExcelSheetPreview, ExcelSourceInfo, ExcelSourceKind, ExcelSourceRef,
    FormulaImportPolicy, ImportErrorPolicy, ImportExportError, ImportProfileConfig, InsertPosition,
    LinkValidationSummary, MergeColumnConfig, MergeDuplicateDocPolicy, MergeDuplicateSheetPolicy,
    MergeExistingPolicy, MergeKeyColumn, MergeMissingPolicy, MergeNewPolicy, MergeOutcome,
    MergeSourceSpec, MultiAppendOutcome, MultiSheetExportInput, MultiSourceLinkIndex,
    MultiSourceRole, MultiSourceSpec, OrphanPolicy, ParentKeyFallback, ProfileColumnConfig,
    ProfileReconcileReport, ProfileSourceConfig,
};
use nestor_view::ViewState;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};

mod steps;
mod theme_widgets;
mod workers;

use steps::*;
use theme_widgets::*;
use workers::*;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ExcelImportMode {
    NewFile,
    NewSheet,
    AppendCurrent,
    Merge,
}

impl ExcelImportMode {
    #[must_use]
    pub const fn is_new_tree(self) -> bool {
        matches!(self, Self::NewFile | Self::NewSheet)
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ExcelImportStep {
    Origin,
    Destination,
    Columns,
    Preview,
    Running,
    Done,
}

pub struct PreparedOriginData {
    pub single_preview: Option<ExcelSheetPreview>,
    pub dirty_notes: Vec<String>,
    pub first_preview: Option<ExcelSheetPreview>,
    pub multi_previews: Vec<ExcelSheetPreview>,
    pub multi_specs: Vec<MultiSourceSpec>,
    pub multi_link_index: MultiSourceLinkIndex,
}

pub enum ExcelImportWorkerMsg {
    OriginLoaded(Box<Result<PreparedOriginData, String>>),
    Progress(usize, usize),
    FinishedNew(Box<Result<ExcelImportReport, ImportExportError>>),
    FinishedAppend(Box<Result<AppendImportOutcome, ImportExportError>>),
    FinishedMultiAppend(Box<Result<MultiAppendOutcome, ImportExportError>>),
    FinishedMerge(Box<Result<MergeOutcome, ImportExportError>>),
}

pub type TargetFieldMeta = (FieldId, String, bool, bool);

pub struct ExcelImportWizardState {
    pub step: ExcelImportStep,
    pub mode: ExcelImportMode,
    pub file_path: PathBuf,
    pub sources: Vec<ExcelSourceInfo>,
    pub source_checked: Vec<bool>,
    pub selected_sheet_idx: usize,
    pub has_header: bool,
    pub header_row_text: String,
    pub dirty_opts: DirtySheetOptions,
    pub dirty_notes: Vec<String>,
    pub root_block_name: String,
    pub target_type: TypeId,
    pub selected_grid_record: Option<RecordId>,
    pub position: InsertPosition,
    pub preview: Option<ExcelSheetPreview>,
    pub preview_error: Option<String>,
    pub append_mappings: Vec<AppendImportColumn>,
    pub merge_cols: Vec<MergeColumnConfig>,
    pub merge_keys: Vec<MergeKeyColumn>,
    pub merge_case_insensitive: bool,
    pub merge_existing_policy: MergeExistingPolicy,
    pub merge_new_policy: MergeNewPolicy,
    pub merge_missing_policy: MergeMissingPolicy,
    pub merge_dup_sheet: MergeDuplicateSheetPolicy,
    pub merge_dup_doc: MergeDuplicateDocPolicy,
    pub merge_delete_confirmed: bool,
    pub merge_keys_seeded: bool,
    pub merge_preview_cache: Option<Result<MergeOutcome, String>>,
    pub merge_preview_loading: bool,
    pub merge_preview_rx: Option<mpsc::Receiver<Result<MergeOutcome, String>>>,
    pub highlight_merge_changes: bool,
    pub error_policy: ImportErrorPolicy,
    pub create_backup: bool,
    pub pending_backup_path: Option<PathBuf>,
    pub profile_name_buf: String,
    pub selected_profile_name: Option<String>,
    pub reconcile_report: Option<ProfileReconcileReport>,
    pub multi_specs: Vec<MultiSourceSpec>,
    pub multi_previews: Vec<ExcelSheetPreview>,
    pub active_multi_col_tab: usize,
    pub active_multi_preview_tab: usize,
    pub origin_loading: bool,
    pub multi_link_index: MultiSourceLinkIndex,
    pub multi_link_summaries: Vec<LinkValidationSummary>,
    pub multi_col_options: Vec<Vec<(usize, String)>>,
    pub doc_block_options: Vec<(TypeId, String)>,
    pub cached_target_fields: Option<(TypeId, Vec<TargetFieldMeta>)>,
    pub replace_all_formulas: bool,
    pub dup_check_col_idx: Option<usize>,
    pub dup_check_count: usize,
    pub dirty_confirmed: bool,
    pub progress: (usize, usize),
    pub cancel_flag: Arc<AtomicBool>,
    pub worker_rx: Option<mpsc::Receiver<ExcelImportWorkerMsg>>,
    pub summary_new: Option<(usize, usize)>,
    pub summary_append: Option<(usize, usize)>,
    pub summary_merge: Option<MergeOutcome>,
    pub warnings: Vec<String>,
    pub error: Option<String>,
}

impl ExcelImportWizardState {
    #[must_use]
    pub fn new(
        file_path: PathBuf,
        sources: Vec<ExcelSourceInfo>,
        root_type: TypeId,
        selected_grid_record: Option<RecordId>,
    ) -> Self {
        let mut source_checked = vec![false; sources.len()];
        let table_indices: Vec<usize> = sources
            .iter()
            .enumerate()
            .filter_map(|(i, s)| {
                (s.source.kind == ExcelSourceKind::Table
                    && s.source
                        .table_name
                        .as_deref()
                        .is_some_and(|t| t.starts_with("tb")))
                .then_some(i)
            })
            .collect();
        let default_idx = if !table_indices.is_empty() {
            for &ti in &table_indices {
                source_checked[ti] = true;
            }
            table_indices[0]
        } else {
            let i = sources.iter().position(|s| s.used_rows > 0).unwrap_or(0);
            if !source_checked.is_empty() {
                source_checked[i] = true;
            }
            i
        };
        let first = sources.get(default_idx);
        let root_block_name = first
            .map(|s| {
                s.source
                    .table_name
                    .as_deref()
                    .and_then(|t| t.strip_prefix("tb"))
                    .unwrap_or(&s.source.display_name)
                    .to_string()
            })
            .unwrap_or_default();
        let header_row_text = first
            .map(|s| s.first_row_1based.to_string())
            .unwrap_or_else(|| "1".to_string());
        Self {
            step: ExcelImportStep::Origin,
            mode: ExcelImportMode::NewFile,
            file_path,
            sources,
            source_checked,
            selected_sheet_idx: default_idx,
            has_header: true,
            header_row_text,
            dirty_opts: DirtySheetOptions::default(),
            dirty_notes: Vec::new(),
            root_block_name,
            target_type: root_type,
            selected_grid_record,
            position: InsertPosition::EndOfBlock,
            preview: None,
            preview_error: None,
            append_mappings: Vec::new(),
            merge_cols: Vec::new(),
            merge_keys: Vec::new(),
            merge_case_insensitive: true,
            merge_existing_policy: MergeExistingPolicy::OverwriteNonEmpty,
            merge_new_policy: MergeNewPolicy::Create,
            merge_missing_policy: MergeMissingPolicy::Keep,
            merge_dup_sheet: MergeDuplicateSheetPolicy::UseFirst,
            merge_dup_doc: MergeDuplicateDocPolicy::UpdateFirst,
            merge_delete_confirmed: false,
            merge_keys_seeded: false,
            merge_preview_cache: None,
            merge_preview_loading: false,
            merge_preview_rx: None,
            highlight_merge_changes: true,
            error_policy: ImportErrorPolicy::AbortAll,
            create_backup: true,
            pending_backup_path: None,
            profile_name_buf: String::new(),
            selected_profile_name: None,
            reconcile_report: None,
            multi_specs: Vec::new(),
            multi_previews: Vec::new(),
            active_multi_col_tab: 0,
            active_multi_preview_tab: 0,
            origin_loading: false,
            multi_link_index: MultiSourceLinkIndex::default(),
            multi_link_summaries: Vec::new(),
            multi_col_options: Vec::new(),
            doc_block_options: Vec::new(),
            cached_target_fields: None,
            replace_all_formulas: false,
            dup_check_col_idx: None,
            dup_check_count: 0,
            dirty_confirmed: false,
            progress: (0, 1),
            cancel_flag: Arc::new(AtomicBool::new(false)),
            worker_rx: None,
            summary_new: None,
            summary_append: None,
            summary_merge: None,
            warnings: Vec::new(),
            error: None,
        }
    }

    fn selected_sheet_name(&self) -> &str {
        self.sources
            .get(self.selected_sheet_idx)
            .map(|s| s.source.sheet_name.as_str())
            .unwrap_or("")
    }

    fn is_multi(&self) -> bool {
        self.source_checked.iter().filter(|&&c| c).count() > 1
    }

    fn parsed_header_row(&self) -> Option<usize> {
        self.header_row_text
            .trim()
            .parse::<usize>()
            .ok()
            .filter(|&n| n >= 1)
    }

    fn clear_origin_caches(&mut self) {
        self.preview = None;
        self.append_mappings.clear();
        self.merge_cols.clear();
        self.merge_keys.clear();
        self.merge_keys_seeded = false;
        self.clear_merge_preview();
        self.multi_specs.clear();
        self.multi_previews.clear();
        self.active_multi_col_tab = 0;
        self.active_multi_preview_tab = 0;
        self.multi_link_index.clear();
        self.multi_link_summaries.clear();
        self.multi_col_options.clear();
    }

    fn clear_merge_preview(&mut self) {
        self.merge_preview_cache = None;
        self.merge_preview_loading = false;
        self.merge_preview_rx = None;
    }

    fn refresh_doc_caches(&mut self, doc: &Document) {
        if self.doc_block_options.is_empty() {
            self.doc_block_options = doc
                .schema
                .preorder_types()
                .into_iter()
                .map(|(tid, _)| (tid, doc.schema.block_path(tid).join(" › ")))
                .collect();
        }
        let need_fields = self
            .cached_target_fields
            .as_ref()
            .is_none_or(|(tid, _)| *tid != self.target_type);
        if need_fields {
            let fields = doc
                .schema
                .type_def(self.target_type)
                .map(|td| {
                    td.scalar_fields()
                        .map(|f| {
                            let (is_c, is_m) = inspect_target_field_formula_kind(doc, f.id);
                            (f.id, f.name.clone(), is_c, is_m)
                        })
                        .collect()
                })
                .unwrap_or_default();
            self.cached_target_fields = Some((self.target_type, fields));
        }
    }

    fn rebuild_multi_col_options(&mut self) {
        self.multi_col_options = self
            .multi_specs
            .iter()
            .map(|sp| {
                sp.columns
                    .iter()
                    .map(|c| (c.source_index, c.target_name.clone()))
                    .collect()
            })
            .collect();
    }

    fn recompute_multi_link_summaries(&mut self) {
        let len = self.multi_specs.len();
        self.multi_link_summaries.clear();
        self.multi_link_summaries
            .resize_with(len, LinkValidationSummary::default);
        for idx in 0..len {
            if let MultiSourceRole::ChildOfImported { parent_source_idx } =
                self.multi_specs[idx].role
            {
                let p_idx = parent_source_idx.min(len.saturating_sub(1));
                if p_idx != idx {
                    self.multi_link_summaries[idx] = validate_multi_source_link_with_index(
                        &mut self.multi_link_index,
                        idx,
                        &self.multi_specs[idx],
                        p_idx,
                        &self.multi_specs[p_idx],
                    );
                }
            }
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ExcelExportStep {
    Options,
    Running,
    Done,
}

pub enum ExcelExportWorkerMsg {
    Progress(usize, usize),
    Finished(Result<ExcelExportResult, ImportExportError>),
}

pub struct ExcelExportWizardState {
    pub step: ExcelExportStep,
    pub dest_path: PathBuf,
    /// `false` = Aba atual (padrão); `true` = Todas as abas (`T26`).
    pub export_all_sheets: bool,
    pub opts: ExcelExportOptions,
    pub block_checks: HashMap<TypeId, bool>,
    pub field_checks: HashMap<TypeId, HashMap<FieldId, bool>>,
    pub save_profile_name: String,
    pub save_profile_done: bool,
    pub show_export_log: bool,
    pub progress: (usize, usize),
    pub cancel_flag: Arc<AtomicBool>,
    pub worker_rx: Option<mpsc::Receiver<ExcelExportWorkerMsg>>,
    pub result: Option<ExcelExportResult>,
    pub error: Option<String>,
    pub cached_preflight: Option<ExcelExportPreflight>,
}

impl ExcelExportWizardState {
    #[must_use]
    pub fn new(dest_path: PathBuf, locale: Locale, doc: &Document) -> Self {
        let mut block_checks = HashMap::new();
        let mut field_checks = HashMap::new();
        for (tid, _) in doc.schema.preorder_types() {
            block_checks.insert(tid, true);
            if let Some(td) = doc.schema.type_def(tid) {
                let mut fset = HashMap::new();
                for f in td.scalar_fields() {
                    fset.insert(f.id, true);
                }
                field_checks.insert(tid, fset);
            }
        }
        let ex = &locale.strings().excel;
        let stem = dest_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(&ex.default_sheet_stem);
        let save_profile_name = fmt1(&ex.reimport_profile_name, stem);
        Self {
            step: ExcelExportStep::Options,
            dest_path,
            export_all_sheets: false,
            opts: ExcelExportOptions {
                is_en: !locale.uses_decimal_comma(),
                locale: Some(locale),
                ..ExcelExportOptions::default()
            },
            block_checks,
            field_checks,
            save_profile_name,
            save_profile_done: false,
            show_export_log: false,
            progress: (0, 1),
            cancel_flag: Arc::new(AtomicBool::new(false)),
            worker_rx: None,
            result: None,
            error: None,
            cached_preflight: None,
        }
    }

    fn synced_options(&self) -> ExcelExportOptions {
        let mut out = self.opts.clone();
        let sel_blocks: HashSet<TypeId> = self
            .block_checks
            .iter()
            .filter(|(_, &checked)| checked)
            .map(|(&tid, _)| tid)
            .collect();
        let mut sel_fields: HashMap<TypeId, HashSet<FieldId>> = HashMap::new();
        for (&tid, fmap) in &self.field_checks {
            let fset: HashSet<FieldId> = fmap
                .iter()
                .filter(|(_, &checked)| checked)
                .map(|(&fid, _)| fid)
                .collect();
            sel_fields.insert(tid, fset);
        }
        out.selected_blocks = Some(sel_blocks);
        out.selected_fields = Some(sel_fields);
        out
    }
}

/// Desenha os assistentes modais de importação e exportação Excel quando ativos (`T08`).
pub fn draw_excel_wizards(ctx: &egui::Context, app: &mut EditorApp, pal: &Palette) {
    if app.excel_import.is_none() && app.excel_export.is_none() {
        return;
    }

    let screen = ctx.screen_rect();
    egui::Area::new(egui::Id::new("excel_modal_backdrop"))
        .order(egui::Order::Middle)
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            let (rect, _) = ui.allocate_exact_size(screen.size(), egui::Sense::click_and_drag());
            ui.painter().rect_filled(
                rect,
                egui::CornerRadius::ZERO,
                egui::Color32::from_rgba_unmultiplied(0, 0, 0, 90),
            );
        });

    if app.excel_import.is_some() {
        draw_import_wizard(ctx, app, pal);
    } else if app.excel_export.is_some() {
        draw_export_wizard(ctx, app, pal);
    }
}

fn draw_import_wizard(ctx: &egui::Context, app: &mut EditorApp, pal: &Palette) {
    let t = app.t();
    let ex = &t.excel;
    let is_en = !app.locale.uses_decimal_comma();
    let fallback_col = t.schema_defaults.fallback_column_prefix.clone();
    let currency_sym = t.ribbon.currency_symbol.clone();
    let has_dirty = app.has_unsaved_changes();

    let Some(mut wiz) = app.excel_import.take() else {
        return;
    };
    wiz.refresh_doc_caches(&app.document);

    poll_merge_preview(&mut wiz);
    if wiz.merge_preview_loading {
        ctx.request_repaint_after(std::time::Duration::from_millis(80));
    }

    let mut origin_loaded: Option<Result<PreparedOriginData, String>> = None;
    let mut finished_new: Option<Result<ExcelImportReport, ImportExportError>> = None;
    let mut finished_append: Option<Result<AppendImportOutcome, ImportExportError>> = None;
    let mut finished_multi_append: Option<Result<MultiAppendOutcome, ImportExportError>> = None;
    let mut finished_merge: Option<Result<MergeOutcome, ImportExportError>> = None;
    if let Some(rx) = &wiz.worker_rx {
        while let Ok(msg) = rx.try_recv() {
            match msg {
                ExcelImportWorkerMsg::OriginLoaded(res) => origin_loaded = Some(*res),
                ExcelImportWorkerMsg::Progress(done, total) => {
                    wiz.progress = (done, total.max(1));
                }
                ExcelImportWorkerMsg::FinishedNew(res) => finished_new = Some(*res),
                ExcelImportWorkerMsg::FinishedAppend(res) => finished_append = Some(*res),
                ExcelImportWorkerMsg::FinishedMultiAppend(res) => {
                    finished_multi_append = Some(*res)
                }
                ExcelImportWorkerMsg::FinishedMerge(res) => finished_merge = Some(*res),
            }
        }
        if origin_loaded.is_none()
            && finished_new.is_none()
            && finished_append.is_none()
            && finished_multi_append.is_none()
            && finished_merge.is_none()
        {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
    }
    if let Some(res) = origin_loaded {
        wiz.worker_rx = None;
        wiz.origin_loading = false;
        match res {
            Ok(data) => {
                apply_prepared_origin_data(&mut wiz, data);
                wiz.step = ExcelImportStep::Destination;
            }
            Err(err) => {
                wiz.preview_error = Some(err);
            }
        }
    }
    if let Some(res) = finished_merge {
        wiz.worker_rx = None;
        match res {
            Ok(outcome) => {
                wiz.warnings = outcome.warnings.clone();
                let target_type = wiz.target_type;
                let prof_used = wiz.selected_profile_name.clone();
                let bak = wiz.pending_backup_path.clone();
                let hl = wiz.highlight_merge_changes;
                app.status_message = fmt3(
                    &ex.merge_summary_fmt,
                    outcome.inserted,
                    outcome.updated,
                    outcome.deleted,
                )
                .replace("{3}", &outcome.error_count.to_string());
                wiz.summary_merge = Some(outcome.clone());
                app.apply_excel_merge(
                    &wiz.file_path,
                    target_type,
                    outcome,
                    hl,
                    prof_used,
                    bak.as_deref(),
                );
                wiz.step = ExcelImportStep::Done;
                app.error_banner = None;
            }
            Err(err) => {
                wiz.error = Some(app.format_ie_error(&err));
                wiz.step = ExcelImportStep::Preview;
            }
        }
    }
    if let Some(res) = finished_multi_append {
        wiz.worker_rx = None;
        match res {
            Ok(outcome) => {
                wiz.warnings = outcome.warnings.clone();
                let (rows, new_cols) = app.apply_excel_multi_append(outcome);
                app.last_excel_import_path = Some(wiz.file_path.clone());
                wiz.summary_append = Some((rows, new_cols));
                wiz.step = ExcelImportStep::Done;
                app.error_banner = None;
                app.status_message = fmt2(&ex.append_summary, rows, new_cols);
            }
            Err(err) => {
                wiz.error = Some(app.format_ie_error(&err));
                wiz.step = ExcelImportStep::Preview;
            }
        }
    }
    if let Some(res) = finished_new {
        wiz.worker_rx = None;
        match res {
            Ok(rep) => {
                wiz.summary_new = Some((rep.rows_imported, rep.cols_imported));
                wiz.warnings = rep.warnings.clone();
                wiz.step = ExcelImportStep::Done;

                if wiz.mode == ExcelImportMode::NewSheet {
                    let suggested_tab = if wiz.is_multi() {
                        wiz.file_path
                            .file_stem()
                            .and_then(|s| s.to_str())
                            .unwrap_or(&wiz.root_block_name)
                            .to_string()
                    } else {
                        wiz.selected_sheet_name().to_string()
                    };
                    let lbl = app.t().tabs.op_import_new_sheet.clone();
                    app.insert_imported_sheet(&suggested_tab, rep.document, ViewState::new(), &lbl);
                } else {
                    app.release_current_lock();
                    app.history.clear();
                    app.current_path = None;
                    app.doc_identity = None;
                    app.sync_warning = None;
                    app.replace_with_single_document(rep.document, ViewState::new());
                }
                app.error_banner = None;
                app.status_message = fmt2(&ex.imp_summary, rep.rows_imported, rep.cols_imported);
            }
            Err(err) => {
                wiz.error = Some(app.format_ie_error(&err));
                wiz.step = ExcelImportStep::Preview;
            }
        }
    }
    if let Some(res) = finished_append {
        wiz.worker_rx = None;
        match res {
            Ok(outcome) => {
                wiz.warnings = outcome.warnings.clone();
                let target_type = wiz.target_type;
                let (rows, new_cols) = app.apply_excel_append(target_type, outcome);
                wiz.summary_append = Some((rows, new_cols));
                wiz.step = ExcelImportStep::Done;
                app.error_banner = None;
                app.status_message = fmt2(&ex.append_summary, rows, new_cols);
            }
            Err(err) => {
                wiz.error = Some(app.format_ie_error(&err));
                wiz.step = ExcelImportStep::Preview;
            }
        }
    }

    let mut keep_open = true;
    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        if wiz.step == ExcelImportStep::Running {
            wiz.cancel_flag.store(true, Ordering::Relaxed);
        } else {
            keep_open = false;
        }
    }

    if wiz.step == ExcelImportStep::Destination
        && wiz.mode == ExcelImportMode::Merge
        && !wiz.merge_keys_seeded
    {
        if let Some(prev) = &wiz.preview {
            if wiz.merge_keys.is_empty() {
                wiz.merge_keys = suggest_merge_keys(&app.document, wiz.target_type, &prev.columns);
            }
            wiz.merge_keys_seeded = true;
        }
    }
    if wiz.step == ExcelImportStep::Preview
        && wiz.mode == ExcelImportMode::Merge
        && wiz.merge_preview_cache.is_none()
        && !wiz.merge_preview_loading
    {
        start_merge_preview_worker(
            &mut wiz,
            &app.document,
            &currency_sym,
            is_en,
            &ex.invalid_source,
            ctx,
        );
    }

    let wt = WizardTheme::from_palette(pal);
    let safe_screen = ctx.screen_rect().shrink2(egui::vec2(16.0, 16.0));
    let max_win_w = safe_screen.width().max(360.0);
    let max_win_h = (safe_screen.height() - 38.0).max(260.0);
    let min_win_w = 560.0_f32.min(max_win_w);
    let min_win_h = 380.0_f32.min(max_win_h);
    let default_w = 920.0_f32.min(max_win_w);
    let default_h = 650.0_f32.min(max_win_h);
    let default_pos = egui::pos2(
        (safe_screen.center().x - default_w * 0.5).max(safe_screen.left()),
        (safe_screen.center().y - (default_h + 36.0) * 0.5).max(safe_screen.top()),
    );
    let title = ex.imp_title.clone();
    let win_frame = egui::Frame::window(&ctx.style())
        .fill(wt.canvas_bg)
        .stroke(egui::Stroke::new(1.0_f32, wt.border))
        .corner_radius(egui::CornerRadius::same(10))
        .inner_margin(egui::Margin::ZERO);

    let (footer_back_label, footer_cancel_label, footer_primary_label, footer_primary_enabled) =
        compute_import_footer_state(&wiz, &app.document, ex, has_dirty);

    let mut footer_back = false;
    let mut footer_cancel = false;
    let mut footer_primary = false;

    egui::Window::new(title)
        .id(egui::Id::new("excel_import_wizard_v2"))
        .order(egui::Order::Foreground)
        .collapsible(false)
        .resizable(true)
        .constrain_to(safe_screen)
        .default_pos(default_pos)
        .default_size([default_w, default_h])
        .min_width(min_win_w)
        .min_height(min_win_h)
        .max_size([max_win_w, max_win_h])
        .frame(win_frame)
        .show(ctx, |ui| {
            ui.set_max_size(egui::vec2(max_win_w, max_win_h));
            ui.spacing_mut().item_spacing.y = 0.0;

            let active_step_idx = match wiz.step {
                ExcelImportStep::Origin => 0,
                ExcelImportStep::Destination => 1,
                ExcelImportStep::Columns => 2,
                ExcelImportStep::Preview | ExcelImportStep::Running => 3,
                ExcelImportStep::Done => 4,
            };

            // 1. Faixa superior fixa (arquivo + stepper)
            let hdr_resp = egui::TopBottomPanel::top("xl_imp_header_panel")
                .frame(
                    egui::Frame::new()
                        .fill(wt.surface_bg)
                        .inner_margin(egui::Margin::symmetric(20, 12)),
                )
                .show_separator_line(false)
                .show_inside(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 10.0;
                    draw_file_badge(ui, &wiz.file_path, &wt, pal);
                    draw_step_strip(
                        ui,
                        &[
                            ex.step_origin.as_str(),
                            ex.step_destination.as_str(),
                            ex.step_columns.as_str(),
                            ex.step_preview.as_str(),
                            ex.step_done.as_str(),
                        ],
                        active_step_idx,
                        &wt,
                        pal,
                    );
                });
            let hdr_rect = hdr_resp.response.rect;
            ui.painter().line_segment(
                [hdr_rect.left_bottom(), hdr_rect.right_bottom()],
                egui::Stroke::new(1.0_f32, wt.border),
            );

            // 2. Rodapé fixo antes do corpo central (sempre visível na janela)
            egui::TopBottomPanel::bottom("xl_imp_footer_panel")
                .frame(
                    egui::Frame::new()
                        .fill(wt.surface_bg)
                        .inner_margin(egui::Margin::ZERO),
                )
                .show_separator_line(false)
                .show_inside(ui, |ui| {
                    draw_wizard_footer(
                        ui,
                        WizardFooterLabels {
                            back: footer_back_label,
                            cancel: footer_cancel_label,
                            primary: footer_primary_label,
                            next: &ex.next,
                            primary_enabled: footer_primary_enabled,
                        },
                        &wt,
                        &mut footer_back,
                        &mut footer_cancel,
                        &mut footer_primary,
                    );
                });

            // 3. Subfaixa fixa da etapa atual (controle segmentado + aviso em Destino, ou abas em Colunas)
            let is_multi_tree = wiz.is_multi() && wiz.mode != ExcelImportMode::Merge;
            if wiz.step == ExcelImportStep::Destination {
                egui::TopBottomPanel::top("xl_imp_dest_bar")
                    .frame(
                        egui::Frame::new()
                            .fill(wt.canvas_bg)
                            .inner_margin(egui::Margin {
                                left: 20,
                                right: 20,
                                top: 12,
                                bottom: 6,
                            }),
                    )
                    .show_separator_line(false)
                    .show_inside(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 8.0;
                        let new_sheet_lbl = app.t().tabs.dest_new_sheet.clone();
                        draw_mode_segmented_control(
                            ui,
                            &mut wiz.mode,
                            ex,
                            &new_sheet_lbl,
                            &wt,
                            pal,
                        );
                        if matches!(
                            wiz.mode,
                            ExcelImportMode::AppendCurrent | ExcelImportMode::Merge
                        ) && app.sheets.len() > 1
                        {
                            let sheet_choices: Vec<(nestor_core::SheetId, String)> = app
                                .sheets
                                .iter()
                                .map(|s| (s.meta.id, s.meta.name.clone()))
                                .collect();
                            let active_sid = app.active_sheet_id;
                            let active_sname = app.active_sheet_name().to_string();
                            let dst_lbl = app.t().tabs.dest_sheet_label.clone();
                            let mut next_sheet: Option<nestor_core::SheetId> = None;
                            ui.horizontal(|ui| {
                                wiz_dropdown(
                                    ui,
                                    "xl_imp_target_sheet",
                                    Some(&dst_lbl),
                                    &active_sname,
                                    260.0,
                                    &wt,
                                    |ui| {
                                        for (sid, sname) in &sheet_choices {
                                            if ui
                                                .selectable_label(*sid == active_sid, sname)
                                                .clicked()
                                            {
                                                next_sheet = Some(*sid);
                                                ui.memory_mut(|m| m.close_popup());
                                            }
                                        }
                                    },
                                );
                            });
                            if let Some(sid) = next_sheet {
                                if app.switch_to_sheet(sid) {
                                    wiz.doc_block_options = app
                                        .document
                                        .schema
                                        .preorder_types()
                                        .into_iter()
                                        .map(|(tid, _)| {
                                            (tid, app.document.schema.block_path(tid).join(" › "))
                                        })
                                        .collect();
                                    wiz.target_type = app.document.schema.root_type;
                                    wiz.selected_grid_record = None;
                                    wiz.append_mappings.clear();
                                    wiz.merge_cols.clear();
                                    wiz.merge_keys.clear();
                                    wiz.merge_keys_seeded = false;
                                    wiz.clear_merge_preview();
                                    wiz.cached_target_fields = None;
                                }
                            }
                        }
                        if is_multi_tree {
                            let has_root = wiz
                                .multi_specs
                                .iter()
                                .any(|s| matches!(s.role, MultiSourceRole::Root));
                            draw_info_banner(ui, &ex.single_root_hint, !has_root, &wt, pal);
                        }
                    });
            } else if wiz.step == ExcelImportStep::Columns
                && wiz.is_multi()
                && wiz.mode != ExcelImportMode::Merge
                && !wiz.multi_specs.is_empty()
            {
                egui::TopBottomPanel::top("xl_imp_cols_tabs")
                    .frame(
                        egui::Frame::new()
                            .fill(wt.canvas_bg)
                            .inner_margin(egui::Margin {
                                left: 20,
                                right: 20,
                                top: 12,
                                bottom: 6,
                            }),
                    )
                    .show_separator_line(false)
                    .show_inside(ui, |ui| {
                        let tree_order = compute_multi_tree_order(&wiz.multi_specs);
                        let tab_labels: Vec<String> = tree_order
                            .iter()
                            .map(|&(spec_idx, depth, _)| {
                                let sp = &wiz.multi_specs[spec_idx];
                                let cnt = if wiz.mode.is_new_tree() {
                                    let link_idx = if matches!(
                                        sp.role,
                                        MultiSourceRole::ChildOfImported { .. }
                                    ) && !sp.keep_unmatched_link_as_data
                                    {
                                        sp.link_source_col_idx
                                    } else {
                                        None
                                    };
                                    sp.columns
                                        .iter()
                                        .filter(|c| c.include && link_idx != Some(c.source_index))
                                        .count()
                                } else {
                                    sp.append_columns
                                        .iter()
                                        .filter(|c| {
                                            c.include
                                                && sp.link_source_col_idx != Some(c.source_index)
                                        })
                                        .count()
                                };
                                if depth == 0 {
                                    format!("{} ({cnt})", sp.block_name)
                                } else {
                                    format!("↳ {} ({cnt})", sp.block_name)
                                }
                            })
                            .collect();
                        let tab_refs: Vec<&str> = tab_labels.iter().map(String::as_str).collect();
                        let mut active_pos = tree_order
                            .iter()
                            .position(|(si, _, _)| *si == wiz.active_multi_col_tab)
                            .unwrap_or(0);
                        egui::ScrollArea::horizontal()
                            .id_salt("xl_cols_tabs_hscroll")
                            .show(ui, |ui| {
                                wiz_segmented_tabs(
                                    ui,
                                    "xl_cols_seg_tabs",
                                    &tab_refs,
                                    &mut active_pos,
                                    &wt,
                                    pal,
                                );
                            });
                        if let Some(&(spec_idx, _, _)) = tree_order.get(active_pos) {
                            wiz.active_multi_col_tab = spec_idx;
                        }
                    });
            }

            // 4. Área central rolável nas duas direções conforme necessário
            egui::CentralPanel::default()
                .frame(
                    egui::Frame::new()
                        .fill(wt.canvas_bg)
                        .inner_margin(egui::Margin {
                            left: 20,
                            right: 20,
                            top: 8,
                            bottom: 12,
                        }),
                )
                .show_inside(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 10.0;
                    if let Some(err) = &wiz.error {
                        draw_info_banner(ui, err, true, &wt, pal);
                    }
                    let scroll_id = if wiz.step == ExcelImportStep::Destination && is_multi_tree {
                        egui::Id::new("xl_multi_dest_tree_scroll")
                    } else {
                        egui::Id::new(("xl_step_scroll", active_step_idx))
                    };
                    egui::ScrollArea::both()
                        .id_salt(scroll_id)
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = 10.0;
                            match wiz.step {
                                ExcelImportStep::Origin => {
                                    draw_origin_step_body(
                                        ui,
                                        &mut wiz,
                                        app,
                                        ex,
                                        &fallback_col,
                                        &wt,
                                        pal,
                                    );
                                }
                                ExcelImportStep::Destination => {
                                    draw_destination_step_body(
                                        ui,
                                        &mut wiz,
                                        &app.document,
                                        ex,
                                        &wt,
                                        pal,
                                    );
                                }
                                ExcelImportStep::Columns => {
                                    draw_columns_step_body(
                                        ui,
                                        &mut wiz,
                                        &app.document,
                                        ex,
                                        &wt,
                                        pal,
                                    );
                                }
                                ExcelImportStep::Preview => {
                                    draw_preview_step_body(
                                        ui, &mut wiz, app, ex, has_dirty, &wt, pal,
                                    );
                                }
                                ExcelImportStep::Running => {
                                    draw_running_step_body(ui, &wiz, ex, &wt, pal);
                                }
                                ExcelImportStep::Done => {
                                    draw_done_step_body(ui, &mut wiz, app, ex, &wt, pal);
                                }
                            }
                        });
                });
        });

    if footer_cancel {
        if wiz.step == ExcelImportStep::Running {
            wiz.cancel_flag.store(true, Ordering::Relaxed);
        } else {
            wiz.worker_rx = None;
            wiz.origin_loading = false;
            keep_open = false;
        }
    } else if footer_back {
        match wiz.step {
            ExcelImportStep::Destination => wiz.step = ExcelImportStep::Origin,
            ExcelImportStep::Columns => wiz.step = ExcelImportStep::Destination,
            ExcelImportStep::Preview => wiz.step = ExcelImportStep::Columns,
            _ => {}
        }
    } else if footer_primary {
        match wiz.step {
            ExcelImportStep::Origin => {
                start_origin_load_worker(&mut wiz, &app.document, &fallback_col, ex, ctx.clone());
            }
            ExcelImportStep::Destination => {
                if !wiz.is_multi()
                    && wiz.mode == ExcelImportMode::AppendCurrent
                    && wiz.append_mappings.is_empty()
                {
                    if let Some(prev) = &wiz.preview {
                        wiz.append_mappings =
                            build_append_mappings(&app.document, wiz.target_type, &prev.columns);
                    }
                } else if wiz.mode == ExcelImportMode::Merge {
                    if wiz.merge_cols.is_empty() {
                        if let Some(prev) = &wiz.preview {
                            wiz.merge_cols = build_merge_column_configs(
                                &app.document,
                                wiz.target_type,
                                &prev.columns,
                                None,
                            );
                        }
                    }
                    wiz.clear_merge_preview();
                } else if wiz.is_multi() && wiz.mode == ExcelImportMode::AppendCurrent {
                    for sp in &mut wiz.multi_specs {
                        if sp.append_columns.is_empty() {
                            let tid = sp
                                .existing_target_type
                                .unwrap_or(app.document.schema.root_type);
                            sp.existing_target_type = Some(tid);
                            sp.append_columns =
                                build_append_mappings(&app.document, tid, &sp.columns);
                        }
                    }
                }
                wiz.step = ExcelImportStep::Columns;
            }
            ExcelImportStep::Columns => {
                wiz.step = ExcelImportStep::Preview;
            }
            ExcelImportStep::Preview => match (wiz.is_multi(), wiz.mode) {
                (_, ExcelImportMode::Merge) => {
                    let mandatory_bak = wiz.merge_missing_policy == MergeMissingPolicy::Delete;
                    if (wiz.create_backup || mandatory_bak)
                        && !prepare_import_backup(&mut wiz, app, ex, mandatory_bak)
                    {
                        wiz.step = ExcelImportStep::Preview;
                    } else {
                        if !wiz.create_backup && !mandatory_bak {
                            wiz.pending_backup_path = None;
                        }
                        start_merge_worker(
                            &mut wiz,
                            &app.document,
                            &currency_sym,
                            is_en,
                            ctx.clone(),
                        );
                    }
                }
                (true, ExcelImportMode::NewFile | ExcelImportMode::NewSheet) => {
                    start_multi_import_worker(
                        &mut wiz,
                        &currency_sym,
                        is_en,
                        &ex.default_sheet_name,
                        ctx.clone(),
                    );
                }
                (true, ExcelImportMode::AppendCurrent) => {
                    if wiz.create_backup {
                        prepare_import_backup(&mut wiz, app, ex, false);
                    } else {
                        wiz.pending_backup_path = None;
                    }
                    start_multi_append_worker(
                        &mut wiz,
                        &app.document,
                        &currency_sym,
                        is_en,
                        ctx.clone(),
                    );
                }
                (false, ExcelImportMode::NewFile | ExcelImportMode::NewSheet) => {
                    start_import_worker(&mut wiz, &currency_sym, is_en, ctx.clone());
                }
                (false, ExcelImportMode::AppendCurrent) => {
                    if wiz.create_backup {
                        prepare_import_backup(&mut wiz, app, ex, false);
                    } else {
                        wiz.pending_backup_path = None;
                    }
                    start_append_worker(&mut wiz, &app.document, &currency_sym, is_en, ctx.clone());
                }
            },
            ExcelImportStep::Done => {
                keep_open = false;
            }
            ExcelImportStep::Running => {}
        }
    }

    if keep_open {
        app.excel_import = Some(wiz);
    }
}

fn prepare_import_backup(
    wiz: &mut ExcelImportWizardState,
    app: &mut EditorApp,
    ex: &ExcelStrings,
    mandatory: bool,
) -> bool {
    match app.create_auto_backup(mandatory) {
        Ok(path_opt) => {
            wiz.pending_backup_path = path_opt;
            if mandatory {
                wiz.error = None;
            }
            true
        }
        Err(err) => {
            let detail = app.format_store_error(&err);
            wiz.pending_backup_path = None;
            if mandatory {
                wiz.error = Some(fmt1(&ex.err_mandatory_backup_failed, &detail));
                false
            } else {
                let warn = fmt1(&ex.warn_optional_backup_failed, &detail);
                wiz.warnings.push(warn.clone());
                app.status_message = warn;
                true
            }
        }
    }
}

fn compute_import_footer_state<'a>(
    wiz: &ExcelImportWizardState,
    doc: &Document,
    ex: &'a ExcelStrings,
    has_dirty: bool,
) -> (Option<&'a str>, Option<&'a str>, Option<&'a str>, bool) {
    match wiz.step {
        ExcelImportStep::Origin => {
            let any_selected = wiz.source_checked.iter().any(|&c| c);
            (
                None,
                Some(ex.cancel.as_str()),
                Some(ex.next.as_str()),
                any_selected && !wiz.origin_loading,
            )
        }
        ExcelImportStep::Destination => {
            let is_multi_tree = wiz.is_multi() && wiz.mode != ExcelImportMode::Merge;
            let can_next = if is_multi_tree {
                wiz.multi_specs
                    .iter()
                    .any(|s| matches!(s.role, MultiSourceRole::Root))
            } else {
                match wiz.mode {
                    ExcelImportMode::NewFile | ExcelImportMode::NewSheet => true,
                    ExcelImportMode::AppendCurrent => {
                        if let Some((parent_tid, _)) = doc.schema.parent_of_type(wiz.target_type) {
                            resolve_parent_for_child_block(
                                doc,
                                wiz.selected_grid_record,
                                parent_tid,
                            )
                            .is_some()
                        } else {
                            true
                        }
                    }
                    ExcelImportMode::Merge => !wiz.merge_keys.is_empty(),
                }
            };
            (
                Some(ex.back.as_str()),
                Some(ex.cancel.as_str()),
                Some(ex.next.as_str()),
                can_next,
            )
        }
        ExcelImportStep::Columns => (
            Some(ex.back.as_str()),
            Some(ex.cancel.as_str()),
            Some(ex.next.as_str()),
            true,
        ),
        ExcelImportStep::Preview => {
            let can_start =
                wiz.mode == ExcelImportMode::AppendCurrent || !has_dirty || wiz.dirty_confirmed;
            let block_merge_delete = wiz.mode == ExcelImportMode::Merge
                && wiz.merge_missing_policy == MergeMissingPolicy::Delete
                && !wiz.merge_delete_confirmed;
            let block_abort_errors = wiz.mode == ExcelImportMode::Merge
                && wiz.error_policy == ImportErrorPolicy::AbortAll
                && matches!(
                    wiz.merge_preview_cache.as_ref(),
                    Some(Ok(m)) if m.error_count > 0
                );
            let waiting_merge_preview = wiz.mode == ExcelImportMode::Merge
                && (wiz.merge_preview_loading
                    || matches!(wiz.merge_preview_cache.as_ref(), Some(Err(_))));
            (
                Some(ex.back.as_str()),
                Some(ex.cancel.as_str()),
                Some(ex.finish_import.as_str()),
                can_start && !block_merge_delete && !block_abort_errors && !waiting_merge_preview,
            )
        }
        ExcelImportStep::Running => (None, Some(ex.cancel.as_str()), None, false),
        ExcelImportStep::Done => (None, None, Some(ex.close.as_str()), true),
    }
}

fn draw_export_wizard(ctx: &egui::Context, app: &mut EditorApp, pal: &Palette) {
    let t = app.t();
    let ex = &t.excel;

    let Some(mut wiz) = app.excel_export.take() else {
        return;
    };

    let mut finished_res: Option<Result<ExcelExportResult, ImportExportError>> = None;
    if let Some(rx) = &wiz.worker_rx {
        while let Ok(msg) = rx.try_recv() {
            match msg {
                ExcelExportWorkerMsg::Progress(done, total) => {
                    wiz.progress = (done, total.max(1));
                }
                ExcelExportWorkerMsg::Finished(res) => {
                    finished_res = Some(res);
                }
            }
        }
        if finished_res.is_none() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
    }
    if let Some(res) = finished_res {
        wiz.worker_rx = None;
        match res {
            Ok(summary) => {
                app.status_message = fmt3(
                    &ex.exp_summary,
                    summary.sheets_exported,
                    summary.tables_exported,
                    summary.rows_exported,
                );
                app.error_banner = None;
                wiz.result = Some(summary);
                wiz.step = ExcelExportStep::Done;
            }
            Err(err) => {
                wiz.error = Some(app.format_ie_error(&err));
                wiz.step = ExcelExportStep::Options;
            }
        }
    }

    let mut keep_open = true;
    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        if wiz.step == ExcelExportStep::Running {
            wiz.cancel_flag.store(true, Ordering::Relaxed);
        } else {
            keep_open = false;
        }
    }

    let wt = WizardTheme::from_palette(pal);
    let safe_screen = ctx.screen_rect().shrink2(egui::vec2(16.0, 16.0));
    let max_win_w = safe_screen.width().max(360.0);
    let max_win_h = (safe_screen.height() - 38.0).max(260.0);
    let min_win_w = 480.0_f32.min(max_win_w);
    let min_win_h = 340.0_f32.min(max_win_h);
    let default_w = 680.0_f32.min(max_win_w);
    let default_h = 560.0_f32.min(max_win_h);
    let default_pos = egui::pos2(
        (safe_screen.center().x - default_w * 0.5).max(safe_screen.left()),
        (safe_screen.center().y - (default_h + 36.0) * 0.5).max(safe_screen.top()),
    );
    let title = ex.exp_title.clone();
    let win_frame = egui::Frame::window(&ctx.style())
        .fill(wt.canvas_bg)
        .stroke(egui::Stroke::new(1.0_f32, wt.border))
        .corner_radius(egui::CornerRadius::same(10))
        .inner_margin(egui::Margin::ZERO);

    let (footer_cancel_label, footer_primary_label, footer_primary_enabled) = match wiz.step {
        ExcelExportStep::Options => (
            Some(ex.cancel.as_str()),
            Some(ex.start_export.as_str()),
            wiz.block_checks.values().any(|&v| v),
        ),
        ExcelExportStep::Running => (Some(ex.cancel.as_str()), None, false),
        ExcelExportStep::Done => (None, Some(ex.close.as_str()), true),
    };
    let mut footer_back = false;
    let mut footer_cancel = false;
    let mut footer_primary = false;

    egui::Window::new(title)
        .id(egui::Id::new("excel_export_wizard_v2"))
        .order(egui::Order::Foreground)
        .collapsible(false)
        .resizable(true)
        .constrain_to(safe_screen)
        .default_pos(default_pos)
        .default_size([default_w, default_h])
        .min_width(min_win_w)
        .min_height(min_win_h)
        .max_size([max_win_w, max_win_h])
        .frame(win_frame)
        .show(ctx, |ui| {
            ui.set_max_size(egui::vec2(max_win_w, max_win_h));
            ui.spacing_mut().item_spacing.y = 0.0;

            let hdr_resp = egui::TopBottomPanel::top("xl_exp_header_panel")
                .frame(
                    egui::Frame::new()
                        .fill(wt.surface_bg)
                        .inner_margin(egui::Margin::symmetric(20, 12)),
                )
                .show_separator_line(false)
                .show_inside(ui, |ui| {
                    draw_file_badge(ui, &wiz.dest_path, &wt, pal);
                });
            let hdr_rect = hdr_resp.response.rect;
            ui.painter().line_segment(
                [hdr_rect.left_bottom(), hdr_rect.right_bottom()],
                egui::Stroke::new(1.0_f32, wt.border),
            );

            egui::TopBottomPanel::bottom("xl_exp_footer_panel")
                .frame(egui::Frame::new().fill(wt.surface_bg).inner_margin(egui::Margin::ZERO))
                .show_separator_line(false)
                .show_inside(ui, |ui| {
                    draw_wizard_footer(
                        ui,
                        WizardFooterLabels {
                            back: None,
                            cancel: footer_cancel_label,
                            primary: footer_primary_label,
                            next: &ex.next,
                            primary_enabled: footer_primary_enabled,
                        },
                        &wt,
                        &mut footer_back,
                        &mut footer_cancel,
                        &mut footer_primary,
                    );
                });

            egui::CentralPanel::default()
                .frame(
                    egui::Frame::new()
                        .fill(wt.canvas_bg)
                        .inner_margin(egui::Margin {
                            left: 20,
                            right: 20,
                            top: 10,
                            bottom: 12,
                        }),
                )
                .show_inside(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 10.0;
                    if let Some(err) = &wiz.error {
                        draw_info_banner(ui, err, true, &wt, pal);
                    }
                    egui::ScrollArea::both()
                        .id_salt("xl_exp_body_scroll")
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = 10.0;
                            match wiz.step {
                                ExcelExportStep::Options => {
                                    let mut invalidate_preflight = false;
                                    if app.sheets.len() > 1 {
                                        let tabs_t = &app.t().tabs;
                                        draw_wizard_card(ui, &wt, |ui| {
                                            ui.horizontal(|ui| {
                                                if ui
                                                    .selectable_label(
                                                        !wiz.export_all_sheets,
                                                        &tabs_t.scope_current_sheet,
                                                    )
                                                    .clicked()
                                                {
                                                    wiz.export_all_sheets = false;
                                                    invalidate_preflight = true;
                                                }
                                                if ui
                                                    .selectable_label(
                                                        wiz.export_all_sheets,
                                                        &tabs_t.scope_all_sheets,
                                                    )
                                                    .clicked()
                                                {
                                                    wiz.export_all_sheets = true;
                                                    invalidate_preflight = true;
                                                }
                                            });
                                        });
                                    }
                                    draw_wizard_card(ui, &wt, |ui| {
                                        draw_section_label(
                                            ui,
                                            &ex.exp_options_title,
                                            &wt,
                                        );
                                        ui.add_space(4.0);
                                        ui.horizontal_wrapped(|ui| {
                                            for (flag, lbl) in [
                                                (
                                                    &mut wiz.opts.only_visible_records,
                                                    ex.only_visible_rows.as_str(),
                                                ),
                                                (
                                                    &mut wiz.opts.only_visible_columns,
                                                    ex.only_visible_cols.as_str(),
                                                ),
                                                (
                                                    &mut wiz.opts.exclude_calculated_fields,
                                                    ex.skip_calculated.as_str(),
                                                ),
                                                (
                                                    &mut wiz.opts.export_uid_for_all_blocks,
                                                    ex.export_uid_all.as_str(),
                                                ),
                                            ] {
                                                if wiz_checkbox_pill(ui, flag, lbl, &wt, pal)
                                                    .changed()
                                                {
                                                    invalidate_preflight = true;
                                                }
                                            }
                                            wiz_checkbox_pill(
                                                ui,
                                                &mut wiz.opts.low_memory,
                                                &ex.export_low_mem,
                                                &wt,
                                                pal,
                                            );
                                        });
                                    });

                                    draw_wizard_card(ui, &wt, |ui| {
                                        draw_section_label(ui, &ex.exp_what_label, &wt);
                                        ui.add_space(4.0);
                                        let ordered = app.document.schema.preorder_types();
                                        let mut nodes: Vec<RenderedTreeNode> =
                                            Vec::with_capacity(ordered.len());
                                        let mut tid_to_slot: HashMap<TypeId, usize> =
                                            HashMap::new();
                                        for (slot, (tid, _)) in ordered.iter().enumerate() {
                                            tid_to_slot.insert(*tid, slot);
                                        }
                                        for (slot, (tid, _)) in ordered.iter().enumerate() {
                                            let depth = app.document.schema.type_depth(*tid);
                                            let indent = (depth.saturating_sub(1) as f32) * 28.0;
                                            let parent_slot = app
                                                .document
                                                .schema
                                                .parent_of_type(*tid)
                                                .and_then(|(ptid, _)| tid_to_slot.get(&ptid).copied());
                                            let block_name = app
                                                .document
                                                .schema
                                                .type_def(*tid)
                                                .map(|td| td.name.clone())
                                                .unwrap_or_else(|| {
                                                    t.address_bar.fallback_block.clone()
                                                });

                                            let row_resp = ui.horizontal(|ui| {
                                                if indent > 0.0 {
                                                    ui.add_space(indent);
                                                }
                                                let card_w =
                                                    (ui.available_width()).max(260.0);
                                                let fr = egui::Frame::new()
                                                    .fill(if depth <= 1 {
                                                        wt.subtle_pill_bg
                                                    } else {
                                                        wt.surface_bg
                                                    })
                                                    .stroke(egui::Stroke::new(1.0_f32, wt.border))
                                                    .corner_radius(egui::CornerRadius::same(8))
                                                    .inner_margin(egui::Margin::symmetric(12, 8))
                                                    .show(ui, |ui| {
                                                        ui.with_layout(
                                                            egui::Layout::top_down(
                                                                egui::Align::Min,
                                                            ),
                                                            |ui| {
                                                                ui.set_width(
                                                                    (card_w - 24.0).max(200.0),
                                                                );
                                                                let b_checked = wiz
                                                                    .block_checks
                                                                    .entry(*tid)
                                                                    .or_insert(true);
                                                                let hdr = ui.horizontal(|ui| {
                                                                    if ui
                                                                        .checkbox(
                                                                            b_checked,
                                                                            egui::RichText::new(
                                                                                &block_name,
                                                                            )
                                                                            .strong()
                                                                            .color(wt.text_primary),
                                                                        )
                                                                        .changed()
                                                                    {
                                                                        invalidate_preflight = true;
                                                                    }
                                                                    if depth <= 1 {
                                                                        draw_count_pill(
                                                                            ui,
                                                                            &ex.root_badge,
                                                                            true,
                                                                            &wt,
                                                                            pal,
                                                                        );
                                                                    }
                                                                });
                                                                if *b_checked {
                                                                    if let Some(td) = app
                                                                        .document
                                                                        .schema
                                                                        .type_def(*tid)
                                                                    {
                                                                        let fchecks = wiz
                                                                            .field_checks
                                                                            .entry(*tid)
                                                                            .or_default();
                                                                        ui.add_space(4.0);
                                                                        ui.horizontal_wrapped(|ui| {
                                                                            for f in
                                                                                td.scalar_fields()
                                                                            {
                                                                                let fc = fchecks
                                                                                    .entry(f.id)
                                                                                    .or_insert(true);
                                                                                if ui
                                                                                    .checkbox(
                                                                                        fc, &f.name,
                                                                                    )
                                                                                    .changed()
                                                                                {
                                                                                    invalidate_preflight = true;
                                                                                }
                                                                            }
                                                                        });
                                                                    }
                                                                }
                                                                hdr.response.rect.center().y
                                                            },
                                                        )
                                                        .inner
                                                    });
                                                (fr.response.rect, fr.inner)
                                            });
                                            let (card_rect, header_y) = row_resp.inner;
                                            nodes.push(RenderedTreeNode {
                                                spec_idx: slot,
                                                parent_spec_idx: parent_slot,
                                                card_rect,
                                                header_y,
                                            });
                                        }
                                        paint_tree_connectors(
                                            ui.painter(),
                                            &nodes,
                                            wt.tree_line,
                                        );
                                    });

                                    if invalidate_preflight || wiz.cached_preflight.is_none() {
                                        let synced = wiz.synced_options();
                                        wiz.cached_preflight =
                                            Some(preflight_excel_export(&app.document, &synced));
                                        invalidate_preflight = false;
                                    }
                                    let preflight =
                                        wiz.cached_preflight.clone().unwrap_or_default();
                                    let has_preflight_items = preflight.omitted_override_cells > 0
                                        || !preflight.orphaned_checked_blocks.is_empty()
                                        || !preflight.limit_warnings.is_empty()
                                        || !preflight.parent_keys.is_empty();
                                    if has_preflight_items {
                                        draw_wizard_card(ui, &wt, |ui| {
                                            if preflight.omitted_override_cells > 0 {
                                                draw_info_banner(
                                                    ui,
                                                    &fmt1(
                                                        &ex.exp_warn_overrides,
                                                        preflight.omitted_override_cells,
                                                    ),
                                                    true,
                                                    &wt,
                                                    pal,
                                                );
                                            }
                                            if !preflight.orphaned_checked_blocks.is_empty() {
                                                draw_info_banner(
                                                    ui,
                                                    &fmt1(
                                                        &ex.exp_warn_orphans,
                                                        preflight
                                                            .orphaned_checked_blocks
                                                            .join(", "),
                                                    ),
                                                    false,
                                                    &wt,
                                                    pal,
                                                );
                                            }
                                            for lw in &preflight.limit_warnings {
                                                draw_info_banner(ui, lw, true, &wt, pal);
                                                wiz_checkbox_pill(
                                                    ui,
                                                    &mut wiz.opts.truncate_to_excel_limits,
                                                    &ex.truncate_excel_limits,
                                                    &wt,
                                                    pal,
                                                );
                                            }
                                            for dec in &preflight.parent_keys {
                                                if dec.empty_key_count > 0 {
                                                    draw_info_banner(
                                                        ui,
                                                        &fmt3(
                                                            &ex.exp_warn_empty_keys,
                                                            &dec.parent_block_name,
                                                            dec.empty_key_count,
                                                            &dec.key_col_name,
                                                        ),
                                                        true,
                                                        &wt,
                                                        pal,
                                                    );
                                                }
                                                if dec.fallback_used.is_some() {
                                                    ui.label(
                                                        egui::RichText::new(fmt2(
                                                            &ex.exp_parent_key_uid_fallback,
                                                            &dec.parent_block_name,
                                                            &dec.key_col_name,
                                                        ))
                                                        .size(pal.fonts.small)
                                                        .color(wt.text_muted),
                                                    );
                                                } else if dec.candidates.len() > 1 {
                                                    ui.horizontal_wrapped(|ui| {
                                                        ui.label(
                                                            egui::RichText::new(fmt2(
                                                                &ex.exp_parent_key_note,
                                                                &dec.key_col_name,
                                                                &dec.parent_block_name,
                                                            ))
                                                            .size(pal.fonts.small)
                                                            .color(wt.text_primary),
                                                        );
                                                        let cur = wiz
                                                            .opts
                                                            .explicit_parent_keys
                                                            .get(&dec.parent_type_id)
                                                            .copied()
                                                            .unwrap_or(dec.key_field_id);
                                                        let mut next_choice: Option<Option<FieldId>> =
                                                            None;
                                                        let mut next_fb: Option<ParentKeyFallback> =
                                                            None;
                                                        wiz_dropdown(
                                                            ui,
                                                            ("xl_exp_pkey", dec.parent_type_id.0),
                                                            None,
                                                            &dec.key_col_name,
                                                            210.0,
                                                            &wt,
                                                            |ui| {
                                                                for (fid, nm) in &dec.candidates {
                                                                    if ui
                                                                        .selectable_label(
                                                                            cur == Some(*fid),
                                                                            nm,
                                                                        )
                                                                        .clicked()
                                                                    {
                                                                        next_choice =
                                                                            Some(Some(*fid));
                                                                        ui.memory_mut(|m| {
                                                                            m.close_popup()
                                                                        });
                                                                    }
                                                                }
                                                                if ui
                                                                    .selectable_label(
                                                                        cur.is_none(),
                                                                        &ex.key_uid_uuid,
                                                                    )
                                                                    .clicked()
                                                                {
                                                                    next_choice = Some(None);
                                                                    next_fb = Some(
                                                                        ParentKeyFallback::Uid,
                                                                    );
                                                                    ui.memory_mut(|m| {
                                                                        m.close_popup()
                                                                    });
                                                                }
                                                                if ui
                                                                    .selectable_label(
                                                                        false,
                                                                        &ex.key_seq_id,
                                                                    )
                                                                    .clicked()
                                                                {
                                                                    next_choice = Some(None);
                                                                    next_fb = Some(
                                                                        ParentKeyFallback::SequentialId,
                                                                    );
                                                                    ui.memory_mut(|m| {
                                                                        m.close_popup()
                                                                    });
                                                                }
                                                            },
                                                        );
                                                        if let Some(ch) = next_choice {
                                                            wiz.opts
                                                                .explicit_parent_keys
                                                                .insert(dec.parent_type_id, ch);
                                                            if let Some(fb) = next_fb {
                                                                wiz.opts.parent_key_fallback = fb;
                                                            }
                                                            invalidate_preflight = true;
                                                        }
                                                    });
                                                }
                                            }
                                            if invalidate_preflight {
                                                wiz.cached_preflight = None;
                                            }
                                        });
                                    }
                                }
                                ExcelExportStep::Running => {
                                    let (done, total) = wiz.progress;
                                    let frac =
                                        (done as f32 / total.max(1) as f32).clamp(0.0, 1.0);
                                    let frame_resp =
                                        egui::Frame::new()
                                            .fill(wt.surface_bg)
                                            .stroke(egui::Stroke::new(1.0_f32, wt.border))
                                            .corner_radius(egui::CornerRadius::same(12))
                                            .inner_margin(egui::Margin {
                                                left: 22,
                                                right: 18,
                                                top: 16,
                                                bottom: 16,
                                            })
                                            .show(ui, |ui| {
                                                ui.with_layout(
                                                    egui::Layout::top_down(egui::Align::Min),
                                                    |ui| {
                                                        ui.set_width(
                                                            (ui.available_width()).max(240.0),
                                                        );
                                                        draw_progress_bar_styled(
                                                            ui,
                                                            frac,
                                                            &fmt2(&ex.processing, done, total),
                                                            &wt,
                                                            pal,
                                                        );
                                                    },
                                                );
                                            });
                                    paint_root_left_stripe(
                                        ui.painter(),
                                        frame_resp.response.rect,
                                        wt.accent,
                                    );
                                }
                                ExcelExportStep::Done => {
                                    if let Some(res) = &wiz.result {
                                        let frame_resp = egui::Frame::new()
                                            .fill(wt.surface_bg)
                                            .stroke(egui::Stroke::new(1.0_f32, wt.border))
                                            .corner_radius(egui::CornerRadius::same(12))
                                            .inner_margin(egui::Margin {
                                                left: 22,
                                                right: 18,
                                                top: 16,
                                                bottom: 16,
                                            })
                                            .show(ui, |ui| {
                                                ui.with_layout(
                                                    egui::Layout::top_down(egui::Align::Min),
                                                    |ui| {
                                                        ui.set_width(
                                                            (ui.available_width()).max(240.0),
                                                        );
                                                        ui.horizontal(|ui| {
                                                            draw_count_pill(
                                                                ui,
                                                                "✓",
                                                                true,
                                                                &wt,
                                                                pal,
                                                            );
                                                            ui.label(
                                                                egui::RichText::new(fmt3(
                                                                    &ex.exp_summary,
                                                                    res.sheets_exported,
                                                                    res.tables_exported,
                                                                    res.rows_exported,
                                                                ))
                                                                .color(wt.accent)
                                                                .strong(),
                                                            );
                                                        });
                                                        if wiz_small_action_button(
                                                            ui,
                                                            &ex.open_folder,
                                                            &wt,
                                                        )
                                                        .clicked()
                                                        {
                                                            open_parent_folder(&wiz.dest_path);
                                                        }
                                                        for w in &res.warnings {
                                                            draw_info_banner(
                                                                ui, w, false, &wt, pal,
                                                            );
                                                        }
                                                    },
                                                );
                                            });
                                        paint_root_left_stripe(
                                            ui.painter(),
                                            frame_resp.response.rect,
                                            wt.accent,
                                        );

                                        draw_wizard_card(ui, &wt, |ui| {
                                            draw_section_label(ui, &ex.profile_section, &wt);
                                            ui.horizontal_wrapped(|ui| {
                                                wiz_inline_prefixed_text_edit(
                                                    ui,
                                                    "xl_exp_prof_name",
                                                    &ex.card_name_prefix,
                                                    &mut wiz.save_profile_name,
                                                    240.0,
                                                    &wt,
                                                    pal,
                                                );
                                                if !wiz.save_profile_done
                                                    && wiz_small_action_button(
                                                        ui,
                                                        &ex.save_reimport_profile,
                                                        &wt,
                                                    )
                                                    .clicked()
                                                    && !wiz.save_profile_name.trim().is_empty()
                                                {
                                                    let cfg = build_export_reimport_profile(
                                                        &app.document,
                                                        &res.exported_blocks,
                                                        wiz.opts.exclude_calculated_fields,
                                                    );
                                                    app.save_import_profile(
                                                        &wiz.save_profile_name,
                                                        &app.document.title.clone(),
                                                        &cfg,
                                                    );
                                                    wiz.save_profile_done = true;
                                                }
                                            });
                                            if !res.export_log.is_empty() {
                                                wiz_checkbox_pill(
                                                    ui,
                                                    &mut wiz.show_export_log,
                                                    &ex.export_log_heading,
                                                    &wt,
                                                    pal,
                                                );
                                                if wiz.show_export_log {
                                                    egui::ScrollArea::vertical()
                                                        .max_height(90.0)
                                                        .show(ui, |ui| {
                                                            for line in &res.export_log {
                                                                ui.label(
                                                                    egui::RichText::new(line)
                                                                        .size(pal.fonts.small)
                                                                        .color(wt.text_muted),
                                                                );
                                                            }
                                                        });
                                                }
                                            }
                                        });
                                    }
                                }
                            }
                        });
                });
        });

    if footer_cancel {
        if wiz.step == ExcelExportStep::Running {
            wiz.cancel_flag.store(true, Ordering::Relaxed);
        } else {
            wiz.worker_rx = None;
            keep_open = false;
        }
    } else if footer_primary {
        match wiz.step {
            ExcelExportStep::Options => {
                wiz.opts = wiz.synced_options();
                start_export_worker(&mut wiz, app, ctx.clone());
            }
            ExcelExportStep::Done => {
                keep_open = false;
            }
            ExcelExportStep::Running => {}
        }
    }

    if keep_open {
        app.excel_export = Some(wiz);
    }
}

fn resolve_parent_for_child_block(
    doc: &Document,
    selected_rec: Option<RecordId>,
    expected_parent_type: TypeId,
) -> Option<RecordId> {
    let mut cur = selected_rec;
    let mut guard = 0usize;
    while let Some(rid) = cur {
        let rec = doc.record(rid)?;
        if rec.type_id == expected_parent_type {
            return Some(rid);
        }
        cur = rec.parent.map(|(p, _)| p);
        guard += 1;
        if guard > 64 {
            break;
        }
    }
    None
}

fn type_choice_label(choice: ExcelColumnTypeChoice, ex: &ExcelStrings) -> &str {
    match choice {
        ExcelColumnTypeChoice::GeneralText => &ex.type_general,
        ExcelColumnTypeChoice::Integer => &ex.type_integer,
        ExcelColumnTypeChoice::Decimal => &ex.type_decimal,
        ExcelColumnTypeChoice::Currency => &ex.type_currency,
        ExcelColumnTypeChoice::Percent => &ex.type_percent,
        ExcelColumnTypeChoice::Date => &ex.type_date,
        ExcelColumnTypeChoice::Boolean => &ex.type_boolean,
    }
}

fn open_parent_folder(path: &Path) {
    let dir = path.parent().unwrap_or(path);
    #[cfg(target_os = "windows")]
    {
        let _ = std::process::Command::new("explorer").arg(dir).spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg(dir).spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = std::process::Command::new("xdg-open").arg(dir).spawn();
    }
}

fn switch_append_to_merge(wiz: &mut ExcelImportWizardState, doc: &Document) {
    wiz.mode = ExcelImportMode::Merge;
    wiz.clear_merge_preview();
    if let Some(prev) = &wiz.preview {
        wiz.merge_cols = build_merge_column_configs(doc, wiz.target_type, &prev.columns, None);
        if let Some(mi) = wiz.dup_check_col_idx {
            if let Some(ac) = wiz.append_mappings.get(mi) {
                if let AppendColumnAction::MapToExisting(fid) = ac.action {
                    wiz.merge_keys = vec![MergeKeyColumn {
                        source_index: ac.source_index,
                        target_field: Some(fid),
                    }];
                }
            }
        }
        if wiz.merge_keys.is_empty() {
            wiz.merge_keys = suggest_merge_keys(doc, wiz.target_type, &prev.columns);
        }
    }
    wiz.step = ExcelImportStep::Destination;
}

fn poll_merge_preview(wiz: &mut ExcelImportWizardState) {
    let mut ready = None;
    if let Some(rx) = &wiz.merge_preview_rx {
        while let Ok(res) = rx.try_recv() {
            ready = Some(res);
        }
    }
    if let Some(res) = ready {
        wiz.merge_preview_cache = Some(res);
        wiz.merge_preview_loading = false;
        wiz.merge_preview_rx = None;
    }
}

fn start_merge_preview_worker(
    wiz: &mut ExcelImportWizardState,
    doc: &Document,
    currency_sym: &str,
    is_en: bool,
    invalid_source_msg: &str,
    ctx: &egui::Context,
) {
    let Some(spec) = build_single_merge_spec(wiz) else {
        wiz.merge_preview_cache = Some(Err(invalid_source_msg.to_string()));
        wiz.merge_preview_loading = false;
        wiz.merge_preview_rx = None;
        return;
    };
    let (tx, rx) = mpsc::channel();
    wiz.merge_preview_rx = Some(rx);
    wiz.merge_preview_loading = true;

    let doc_clone = doc.clone();
    let path = wiz.file_path.clone();
    let err_pol = wiz.error_policy;
    let curr = currency_sym.to_string();
    let ctx_clone = ctx.clone();

    std::thread::spawn(move || {
        let cancel = AtomicBool::new(false);
        let res = build_merge_import_plan(
            &doc_clone,
            &path,
            &[spec],
            err_pol,
            &curr,
            is_en,
            &|_, _| {},
            &cancel,
        )
        .map_err(|e| e.to_string());
        let _ = tx.send(res);
        ctx_clone.request_repaint();
    });
}

fn build_single_merge_spec(wiz: &ExcelImportWizardState) -> Option<MergeSourceSpec> {
    let info = wiz.sources.get(wiz.selected_sheet_idx)?;
    Some(MergeSourceSpec {
        source: info.source.clone(),
        has_header: wiz.has_header,
        header_row_1based: wiz.parsed_header_row(),
        target_type: wiz.target_type,
        parent_source_idx: None,
        link_source_col_idx: None,
        parent_link_target_field: None,
        orphan_policy: OrphanPolicy::Error,
        match_keys: wiz.merge_keys.clone(),
        case_insensitive_keys: wiz.merge_case_insensitive,
        existing_policy: wiz.merge_existing_policy,
        new_policy: wiz.merge_new_policy,
        missing_policy: wiz.merge_missing_policy,
        dup_sheet_policy: wiz.merge_dup_sheet,
        dup_doc_policy: wiz.merge_dup_doc,
        replace_all_formulas: wiz.replace_all_formulas,
        columns: wiz.merge_cols.clone(),
    })
}

fn start_merge_worker(
    wiz: &mut ExcelImportWizardState,
    doc: &Document,
    currency_sym: &str,
    is_en: bool,
    ctx: egui::Context,
) {
    let Some(spec) = build_single_merge_spec(wiz) else {
        return;
    };
    wiz.cancel_flag = Arc::new(AtomicBool::new(false));
    let cancel = wiz.cancel_flag.clone();
    let (tx, rx) = mpsc::channel();
    wiz.worker_rx = Some(rx);
    wiz.error = None;
    wiz.step = ExcelImportStep::Running;

    let path = wiz.file_path.clone();
    let doc_clone = doc.clone();
    let err_pol = wiz.error_policy;
    let curr = currency_sym.to_string();

    std::thread::spawn(move || {
        let last_emit =
            std::sync::Mutex::new(std::time::Instant::now() - std::time::Duration::from_secs(1));
        let res = build_merge_import_plan(
            &doc_clone,
            &path,
            &[spec],
            err_pol,
            &curr,
            is_en,
            &|done, total| {
                if should_emit_progress(&last_emit, done, total) {
                    let _ = tx.send(ExcelImportWorkerMsg::Progress(done, total));
                    ctx.request_repaint();
                }
            },
            &cancel,
        );
        let _ = tx.send(ExcelImportWorkerMsg::FinishedMerge(Box::new(res)));
        ctx.request_repaint();
    });
}

fn snapshot_wizard_profile(wiz: &ExcelImportWizardState, doc: &Document) -> ImportProfileConfig {
    let info = wiz.sources.get(wiz.selected_sheet_idx);
    let target_td = doc.schema.type_def(wiz.target_type);
    let target_block_name = target_td
        .map(|t| t.name.clone())
        .unwrap_or_else(|| wiz.root_block_name.clone());
    let mode = match wiz.mode {
        ExcelImportMode::NewFile => "novo",
        ExcelImportMode::NewSheet => "nova_aba",
        ExcelImportMode::AppendCurrent => "incrementar",
        ExcelImportMode::Merge => "mesclar",
    };
    let merge_key_cols: Vec<String> = wiz
        .merge_keys
        .iter()
        .filter_map(|mk| {
            wiz.merge_cols
                .iter()
                .find(|c| c.source_index == mk.source_index)
                .map(|c| c.source_name.clone())
        })
        .collect();
    let cols: Vec<ProfileColumnConfig> = match wiz.mode {
        ExcelImportMode::Merge => wiz
            .merge_cols
            .iter()
            .map(|c| {
                let tcol = match c.action {
                    AppendColumnAction::MapToExisting(fid) => target_td
                        .and_then(|td| td.field(fid))
                        .map(|f| f.name.clone()),
                    AppendColumnAction::CreateNewColumn => Some(c.target_name.clone()),
                    AppendColumnAction::Ignore => None,
                };
                ProfileColumnConfig {
                    source_name: c.source_name.clone(),
                    target_col_name: tcol,
                    include: c.include,
                    allow_update: c.allow_update,
                    create_if_missing: c.action == AppendColumnAction::CreateNewColumn,
                    col_type: "general".to_string(),
                    replace_formula: c.formula_policy == FormulaImportPolicy::ReplaceWithValue,
                }
            })
            .collect(),
        _ => wiz
            .append_mappings
            .iter()
            .map(|c| {
                let tcol = match c.action {
                    AppendColumnAction::MapToExisting(fid) => target_td
                        .and_then(|td| td.field(fid))
                        .map(|f| f.name.clone()),
                    AppendColumnAction::CreateNewColumn => Some(c.target_name.clone()),
                    AppendColumnAction::Ignore => None,
                };
                ProfileColumnConfig {
                    source_name: c.source_name.clone(),
                    target_col_name: tcol,
                    include: c.include,
                    allow_update: true,
                    create_if_missing: c.action == AppendColumnAction::CreateNewColumn,
                    col_type: "general".to_string(),
                    replace_formula: c.formula_policy == FormulaImportPolicy::ReplaceWithValue,
                }
            })
            .collect(),
    };
    ImportProfileConfig {
        version: 2,
        mode: mode.to_string(),
        target_sheet_uuid: None,
        target_sheet_name: None,
        sources: vec![ProfileSourceConfig {
            source_kind: info
                .map(|s| {
                    if s.source.kind == ExcelSourceKind::Table {
                        "table"
                    } else {
                        "sheet"
                    }
                })
                .unwrap_or("sheet")
                .to_string(),
            sheet_name: wiz.selected_sheet_name().to_string(),
            table_name: info.and_then(|s| s.source.table_name.clone()),
            target_block_name,
            has_header: wiz.has_header,
            header_row_1based: wiz.parsed_header_row(),
            parent_link_col_name: None,
            parent_key_col_name: None,
            merge_key_cols,
            merge_existing_policy: "overwrite_non_empty".to_string(),
            merge_new_policy: "create".to_string(),
            case_insensitive_keys: wiz.merge_case_insensitive,
            columns: cols,
        }],
        error_policy: wiz.error_policy,
        dirty_options: wiz.dirty_opts.clone(),
        replace_all_formulas: wiz.replace_all_formulas,
        delete_missing_requested: false,
    }
}

pub(crate) fn apply_profile_config_to_wizard(
    wiz: &mut ExcelImportWizardState,
    doc: &Document,
    profile_name: &str,
    cfg: &ImportProfileConfig,
    fallback_col: &str,
    ex: &ExcelStrings,
) {
    wiz.selected_profile_name = Some(profile_name.to_string());
    wiz.dirty_opts = cfg.dirty_options.clone();
    wiz.error_policy = cfg.error_policy;
    wiz.replace_all_formulas = cfg.replace_all_formulas;
    wiz.mode = match cfg.mode.as_str() {
        "merge" | "mesclar" => ExcelImportMode::Merge,
        "append" | "incrementar" => ExcelImportMode::AppendCurrent,
        "nova_aba" | "new_sheet" => ExcelImportMode::NewSheet,
        _ => ExcelImportMode::NewFile,
    };
    if let Some(psrc) = cfg.sources.first() {
        wiz.has_header = psrc.has_header;
        if let Some(hr) = psrc.header_row_1based {
            wiz.header_row_text = hr.to_string();
        }
        if let Some(idx) = wiz.sources.iter().position(|s| {
            if psrc.source_kind == "table" && s.source.kind == ExcelSourceKind::Table {
                s.source.table_name.as_deref() == psrc.table_name.as_deref()
            } else {
                s.source.sheet_name == psrc.sheet_name
            }
        }) {
            wiz.source_checked.fill(false);
            wiz.source_checked[idx] = true;
            wiz.selected_sheet_idx = idx;
        }
        if let Some(td) = doc
            .schema
            .types
            .values()
            .find(|t| t.name.eq_ignore_ascii_case(&psrc.target_block_name))
        {
            wiz.target_type = td.id;
        }
        load_origin_previews(wiz, doc, fallback_col, ex);
        if let Some(prev) = &wiz.preview {
            let refs: Vec<_> = wiz.sources.iter().map(|s| s.source.clone()).collect();
            wiz.reconcile_report = Some(reconcile_profile_with_sheet(
                doc,
                psrc,
                &prev.columns,
                &refs,
            ));
            wiz.merge_cols = build_merge_column_configs(doc, wiz.target_type, &prev.columns, None);
            // Colunas novas desconhecidas ficam desmarcadas até decisão do usuário (`I119`).
            for mc in &mut wiz.merge_cols {
                if let Some(pc) = psrc
                    .columns
                    .iter()
                    .find(|c| c.source_name.eq_ignore_ascii_case(&mc.source_name))
                {
                    mc.include = pc.include;
                    mc.allow_update = pc.allow_update;
                    if pc.replace_formula {
                        mc.formula_policy = FormulaImportPolicy::ReplaceWithValue;
                    }
                } else {
                    mc.include = false;
                }
            }
            wiz.merge_keys = psrc
                .merge_key_cols
                .iter()
                .filter_map(|knm| {
                    wiz.merge_cols
                        .iter()
                        .find(|mc| mc.source_name.eq_ignore_ascii_case(knm))
                        .map(|mc| MergeKeyColumn {
                            source_index: mc.source_index,
                            target_field: match mc.action {
                                AppendColumnAction::MapToExisting(fid) => Some(fid),
                                _ => None,
                            },
                        })
                })
                .collect();
            if wiz.merge_keys.is_empty() {
                wiz.merge_keys = suggest_merge_keys(doc, wiz.target_type, &prev.columns);
            }
            wiz.step = ExcelImportStep::Preview;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_spec(name: &str, role: MultiSourceRole) -> MultiSourceSpec {
        MultiSourceSpec {
            source: ExcelSourceRef::table(name, name),
            block_name: name.to_string(),
            has_header: true,
            header_row_1based: None,
            role,
            columns: Vec::new(),
            existing_target_type: None,
            append_columns: Vec::new(),
            link_source_col_idx: None,
            parent_key_col_idx: None,
            keep_unmatched_link_as_data: false,
            orphan_policy: OrphanPolicy::CreateEmptyParent,
        }
    }

    #[test]
    fn compute_multi_tree_order_handles_depth_and_cycles() {
        let specs = vec![
            mk_spec(
                "Item",
                MultiSourceRole::ChildOfImported {
                    parent_source_idx: 2,
                },
            ),
            mk_spec("Estrategia", MultiSourceRole::Root),
            mk_spec(
                "Plano",
                MultiSourceRole::ChildOfImported {
                    parent_source_idx: 1,
                },
            ),
            mk_spec(
                "Pacote",
                MultiSourceRole::ChildOfImported {
                    parent_source_idx: 1,
                },
            ),
            // Ciclo isolado sem raiz deve aparecer sem desaparecer nem entrar em loop infinito
            mk_spec(
                "CicloA",
                MultiSourceRole::ChildOfImported {
                    parent_source_idx: 5,
                },
            ),
            mk_spec(
                "CicloB",
                MultiSourceRole::ChildOfImported {
                    parent_source_idx: 4,
                },
            ),
        ];

        let order = compute_multi_tree_order(&specs);
        assert_eq!(order.len(), 6);
        assert_eq!(order[0], (1, 0, None));
        assert_eq!(order[1], (2, 1, Some(1)));
        assert_eq!(order[2], (0, 2, Some(2)));
        assert_eq!(order[3], (3, 1, Some(1)));
        assert_eq!(order[4].0, 4);
        assert_eq!(order[5].0, 5);
    }

    #[test]
    fn destructive_merge_aborts_when_mandatory_backup_fails() {
        let dir = std::env::temp_dir().join(format!("nestor_c07_wiz_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file_as_dir = dir.join("not_a_dir");
        std::fs::write(&file_as_dir, b"blocking").unwrap();

        let prefs = crate::prefs::UserPrefs {
            backup_dir: Some(file_as_dir.to_string_lossy().into_owned()),
            ..Default::default()
        };
        let mut app = EditorApp::new_with_prefs(
            Locale::PtBr,
            prefs,
            crate::prefs::AppSessionState::default(),
            None,
        );
        let root_tid = app.document.schema.root_type;
        let mut wiz =
            ExcelImportWizardState::new(dir.join("dummy.xlsx"), Vec::new(), root_tid, None);
        wiz.merge_missing_policy = MergeMissingPolicy::Delete;
        let ex = app.locale.strings().excel.clone();

        // Mandatory backup failure aborts destructive merge cleanly with visible error.
        assert!(!prepare_import_backup(&mut wiz, &mut app, &ex, true));
        assert!(wiz.error.is_some());
        assert!(wiz.pending_backup_path.is_none());

        // Optional backup failure emits warning and allows continuing.
        assert!(prepare_import_backup(&mut wiz, &mut app, &ex, false));
        assert!(!wiz.warnings.is_empty());
        assert!(!app.status_message.is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn merge_preview_caches_error_without_retrying_and_loads_in_background_d05() {
        let app = EditorApp::new_with_prefs(
            Locale::PtBr,
            crate::prefs::UserPrefs::default(),
            crate::prefs::AppSessionState::default(),
            None,
        );
        let root_tid = app.document.schema.root_type;
        let dummy_source = ExcelSourceInfo {
            source: ExcelSourceRef {
                kind: nestor_import_export::ExcelSourceKind::Sheet,
                sheet_name: "Plan1".to_string(),
                table_name: None,
                display_name: "Plan1".to_string(),
            },
            used_rows: 1,
            used_cols: 1,
            first_row_1based: 1,
            first_col_1based: 1,
        };
        let mut wiz = ExcelImportWizardState::new(
            PathBuf::from("/tmp/nao_existe_d05_test.xlsx"),
            vec![dummy_source],
            root_tid,
            None,
        );
        wiz.mode = ExcelImportMode::Merge;
        wiz.step = ExcelImportStep::Preview;

        let ctx = egui::Context::default();
        start_merge_preview_worker(&mut wiz, &app.document, "R$", false, "Fonte inválida", &ctx);
        assert!(wiz.merge_preview_loading);

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while wiz.merge_preview_loading && std::time::Instant::now() < deadline {
            poll_merge_preview(&mut wiz);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }

        assert!(!wiz.merge_preview_loading);
        assert!(
            matches!(wiz.merge_preview_cache, Some(Err(_))),
            "falha de prévia deve ficar cacheada em Some(Err(_)) em vez de None"
        );
        wiz.clear_merge_preview();
        assert!(wiz.merge_preview_cache.is_none());
        assert!(!wiz.merge_preview_loading);
    }
}
