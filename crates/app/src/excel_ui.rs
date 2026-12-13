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
    import_excel_multi_new_document, import_excel_new_document, import_profile_json,
    inspect_target_field_formula_kind, load_multi_source_previews_and_index,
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
    MergeSourceSpec, MultiAppendOutcome, MultiSourceLinkIndex, MultiSourceRole, MultiSourceSpec,
    OrphanPolicy, ParentKeyFallback, ProfileColumnConfig, ProfileReconcileReport,
    ProfileSourceConfig,
};
use nestor_view::ViewState;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ExcelImportMode {
    NewFile,
    AppendCurrent,
    Merge,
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

                app.release_current_lock();
                app.document = rep.document;
                app.history.clear();
                app.view = ViewState::new();
                app.current_path = None;
                app.sync_warning = None;
                app.rebuild_view_and_layout();
                app.select_first_cell();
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
                        footer_back_label,
                        footer_cancel_label,
                        footer_primary_label,
                        &ex.next,
                        footer_primary_enabled,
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
                        draw_mode_segmented_control(ui, &mut wiz.mode, ex, &wt, pal);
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
                                let cnt = if wiz.mode == ExcelImportMode::NewFile {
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
                (true, ExcelImportMode::NewFile) => {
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
                (false, ExcelImportMode::NewFile) => {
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
                    ExcelImportMode::NewFile => true,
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
                        None,
                        footer_cancel_label,
                        footer_primary_label,
                        &ex.next,
                        footer_primary_enabled,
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
                                                            pal,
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

#[derive(Copy, Clone, Debug)]
struct WizardTheme {
    canvas_bg: egui::Color32,
    surface_bg: egui::Color32,
    border: egui::Color32,
    input_border: egui::Color32,
    subtle_pill_bg: egui::Color32,
    mono_fg: egui::Color32,
    seg_track_bg: egui::Color32,
    accent: egui::Color32,
    accent_halo: egui::Color32,
    root_pill_bg: egui::Color32,
    root_pill_fg: egui::Color32,
    ok_pill_bg: egui::Color32,
    ok_icon: egui::Color32,
    ok_fg: egui::Color32,
    warn_pill_bg: egui::Color32,
    warn_icon: egui::Color32,
    warn_fg: egui::Color32,
    warn_bar: egui::Color32,
    info_bg: egui::Color32,
    info_border: egui::Color32,
    info_icon: egui::Color32,
    info_fg: egui::Color32,
    tree_line: egui::Color32,
    bar_track: egui::Color32,
    step_line_pending: egui::Color32,
    step_circle_border: egui::Color32,
    text_primary: egui::Color32,
    text_muted: egui::Color32,
    text_prefix: egui::Color32,
}

impl WizardTheme {
    fn from_palette(pal: &Palette) -> Self {
        if pal.dark_mode {
            Self {
                canvas_bg: egui::Color32::from_rgb(24, 27, 26),
                surface_bg: egui::Color32::from_rgb(34, 38, 37),
                border: egui::Color32::from_rgb(58, 66, 62),
                input_border: egui::Color32::from_rgb(72, 82, 77),
                subtle_pill_bg: egui::Color32::from_rgb(44, 51, 48),
                mono_fg: egui::Color32::from_rgb(186, 214, 198),
                seg_track_bg: egui::Color32::from_rgb(42, 48, 45),
                accent: egui::Color32::from_rgb(46, 160, 96),
                accent_halo: egui::Color32::from_rgb(32, 68, 49),
                root_pill_bg: egui::Color32::from_rgb(31, 66, 47),
                root_pill_fg: egui::Color32::from_rgb(138, 224, 174),
                ok_pill_bg: egui::Color32::from_rgb(29, 64, 46),
                ok_icon: egui::Color32::from_rgb(46, 168, 106),
                ok_fg: egui::Color32::from_rgb(138, 224, 174),
                warn_pill_bg: egui::Color32::from_rgb(66, 51, 24),
                warn_icon: egui::Color32::from_rgb(228, 162, 46),
                warn_fg: egui::Color32::from_rgb(248, 206, 118),
                warn_bar: egui::Color32::from_rgb(228, 162, 46),
                info_bg: egui::Color32::from_rgb(28, 44, 62),
                info_border: egui::Color32::from_rgb(56, 88, 122),
                info_icon: egui::Color32::from_rgb(84, 158, 224),
                info_fg: egui::Color32::from_rgb(178, 214, 246),
                tree_line: egui::Color32::from_rgb(78, 96, 86),
                bar_track: egui::Color32::from_rgb(48, 55, 52),
                step_line_pending: egui::Color32::from_rgb(64, 72, 68),
                step_circle_border: egui::Color32::from_rgb(84, 94, 89),
                text_primary: pal.text_primary,
                text_muted: pal.text_muted,
                text_prefix: egui::Color32::from_rgb(136, 148, 141),
            }
        } else {
            Self {
                canvas_bg: egui::Color32::from_rgb(243, 246, 244),
                surface_bg: egui::Color32::WHITE,
                border: egui::Color32::from_rgb(221, 228, 224),
                input_border: egui::Color32::from_rgb(201, 212, 206),
                subtle_pill_bg: egui::Color32::from_rgb(233, 239, 236),
                mono_fg: egui::Color32::from_rgb(47, 67, 57),
                seg_track_bg: egui::Color32::from_rgb(227, 234, 230),
                accent: egui::Color32::from_rgb(27, 106, 72),
                accent_halo: egui::Color32::from_rgb(214, 236, 223),
                root_pill_bg: egui::Color32::from_rgb(217, 238, 225),
                root_pill_fg: egui::Color32::from_rgb(23, 87, 59),
                ok_pill_bg: egui::Color32::from_rgb(225, 244, 233),
                ok_icon: egui::Color32::from_rgb(30, 138, 90),
                ok_fg: egui::Color32::from_rgb(23, 101, 63),
                warn_pill_bg: egui::Color32::from_rgb(253, 240, 211),
                warn_icon: egui::Color32::from_rgb(217, 146, 26),
                warn_fg: egui::Color32::from_rgb(138, 90, 0),
                warn_bar: egui::Color32::from_rgb(224, 160, 43),
                info_bg: egui::Color32::from_rgb(234, 243, 251),
                info_border: egui::Color32::from_rgb(188, 214, 236),
                info_icon: egui::Color32::from_rgb(47, 120, 183),
                info_fg: egui::Color32::from_rgb(36, 75, 107),
                tree_line: egui::Color32::from_rgb(179, 196, 187),
                bar_track: egui::Color32::from_rgb(230, 236, 233),
                step_line_pending: egui::Color32::from_rgb(211, 221, 216),
                step_circle_border: egui::Color32::from_rgb(195, 207, 201),
                text_primary: egui::Color32::from_rgb(31, 42, 36),
                text_muted: egui::Color32::from_rgb(107, 122, 114),
                text_prefix: egui::Color32::from_rgb(123, 138, 130),
            }
        }
    }
}

fn draw_full_width_hline(ui: &mut egui::Ui, color: egui::Color32) {
    let w = ui.available_width().max(1.0);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(w, 1.0), egui::Sense::hover());
    ui.painter()
        .rect_filled(rect, egui::CornerRadius::ZERO, color);
}

fn draw_wizard_card(ui: &mut egui::Ui, wt: &WizardTheme, add_contents: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new()
        .fill(wt.surface_bg)
        .stroke(egui::Stroke::new(1.0_f32, wt.border))
        .corner_radius(egui::CornerRadius::same(12))
        .inner_margin(egui::Margin::same(16))
        .show(ui, |ui| {
            ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.set_width(ui.available_width().max(200.0));
                ui.spacing_mut().item_spacing.y = 8.0;
                add_contents(ui);
            });
        });
}

fn draw_section_label(ui: &mut egui::Ui, text: &str, wt: &WizardTheme) {
    ui.label(
        egui::RichText::new(text.trim_end_matches(':').to_uppercase())
            .size(10.5)
            .color(wt.text_muted)
            .strong(),
    );
}

fn draw_count_pill(
    ui: &mut egui::Ui,
    text: &str,
    is_accent: bool,
    wt: &WizardTheme,
    pal: &Palette,
) {
    let (bg, fg) = if is_accent {
        (wt.root_pill_bg, wt.root_pill_fg)
    } else {
        (wt.subtle_pill_bg, wt.text_muted)
    };
    egui::Frame::new()
        .fill(bg)
        .corner_radius(egui::CornerRadius::same(12))
        .inner_margin(egui::Margin::symmetric(10, 4))
        .show(ui, |ui| {
            ui.label(
                egui::RichText::new(text)
                    .size(pal.fonts.small)
                    .color(fg)
                    .strong(),
            );
        });
}

fn wiz_small_action_button(ui: &mut egui::Ui, label: &str, wt: &WizardTheme) -> egui::Response {
    let btn = egui::Button::new(egui::RichText::new(label).color(wt.text_primary))
        .fill(wt.surface_bg)
        .stroke(egui::Stroke::new(1.0_f32, wt.input_border))
        .corner_radius(egui::CornerRadius::same(7))
        .min_size(egui::vec2(72.0, 28.0));
    let resp = ui.add(btn);
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

fn wiz_segmented_tabs(
    ui: &mut egui::Ui,
    id_salt: impl std::hash::Hash,
    items: &[&str],
    active: &mut usize,
    wt: &WizardTheme,
    pal: &Palette,
) {
    if items.is_empty() {
        return;
    }
    let galleys: Vec<Arc<egui::Galley>> = items
        .iter()
        .map(|lbl| {
            ui.fonts(|f| {
                f.layout_no_wrap(
                    (*lbl).to_string(),
                    egui::FontId::proportional(pal.fonts.body),
                    wt.text_muted,
                )
            })
        })
        .collect();
    let seg_widths: Vec<f32> = galleys
        .iter()
        .map(|g| (g.size().x + 40.0).max(96.0))
        .collect();
    let pad = 4.0_f32;
    let total_needed: f32 = seg_widths.iter().sum::<f32>() + pad * 2.0;
    let avail = ui.available_width().max(220.0);
    let track_w = total_needed.max(avail.min(total_needed));
    let (track_rect, _) = ui.allocate_exact_size(egui::vec2(track_w, 36.0), egui::Sense::hover());
    ui.painter()
        .rect_filled(track_rect, egui::CornerRadius::same(9), wt.seg_track_bg);

    let base_id = ui.make_persistent_id(id_salt);
    let mut cur_x = track_rect.left() + pad;
    for (idx, (lbl, seg_w)) in items.iter().zip(seg_widths.iter()).enumerate() {
        let seg_rect = egui::Rect::from_min_size(
            egui::pos2(cur_x, track_rect.top() + pad),
            egui::vec2(*seg_w, track_rect.height() - pad * 2.0),
        );
        let resp = ui.interact(seg_rect, base_id.with(idx), egui::Sense::click());
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if resp.clicked() {
            *active = idx;
        }
        if *active == idx {
            ui.painter().rect(
                seg_rect,
                egui::CornerRadius::same(7),
                wt.surface_bg,
                egui::Stroke::new(1.0_f32, wt.border),
                egui::StrokeKind::Inside,
            );
            let dot_x = seg_rect.left() + 14.0;
            ui.painter()
                .circle_filled(egui::pos2(dot_x, seg_rect.center().y), 4.0, wt.accent);
            let tx = dot_x + 10.0;
            let clip = egui::Rect::from_min_max(
                egui::pos2(tx, seg_rect.top()),
                egui::pos2(seg_rect.right() - 8.0, seg_rect.bottom()),
            );
            ui.painter().with_clip_rect(clip).text(
                egui::pos2(tx, seg_rect.center().y),
                egui::Align2::LEFT_CENTER,
                *lbl,
                egui::FontId::proportional(pal.fonts.body),
                wt.accent,
            );
        } else {
            if resp.hovered() {
                ui.painter().rect_filled(
                    seg_rect,
                    egui::CornerRadius::same(7),
                    egui::Color32::from_rgba_unmultiplied(255, 255, 255, 16),
                );
            }
            ui.painter()
                .with_clip_rect(seg_rect.shrink2(egui::vec2(6.0, 0.0)))
                .text(
                    seg_rect.center(),
                    egui::Align2::CENTER_CENTER,
                    *lbl,
                    egui::FontId::proportional(pal.fonts.body),
                    wt.text_muted,
                );
        }
        cur_x += *seg_w;
    }
}

fn wiz_checkbox_pill(
    ui: &mut egui::Ui,
    checked: &mut bool,
    label: &str,
    wt: &WizardTheme,
    pal: &Palette,
) -> egui::Response {
    let (bg, border, fg) = if *checked {
        (wt.root_pill_bg, wt.accent, wt.root_pill_fg)
    } else {
        (wt.surface_bg, wt.input_border, wt.text_primary)
    };
    let fr = egui::Frame::new()
        .fill(bg)
        .stroke(egui::Stroke::new(1.0_f32, border))
        .corner_radius(egui::CornerRadius::same(8))
        .inner_margin(egui::Margin::symmetric(10, 5))
        .show(ui, |ui| {
            ui.checkbox(
                checked,
                egui::RichText::new(label).size(pal.fonts.body).color(fg),
            )
        });
    fr.inner
}

fn wiz_styled_text_input(
    ui: &mut egui::Ui,
    id_salt: impl std::hash::Hash,
    value: &mut String,
    width: f32,
    wt: &WizardTheme,
) -> egui::Response {
    let id = ui.make_persistent_id(id_salt);
    let is_focused = ui.memory(|m| m.has_focus(id));
    let border = if is_focused {
        wt.accent
    } else {
        wt.input_border
    };
    egui::Frame::new()
        .fill(wt.surface_bg)
        .stroke(egui::Stroke::new(1.0_f32, border))
        .corner_radius(egui::CornerRadius::same(8))
        .inner_margin(egui::Margin::symmetric(10, 5))
        .show(ui, |ui| {
            ui.set_height(20.0);
            ui.add(
                egui::TextEdit::singleline(value)
                    .id(id)
                    .frame(false)
                    .desired_width((width - 20.0).max(60.0)),
            )
        })
        .inner
}

fn draw_progress_bar_styled(
    ui: &mut egui::Ui,
    frac: f32,
    label_left: &str,
    wt: &WizardTheme,
    pal: &Palette,
) {
    let pct = (frac.clamp(0.0, 1.0) * 100.0).round() as usize;
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new(label_left)
                .color(wt.text_primary)
                .strong(),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            draw_count_pill(ui, &format!("{pct}%"), true, wt, pal);
        });
    });
    ui.add_space(6.0);
    let track_w = ui.available_width().max(160.0);
    let (bar_rect, _) = ui.allocate_exact_size(egui::vec2(track_w, 8.0), egui::Sense::hover());
    ui.painter()
        .rect_filled(bar_rect, egui::CornerRadius::same(4), wt.bar_track);
    if frac > 0.0 {
        let fill_w = (track_w * frac.clamp(0.0, 1.0)).max(8.0);
        let fill_rect = egui::Rect::from_min_size(bar_rect.min, egui::vec2(fill_w, 8.0));
        ui.painter()
            .rect_filled(fill_rect, egui::CornerRadius::same(4), wt.ok_icon);
    }
}

fn draw_file_badge(ui: &mut egui::Ui, path: &Path, wt: &WizardTheme, pal: &Palette) {
    let full_path = path.display().to_string();
    let w = ui.available_width().max(160.0);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 32.0), egui::Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, egui::CornerRadius::same(8), wt.subtle_pill_bg);

    // Ícone vetorial de documento
    let ix = rect.left() + 14.0;
    let iy = rect.center().y - 8.0;
    let stroke = egui::Stroke::new(1.6_f32, wt.accent);
    p.line_segment([egui::pos2(ix, iy), egui::pos2(ix + 7.0, iy)], stroke);
    p.line_segment(
        [egui::pos2(ix + 7.0, iy), egui::pos2(ix + 11.0, iy + 4.0)],
        stroke,
    );
    p.line_segment(
        [
            egui::pos2(ix + 11.0, iy + 4.0),
            egui::pos2(ix + 11.0, iy + 15.0),
        ],
        stroke,
    );
    p.line_segment(
        [egui::pos2(ix + 11.0, iy + 15.0), egui::pos2(ix, iy + 15.0)],
        stroke,
    );
    p.line_segment([egui::pos2(ix, iy + 15.0), egui::pos2(ix, iy)], stroke);

    let text_left = rect.left() + 36.0;
    let max_text_w = (rect.right() - text_left - 12.0).max(40.0);
    let clip = egui::Rect::from_min_max(
        egui::pos2(text_left, rect.top()),
        egui::pos2(text_left + max_text_w, rect.bottom()),
    );
    p.with_clip_rect(clip).text(
        egui::pos2(text_left, rect.center().y),
        egui::Align2::LEFT_CENTER,
        &full_path,
        egui::FontId::proportional(pal.fonts.body),
        wt.text_primary,
    );
    resp.on_hover_text(full_path);
}

fn draw_step_strip(
    ui: &mut egui::Ui,
    steps: &[&str],
    active_idx: usize,
    wt: &WizardTheme,
    pal: &Palette,
) {
    let clean_labels: Vec<&str> = steps
        .iter()
        .map(|s| s.split_once(". ").map_or(*s, |(_, rest)| rest))
        .collect();
    let label_galleys: Vec<Arc<egui::Galley>> = clean_labels
        .iter()
        .enumerate()
        .map(|(i, lbl)| {
            let color = if i == active_idx {
                wt.accent
            } else {
                wt.text_muted
            };
            ui.fonts(|f| {
                f.layout_no_wrap(
                    (*lbl).to_string(),
                    egui::FontId::proportional(pal.fonts.body),
                    color,
                )
            })
        })
        .collect();

    let n = clean_labels.len();
    let circle_d = 26.0;
    let gap_circle_label = 8.0;
    let total_items_w: f32 = label_galleys
        .iter()
        .map(|g| circle_d + gap_circle_label + g.size().x)
        .sum();
    let avail_w = ui.available_width().max(260.0);
    let connectors = n.saturating_sub(1).max(1) as f32;
    let raw_gap = (avail_w - total_items_w) / connectors;
    let (line_pad, line_w) = if raw_gap >= 28.0 {
        (10.0_f32, (raw_gap - 20.0).max(8.0))
    } else {
        let pad = (raw_gap * 0.25).max(2.0);
        (pad, (raw_gap - pad * 2.0).max(0.0))
    };

    let (row_rect, _) = ui.allocate_exact_size(egui::vec2(avail_w, 28.0), egui::Sense::hover());
    let p = ui.painter().with_clip_rect(row_rect);
    let cy = row_rect.center().y;
    let mut x = row_rect.left();

    for (i, gal) in label_galleys.iter().enumerate() {
        let cx = x + 13.0;
        if i < active_idx {
            p.circle_filled(egui::pos2(cx, cy), 11.0, wt.accent);
            let check = [
                egui::pos2(cx - 4.5, cy),
                egui::pos2(cx - 1.0, cy + 3.5),
                egui::pos2(cx + 5.0, cy - 3.5),
            ];
            p.line_segment(
                [check[0], check[1]],
                egui::Stroke::new(2.0_f32, egui::Color32::WHITE),
            );
            p.line_segment(
                [check[1], check[2]],
                egui::Stroke::new(2.0_f32, egui::Color32::WHITE),
            );
        } else if i == active_idx {
            p.circle_filled(egui::pos2(cx, cy), 13.0, wt.accent_halo);
            p.circle_filled(egui::pos2(cx, cy), 11.0, wt.accent);
            p.text(
                egui::pos2(cx, cy),
                egui::Align2::CENTER_CENTER,
                (i + 1).to_string(),
                egui::FontId::proportional(pal.fonts.small),
                egui::Color32::WHITE,
            );
        } else {
            p.circle_filled(egui::pos2(cx, cy), 10.5, wt.surface_bg);
            p.circle_stroke(
                egui::pos2(cx, cy),
                10.5,
                egui::Stroke::new(1.5_f32, wt.step_circle_border),
            );
            p.text(
                egui::pos2(cx, cy),
                egui::Align2::CENTER_CENTER,
                (i + 1).to_string(),
                egui::FontId::proportional(pal.fonts.small),
                wt.text_muted,
            );
        }

        let lbl_x = x + circle_d + gap_circle_label;
        let lbl_y = cy - gal.size().y * 0.5;
        let lbl_color = if i == active_idx {
            wt.accent
        } else {
            wt.text_muted
        };
        p.galley(egui::pos2(lbl_x, lbl_y), Arc::clone(gal), lbl_color);
        if i == active_idx {
            p.galley(egui::pos2(lbl_x + 0.35, lbl_y), Arc::clone(gal), lbl_color);
        }
        x = lbl_x + gal.size().x;

        if i + 1 < n {
            let line_x0 = (x + line_pad).min(row_rect.right());
            let line_x1 = (line_x0 + line_w).min(row_rect.right());
            if line_x1 > line_x0 + 2.0 {
                let lcol = if i < active_idx {
                    wt.accent
                } else {
                    wt.step_line_pending
                };
                p.line_segment(
                    [egui::pos2(line_x0, cy), egui::pos2(line_x1, cy)],
                    egui::Stroke::new(2.0_f32, lcol),
                );
            }
            x = line_x1 + line_pad;
        }
    }
}

fn draw_mode_segmented_control(
    ui: &mut egui::Ui,
    mode: &mut ExcelImportMode,
    ex: &ExcelStrings,
    wt: &WizardTheme,
    pal: &Palette,
) {
    let options = [
        (ExcelImportMode::NewFile, ex.mode_new_file.as_str()),
        (ExcelImportMode::AppendCurrent, ex.mode_append.as_str()),
        (ExcelImportMode::Merge, ex.mode_merge.as_str()),
    ];
    let galleys: Vec<Arc<egui::Galley>> = options
        .iter()
        .map(|(_, lbl)| {
            ui.fonts(|f| {
                f.layout_no_wrap(
                    (*lbl).to_string(),
                    egui::FontId::proportional(pal.fonts.body),
                    wt.text_muted,
                )
            })
        })
        .collect();
    let seg_widths: Vec<f32> = galleys
        .iter()
        .map(|g| (g.size().x + 48.0).max(140.0))
        .collect();
    let pad = 4.0_f32;
    let total_needed: f32 = seg_widths.iter().sum::<f32>() + pad * 2.0;
    let avail = ui.available_width().max(320.0);
    let track_w = total_needed.min(avail);
    let scale = if total_needed > avail {
        (avail - pad * 2.0) / (total_needed - pad * 2.0)
    } else {
        1.0
    };

    let (track_rect, _) = ui.allocate_exact_size(egui::vec2(track_w, 40.0), egui::Sense::hover());
    ui.painter()
        .rect_filled(track_rect, egui::CornerRadius::same(10), wt.seg_track_bg);

    let mut cur_x = track_rect.left() + pad;
    for (idx, ((opt_mode, lbl), raw_w)) in options.iter().zip(seg_widths.iter()).enumerate() {
        let w = *raw_w * scale;
        let seg_rect = egui::Rect::from_min_size(
            egui::pos2(cur_x, track_rect.top() + pad),
            egui::vec2(w, track_rect.height() - pad * 2.0),
        );
        let id = ui.make_persistent_id(("xl_mode_seg", idx));
        let resp = ui.interact(seg_rect, id, egui::Sense::click());
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if resp.clicked() {
            *mode = *opt_mode;
        }
        let active = *mode == *opt_mode;
        if active {
            ui.painter().rect(
                seg_rect,
                egui::CornerRadius::same(8),
                wt.surface_bg,
                egui::Stroke::new(1.0_f32, wt.border),
                egui::StrokeKind::Inside,
            );
            let dot_x = seg_rect.left() + 18.0;
            ui.painter()
                .circle_filled(egui::pos2(dot_x, seg_rect.center().y), 4.5, wt.accent);
            let tx = dot_x + 12.0;
            let clip = egui::Rect::from_min_max(
                egui::pos2(tx, seg_rect.top()),
                egui::pos2(seg_rect.right() - 8.0, seg_rect.bottom()),
            );
            ui.painter().with_clip_rect(clip).text(
                egui::pos2(tx, seg_rect.center().y),
                egui::Align2::LEFT_CENTER,
                *lbl,
                egui::FontId::proportional(pal.fonts.body),
                wt.accent,
            );
        } else {
            if resp.hovered() {
                ui.painter().rect_filled(
                    seg_rect,
                    egui::CornerRadius::same(8),
                    egui::Color32::from_rgba_unmultiplied(255, 255, 255, 18),
                );
            }
            ui.painter()
                .with_clip_rect(seg_rect.shrink2(egui::vec2(8.0, 0.0)))
                .text(
                    seg_rect.center(),
                    egui::Align2::CENTER_CENTER,
                    *lbl,
                    egui::FontId::proportional(pal.fonts.body),
                    wt.text_muted,
                );
        }
        cur_x += w;
    }
}

fn draw_info_banner(
    ui: &mut egui::Ui,
    text: &str,
    is_warning: bool,
    wt: &WizardTheme,
    pal: &Palette,
) {
    let (bg, border, icon_col, fg) = if is_warning {
        (wt.warn_pill_bg, wt.warn_icon, wt.warn_icon, wt.warn_fg)
    } else {
        (wt.info_bg, wt.info_border, wt.info_icon, wt.info_fg)
    };
    egui::Frame::new()
        .fill(bg)
        .stroke(egui::Stroke::new(1.0_f32, border))
        .corner_radius(egui::CornerRadius::same(9))
        .inner_margin(egui::Margin::symmetric(14, 9))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let (icon_rect, _) =
                    ui.allocate_exact_size(egui::vec2(18.0, 18.0), egui::Sense::hover());
                let c = icon_rect.center();
                ui.painter().circle_filled(c, 8.0, icon_col);
                if is_warning {
                    ui.painter().rect_filled(
                        egui::Rect::from_center_size(
                            egui::pos2(c.x, c.y - 2.0),
                            egui::vec2(2.0, 6.0),
                        ),
                        egui::CornerRadius::ZERO,
                        egui::Color32::WHITE,
                    );
                    ui.painter().circle_filled(
                        egui::pos2(c.x, c.y + 3.8),
                        1.2,
                        egui::Color32::WHITE,
                    );
                } else {
                    ui.painter().circle_filled(
                        egui::pos2(c.x, c.y - 3.6),
                        1.2,
                        egui::Color32::WHITE,
                    );
                    ui.painter().rect_filled(
                        egui::Rect::from_center_size(
                            egui::pos2(c.x, c.y + 1.5),
                            egui::vec2(2.0, 5.5),
                        ),
                        egui::CornerRadius::ZERO,
                        egui::Color32::WHITE,
                    );
                }
                ui.add_space(4.0);
                ui.add(
                    egui::Label::new(egui::RichText::new(text).size(pal.fonts.body).color(fg))
                        .wrap(),
                );
            });
        });
}

fn compute_multi_tree_order(specs: &[MultiSourceSpec]) -> Vec<(usize, usize, Option<usize>)> {
    fn visit(
        idx: usize,
        depth: usize,
        parent: Option<usize>,
        specs: &[MultiSourceSpec],
        visited: &mut [bool],
        out: &mut Vec<(usize, usize, Option<usize>)>,
    ) {
        if visited[idx] {
            return;
        }
        visited[idx] = true;
        out.push((idx, depth, parent));
        for (ci, child) in specs.iter().enumerate() {
            if matches!(
                child.role,
                MultiSourceRole::ChildOfImported { parent_source_idx } if parent_source_idx == idx
            ) {
                visit(ci, depth + 1, Some(idx), specs, visited, out);
            }
        }
    }

    let n = specs.len();
    let mut visited = vec![false; n];
    let mut out = Vec::with_capacity(n);
    for (i, sp) in specs.iter().enumerate() {
        if matches!(sp.role, MultiSourceRole::Root) {
            visit(i, 0, None, specs, &mut visited, &mut out);
        }
    }
    for i in 0..n {
        if !visited[i] {
            visit(i, 0, None, specs, &mut visited, &mut out);
        }
    }
    out
}

struct RenderedTreeNode {
    spec_idx: usize,
    parent_spec_idx: Option<usize>,
    card_rect: egui::Rect,
    header_y: f32,
}

fn paint_tree_connectors(
    painter: &egui::Painter,
    nodes: &[RenderedTreeNode],
    color: egui::Color32,
) {
    let stroke = egui::Stroke::new(2.0_f32, color);
    for parent in nodes {
        let children: Vec<&RenderedTreeNode> = nodes
            .iter()
            .filter(|n| n.parent_spec_idx == Some(parent.spec_idx))
            .collect();
        if children.is_empty() {
            continue;
        }
        let stem_x = parent.card_rect.left() + 20.0;
        let top_y = parent.card_rect.bottom();
        let bottom_y = children.iter().map(|c| c.header_y).fold(top_y, f32::max);
        if bottom_y > top_y {
            painter.line_segment(
                [egui::pos2(stem_x, top_y), egui::pos2(stem_x, bottom_y)],
                stroke,
            );
        }
        for child in children {
            let end_x = child.card_rect.left();
            if end_x > stem_x {
                painter.line_segment(
                    [
                        egui::pos2(stem_x, child.header_y),
                        egui::pos2(end_x, child.header_y),
                    ],
                    stroke,
                );
            }
        }
    }
}

fn draw_source_mono_badge(ui: &mut egui::Ui, text: &str, wt: &WizardTheme, pal: &Palette) {
    egui::Frame::new()
        .fill(wt.subtle_pill_bg)
        .corner_radius(egui::CornerRadius::same(7))
        .inner_margin(egui::Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.label(
                egui::RichText::new(text)
                    .font(pal.fonts.mono_font())
                    .color(wt.mono_fg)
                    .strong(),
            );
        });
}

fn wiz_inline_prefixed_text_edit(
    ui: &mut egui::Ui,
    id_salt: impl std::hash::Hash,
    prefix: &str,
    value: &mut String,
    width: f32,
    wt: &WizardTheme,
    pal: &Palette,
) {
    let focused_id = ui.make_persistent_id(id_salt);
    let is_focused = ui.memory(|m| m.has_focus(focused_id));
    let border_col = if is_focused {
        wt.accent
    } else {
        wt.input_border
    };
    egui::Frame::new()
        .fill(wt.surface_bg)
        .stroke(egui::Stroke::new(1.0_f32, border_col))
        .corner_radius(egui::CornerRadius::same(8))
        .inner_margin(egui::Margin::symmetric(10, 5))
        .show(ui, |ui| {
            ui.set_height(20.0);
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new(prefix)
                        .size(pal.fonts.small)
                        .color(wt.text_prefix),
                );
                let text_w = (width - 68.0).max(80.0);
                ui.add(
                    egui::TextEdit::singleline(value)
                        .id(focused_id)
                        .frame(false)
                        .desired_width(text_w),
                );
            });
        });
}

#[allow(clippy::too_many_arguments)]
fn wiz_dropdown(
    ui: &mut egui::Ui,
    id_salt: impl std::hash::Hash,
    prefix: Option<&str>,
    selected_text: &str,
    width: f32,
    wt: &WizardTheme,
    pal: &Palette,
    add_items: impl FnOnce(&mut egui::Ui),
) {
    let btn_id = ui.make_persistent_id(id_salt);
    let popup_id = btn_id.with("popup");
    let open = ui.memory(|m| m.is_popup_open(popup_id));
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, 30.0), egui::Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if resp.clicked() {
        ui.memory_mut(|m| m.toggle_popup(popup_id));
    }
    let border = if open || resp.hovered() {
        wt.accent
    } else {
        wt.input_border
    };
    let p = ui.painter();
    p.rect(
        rect,
        egui::CornerRadius::same(8),
        wt.surface_bg,
        egui::Stroke::new(1.0_f32, border),
        egui::StrokeKind::Inside,
    );

    let mut text_x = rect.left() + 12.0;
    if let Some(pre) = prefix {
        let gal = ui.fonts(|f| {
            f.layout_no_wrap(
                pre.to_string(),
                egui::FontId::proportional(pal.fonts.small),
                wt.text_prefix,
            )
        });
        let pw = gal.size().x;
        p.galley(
            egui::pos2(text_x, rect.center().y - gal.size().y * 0.5),
            gal,
            wt.text_prefix,
        );
        text_x += pw + 8.0;
    }

    let chev_x = rect.right() - 16.0;
    let cy = rect.center().y;
    let chev_stroke = egui::Stroke::new(1.7_f32, wt.text_muted);
    p.line_segment(
        [
            egui::pos2(chev_x - 4.5, cy - 2.0),
            egui::pos2(chev_x, cy + 2.5),
        ],
        chev_stroke,
    );
    p.line_segment(
        [
            egui::pos2(chev_x, cy + 2.5),
            egui::pos2(chev_x + 4.5, cy - 2.0),
        ],
        chev_stroke,
    );

    let max_val_w = (chev_x - 10.0 - text_x).max(20.0);
    let clip = egui::Rect::from_min_max(
        egui::pos2(text_x, rect.top()),
        egui::pos2(text_x + max_val_w, rect.bottom()),
    );
    p.with_clip_rect(clip).text(
        egui::pos2(text_x, cy),
        egui::Align2::LEFT_CENTER,
        selected_text,
        egui::FontId::proportional(pal.fonts.body),
        wt.text_primary,
    );

    egui::popup_below_widget(
        ui,
        popup_id,
        &resp,
        egui::PopupCloseBehavior::CloseOnClickOutside,
        |ui| {
            ui.set_min_width(width.max(160.0));
            egui::ScrollArea::vertical()
                .max_height(240.0)
                .show(ui, |ui| {
                    add_items(ui);
                });
        },
    );
}

fn draw_root_pill_selector(
    ui: &mut egui::Ui,
    id_salt: impl std::hash::Hash,
    label: &str,
    can_switch_to_child: bool,
    wt: &WizardTheme,
    pal: &Palette,
    add_items: impl FnOnce(&mut egui::Ui),
) {
    let gal = ui.fonts(|f| {
        f.layout_no_wrap(
            label.to_string(),
            egui::FontId::proportional(pal.fonts.body),
            wt.root_pill_fg,
        )
    });
    let w = (gal.size().x + 44.0).clamp(150.0, 240.0);
    let sense = if can_switch_to_child {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 30.0), sense);
    if can_switch_to_child && resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let p = ui.painter();
    p.rect_filled(rect, egui::CornerRadius::same(15), wt.root_pill_bg);
    if can_switch_to_child && resp.hovered() {
        p.rect_stroke(
            rect,
            egui::CornerRadius::same(15),
            egui::Stroke::new(1.0_f32, wt.accent),
            egui::StrokeKind::Inside,
        );
    }
    p.text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        label,
        egui::FontId::proportional(pal.fonts.body),
        wt.root_pill_fg,
    );

    if can_switch_to_child {
        let popup_id = ui.make_persistent_id(id_salt);
        if resp.clicked() {
            ui.memory_mut(|m| m.toggle_popup(popup_id));
        }
        egui::popup_below_widget(
            ui,
            popup_id,
            &resp,
            egui::PopupCloseBehavior::CloseOnClickOutside,
            |ui| {
                ui.set_min_width(w.max(170.0));
                add_items(ui);
            },
        );
    }
}

fn draw_link_status_pill(
    ui: &mut egui::Ui,
    val_sum: &LinkValidationSummary,
    has_cols: bool,
    ex: &ExcelStrings,
    wt: &WizardTheme,
    pal: &Palette,
) {
    if !has_cols || val_sum.total_child_rows == 0 {
        let text = "—";
        egui::Frame::new()
            .fill(wt.subtle_pill_bg)
            .corner_radius(egui::CornerRadius::same(15))
            .inner_margin(egui::Margin::symmetric(14, 6))
            .show(ui, |ui| {
                ui.label(
                    egui::RichText::new(text)
                        .size(pal.fonts.body)
                        .color(wt.text_muted),
                );
            });
        return;
    }

    let ok = val_sum.orphan_rows == 0;
    let text = fmt2(
        &ex.link_match_stats,
        val_sum.matched_rows,
        val_sum.total_child_rows,
    );
    let (pill_bg, icon_col, text_col) = if ok {
        (wt.ok_pill_bg, wt.ok_icon, wt.ok_fg)
    } else {
        (wt.warn_pill_bg, wt.warn_icon, wt.warn_fg)
    };
    let gal = ui.fonts(|f| {
        f.layout_no_wrap(
            text.clone(),
            egui::FontId::proportional(pal.fonts.small),
            text_col,
        )
    });
    let w = (gal.size().x + 44.0).max(164.0);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(w, 30.0), egui::Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, egui::CornerRadius::same(15), pill_bg);
    let ic = egui::pos2(rect.left() + 17.0, rect.center().y);
    if ok {
        p.circle_filled(ic, 7.5, icon_col);
        p.line_segment(
            [
                egui::pos2(ic.x - 3.5, ic.y),
                egui::pos2(ic.x - 1.0, ic.y + 2.5),
            ],
            egui::Stroke::new(1.8_f32, egui::Color32::WHITE),
        );
        p.line_segment(
            [
                egui::pos2(ic.x - 1.0, ic.y + 2.5),
                egui::pos2(ic.x + 3.5, ic.y - 2.5),
            ],
            egui::Stroke::new(1.8_f32, egui::Color32::WHITE),
        );
    } else {
        p.add(egui::Shape::convex_polygon(
            vec![
                egui::pos2(ic.x, ic.y - 7.0),
                egui::pos2(ic.x + 7.5, ic.y + 6.0),
                egui::pos2(ic.x - 7.5, ic.y + 6.0),
            ],
            icon_col,
            egui::Stroke::NONE,
        ));
        p.rect_filled(
            egui::Rect::from_center_size(egui::pos2(ic.x, ic.y - 0.5), egui::vec2(1.8, 4.8)),
            egui::CornerRadius::ZERO,
            egui::Color32::WHITE,
        );
        p.circle_filled(egui::pos2(ic.x, ic.y + 3.8), 1.0, egui::Color32::WHITE);
    }
    p.text(
        egui::pos2(rect.left() + 31.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        text,
        egui::FontId::proportional(pal.fonts.small),
        text_col,
    );
}

fn draw_single_new_root_card(
    ui: &mut egui::Ui,
    wiz: &mut ExcelImportWizardState,
    card_w: f32,
    ex: &ExcelStrings,
    wt: &WizardTheme,
    pal: &Palette,
) {
    let badge = wiz
        .sources
        .get(wiz.selected_sheet_idx)
        .map(|s| {
            s.source
                .table_name
                .clone()
                .unwrap_or_else(|| s.source.display_name.clone())
        })
        .unwrap_or_default();
    let inner_w = (card_w - 38.0).max(240.0);
    let name_w = (inner_w * 0.30).clamp(150.0, 240.0);
    let frame_resp = egui::Frame::new()
        .fill(wt.surface_bg)
        .stroke(egui::Stroke::new(1.0_f32, wt.border))
        .corner_radius(egui::CornerRadius::same(12))
        .inner_margin(egui::Margin {
            left: 20,
            right: 18,
            top: 16,
            bottom: 16,
        })
        .show(ui, |ui| {
            ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.set_min_width(inner_w);
                ui.set_max_width(inner_w);
                ui.horizontal(|ui| {
                    draw_source_mono_badge(ui, &badge, wt, pal);
                    ui.add_space(6.0);
                    wiz_inline_prefixed_text_edit(
                        ui,
                        "xl_single_root_name",
                        &ex.card_name_prefix,
                        &mut wiz.root_block_name,
                        name_w,
                        wt,
                        pal,
                    );
                    ui.add_space(6.0);
                    let pill_lbl = fmt1(&ex.role_root, wiz.root_block_name.as_str());
                    draw_root_pill_selector(
                        ui,
                        "xl_single_root_pill",
                        &pill_lbl,
                        false,
                        wt,
                        pal,
                        |_| {},
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            egui::RichText::new(&ex.root_hierarchy_caption)
                                .size(pal.fonts.body)
                                .color(wt.text_muted),
                        );
                    });
                });
            });
        });
    paint_root_left_stripe(ui.painter(), frame_resp.response.rect, wt.accent);
}

fn paint_root_left_stripe(painter: &egui::Painter, rect: egui::Rect, color: egui::Color32) {
    let stripe_rect = egui::Rect::from_min_max(
        rect.min,
        egui::pos2((rect.left() + 8.0).min(rect.right()), rect.bottom()),
    );
    painter.rect_filled(
        stripe_rect,
        egui::CornerRadius {
            nw: 12,
            sw: 12,
            ne: 0,
            se: 0,
        },
        color,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_root_source_card(
    ui: &mut egui::Ui,
    wiz: &mut ExcelImportWizardState,
    spec_idx: usize,
    card_w: f32,
    doc: &Document,
    ex: &ExcelStrings,
    wt: &WizardTheme,
    pal: &Palette,
    new_root_idx: &mut Option<usize>,
    link_dirty: &mut bool,
) -> (egui::Rect, f32) {
    let len = wiz.multi_specs.len();
    let badge = wiz.multi_specs[spec_idx]
        .source
        .table_name
        .clone()
        .unwrap_or_else(|| wiz.multi_specs[spec_idx].source.display_name.clone());
    let inner_w = (card_w - 38.0).max(240.0);
    let name_w = (inner_w * 0.28).clamp(150.0, 230.0);
    let mut header_y = 0.0;
    let frame_resp = egui::Frame::new()
        .fill(wt.surface_bg)
        .stroke(egui::Stroke::new(1.0_f32, wt.border))
        .corner_radius(egui::CornerRadius::same(12))
        .inner_margin(egui::Margin {
            left: 20,
            right: 18,
            top: 16,
            bottom: 16,
        })
        .show(ui, |ui| {
            ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.set_min_width(inner_w);
                ui.set_max_width(inner_w);
                let row_resp = ui.horizontal(|ui| {
                    draw_source_mono_badge(ui, &badge, wt, pal);
                    ui.add_space(6.0);
                    if wiz.mode == ExcelImportMode::NewFile {
                        wiz_inline_prefixed_text_edit(
                            ui,
                            ("xl_multi_root_name", spec_idx),
                            &ex.card_name_prefix,
                            &mut wiz.multi_specs[spec_idx].block_name,
                            name_w,
                            wt,
                            pal,
                        );
                    } else {
                        let cur_tid = wiz.multi_specs[spec_idx]
                            .existing_target_type
                            .unwrap_or(doc.schema.root_type);
                        let cur_lbl = wiz
                            .doc_block_options
                            .iter()
                            .find(|(tid, _)| *tid == cur_tid)
                            .map(|(_, l)| l.as_str())
                            .unwrap_or("-");
                        let mut chosen_tid: Option<TypeId> = None;
                        wiz_dropdown(
                            ui,
                            ("xl_multi_dst", spec_idx),
                            Some(&ex.card_block_prefix),
                            cur_lbl,
                            name_w,
                            wt,
                            pal,
                            |ui| {
                                for (tid, path_lbl) in &wiz.doc_block_options {
                                    if ui.selectable_label(cur_tid == *tid, path_lbl).clicked() {
                                        chosen_tid = Some(*tid);
                                        ui.memory_mut(|m| m.close_popup());
                                    }
                                }
                            },
                        );
                        if let Some(tid) = chosen_tid {
                            wiz.multi_specs[spec_idx].existing_target_type = Some(tid);
                            wiz.multi_specs[spec_idx].append_columns =
                                build_append_mappings(doc, tid, &wiz.multi_specs[spec_idx].columns);
                        }
                    }
                    ui.add_space(6.0);
                    let pill_lbl =
                        fmt1(&ex.role_root, wiz.multi_specs[spec_idx].block_name.as_str());
                    draw_root_pill_selector(
                        ui,
                        ("xl_multi_role", spec_idx),
                        &pill_lbl,
                        len > 1,
                        wt,
                        pal,
                        |ui| {
                            if ui.selectable_label(true, &pill_lbl).clicked() {
                                *new_root_idx = Some(spec_idx);
                                ui.memory_mut(|m| m.close_popup());
                            }
                            if ui.selectable_label(false, &ex.role_child_of).clicked() && len > 1 {
                                let other = usize::from(spec_idx == 0);
                                wiz.multi_specs[spec_idx].role = MultiSourceRole::ChildOfImported {
                                    parent_source_idx: other,
                                };
                                *link_dirty = true;
                                ui.memory_mut(|m| m.close_popup());
                            }
                        },
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            egui::RichText::new(&ex.root_hierarchy_caption)
                                .size(pal.fonts.body)
                                .color(wt.text_muted),
                        );
                    });
                });
                header_y = row_resp.response.rect.center().y;
            });
        });
    let card_rect = frame_resp.response.rect;
    paint_root_left_stripe(ui.painter(), card_rect, wt.accent);
    (card_rect, header_y)
}

#[allow(clippy::too_many_arguments)]
fn draw_child_source_card(
    ui: &mut egui::Ui,
    wiz: &mut ExcelImportWizardState,
    spec_idx: usize,
    card_w: f32,
    doc: &Document,
    ex: &ExcelStrings,
    wt: &WizardTheme,
    pal: &Palette,
    new_root_idx: &mut Option<usize>,
    link_dirty: &mut bool,
) -> (egui::Rect, f32) {
    let len = wiz.multi_specs.len();
    let badge = wiz.multi_specs[spec_idx]
        .source
        .table_name
        .clone()
        .unwrap_or_else(|| wiz.multi_specs[spec_idx].source.display_name.clone());
    let val_sum = wiz
        .multi_link_summaries
        .get(spec_idx)
        .cloned()
        .unwrap_or_default();
    let inner_w = (card_w - 36.0).max(240.0);
    let name_w = (inner_w * 0.28).clamp(150.0, 220.0);
    let role_w = (inner_w * 0.24).clamp(145.0, 185.0);
    let mut header_y = 0.0;

    let frame_resp = egui::Frame::new()
        .fill(wt.surface_bg)
        .stroke(egui::Stroke::new(1.0_f32, wt.border))
        .corner_radius(egui::CornerRadius::same(12))
        .inner_margin(egui::Margin::symmetric(18, 15))
        .show(ui, |ui| {
            ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.set_min_width(inner_w);
                ui.set_max_width(inner_w);
                ui.spacing_mut().item_spacing.y = 12.0;

                // Camada 1: Identificação + Papel + Selo de vínculo
                let row1 = ui.horizontal(|ui| {
                    draw_source_mono_badge(ui, &badge, wt, pal);
                    ui.add_space(6.0);
                    if wiz.mode == ExcelImportMode::NewFile {
                        wiz_inline_prefixed_text_edit(
                            ui,
                            ("xl_multi_name", spec_idx),
                            &ex.card_name_prefix,
                            &mut wiz.multi_specs[spec_idx].block_name,
                            name_w,
                            wt,
                            pal,
                        );
                    } else {
                        let cur_tid = wiz.multi_specs[spec_idx]
                            .existing_target_type
                            .unwrap_or(doc.schema.root_type);
                        let cur_lbl = wiz
                            .doc_block_options
                            .iter()
                            .find(|(tid, _)| *tid == cur_tid)
                            .map(|(_, l)| l.as_str())
                            .unwrap_or("-");
                        let mut chosen_tid: Option<TypeId> = None;
                        wiz_dropdown(
                            ui,
                            ("xl_multi_dst", spec_idx),
                            Some(&ex.card_block_prefix),
                            cur_lbl,
                            name_w,
                            wt,
                            pal,
                            |ui| {
                                for (tid, path_lbl) in &wiz.doc_block_options {
                                    if ui.selectable_label(cur_tid == *tid, path_lbl).clicked() {
                                        chosen_tid = Some(*tid);
                                        ui.memory_mut(|m| m.close_popup());
                                    }
                                }
                            },
                        );
                        if let Some(tid) = chosen_tid {
                            wiz.multi_specs[spec_idx].existing_target_type = Some(tid);
                            wiz.multi_specs[spec_idx].append_columns =
                                build_append_mappings(doc, tid, &wiz.multi_specs[spec_idx].columns);
                        }
                    }
                    ui.add_space(6.0);
                    let root_lbl =
                        fmt1(&ex.role_root, wiz.multi_specs[spec_idx].block_name.as_str());
                    wiz_dropdown(
                        ui,
                        ("xl_multi_role", spec_idx),
                        Some(&ex.card_role_prefix),
                        &ex.role_child_of,
                        role_w,
                        wt,
                        pal,
                        |ui| {
                            if ui.selectable_label(false, &root_lbl).clicked() {
                                *new_root_idx = Some(spec_idx);
                                ui.memory_mut(|m| m.close_popup());
                            }
                            if ui.selectable_label(true, &ex.role_child_of).clicked() {
                                ui.memory_mut(|m| m.close_popup());
                            }
                        },
                    );

                    let has_cols = wiz.multi_specs[spec_idx].link_source_col_idx.is_some()
                        && wiz.multi_specs[spec_idx].parent_key_col_idx.is_some();
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        draw_link_status_pill(ui, &val_sum, has_cols, ex, wt, pal);
                    });
                });
                header_y = row1.response.rect.center().y;

                // Camada 2: 4 campos com rótulos em cima
                if let MultiSourceRole::ChildOfImported { parent_source_idx } =
                    wiz.multi_specs[spec_idx].role
                {
                    let p_idx = parent_source_idx.min(len.saturating_sub(1));
                    let gap = 12.0_f32;
                    let col_w = ((inner_w - gap * 3.0) / 4.0).max(120.0);

                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = gap;

                        // 1) FONTE PAI
                        ui.vertical(|ui| {
                            ui.set_width(col_w);
                            ui.spacing_mut().item_spacing.y = 5.0;
                            draw_section_label(ui, &ex.parent_source_label, wt);
                            let parent_name = wiz.multi_specs[p_idx].block_name.clone();
                            let parent_choices: Vec<(usize, String)> = wiz
                                .multi_specs
                                .iter()
                                .enumerate()
                                .filter(|(pi, _)| *pi != spec_idx)
                                .map(|(pi, s)| (pi, s.block_name.clone()))
                                .collect();
                            let mut next_parent = p_idx;
                            wiz_dropdown(
                                ui,
                                ("xl_multi_par", spec_idx),
                                None,
                                &parent_name,
                                col_w,
                                wt,
                                pal,
                                |ui| {
                                    for (pi, pnm) in &parent_choices {
                                        if ui.selectable_label(*pi == p_idx, pnm).clicked() {
                                            next_parent = *pi;
                                            ui.memory_mut(|m| m.close_popup());
                                        }
                                    }
                                },
                            );
                            if next_parent != p_idx {
                                wiz.multi_specs[spec_idx].role = MultiSourceRole::ChildOfImported {
                                    parent_source_idx: next_parent,
                                };
                                *link_dirty = true;
                            }
                        });

                        // 2) COLUNA DE LIGAÇÃO (NESTA)
                        ui.vertical(|ui| {
                            ui.set_width(col_w);
                            ui.spacing_mut().item_spacing.y = 5.0;
                            draw_section_label(ui, &ex.link_col_source, wt);
                            let cur_l_idx = wiz.multi_specs[spec_idx].link_source_col_idx;
                            let child_cols = wiz
                                .multi_col_options
                                .get(spec_idx)
                                .map(Vec::as_slice)
                                .unwrap_or(&[]);
                            let cur_l_txt = cur_l_idx
                                .and_then(|si| {
                                    child_cols
                                        .iter()
                                        .find(|(c, _)| *c == si)
                                        .map(|(_, n)| n.as_str())
                                })
                                .unwrap_or("-");
                            let mut next_l = cur_l_idx;
                            wiz_dropdown(
                                ui,
                                ("xl_multi_lcol", spec_idx),
                                None,
                                cur_l_txt,
                                col_w,
                                wt,
                                pal,
                                |ui| {
                                    for (si, nm) in child_cols {
                                        if ui.selectable_label(cur_l_idx == Some(*si), nm).clicked()
                                        {
                                            next_l = Some(*si);
                                            ui.memory_mut(|m| m.close_popup());
                                        }
                                    }
                                },
                            );
                            if next_l != cur_l_idx {
                                wiz.multi_specs[spec_idx].link_source_col_idx = next_l;
                                *link_dirty = true;
                            }
                        });

                        // 3) CHAVE NO PAI
                        ui.vertical(|ui| {
                            ui.set_width(col_w);
                            ui.spacing_mut().item_spacing.y = 5.0;
                            draw_section_label(ui, &ex.link_col_parent, wt);
                            let cur_pk_idx = wiz.multi_specs[spec_idx].parent_key_col_idx;
                            let parent_cols = wiz
                                .multi_col_options
                                .get(p_idx)
                                .map(Vec::as_slice)
                                .unwrap_or(&[]);
                            let cur_pk_txt = cur_pk_idx
                                .and_then(|si| {
                                    parent_cols
                                        .iter()
                                        .find(|(c, _)| *c == si)
                                        .map(|(_, n)| n.as_str())
                                })
                                .unwrap_or("-");
                            let mut next_pk = cur_pk_idx;
                            wiz_dropdown(
                                ui,
                                ("xl_multi_pcol", spec_idx),
                                None,
                                cur_pk_txt,
                                col_w,
                                wt,
                                pal,
                                |ui| {
                                    for (si, nm) in parent_cols {
                                        if ui
                                            .selectable_label(cur_pk_idx == Some(*si), nm)
                                            .clicked()
                                        {
                                            next_pk = Some(*si);
                                            ui.memory_mut(|m| m.close_popup());
                                        }
                                    }
                                },
                            );
                            if next_pk != cur_pk_idx {
                                wiz.multi_specs[spec_idx].parent_key_col_idx = next_pk;
                                *link_dirty = true;
                            }
                        });

                        // 4) LINHAS ÓRFÃS (SEM PAI)
                        ui.vertical(|ui| {
                            ui.set_width(col_w);
                            ui.spacing_mut().item_spacing.y = 5.0;
                            draw_section_label(ui, &ex.orphan_policy_label, wt);
                            let cur_orph = wiz.multi_specs[spec_idx].orphan_policy;
                            let o_lbl = match cur_orph {
                                OrphanPolicy::CreateEmptyParent => ex.orphan_create.as_str(),
                                OrphanPolicy::Ignore => ex.orphan_ignore.as_str(),
                                OrphanPolicy::Error => ex.orphan_error.as_str(),
                            };
                            let mut next_orph = cur_orph;
                            wiz_dropdown(
                                ui,
                                ("xl_multi_orph", spec_idx),
                                None,
                                o_lbl,
                                col_w,
                                wt,
                                pal,
                                |ui| {
                                    for (pol, lbl) in [
                                        (OrphanPolicy::CreateEmptyParent, &ex.orphan_create),
                                        (OrphanPolicy::Ignore, &ex.orphan_ignore),
                                        (OrphanPolicy::Error, &ex.orphan_error),
                                    ] {
                                        if ui.selectable_label(cur_orph == pol, lbl).clicked() {
                                            next_orph = pol;
                                            ui.memory_mut(|m| m.close_popup());
                                        }
                                    }
                                },
                            );
                            wiz.multi_specs[spec_idx].orphan_policy = next_orph;
                        });
                    });

                    // Camada 3: Barra de vínculo proporcional + legenda
                    let has_cols = wiz.multi_specs[spec_idx].link_source_col_idx.is_some()
                        && wiz.multi_specs[spec_idx].parent_key_col_idx.is_some();
                    ui.horizontal(|ui| {
                        let track_w = (inner_w * 0.56).clamp(180.0, 480.0);
                        let (bar_rect, _) =
                            ui.allocate_exact_size(egui::vec2(track_w, 6.0), egui::Sense::hover());
                        ui.painter().rect_filled(
                            bar_rect,
                            egui::CornerRadius::same(3),
                            wt.bar_track,
                        );
                        if has_cols && val_sum.total_child_rows > 0 {
                            let frac = (val_sum.matched_rows as f32
                                / val_sum.total_child_rows as f32)
                                .clamp(0.0, 1.0);
                            let fill_w = if val_sum.matched_rows > 0 {
                                (track_w * frac).max(6.0)
                            } else {
                                0.0
                            };
                            if fill_w > 0.0 {
                                let fill_rect = egui::Rect::from_min_size(
                                    bar_rect.min,
                                    egui::vec2(fill_w, bar_rect.height()),
                                );
                                let fill_col = if val_sum.orphan_rows == 0 {
                                    wt.ok_icon
                                } else {
                                    wt.warn_bar
                                };
                                ui.painter().rect_filled(
                                    fill_rect,
                                    egui::CornerRadius::same(3),
                                    fill_col,
                                );
                            }
                        }
                        ui.add_space(10.0);
                        let caption = if !has_cols {
                            ex.link_select_cols_hint.clone()
                        } else if val_sum.orphan_rows == 0 {
                            ex.link_all_have_parent.clone()
                        } else {
                            fmt1(&ex.link_orphan_hint, val_sum.orphan_rows)
                        };
                        ui.label(
                            egui::RichText::new(caption)
                                .size(pal.fonts.small)
                                .color(wt.text_muted),
                        );
                    });
                }
            });
        });
    (frame_resp.response.rect, header_y)
}

#[allow(clippy::too_many_arguments)]
fn draw_wizard_footer(
    ui: &mut egui::Ui,
    back_label: Option<&str>,
    cancel_label: Option<&str>,
    primary_label: Option<&str>,
    next_label: &str,
    primary_enabled: bool,
    wt: &WizardTheme,
    out_back: &mut bool,
    out_cancel: &mut bool,
    out_primary: &mut bool,
) {
    draw_full_width_hline(ui, wt.border);
    egui::Frame::new()
        .fill(wt.surface_bg)
        .inner_margin(egui::Margin::symmetric(24, 14))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                if let Some(lbl) = back_label {
                    let btn = egui::Button::new(
                        egui::RichText::new(format!("‹  {lbl}"))
                            .color(wt.text_primary)
                            .strong(),
                    )
                    .fill(wt.surface_bg)
                    .stroke(egui::Stroke::new(1.0_f32, wt.input_border))
                    .corner_radius(egui::CornerRadius::same(8))
                    .min_size(egui::vec2(102.0, 36.0));
                    if ui.add(btn).clicked() {
                        *out_back = true;
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    if let Some(lbl) = primary_label {
                        let txt = if lbl == next_label {
                            format!("{lbl}  ›")
                        } else {
                            lbl.to_string()
                        };
                        ui.add_enabled_ui(primary_enabled, |ui| {
                            let btn = egui::Button::new(
                                egui::RichText::new(txt)
                                    .color(egui::Color32::WHITE)
                                    .strong(),
                            )
                            .fill(wt.accent)
                            .stroke(egui::Stroke::new(1.0_f32, wt.accent))
                            .corner_radius(egui::CornerRadius::same(8))
                            .min_size(egui::vec2(110.0, 36.0));
                            if ui.add(btn).clicked() {
                                *out_primary = true;
                            }
                        });
                    }
                    if let Some(lbl) = cancel_label {
                        let btn = egui::Button::new(
                            egui::RichText::new(lbl).color(wt.text_primary).strong(),
                        )
                        .fill(wt.surface_bg)
                        .stroke(egui::Stroke::new(1.0_f32, wt.input_border))
                        .corner_radius(egui::CornerRadius::same(8))
                        .min_size(egui::vec2(102.0, 36.0));
                        if ui.add(btn).clicked() {
                            *out_cancel = true;
                        }
                    }
                });
            });
        });
}

fn sync_origin_first_checked(wiz: &mut ExcelImportWizardState) {
    if let Some(first_checked) = wiz.source_checked.iter().position(|&c| c) {
        wiz.selected_sheet_idx = first_checked;
        let first_info = &wiz.sources[first_checked];
        wiz.root_block_name = first_info
            .source
            .table_name
            .as_deref()
            .and_then(|t| t.strip_prefix("tb"))
            .unwrap_or(&first_info.source.display_name)
            .to_string();
        wiz.header_row_text = first_info.first_row_1based.to_string();
    }
    wiz.clear_origin_caches();
}

fn draw_origin_step_body(
    ui: &mut egui::Ui,
    wiz: &mut ExcelImportWizardState,
    app: &EditorApp,
    ex: &ExcelStrings,
    fallback_col: &str,
    wt: &WizardTheme,
    pal: &Palette,
) {
    let selected_cnt = wiz.source_checked.iter().filter(|&&c| c).count();
    let total_cnt = wiz.sources.len();

    ui.add_enabled_ui(!wiz.origin_loading, |ui| {
        // Card 1: Árvore hierárquica de abas e tabelas
        draw_wizard_card(ui, wt, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.strong(fmt1(&ex.multi_source_title, selected_cnt));
                ui.add_space(6.0);
                if wiz_small_action_button(ui, &ex.select_all_cols, wt).clicked() {
                    wiz.source_checked.fill(true);
                    sync_origin_first_checked(wiz);
                }
                if wiz_small_action_button(ui, &ex.deselect_all_cols, wt).clicked() {
                    wiz.source_checked.fill(false);
                    wiz.clear_origin_caches();
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    draw_count_pill(
                        ui,
                        &format!("{selected_cnt}/{total_cnt}"),
                        selected_cnt > 0,
                        wt,
                        pal,
                    );
                });
            });

            let mut sheet_groups: Vec<(Option<usize>, String, Vec<usize>)> = Vec::new();
            for (idx, info) in wiz.sources.iter().enumerate() {
                let sname = &info.source.sheet_name;
                let gpos = if let Some(p) = sheet_groups.iter().position(|(_, s, _)| s == sname) {
                    p
                } else {
                    sheet_groups.push((None, sname.clone(), Vec::new()));
                    sheet_groups.len() - 1
                };
                if info.source.kind == ExcelSourceKind::Sheet {
                    sheet_groups[gpos].0 = Some(idx);
                } else {
                    sheet_groups[gpos].2.push(idx);
                }
            }

            let mut nodes: Vec<RenderedTreeNode> = Vec::with_capacity(wiz.sources.len());
            let mut slot_counter = 0usize;
            let row_w = ui.available_width().max(340.0);

            for (sheet_idx_opt, sname, tbl_indices) in sheet_groups {
                let mut parent_slot: Option<usize> = None;
                if let Some(s_idx) = sheet_idx_opt {
                    let slot = slot_counter;
                    slot_counter += 1;
                    parent_slot = Some(slot);
                    let sheet_disp = wiz.sources[s_idx].source.display_name.clone();
                    let dims = format!(
                        "{} × {}",
                        wiz.sources[s_idx].used_rows, wiz.sources[s_idx].used_cols
                    );
                    let fr = egui::Frame::new()
                        .fill(wt.subtle_pill_bg)
                        .stroke(egui::Stroke::new(1.0_f32, wt.border))
                        .corner_radius(egui::CornerRadius::same(8))
                        .inner_margin(egui::Margin::symmetric(12, 7))
                        .show(ui, |ui| {
                            ui.set_width((row_w - 24.0).max(200.0));
                            ui.horizontal(|ui| {
                                if ui.checkbox(&mut wiz.source_checked[s_idx], "").changed() {
                                    sync_origin_first_checked(wiz);
                                }
                                draw_count_pill(ui, &ex.source_kind_sheet, false, wt, pal);
                                ui.label(
                                    egui::RichText::new(&sheet_disp)
                                        .strong()
                                        .color(wt.text_primary),
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        draw_count_pill(ui, &dims, false, wt, pal);
                                    },
                                );
                            })
                        });
                    nodes.push(RenderedTreeNode {
                        spec_idx: slot,
                        parent_spec_idx: None,
                        card_rect: fr.response.rect,
                        header_y: fr.response.rect.center().y,
                    });
                } else if !tbl_indices.is_empty() {
                    ui.label(
                        egui::RichText::new(&sname)
                            .size(pal.fonts.small)
                            .color(wt.text_muted)
                            .strong(),
                    );
                }

                for t_idx in tbl_indices {
                    let slot = slot_counter;
                    slot_counter += 1;
                    let tbl_disp = wiz.sources[t_idx].source.display_name.clone();
                    let dims = format!(
                        "{} × {}",
                        wiz.sources[t_idx].used_rows, wiz.sources[t_idx].used_cols
                    );
                    let indent = if parent_slot.is_some() { 32.0 } else { 0.0 };
                    let row_resp = ui.horizontal(|ui| {
                        if indent > 0.0 {
                            ui.add_space(indent);
                        }
                        let tbl_w = (row_w - indent - 24.0).max(200.0);
                        let fr = egui::Frame::new()
                            .fill(wt.surface_bg)
                            .stroke(egui::Stroke::new(1.0_f32, wt.border))
                            .corner_radius(egui::CornerRadius::same(8))
                            .inner_margin(egui::Margin::symmetric(12, 6))
                            .show(ui, |ui| {
                                ui.set_width(tbl_w);
                                ui.horizontal(|ui| {
                                    if ui.checkbox(&mut wiz.source_checked[t_idx], "").changed() {
                                        sync_origin_first_checked(wiz);
                                    }
                                    draw_source_mono_badge(ui, &tbl_disp, wt, pal);
                                    draw_count_pill(ui, &ex.source_kind_table, true, wt, pal);
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            draw_count_pill(ui, &dims, false, wt, pal);
                                        },
                                    );
                                });
                            });
                        fr.response.rect
                    });
                    let rect = row_resp.inner;
                    nodes.push(RenderedTreeNode {
                        spec_idx: slot,
                        parent_spec_idx: parent_slot,
                        card_rect: rect,
                        header_y: rect.center().y,
                    });
                }
            }
            paint_tree_connectors(ui.painter(), &nodes, wt.tree_line);
        });

        // Card 2: Cabeçalho e limpeza da planilha
        draw_wizard_card(ui, wt, |ui| {
            draw_section_label(ui, &ex.dirty_opts_label, wt);
            ui.horizontal_wrapped(|ui| {
                if wiz_checkbox_pill(ui, &mut wiz.has_header, &ex.has_header, wt, pal).changed() {
                    wiz.clear_origin_caches();
                }
                ui.add_enabled_ui(wiz.has_header, |ui| {
                    let prev_hdr = wiz.header_row_text.clone();
                    wiz_inline_prefixed_text_edit(
                        ui,
                        "xl_origin_hdr_row",
                        ex.header_row_label.trim_end_matches(':'),
                        &mut wiz.header_row_text,
                        185.0,
                        wt,
                        pal,
                    );
                    if wiz.header_row_text != prev_hdr {
                        wiz.clear_origin_caches();
                    }
                });
            });
            ui.horizontal_wrapped(|ui| {
                wiz_checkbox_pill(
                    ui,
                    &mut wiz.dirty_opts.expand_merged_cells,
                    &ex.dirty_merged,
                    wt,
                    pal,
                );
                wiz_checkbox_pill(
                    ui,
                    &mut wiz.dirty_opts.merge_double_header,
                    &ex.dirty_double_header,
                    wt,
                    pal,
                );
                wiz_checkbox_pill(
                    ui,
                    &mut wiz.dirty_opts.ignore_total_rows,
                    &ex.dirty_totals,
                    wt,
                    pal,
                );
                wiz_checkbox_pill(
                    ui,
                    &mut wiz.dirty_opts.ignore_hidden_rows,
                    &ex.dirty_hidden,
                    wt,
                    pal,
                );
                wiz_checkbox_pill(
                    ui,
                    &mut wiz.dirty_opts.preserve_leading_zeros_text,
                    &ex.dirty_leading_zeros,
                    wt,
                    pal,
                );
            });
        });

        // Card 3: Perfis salvos / JSON portátil
        draw_wizard_card(ui, wt, |ui| {
            draw_section_label(ui, &ex.profile_load_label, wt);
            let cur_p = wiz.selected_profile_name.as_deref().unwrap_or("-");
            let saved_profiles = app.document.import_profiles.clone();
            let mut chosen_profile: Option<(String, ImportProfileConfig)> = None;
            ui.horizontal_wrapped(|ui| {
                wiz_dropdown(
                    ui,
                    "xl_saved_profile_pick",
                    None,
                    cur_p,
                    250.0,
                    wt,
                    pal,
                    |ui| {
                        for p in &saved_profiles {
                            if ui
                                .selectable_label(
                                    wiz.selected_profile_name.as_deref() == Some(p.name.as_str()),
                                    &p.name,
                                )
                                .clicked()
                            {
                                if let Ok(cfg) = import_profile_json(&p.config_json) {
                                    chosen_profile = Some((p.name.clone(), cfg));
                                }
                                ui.memory_mut(|m| m.close_popup());
                            }
                        }
                    },
                );
                if wiz_small_action_button(ui, &ex.profile_import_json, wt).clicked() {
                    if let Some(jp) = app
                        .new_file_dialog()
                        .add_filter("JSON", &["json"])
                        .pick_file()
                    {
                        if let Ok(raw) = std::fs::read_to_string(&jp) {
                            match import_profile_json(&raw) {
                                Ok(cfg) => {
                                    let nm = jp
                                        .file_stem()
                                        .and_then(|s| s.to_str())
                                        .unwrap_or(&ex.default_profile_name)
                                        .to_string();
                                    chosen_profile = Some((nm, cfg));
                                }
                                Err(e) => wiz.error = Some(app.format_ie_error(&e)),
                            }
                        }
                    }
                }
            });
            if let Some((nm, cfg)) = chosen_profile {
                apply_profile_config_to_wizard(wiz, &app.document, &nm, &cfg, fallback_col, ex);
            }
            if let Some(rec_rep) = &wiz.reconcile_report {
                if !rec_rep.new_sheet_columns.is_empty()
                    || !rec_rep.missing_sheet_columns.is_empty()
                    || !rec_rep.missing_schema_targets.is_empty()
                {
                    draw_info_banner(
                        ui,
                        &fmt3(
                            &ex.profile_reconcile_summary,
                            rec_rep.new_sheet_columns.len(),
                            rec_rep.missing_sheet_columns.len(),
                            rec_rep.missing_schema_targets.len(),
                        ),
                        false,
                        wt,
                        pal,
                    );
                }
            }
        });
    });

    if wiz.origin_loading {
        draw_wizard_card(ui, wt, |ui| {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(egui::RichText::new(&ex.loading_sources).color(wt.text_muted));
            });
        });
    }
    if let Some(perr) = &wiz.preview_error {
        draw_info_banner(ui, perr, true, wt, pal);
    }
}

fn draw_destination_step_body(
    ui: &mut egui::Ui,
    wiz: &mut ExcelImportWizardState,
    doc: &Document,
    ex: &ExcelStrings,
    wt: &WizardTheme,
    pal: &Palette,
) {
    let is_multi_tree = wiz.is_multi() && wiz.mode != ExcelImportMode::Merge;
    if is_multi_tree {
        let mut new_root_idx: Option<usize> = None;
        let mut link_dirty = false;
        let tree_order = compute_multi_tree_order(&wiz.multi_specs);
        let viewport_w = ui.available_width().max(240.0);
        let max_indent = tree_order
            .iter()
            .map(|&(_, d, _)| (d.min(6) as f32) * 36.0)
            .fold(0.0_f32, f32::max);
        let min_card_w = 660.0_f32;
        let canvas_w = viewport_w.max(max_indent + min_card_w);

        ui.allocate_ui_with_layout(
            egui::vec2(canvas_w, 0.0),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                let mut rendered_nodes: Vec<RenderedTreeNode> =
                    Vec::with_capacity(tree_order.len());
                ui.spacing_mut().item_spacing.y = 12.0;

                for (spec_idx, depth, parent_opt) in tree_order {
                    let indent = (depth.min(6) as f32) * 36.0;
                    let card_w = (canvas_w - indent).max(min_card_w);
                    let is_root = matches!(wiz.multi_specs[spec_idx].role, MultiSourceRole::Root);
                    let card_resp = ui.horizontal(|ui| {
                        if indent > 0.0 {
                            ui.add_space(indent);
                        }
                        if is_root {
                            draw_root_source_card(
                                ui,
                                wiz,
                                spec_idx,
                                card_w,
                                doc,
                                ex,
                                wt,
                                pal,
                                &mut new_root_idx,
                                &mut link_dirty,
                            )
                        } else {
                            draw_child_source_card(
                                ui,
                                wiz,
                                spec_idx,
                                card_w,
                                doc,
                                ex,
                                wt,
                                pal,
                                &mut new_root_idx,
                                &mut link_dirty,
                            )
                        }
                    });
                    let (card_rect, header_y) = card_resp.inner;
                    rendered_nodes.push(RenderedTreeNode {
                        spec_idx,
                        parent_spec_idx: parent_opt,
                        card_rect,
                        header_y,
                    });
                }

                paint_tree_connectors(ui.painter(), &rendered_nodes, wt.tree_line);
            },
        );

        if let Some(nr) = new_root_idx {
            for (i, sp) in wiz.multi_specs.iter_mut().enumerate() {
                if i == nr {
                    sp.role = MultiSourceRole::Root;
                } else if matches!(sp.role, MultiSourceRole::Root) {
                    sp.role = MultiSourceRole::ChildOfImported {
                        parent_source_idx: nr,
                    };
                }
            }
            link_dirty = true;
        }
        if link_dirty {
            wiz.recompute_multi_link_summaries();
        }
        return;
    }

    let card_w = ui.available_width().clamp(520.0, 920.0);
    let badge = wiz
        .sources
        .get(wiz.selected_sheet_idx)
        .map(|s| {
            s.source
                .table_name
                .clone()
                .unwrap_or_else(|| s.source.display_name.clone())
        })
        .unwrap_or_default();

    match wiz.mode {
        ExcelImportMode::NewFile => {
            draw_single_new_root_card(ui, wiz, card_w, ex, wt, pal);
        }
        ExcelImportMode::AppendCurrent => {
            draw_wizard_card(ui, wt, |ui| {
                // Camada 1: Origem + Bloco de destino + Selo de status
                let cur_label = wiz
                    .doc_block_options
                    .iter()
                    .find(|(tid, _)| *tid == wiz.target_type)
                    .map(|(_, l)| l.as_str())
                    .unwrap_or("-");
                let parent_opt = doc.schema.parent_of_type(wiz.target_type);
                let parent_rec_opt = parent_opt.and_then(|(ptid, _)| {
                    resolve_parent_for_child_block(doc, wiz.selected_grid_record, ptid)
                });
                let ready = parent_opt.is_none() || parent_rec_opt.is_some();

                ui.horizontal_wrapped(|ui| {
                    draw_source_mono_badge(ui, &badge, wt, pal);
                    let mut next_tid: Option<TypeId> = None;
                    wiz_dropdown(
                        ui,
                        "xl_append_target_block",
                        Some(&ex.card_block_prefix),
                        cur_label,
                        280.0,
                        wt,
                        pal,
                        |ui| {
                            for (tid, path_lbl) in &wiz.doc_block_options {
                                if ui
                                    .selectable_label(wiz.target_type == *tid, path_lbl)
                                    .clicked()
                                {
                                    next_tid = Some(*tid);
                                    ui.memory_mut(|m| m.close_popup());
                                }
                            }
                        },
                    );
                    if let Some(tid) = next_tid {
                        wiz.target_type = tid;
                        wiz.append_mappings.clear();
                        wiz.dup_check_col_idx = None;
                        wiz.dup_check_count = 0;
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        draw_count_pill(ui, if ready { "✓" } else { "!" }, ready, wt, pal);
                    });
                });

                // Camada 2: Posição de inserção em controle segmentado
                draw_section_label(ui, &ex.insert_pos_label, wt);
                let selected_same_block = wiz.selected_grid_record.filter(|&rid| {
                    doc.record(rid)
                        .is_some_and(|r| r.type_id == wiz.target_type)
                });
                if let Some(srid) = selected_same_block {
                    let mut pos_idx =
                        usize::from(matches!(wiz.position, InsertPosition::AfterRecord(_)));
                    wiz_segmented_tabs(
                        ui,
                        "xl_append_pos_tabs",
                        &[&ex.insert_at_end, &ex.insert_after_sel],
                        &mut pos_idx,
                        wt,
                        pal,
                    );
                    wiz.position = if pos_idx == 1 {
                        InsertPosition::AfterRecord(srid)
                    } else {
                        InsertPosition::EndOfBlock
                    };
                } else {
                    let mut pos_idx = 0usize;
                    wiz_segmented_tabs(
                        ui,
                        "xl_append_pos_tabs_single",
                        &[&ex.insert_at_end],
                        &mut pos_idx,
                        wt,
                        pal,
                    );
                    wiz.position = InsertPosition::EndOfBlock;
                }

                // Camada 3: Banner de pai selecionado ou aviso
                if let Some((parent_tid, _)) = parent_opt {
                    if let Some(pid) = parent_rec_opt {
                        let p_label = doc.readable_record_address(pid);
                        draw_info_banner(
                            ui,
                            &fmt1(&ex.under_selected_parent, p_label),
                            false,
                            wt,
                            pal,
                        );
                    } else {
                        let pname = doc
                            .schema
                            .type_def(parent_tid)
                            .map(|t| t.name.clone())
                            .unwrap_or_default();
                        draw_info_banner(ui, &fmt1(&ex.missing_parent_warn, pname), true, wt, pal);
                    }
                }
            });
        }
        ExcelImportMode::Merge => {
            wiz.refresh_doc_caches(doc);
            draw_wizard_card(ui, wt, |ui| {
                // Camada 1: Origem + Bloco de destino + Contagem de chaves
                let cur_label = wiz
                    .doc_block_options
                    .iter()
                    .find(|(tid, _)| *tid == wiz.target_type)
                    .map(|(_, l)| l.clone())
                    .unwrap_or_else(|| "-".to_string());
                ui.horizontal_wrapped(|ui| {
                    draw_source_mono_badge(ui, &badge, wt, pal);
                    let mut next_tid: Option<TypeId> = None;
                    wiz_dropdown(
                        ui,
                        "xl_merge_target_block",
                        Some(&ex.card_block_prefix),
                        &cur_label,
                        280.0,
                        wt,
                        pal,
                        |ui| {
                            for (tid, path_lbl) in &wiz.doc_block_options {
                                if ui
                                    .selectable_label(wiz.target_type == *tid, path_lbl)
                                    .clicked()
                                {
                                    next_tid = Some(*tid);
                                    ui.memory_mut(|m| m.close_popup());
                                }
                            }
                        },
                    );
                    if let Some(tid) = next_tid {
                        wiz.target_type = tid;
                        wiz.merge_cols.clear();
                        wiz.merge_keys.clear();
                        wiz.merge_keys_seeded = false;
                        wiz.clear_merge_preview();
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let key_cnt = wiz.merge_keys.len();
                        draw_count_pill(
                            ui,
                            &fmt1(&ex.keys_count_badge, key_cnt),
                            key_cnt > 0,
                            wt,
                            pal,
                        );
                    });
                });
                wiz.refresh_doc_caches(doc);

                // Camada 2: Chaves de correspondência como pílulas estilizadas
                let mut clear_preview = false;
                if let Some(prev) = &wiz.preview {
                    let target_fields = wiz
                        .cached_target_fields
                        .as_ref()
                        .map(|(_, v)| v.as_slice())
                        .unwrap_or(&[]);
                    draw_section_label(ui, &ex.match_keys_label, wt);
                    ui.horizontal_wrapped(|ui| {
                        for c in &prev.columns {
                            let active_pos = wiz
                                .merge_keys
                                .iter()
                                .position(|k| k.source_index == c.source_index);
                            let mut checked = active_pos.is_some();
                            if wiz_checkbox_pill(ui, &mut checked, &c.source_name, wt, pal)
                                .changed()
                            {
                                clear_preview = true;
                                if checked {
                                    let matched_fid =
                                        if c.source_name.trim().eq_ignore_ascii_case("uid") {
                                            None
                                        } else {
                                            target_fields
                                                .iter()
                                                .find(|(_, nm, _, _)| {
                                                    nm.eq_ignore_ascii_case(c.source_name.trim())
                                                })
                                                .map(|(fid, _, _, _)| *fid)
                                                .or_else(|| {
                                                    target_fields.first().map(|(fid, _, _, _)| *fid)
                                                })
                                        };
                                    wiz.merge_keys.push(MergeKeyColumn {
                                        source_index: c.source_index,
                                        target_field: matched_fid,
                                    });
                                } else if let Some(pi) = active_pos {
                                    wiz.merge_keys.remove(pi);
                                }
                            }
                            if let Some(pi) = active_pos {
                                if !c.source_name.trim().eq_ignore_ascii_case("uid") {
                                    let cur_tf = wiz.merge_keys[pi]
                                        .target_field
                                        .and_then(|fid| {
                                            target_fields
                                                .iter()
                                                .find(|(id, _, _, _)| *id == fid)
                                                .map(|(_, nm, _, _)| nm.as_str())
                                        })
                                        .unwrap_or(ex.match_key_uid.as_str());
                                    let mut next_tf = wiz.merge_keys[pi].target_field;
                                    wiz_dropdown(
                                        ui,
                                        ("mk_tf", pi),
                                        None,
                                        cur_tf,
                                        170.0,
                                        wt,
                                        pal,
                                        |ui| {
                                            if ui
                                                .selectable_label(
                                                    next_tf.is_none(),
                                                    &ex.match_key_uid,
                                                )
                                                .clicked()
                                            {
                                                next_tf = None;
                                                ui.memory_mut(|m| m.close_popup());
                                            }
                                            for (fid, nm, _, _) in target_fields {
                                                if ui
                                                    .selectable_label(next_tf == Some(*fid), nm)
                                                    .clicked()
                                                {
                                                    next_tf = Some(*fid);
                                                    ui.memory_mut(|m| m.close_popup());
                                                }
                                            }
                                        },
                                    );
                                    if next_tf != wiz.merge_keys[pi].target_field {
                                        wiz.merge_keys[pi].target_field = next_tf;
                                        clear_preview = true;
                                    }
                                }
                            }
                        }
                    });
                }
                if clear_preview {
                    wiz.clear_merge_preview();
                }

                // Camada 3: 4 dropdowns de política alinhados em grade
                let inner_w = ui.available_width().max(480.0);
                let gap = 12.0_f32;
                let col_w = ((inner_w - gap * 3.0) / 4.0).max(120.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;

                    // 1) Registros existentes
                    ui.vertical(|ui| {
                        ui.set_width(col_w);
                        ui.spacing_mut().item_spacing.y = 5.0;
                        draw_section_label(ui, &ex.merge_existing_label, wt);
                        let cur_lbl = match wiz.merge_existing_policy {
                            MergeExistingPolicy::OverwriteAll => &ex.merge_ex_overwrite_all,
                            MergeExistingPolicy::OverwriteNonEmpty => {
                                &ex.merge_ex_overwrite_non_empty
                            }
                            MergeExistingPolicy::FillEmptyOnly => &ex.merge_ex_fill_empty,
                            MergeExistingPolicy::DoNotChange => &ex.merge_ex_keep,
                        };
                        let mut next_pol = wiz.merge_existing_policy;
                        wiz_dropdown(
                            ui,
                            "xl_mg_existing_pol",
                            None,
                            cur_lbl,
                            col_w,
                            wt,
                            pal,
                            |ui| {
                                for (pol, lbl) in [
                                    (
                                        MergeExistingPolicy::OverwriteAll,
                                        &ex.merge_ex_overwrite_all,
                                    ),
                                    (
                                        MergeExistingPolicy::OverwriteNonEmpty,
                                        &ex.merge_ex_overwrite_non_empty,
                                    ),
                                    (MergeExistingPolicy::FillEmptyOnly, &ex.merge_ex_fill_empty),
                                    (MergeExistingPolicy::DoNotChange, &ex.merge_ex_keep),
                                ] {
                                    if ui
                                        .selectable_label(wiz.merge_existing_policy == pol, lbl)
                                        .clicked()
                                    {
                                        next_pol = pol;
                                        ui.memory_mut(|m| m.close_popup());
                                    }
                                }
                            },
                        );
                        if next_pol != wiz.merge_existing_policy {
                            wiz.merge_existing_policy = next_pol;
                            wiz.clear_merge_preview();
                        }
                    });

                    // 2) Registros novos
                    ui.vertical(|ui| {
                        ui.set_width(col_w);
                        ui.spacing_mut().item_spacing.y = 5.0;
                        draw_section_label(ui, &ex.merge_new_label, wt);
                        let cur_lbl = match wiz.merge_new_policy {
                            MergeNewPolicy::Create => &ex.merge_new_create,
                            MergeNewPolicy::Ignore => &ex.merge_new_ignore,
                        };
                        let mut next_pol = wiz.merge_new_policy;
                        wiz_dropdown(ui, "xl_mg_new_pol", None, cur_lbl, col_w, wt, pal, |ui| {
                            for (pol, lbl) in [
                                (MergeNewPolicy::Create, &ex.merge_new_create),
                                (MergeNewPolicy::Ignore, &ex.merge_new_ignore),
                            ] {
                                if ui
                                    .selectable_label(wiz.merge_new_policy == pol, lbl)
                                    .clicked()
                                {
                                    next_pol = pol;
                                    ui.memory_mut(|m| m.close_popup());
                                }
                            }
                        });
                        if next_pol != wiz.merge_new_policy {
                            wiz.merge_new_policy = next_pol;
                            wiz.clear_merge_preview();
                        }
                    });

                    // 3) Ausentes na planilha
                    ui.vertical(|ui| {
                        ui.set_width(col_w);
                        ui.spacing_mut().item_spacing.y = 5.0;
                        draw_section_label(ui, &ex.merge_missing_label, wt);
                        let cur_lbl = match wiz.merge_missing_policy {
                            MergeMissingPolicy::Keep => &ex.merge_miss_keep,
                            MergeMissingPolicy::Delete => &ex.merge_miss_delete,
                        };
                        let mut next_pol = wiz.merge_missing_policy;
                        wiz_dropdown(ui, "xl_mg_miss_pol", None, cur_lbl, col_w, wt, pal, |ui| {
                            for (pol, lbl) in [
                                (MergeMissingPolicy::Keep, &ex.merge_miss_keep),
                                (MergeMissingPolicy::Delete, &ex.merge_miss_delete),
                            ] {
                                if ui
                                    .selectable_label(wiz.merge_missing_policy == pol, lbl)
                                    .clicked()
                                {
                                    next_pol = pol;
                                    ui.memory_mut(|m| m.close_popup());
                                }
                            }
                        });
                        if next_pol != wiz.merge_missing_policy {
                            wiz.merge_missing_policy = next_pol;
                            if next_pol == MergeMissingPolicy::Delete {
                                wiz.create_backup = true;
                                wiz.merge_delete_confirmed = false;
                            }
                            wiz.clear_merge_preview();
                        }
                    });

                    // 4) Política de erros
                    ui.vertical(|ui| {
                        ui.set_width(col_w);
                        ui.spacing_mut().item_spacing.y = 5.0;
                        draw_section_label(ui, &ex.error_policy_label, wt);
                        let cur_lbl = match wiz.error_policy {
                            ImportErrorPolicy::AbortAll => &ex.err_pol_abort,
                            ImportErrorPolicy::ImportValidOnly => &ex.err_pol_valid,
                        };
                        let mut next_pol = wiz.error_policy;
                        wiz_dropdown(ui, "xl_mg_err_pol", None, cur_lbl, col_w, wt, pal, |ui| {
                            for (pol, lbl) in [
                                (ImportErrorPolicy::AbortAll, &ex.err_pol_abort),
                                (ImportErrorPolicy::ImportValidOnly, &ex.err_pol_valid),
                            ] {
                                if ui.selectable_label(wiz.error_policy == pol, lbl).clicked() {
                                    next_pol = pol;
                                    ui.memory_mut(|m| m.close_popup());
                                }
                            }
                        });
                        wiz.error_policy = next_pol;
                    });
                });

                // Camada 4: Backup automático
                let force_bak = wiz.merge_missing_policy == MergeMissingPolicy::Delete;
                if force_bak {
                    wiz.create_backup = true;
                }
                ui.add_enabled_ui(!force_bak, |ui| {
                    wiz_checkbox_pill(ui, &mut wiz.create_backup, &ex.auto_backup_check, wt, pal);
                });
            });
        }
    }
}

fn draw_table_header_strip(ui: &mut egui::Ui, cols: &[(&str, f32)], wt: &WizardTheme) {
    let total_w: f32 =
        cols.iter().map(|(_, w)| *w).sum::<f32>() + (cols.len().saturating_sub(1) as f32) * 10.0;
    let (rect, _) =
        ui.allocate_exact_size(egui::vec2(total_w.max(200.0), 30.0), egui::Sense::hover());
    ui.painter()
        .rect_filled(rect, egui::CornerRadius::same(7), wt.subtle_pill_bg);
    let mut x = rect.left() + 10.0;
    for (title, w) in cols {
        let clip = egui::Rect::from_min_max(
            egui::pos2(x, rect.top()),
            egui::pos2((x + *w).min(rect.right()), rect.bottom()),
        );
        ui.painter().with_clip_rect(clip).text(
            egui::pos2(x, rect.center().y),
            egui::Align2::LEFT_CENTER,
            title.to_uppercase(),
            egui::FontId::proportional(10.5),
            wt.text_muted,
        );
        x += *w + 10.0;
    }
}

fn draw_columns_step_body(
    ui: &mut egui::Ui,
    wiz: &mut ExcelImportWizardState,
    doc: &Document,
    ex: &ExcelStrings,
    wt: &WizardTheme,
    pal: &Palette,
) {
    draw_wizard_card(ui, wt, |ui| match (wiz.is_multi(), wiz.mode) {
        (_, ExcelImportMode::Merge) => {
            let target_fields = wiz
                .cached_target_fields
                .as_ref()
                .map(|(_, v)| v.clone())
                .unwrap_or_default();
            let active_cnt = wiz.merge_cols.iter().filter(|c| c.include).count();
            ui.horizontal(|ui| {
                ui.strong(ex.col_type.as_str());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    draw_count_pill(
                        ui,
                        &format!("{active_cnt}/{}", wiz.merge_cols.len()),
                        active_cnt > 0,
                        wt,
                        pal,
                    );
                });
            });
            draw_table_header_strip(
                ui,
                &[
                    (&ex.import_check, 58.0),
                    (&ex.allow_update_col, 68.0),
                    (&ex.source_col, 210.0),
                    (&ex.action_col, 230.0),
                    (&ex.col_type, 165.0),
                ],
                wt,
            );
            for (ci, col) in wiz.merge_cols.iter_mut().enumerate() {
                let is_key = wiz
                    .merge_keys
                    .iter()
                    .any(|k| k.source_index == col.source_index);
                let row_bg = if ci % 2 == 1 {
                    wt.subtle_pill_bg
                } else {
                    wt.surface_bg
                };
                egui::Frame::new()
                    .fill(row_bg)
                    .corner_radius(egui::CornerRadius::same(6))
                    .inner_margin(egui::Margin::symmetric(8, 5))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 10.0;
                            ui.allocate_ui(egui::vec2(58.0, 30.0), |ui| {
                                ui.add_enabled(!is_key, egui::Checkbox::new(&mut col.include, ""));
                            });
                            ui.allocate_ui(egui::vec2(68.0, 30.0), |ui| {
                                ui.add_enabled(
                                    col.include,
                                    egui::Checkbox::new(&mut col.allow_update, ""),
                                );
                            });
                            ui.allocate_ui(egui::vec2(210.0, 30.0), |ui| {
                                ui.horizontal(|ui| {
                                    draw_source_mono_badge(ui, &col.source_name, wt, pal);
                                    if is_key {
                                        draw_count_pill(ui, "🔑", true, wt, pal);
                                    }
                                });
                            });
                            ui.add_enabled_ui(col.include, |ui| {
                                let act_lbl = match col.action {
                                    AppendColumnAction::MapToExisting(fid) => target_fields
                                        .iter()
                                        .find(|(id, _, _, _)| *id == fid)
                                        .map(|(_, n, _, _)| n.clone())
                                        .unwrap_or_else(|| ex.action_create_new.clone()),
                                    AppendColumnAction::CreateNewColumn => {
                                        ex.action_create_new.clone()
                                    }
                                    AppendColumnAction::Ignore => ex.action_ignore.clone(),
                                };
                                let mut next_act = col.action;
                                wiz_dropdown(
                                    ui,
                                    ("xl_mg_act", ci),
                                    None,
                                    &act_lbl,
                                    230.0,
                                    wt,
                                    pal,
                                    |ui| {
                                        for (fid, nm, _, _) in &target_fields {
                                            if ui
                                                .selectable_label(
                                                    next_act
                                                        == AppendColumnAction::MapToExisting(*fid),
                                                    nm,
                                                )
                                                .clicked()
                                            {
                                                next_act = AppendColumnAction::MapToExisting(*fid);
                                                ui.memory_mut(|m| m.close_popup());
                                            }
                                        }
                                        if ui
                                            .selectable_label(
                                                next_act == AppendColumnAction::CreateNewColumn,
                                                &ex.action_create_new,
                                            )
                                            .clicked()
                                        {
                                            next_act = AppendColumnAction::CreateNewColumn;
                                            ui.memory_mut(|m| m.close_popup());
                                        }
                                        if ui
                                            .selectable_label(
                                                next_act == AppendColumnAction::Ignore,
                                                &ex.action_ignore,
                                            )
                                            .clicked()
                                        {
                                            next_act = AppendColumnAction::Ignore;
                                            ui.memory_mut(|m| m.close_popup());
                                        }
                                    },
                                );
                                col.action = next_act;
                            });
                            if let AppendColumnAction::MapToExisting(fid) = col.action {
                                let is_c = target_fields
                                    .iter()
                                    .find(|(id, _, _, _)| *id == fid)
                                    .is_some_and(|(_, _, is_c, _)| *is_c);
                                if is_c && col.include {
                                    let pol_lbl = match col.formula_policy {
                                        FormulaImportPolicy::KeepFormula => &ex.formula_keep,
                                        FormulaImportPolicy::ReplaceWithValue => {
                                            &ex.formula_replace
                                        }
                                    };
                                    let mut next_fpol = col.formula_policy;
                                    wiz_dropdown(
                                        ui,
                                        ("xl_mg_f", ci),
                                        None,
                                        pol_lbl,
                                        165.0,
                                        wt,
                                        pal,
                                        |ui| {
                                            for (pol, lbl) in [
                                                (
                                                    FormulaImportPolicy::KeepFormula,
                                                    &ex.formula_keep,
                                                ),
                                                (
                                                    FormulaImportPolicy::ReplaceWithValue,
                                                    &ex.formula_replace,
                                                ),
                                            ] {
                                                if ui
                                                    .selectable_label(next_fpol == pol, lbl)
                                                    .clicked()
                                                {
                                                    next_fpol = pol;
                                                    ui.memory_mut(|m| m.close_popup());
                                                }
                                            }
                                        },
                                    );
                                    col.formula_policy = next_fpol;
                                } else {
                                    ui.allocate_ui(egui::vec2(165.0, 30.0), |ui| {
                                        ui.label(egui::RichText::new("—").color(wt.text_muted));
                                    });
                                }
                            } else {
                                ui.allocate_ui(egui::vec2(165.0, 30.0), |ui| {
                                    ui.label(egui::RichText::new("—").color(wt.text_muted));
                                });
                            }
                        });
                    });
            }
        }
        (true, ExcelImportMode::NewFile) => {
            let tab = wiz
                .active_multi_col_tab
                .min(wiz.multi_specs.len().saturating_sub(1));
            let mut updated_name: Option<(usize, String)> = None;
            if let Some(sp) = wiz.multi_specs.get_mut(tab) {
                let link_idx = if matches!(sp.role, MultiSourceRole::ChildOfImported { .. })
                    && !sp.keep_unmatched_link_as_data
                {
                    sp.link_source_col_idx
                } else {
                    None
                };
                let active_cnt = sp
                    .columns
                    .iter()
                    .filter(|c| c.include && link_idx != Some(c.source_index))
                    .count();
                ui.horizontal(|ui| {
                    draw_source_mono_badge(ui, &sp.source.display_name, wt, pal);
                    ui.label(
                        egui::RichText::new(&sp.block_name)
                            .strong()
                            .color(wt.text_primary),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        draw_count_pill(
                            ui,
                            &format!("{active_cnt}/{}", sp.columns.len()),
                            active_cnt > 0,
                            wt,
                            pal,
                        );
                    });
                });
                draw_table_header_strip(
                    ui,
                    &[
                        (&ex.import_check, 62.0),
                        (&ex.source_col, 220.0),
                        (&ex.target_col, 230.0),
                        (&ex.col_type, 180.0),
                    ],
                    wt,
                );
                for (ci, col) in sp.columns.iter_mut().enumerate() {
                    let is_link = link_idx == Some(col.source_index);
                    let row_bg = if ci % 2 == 1 {
                        wt.subtle_pill_bg
                    } else {
                        wt.surface_bg
                    };
                    egui::Frame::new()
                        .fill(row_bg)
                        .corner_radius(egui::CornerRadius::same(6))
                        .inner_margin(egui::Margin::symmetric(8, 5))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 10.0;
                                ui.allocate_ui(egui::vec2(62.0, 30.0), |ui| {
                                    ui.add_enabled(
                                        !is_link,
                                        egui::Checkbox::new(&mut col.include, ""),
                                    );
                                });
                                ui.allocate_ui(egui::vec2(220.0, 30.0), |ui| {
                                    let src_lbl = if col.source_name.trim().is_empty() {
                                        format!("({})", col.source_index + 1)
                                    } else {
                                        col.source_name.clone()
                                    };
                                    ui.horizontal(|ui| {
                                        draw_source_mono_badge(ui, &src_lbl, wt, pal);
                                        if is_link {
                                            draw_count_pill(ui, "🔗", true, wt, pal);
                                        }
                                    });
                                });
                                ui.add_enabled_ui(!is_link && col.include, |ui| {
                                    if wiz_styled_text_input(
                                        ui,
                                        ("xl_mcol_name_in", tab, ci),
                                        &mut col.target_name,
                                        230.0,
                                        wt,
                                    )
                                    .changed()
                                    {
                                        updated_name = Some((ci, col.target_name.clone()));
                                    }
                                });
                                ui.add_enabled_ui(!is_link && col.include, |ui| {
                                    let mut next_ch = col.choice;
                                    wiz_dropdown(
                                        ui,
                                        ("xl_mcol_type", tab, ci),
                                        None,
                                        type_choice_label(col.choice, ex),
                                        180.0,
                                        wt,
                                        pal,
                                        |ui| {
                                            for &choice in ExcelColumnTypeChoice::all() {
                                                if ui
                                                    .selectable_label(
                                                        next_ch == choice,
                                                        type_choice_label(choice, ex),
                                                    )
                                                    .clicked()
                                                {
                                                    next_ch = choice;
                                                    ui.memory_mut(|m| m.close_popup());
                                                }
                                            }
                                        },
                                    );
                                    col.choice = next_ch;
                                });
                            });
                        });
                }
            }
            if let Some((ci, nm)) = updated_name {
                if let Some(opt) = wiz
                    .multi_col_options
                    .get_mut(tab)
                    .and_then(|v| v.get_mut(ci))
                {
                    opt.1 = nm;
                }
            }
        }
        (true, ExcelImportMode::AppendCurrent) => {
            let tab = wiz
                .active_multi_col_tab
                .min(wiz.multi_specs.len().saturating_sub(1));
            if let Some(sp) = wiz.multi_specs.get_mut(tab) {
                let target_tid = sp.existing_target_type.unwrap_or(doc.schema.root_type);
                let target_fields: Vec<(FieldId, String)> = doc
                    .schema
                    .type_def(target_tid)
                    .map(|td| td.scalar_fields().map(|f| (f.id, f.name.clone())).collect())
                    .unwrap_or_default();
                let link_idx = sp.link_source_col_idx;
                let active_cnt = sp
                    .append_columns
                    .iter()
                    .filter(|c| c.include && link_idx != Some(c.source_index))
                    .count();
                ui.horizontal(|ui| {
                    draw_source_mono_badge(ui, &sp.source.display_name, wt, pal);
                    ui.label(
                        egui::RichText::new(&sp.block_name)
                            .strong()
                            .color(wt.text_primary),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        draw_count_pill(
                            ui,
                            &format!("{active_cnt}/{}", sp.append_columns.len()),
                            active_cnt > 0,
                            wt,
                            pal,
                        );
                    });
                });
                draw_table_header_strip(
                    ui,
                    &[
                        (&ex.import_check, 62.0),
                        (&ex.source_col, 260.0),
                        (&ex.action_col, 280.0),
                    ],
                    wt,
                );
                for (ci, col) in sp.append_columns.iter_mut().enumerate() {
                    let is_link = link_idx == Some(col.source_index);
                    let row_bg = if ci % 2 == 1 {
                        wt.subtle_pill_bg
                    } else {
                        wt.surface_bg
                    };
                    egui::Frame::new()
                        .fill(row_bg)
                        .corner_radius(egui::CornerRadius::same(6))
                        .inner_margin(egui::Margin::symmetric(8, 5))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 10.0;
                                ui.allocate_ui(egui::vec2(62.0, 30.0), |ui| {
                                    ui.add_enabled(
                                        !is_link,
                                        egui::Checkbox::new(&mut col.include, ""),
                                    );
                                });
                                ui.allocate_ui(egui::vec2(260.0, 30.0), |ui| {
                                    ui.horizontal(|ui| {
                                        draw_source_mono_badge(ui, &col.source_name, wt, pal);
                                        if is_link {
                                            draw_count_pill(ui, "🔗", true, wt, pal);
                                        }
                                    });
                                });
                                ui.add_enabled_ui(!is_link && col.include, |ui| {
                                    let lbl = match col.action {
                                        AppendColumnAction::MapToExisting(fid) => target_fields
                                            .iter()
                                            .find(|(id, _)| *id == fid)
                                            .map(|(_, n)| n.clone())
                                            .unwrap_or_else(|| ex.action_create_new.clone()),
                                        AppendColumnAction::CreateNewColumn => {
                                            ex.action_create_new.clone()
                                        }
                                        AppendColumnAction::Ignore => ex.action_ignore.clone(),
                                    };
                                    let mut next_act = col.action;
                                    wiz_dropdown(
                                        ui,
                                        ("xl_mact", tab, ci),
                                        None,
                                        &lbl,
                                        280.0,
                                        wt,
                                        pal,
                                        |ui| {
                                            for (fid, nm) in &target_fields {
                                                if ui
                                                    .selectable_label(
                                                        next_act
                                                            == AppendColumnAction::MapToExisting(
                                                                *fid,
                                                            ),
                                                        nm,
                                                    )
                                                    .clicked()
                                                {
                                                    next_act =
                                                        AppendColumnAction::MapToExisting(*fid);
                                                    ui.memory_mut(|m| m.close_popup());
                                                }
                                            }
                                            if ui
                                                .selectable_label(
                                                    next_act == AppendColumnAction::CreateNewColumn,
                                                    &ex.action_create_new,
                                                )
                                                .clicked()
                                            {
                                                next_act = AppendColumnAction::CreateNewColumn;
                                                ui.memory_mut(|m| m.close_popup());
                                            }
                                            if ui
                                                .selectable_label(
                                                    next_act == AppendColumnAction::Ignore,
                                                    &ex.action_ignore,
                                                )
                                                .clicked()
                                            {
                                                next_act = AppendColumnAction::Ignore;
                                                ui.memory_mut(|m| m.close_popup());
                                            }
                                        },
                                    );
                                    col.action = next_act;
                                });
                            });
                        });
                }
            }
        }
        (false, ExcelImportMode::NewFile) => {
            if let Some(prev) = &mut wiz.preview {
                ui.horizontal(|ui| {
                    ui.strong(wiz.root_block_name.as_str());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        draw_count_pill(
                            ui,
                            &fmt1(&ex.cols_count_badge, prev.columns.len()),
                            true,
                            wt,
                            pal,
                        );
                    });
                });
                draw_table_header_strip(
                    ui,
                    &[
                        (&ex.source_col, 240.0),
                        (&ex.target_col, 250.0),
                        (&ex.col_type, 200.0),
                    ],
                    wt,
                );
                for (ci, col) in prev.columns.iter_mut().enumerate() {
                    let row_bg = if ci % 2 == 1 {
                        wt.subtle_pill_bg
                    } else {
                        wt.surface_bg
                    };
                    egui::Frame::new()
                        .fill(row_bg)
                        .corner_radius(egui::CornerRadius::same(6))
                        .inner_margin(egui::Margin::symmetric(8, 5))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 10.0;
                                ui.allocate_ui(egui::vec2(240.0, 30.0), |ui| {
                                    let lbl = if col.source_name.trim().is_empty() {
                                        format!("({})", col.source_index + 1)
                                    } else {
                                        col.source_name.clone()
                                    };
                                    draw_source_mono_badge(ui, &lbl, wt, pal);
                                });
                                wiz_styled_text_input(
                                    ui,
                                    ("xl_scol_name_in", ci),
                                    &mut col.target_name,
                                    250.0,
                                    wt,
                                );
                                let mut next_ch = col.choice;
                                wiz_dropdown(
                                    ui,
                                    ("xl_col_type", ci),
                                    None,
                                    type_choice_label(col.choice, ex),
                                    200.0,
                                    wt,
                                    pal,
                                    |ui| {
                                        for &choice in ExcelColumnTypeChoice::all() {
                                            if ui
                                                .selectable_label(
                                                    next_ch == choice,
                                                    type_choice_label(choice, ex),
                                                )
                                                .clicked()
                                            {
                                                next_ch = choice;
                                                ui.memory_mut(|m| m.close_popup());
                                            }
                                        }
                                    },
                                );
                                col.choice = next_ch;
                            });
                        });
                }
            }
        }
        (false, ExcelImportMode::AppendCurrent) => {
            let target_fields = wiz
                .cached_target_fields
                .as_ref()
                .map(|(_, v)| v.clone())
                .unwrap_or_default();
            let active_cnt = wiz.append_mappings.iter().filter(|c| c.include).count();
            ui.horizontal_wrapped(|ui| {
                if wiz_small_action_button(ui, &ex.select_all_cols, wt).clicked() {
                    for c in &mut wiz.append_mappings {
                        c.include = true;
                        if c.action == AppendColumnAction::Ignore {
                            c.action = AppendColumnAction::CreateNewColumn;
                        }
                    }
                }
                if wiz_small_action_button(ui, &ex.deselect_all_cols, wt).clicked() {
                    for c in &mut wiz.append_mappings {
                        c.include = false;
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    draw_count_pill(
                        ui,
                        &format!("{active_cnt}/{}", wiz.append_mappings.len()),
                        active_cnt > 0,
                        wt,
                        pal,
                    );
                });
            });
            let formula_col_count = wiz
                .append_mappings
                .iter()
                .filter(|c| {
                    c.include
                        && matches!(
                            c.action,
                            AppendColumnAction::MapToExisting(fid)
                                if target_fields
                                    .iter()
                                    .find(|(id, _, _, _)| *id == fid)
                                    .is_some_and(|(_, _, is_c, _)| *is_c)
                        )
                })
                .count();
            if formula_col_count > 0 {
                wiz_checkbox_pill(
                    ui,
                    &mut wiz.replace_all_formulas,
                    &fmt1(&ex.replace_all_formulas, formula_col_count),
                    wt,
                    pal,
                );
            }
            draw_table_header_strip(
                ui,
                &[
                    (&ex.import_check, 62.0),
                    (&ex.source_col, 220.0),
                    (&ex.action_col, 240.0),
                    (&ex.col_type, 180.0),
                ],
                wt,
            );
            for (ci, col) in wiz.append_mappings.iter_mut().enumerate() {
                let row_bg = if ci % 2 == 1 {
                    wt.subtle_pill_bg
                } else {
                    wt.surface_bg
                };
                egui::Frame::new()
                    .fill(row_bg)
                    .corner_radius(egui::CornerRadius::same(6))
                    .inner_margin(egui::Margin::symmetric(8, 5))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 10.0;
                            ui.allocate_ui(egui::vec2(62.0, 30.0), |ui| {
                                ui.checkbox(&mut col.include, "");
                            });
                            ui.allocate_ui(egui::vec2(220.0, 30.0), |ui| {
                                let lbl = if col.source_name.trim().is_empty() {
                                    format!("({})", col.source_index + 1)
                                } else {
                                    col.source_name.clone()
                                };
                                draw_source_mono_badge(ui, &lbl, wt, pal);
                            });
                            ui.add_enabled_ui(col.include, |ui| {
                                let cur_action_lbl = match col.action {
                                    AppendColumnAction::MapToExisting(fid) => target_fields
                                        .iter()
                                        .find(|(id, _, _, _)| *id == fid)
                                        .map(|(_, nm, is_c, is_m)| {
                                            if *is_c {
                                                format!("{nm} [{}]", ex.formula_col_badge)
                                            } else if *is_m {
                                                format!("{nm} [{}]", ex.mixed_col_badge)
                                            } else {
                                                nm.clone()
                                            }
                                        })
                                        .unwrap_or_else(|| ex.action_create_new.clone()),
                                    AppendColumnAction::CreateNewColumn => {
                                        ex.action_create_new.clone()
                                    }
                                    AppendColumnAction::Ignore => ex.action_ignore.clone(),
                                };
                                let mut next_act = col.action;
                                wiz_dropdown(
                                    ui,
                                    ("xl_act", ci),
                                    None,
                                    &cur_action_lbl,
                                    240.0,
                                    wt,
                                    pal,
                                    |ui| {
                                        for (fid, nm, is_c, is_m) in &target_fields {
                                            let lbl = if *is_c {
                                                format!("{nm} [{}]", ex.formula_col_badge)
                                            } else if *is_m {
                                                format!("{nm} [{}]", ex.mixed_col_badge)
                                            } else {
                                                nm.clone()
                                            };
                                            if ui
                                                .selectable_label(
                                                    next_act
                                                        == AppendColumnAction::MapToExisting(*fid),
                                                    lbl,
                                                )
                                                .clicked()
                                            {
                                                next_act = AppendColumnAction::MapToExisting(*fid);
                                                ui.memory_mut(|m| m.close_popup());
                                            }
                                        }
                                        if ui
                                            .selectable_label(
                                                next_act == AppendColumnAction::CreateNewColumn,
                                                &ex.action_create_new,
                                            )
                                            .clicked()
                                        {
                                            next_act = AppendColumnAction::CreateNewColumn;
                                            ui.memory_mut(|m| m.close_popup());
                                        }
                                        if ui
                                            .selectable_label(
                                                next_act == AppendColumnAction::Ignore,
                                                &ex.action_ignore,
                                            )
                                            .clicked()
                                        {
                                            next_act = AppendColumnAction::Ignore;
                                            ui.memory_mut(|m| m.close_popup());
                                        }
                                    },
                                );
                                col.action = next_act;
                            });

                            if let AppendColumnAction::MapToExisting(fid) = col.action {
                                let is_c = target_fields
                                    .iter()
                                    .find(|(id, _, _, _)| *id == fid)
                                    .is_some_and(|(_, _, is_c, _)| *is_c);
                                if is_c && col.include && !wiz.replace_all_formulas {
                                    let pol_lbl = match col.formula_policy {
                                        FormulaImportPolicy::KeepFormula => &ex.formula_keep,
                                        FormulaImportPolicy::ReplaceWithValue => {
                                            &ex.formula_replace
                                        }
                                    };
                                    let mut next_fpol = col.formula_policy;
                                    wiz_dropdown(
                                        ui,
                                        ("xl_fpol", ci),
                                        None,
                                        pol_lbl,
                                        180.0,
                                        wt,
                                        pal,
                                        |ui| {
                                            for (pol, lbl) in [
                                                (
                                                    FormulaImportPolicy::KeepFormula,
                                                    &ex.formula_keep,
                                                ),
                                                (
                                                    FormulaImportPolicy::ReplaceWithValue,
                                                    &ex.formula_replace,
                                                ),
                                            ] {
                                                if ui
                                                    .selectable_label(next_fpol == pol, lbl)
                                                    .clicked()
                                                {
                                                    next_fpol = pol;
                                                    ui.memory_mut(|m| m.close_popup());
                                                }
                                            }
                                        },
                                    );
                                    col.formula_policy = next_fpol;
                                } else {
                                    ui.allocate_ui(egui::vec2(180.0, 30.0), |ui| {
                                        ui.label(egui::RichText::new("—").color(wt.text_muted));
                                    });
                                }
                            } else if col.include
                                && col.action == AppendColumnAction::CreateNewColumn
                            {
                                let mut next_ch = col.choice;
                                wiz_dropdown(
                                    ui,
                                    ("xl_ntype", ci),
                                    None,
                                    type_choice_label(col.choice, ex),
                                    180.0,
                                    wt,
                                    pal,
                                    |ui| {
                                        for &choice in ExcelColumnTypeChoice::all() {
                                            if ui
                                                .selectable_label(
                                                    next_ch == choice,
                                                    type_choice_label(choice, ex),
                                                )
                                                .clicked()
                                            {
                                                next_ch = choice;
                                                ui.memory_mut(|m| m.close_popup());
                                            }
                                        }
                                    },
                                );
                                col.choice = next_ch;
                            } else {
                                ui.allocate_ui(egui::vec2(180.0, 30.0), |ui| {
                                    ui.label(egui::RichText::new("—").color(wt.text_muted));
                                });
                            }
                        });
                    });
            }
        }
    });
}

fn draw_sample_preview_table(
    ui: &mut egui::Ui,
    prev: &ExcelSheetPreview,
    ex: &ExcelStrings,
    wt: &WizardTheme,
    pal: &Palette,
) {
    ui.horizontal(|ui| {
        ui.strong(prev.sheet_name.as_str());
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            draw_count_pill(
                ui,
                &fmt1(&ex.preview_rows_info, prev.total_data_rows),
                true,
                wt,
                pal,
            );
        });
    });
    egui::ScrollArea::both()
        .id_salt(("xl_sample_table_scroll", &prev.sheet_name))
        .max_height(260.0)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            egui::Grid::new(("xl_sample_grid", &prev.sheet_name))
                .num_columns(prev.columns.len().max(1))
                .striped(true)
                .spacing([14.0, 6.0])
                .show(ui, |ui| {
                    for col in &prev.columns {
                        egui::Frame::new()
                            .fill(wt.subtle_pill_bg)
                            .corner_radius(egui::CornerRadius::same(5))
                            .inner_margin(egui::Margin::symmetric(8, 4))
                            .show(ui, |ui| {
                                ui.label(
                                    egui::RichText::new(&col.target_name)
                                        .size(pal.fonts.small)
                                        .color(wt.text_primary)
                                        .strong(),
                                );
                            });
                    }
                    ui.end_row();
                    for row in &prev.sample_rows {
                        for cell in row {
                            ui.label(
                                egui::RichText::new(cell)
                                    .size(pal.fonts.small)
                                    .color(wt.text_primary),
                            );
                        }
                        ui.end_row();
                    }
                });
        });
}

#[allow(clippy::too_many_arguments)]
fn draw_preview_step_body(
    ui: &mut egui::Ui,
    wiz: &mut ExcelImportWizardState,
    app: &mut EditorApp,
    ex: &ExcelStrings,
    has_dirty: bool,
    wt: &WizardTheme,
    pal: &Palette,
) {
    if wiz.is_multi() && wiz.mode != ExcelImportMode::Merge && !wiz.multi_specs.is_empty() {
        let root_cnt = wiz
            .multi_specs
            .iter()
            .filter(|s| matches!(s.role, MultiSourceRole::Root))
            .count();
        let child_cnt = wiz.multi_specs.len().saturating_sub(root_cnt);
        let tree_order = compute_multi_tree_order(&wiz.multi_specs);

        // Card 1: Resumo visual da árvore hierárquica
        draw_wizard_card(ui, wt, |ui| {
            ui.horizontal(|ui| {
                ui.strong(fmt2(&ex.tree_preview_label, root_cnt, child_cnt));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    draw_count_pill(
                        ui,
                        &fmt1(&ex.blocks_count_badge, wiz.multi_specs.len()),
                        true,
                        wt,
                        pal,
                    );
                });
            });

            let mut nodes: Vec<RenderedTreeNode> = Vec::with_capacity(tree_order.len());
            let row_base_w = ui.available_width().max(380.0);
            for &(spec_idx, depth, parent_opt) in &tree_order {
                let sp = &wiz.multi_specs[spec_idx];
                let col_cnt = sp
                    .columns
                    .iter()
                    .filter(|c| c.include && sp.link_source_col_idx != Some(c.source_index))
                    .count();
                let badge = sp
                    .source
                    .table_name
                    .clone()
                    .unwrap_or_else(|| sp.source.display_name.clone());
                let is_root = matches!(sp.role, MultiSourceRole::Root);
                let indent = (depth.min(6) as f32) * 28.0;
                let mini_w = (row_base_w - indent - 26.0).max(240.0);
                let row_resp = ui.horizontal(|ui| {
                    if indent > 0.0 {
                        ui.add_space(indent);
                    }
                    let fr = egui::Frame::new()
                        .fill(if is_root {
                            wt.subtle_pill_bg
                        } else {
                            wt.surface_bg
                        })
                        .stroke(egui::Stroke::new(1.0_f32, wt.border))
                        .corner_radius(egui::CornerRadius::same(10))
                        .inner_margin(egui::Margin {
                            left: if is_root { 18 } else { 14 },
                            right: 14,
                            top: 10,
                            bottom: 10,
                        })
                        .show(ui, |ui| {
                            ui.set_width(mini_w);
                            ui.horizontal(|ui| {
                                draw_source_mono_badge(ui, &badge, wt, pal);
                                ui.label(
                                    egui::RichText::new(&sp.block_name)
                                        .strong()
                                        .color(wt.text_primary),
                                );
                                draw_count_pill(
                                    ui,
                                    &fmt1(&ex.cols_count_badge, col_cnt),
                                    is_root,
                                    wt,
                                    pal,
                                );
                                if !is_root {
                                    let val_sum = wiz
                                        .multi_link_summaries
                                        .get(spec_idx)
                                        .cloned()
                                        .unwrap_or_default();
                                    let has_cols = sp.link_source_col_idx.is_some()
                                        && sp.parent_key_col_idx.is_some();
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            draw_link_status_pill(
                                                ui, &val_sum, has_cols, ex, wt, pal,
                                            );
                                        },
                                    );
                                }
                            });
                        });
                    if is_root {
                        paint_root_left_stripe(ui.painter(), fr.response.rect, wt.accent);
                    }
                    fr.response.rect
                });
                let rect = row_resp.inner;
                nodes.push(RenderedTreeNode {
                    spec_idx,
                    parent_spec_idx: parent_opt,
                    card_rect: rect,
                    header_y: rect.center().y,
                });
            }
            paint_tree_connectors(ui.painter(), &nodes, wt.tree_line);
        });

        // Card 2: Amostra de linhas por tabela (dados já em memória)
        if !wiz.multi_previews.is_empty() {
            draw_wizard_card(ui, wt, |ui| {
                let tab_labels: Vec<String> = tree_order
                    .iter()
                    .map(|&(si, depth, _)| {
                        let nm = &wiz.multi_specs[si].block_name;
                        if depth == 0 {
                            nm.clone()
                        } else {
                            format!("↳ {nm}")
                        }
                    })
                    .collect();
                let tab_refs: Vec<&str> = tab_labels.iter().map(String::as_str).collect();
                let mut active_pos = tree_order
                    .iter()
                    .position(|(si, _, _)| *si == wiz.active_multi_preview_tab)
                    .unwrap_or(0);
                egui::ScrollArea::horizontal()
                    .id_salt("xl_prev_tabs_hscroll")
                    .show(ui, |ui| {
                        wiz_segmented_tabs(
                            ui,
                            "xl_prev_seg_tabs",
                            &tab_refs,
                            &mut active_pos,
                            wt,
                            pal,
                        );
                    });
                if let Some(&(si, _, _)) = tree_order.get(active_pos) {
                    wiz.active_multi_preview_tab = si;
                    if let Some(prev) = wiz.multi_previews.get(si) {
                        draw_sample_preview_table(ui, prev, ex, wt, pal);
                    }
                }
            });
        }
    } else if let Some(prev) = &wiz.preview {
        draw_wizard_card(ui, wt, |ui| {
            draw_sample_preview_table(ui, prev, ex, wt, pal);
        });
    }

    if !wiz.is_multi() && wiz.mode == ExcelImportMode::AppendCurrent {
        let mapped_candidates: Vec<(usize, String, FieldId, ExcelColumnTypeChoice)> = wiz
            .append_mappings
            .iter()
            .enumerate()
            .filter_map(|(idx, c)| match c.action {
                AppendColumnAction::MapToExisting(fid) if c.include => {
                    Some((idx, c.target_name.clone(), fid, c.choice))
                }
                _ => None,
            })
            .collect();
        if !mapped_candidates.is_empty() {
            draw_wizard_card(ui, wt, |ui| {
                draw_section_label(ui, &ex.dup_check_label, wt);
                let cur_dup_lbl = wiz
                    .dup_check_col_idx
                    .and_then(|i| mapped_candidates.iter().find(|(mi, _, _, _)| *mi == i))
                    .map(|(_, nm, _, _)| nm.as_str())
                    .unwrap_or(ex.dup_check_none.as_str());
                let mut chosen: Option<Option<(usize, FieldId, ExcelColumnTypeChoice)>> = None;
                wiz_dropdown(
                    ui,
                    "xl_dup_check_col",
                    None,
                    cur_dup_lbl,
                    280.0,
                    wt,
                    pal,
                    |ui| {
                        if ui
                            .selectable_label(wiz.dup_check_col_idx.is_none(), &ex.dup_check_none)
                            .clicked()
                        {
                            chosen = Some(None);
                            ui.memory_mut(|m| m.close_popup());
                        }
                        for (mi, nm, fid, ch) in &mapped_candidates {
                            if ui
                                .selectable_label(wiz.dup_check_col_idx == Some(*mi), nm)
                                .clicked()
                            {
                                chosen = Some(Some((*mi, *fid, *ch)));
                                ui.memory_mut(|m| m.close_popup());
                            }
                        }
                    },
                );
                if let Some(opt) = chosen {
                    match opt {
                        None => {
                            wiz.dup_check_col_idx = None;
                            wiz.dup_check_count = 0;
                        }
                        Some((mi, fid, ch)) => {
                            wiz.dup_check_col_idx = Some(mi);
                            wiz.dup_check_count =
                                count_append_key_duplicates(&AppendDuplicateCheck {
                                    doc: &app.document,
                                    path: &wiz.file_path,
                                    sheet_name: wiz.selected_sheet_name(),
                                    has_header: wiz.has_header,
                                    header_row_1based: wiz.parsed_header_row(),
                                    source_col_index: wiz.append_mappings[mi].source_index,
                                    target_type: wiz.target_type,
                                    target_field: fid,
                                    choice: ch,
                                });
                        }
                    }
                }
                if wiz.dup_check_count > 0 {
                    draw_info_banner(
                        ui,
                        &fmt2(&ex.dup_found_warn, wiz.dup_check_count, cur_dup_lbl),
                        true,
                        wt,
                        pal,
                    );
                    if wiz_small_action_button(ui, &ex.switch_to_merge, wt).clicked() {
                        switch_append_to_merge(wiz, &app.document);
                    }
                }
            });
        }
    } else if wiz.mode == ExcelImportMode::Merge {
        if wiz.merge_preview_loading {
            draw_wizard_card(ui, wt, |ui| {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(&ex.loading_sources);
                });
            });
        } else if let Some(Err(err_msg)) = &wiz.merge_preview_cache {
            draw_wizard_card(ui, wt, |ui| {
                draw_info_banner(ui, err_msg, true, wt, pal);
            });
        } else if let Some(Ok(m)) = wiz.merge_preview_cache.clone() {
            draw_wizard_card(ui, wt, |ui| {
                let summary_txt = fmt3(&ex.merge_summary_fmt, m.inserted, m.updated, m.deleted)
                    .replace("{3}", &m.error_count.to_string());
                ui.horizontal_wrapped(|ui| {
                    ui.strong(summary_txt);
                    draw_count_pill(ui, &fmt1(&ex.merge_badge_new, m.inserted), true, wt, pal);
                    draw_count_pill(
                        ui,
                        &fmt1(&ex.merge_badge_updated, m.updated),
                        false,
                        wt,
                        pal,
                    );
                    draw_count_pill(
                        ui,
                        &fmt1(&ex.merge_badge_deleted, m.deleted),
                        false,
                        wt,
                        pal,
                    );
                    if m.error_count > 0 {
                        draw_count_pill(
                            ui,
                            &fmt1(&ex.merge_badge_errors, m.error_count),
                            false,
                            wt,
                            pal,
                        );
                    }
                });
                wiz_checkbox_pill(
                    ui,
                    &mut wiz.highlight_merge_changes,
                    &ex.highlight_changes_check,
                    wt,
                    pal,
                );
                if m.delete_half_count_warning {
                    draw_info_banner(ui, &ex.merge_delete_half_warn, true, wt, pal);
                }
                if wiz.merge_missing_policy == MergeMissingPolicy::Delete {
                    if !m.delete_safeguard_ok {
                        draw_info_banner(ui, &ex.merge_delete_blocked_warn, true, wt, pal);
                    } else {
                        let c_lbl = fmt2(&ex.merge_delete_confirm, m.deleted, m.deleted_children);
                        wiz_checkbox_pill(ui, &mut wiz.merge_delete_confirmed, &c_lbl, wt, pal);
                    }
                }
                if !m.validation_errors.is_empty() {
                    ui.horizontal(|ui| {
                        draw_info_banner(
                            ui,
                            &fmt1(&ex.validation_errors_count, m.validation_errors.len()),
                            true,
                            wt,
                            pal,
                        );
                        if wiz_small_action_button(ui, &ex.export_errors_csv, wt).clicked() {
                            if let Some(sp) = app
                                .new_file_dialog()
                                .set_file_name(&ex.default_errors_csv_name)
                                .add_filter("CSV", &["csv"])
                                .save_file()
                            {
                                let sep = if app.locale.uses_decimal_comma() {
                                    ';'
                                } else {
                                    ','
                                };
                                let csv = validation_errors_to_csv_localized(
                                    &m.validation_errors,
                                    sep,
                                    app.locale,
                                );
                                if let Err(err) = std::fs::write(sp, csv) {
                                    let msg =
                                        app.format_store_error(&nestor_store::StoreError::Io(err));
                                    wiz.error = Some(msg.clone());
                                    app.error_banner = Some(msg);
                                }
                            }
                        }
                    });
                    egui::ScrollArea::vertical()
                        .max_height(100.0)
                        .show(ui, |ui| {
                            for ve in m.validation_errors.iter().take(25) {
                                ui.label(
                                    egui::RichText::new(format!(
                                        "L{}: {} = '{}' ({})",
                                        ve.row_1based, ve.col_name, ve.raw_value, ve.reason
                                    ))
                                    .size(pal.fonts.small)
                                    .color(wt.text_primary),
                                );
                            }
                        });
                } else if !m.diffs.is_empty() {
                    egui::ScrollArea::vertical()
                        .max_height(110.0)
                        .show(ui, |ui| {
                            for d in m.diffs.iter().take(25) {
                                ui.label(
                                    egui::RichText::new(format!(
                                        "L{} [{}] {}: '{}' → '{}'",
                                        d.row_1based,
                                        d.block_name,
                                        d.col_name,
                                        d.old_value,
                                        d.new_value
                                    ))
                                    .size(pal.fonts.small)
                                    .color(wt.text_primary),
                                );
                            }
                        });
                }
            });
        }
    } else if has_dirty && !wiz.dirty_confirmed {
        draw_wizard_card(ui, wt, |ui| {
            draw_info_banner(ui, &ex.unsaved_confirm, true, wt, pal);
            wiz_checkbox_pill(ui, &mut wiz.dirty_confirmed, &ex.finish_import, wt, pal);
        });
    }
}

fn draw_running_step_body(
    ui: &mut egui::Ui,
    wiz: &ExcelImportWizardState,
    ex: &ExcelStrings,
    wt: &WizardTheme,
    pal: &Palette,
) {
    let (done, total) = wiz.progress;
    let frac = (done as f32 / total.max(1) as f32).clamp(0.0, 1.0);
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
            ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.set_width((ui.available_width()).max(240.0));
                draw_progress_bar_styled(ui, frac, &fmt2(&ex.processing, done, total), wt, pal);
            });
        });
    paint_root_left_stripe(ui.painter(), frame_resp.response.rect, wt.accent);
}

fn draw_done_step_body(
    ui: &mut egui::Ui,
    wiz: &mut ExcelImportWizardState,
    app: &mut EditorApp,
    ex: &ExcelStrings,
    wt: &WizardTheme,
    pal: &Palette,
) {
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
            ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.set_width((ui.available_width()).max(240.0));
                ui.spacing_mut().item_spacing.y = 10.0;
                if let Some((rows, cols)) = wiz.summary_new {
                    ui.horizontal(|ui| {
                        draw_count_pill(ui, "✓", true, wt, pal);
                        ui.label(
                            egui::RichText::new(fmt2(&ex.imp_summary, rows, cols))
                                .color(wt.accent)
                                .strong(),
                        );
                    });
                }
                if let Some((rows, new_cols)) = wiz.summary_append {
                    ui.horizontal(|ui| {
                        draw_count_pill(ui, "✓", true, wt, pal);
                        ui.label(
                            egui::RichText::new(fmt2(&ex.append_summary, rows, new_cols))
                                .color(wt.accent)
                                .strong(),
                        );
                    });
                }
                if let Some(m) = &wiz.summary_merge {
                    let summary_txt = fmt3(&ex.merge_summary_fmt, m.inserted, m.updated, m.deleted)
                        .replace("{3}", &m.error_count.to_string());
                    ui.horizontal(|ui| {
                        draw_count_pill(ui, "✓", true, wt, pal);
                        ui.label(egui::RichText::new(summary_txt).color(wt.accent).strong());
                    });
                    ui.horizontal_wrapped(|ui| {
                        if !m.diffs.is_empty()
                            && wiz_small_action_button(ui, &ex.export_diffs_csv, wt).clicked()
                        {
                            if let Some(sp) = app
                                .new_file_dialog()
                                .set_file_name(&ex.default_diffs_csv_name)
                                .add_filter("CSV", &["csv"])
                                .save_file()
                            {
                                let sep = if app.locale.uses_decimal_comma() {
                                    ';'
                                } else {
                                    ','
                                };
                                let csv = merge_diffs_to_csv_localized(&m.diffs, sep, app.locale);
                                if let Err(err) = std::fs::write(sp, csv) {
                                    let msg =
                                        app.format_store_error(&nestor_store::StoreError::Io(err));
                                    wiz.error = Some(msg.clone());
                                    app.error_banner = Some(msg);
                                }
                            }
                        }
                        if !m.validation_errors.is_empty()
                            && wiz_small_action_button(ui, &ex.export_errors_csv, wt).clicked()
                        {
                            if let Some(sp) = app
                                .new_file_dialog()
                                .set_file_name(&ex.default_errors_csv_name)
                                .add_filter("CSV", &["csv"])
                                .save_file()
                            {
                                let sep = if app.locale.uses_decimal_comma() {
                                    ';'
                                } else {
                                    ','
                                };
                                let csv = validation_errors_to_csv_localized(
                                    &m.validation_errors,
                                    sep,
                                    app.locale,
                                );
                                if let Err(err) = std::fs::write(sp, csv) {
                                    let msg =
                                        app.format_store_error(&nestor_store::StoreError::Io(err));
                                    wiz.error = Some(msg.clone());
                                    app.error_banner = Some(msg);
                                }
                            }
                        }
                        if app.history.can_undo()
                            && wiz_small_action_button(ui, &ex.undo_import_btn, wt).clicked()
                        {
                            app.undo();
                        }
                    });
                } else if wiz.summary_append.is_some()
                    && app.history.can_undo()
                    && wiz_small_action_button(ui, &ex.undo_import_btn, wt).clicked()
                {
                    app.undo();
                }
                for w in &wiz.warnings {
                    draw_info_banner(ui, w, false, wt, pal);
                }
            });
        });
    paint_root_left_stripe(ui.painter(), frame_resp.response.rect, wt.accent);

    draw_wizard_card(ui, wt, |ui| {
        draw_section_label(ui, &ex.profile_section, wt);
        if wiz.profile_name_buf.is_empty() {
            wiz.profile_name_buf = app
                .document
                .schema
                .type_def(wiz.target_type)
                .map(|t| fmt1(&ex.profile_name_for_file, &t.name))
                .unwrap_or_else(|| ex.profile_name_default.clone());
        }
        ui.horizontal_wrapped(|ui| {
            wiz_inline_prefixed_text_edit(
                ui,
                "xl_done_profile_name",
                &ex.card_name_prefix,
                &mut wiz.profile_name_buf,
                220.0,
                wt,
                pal,
            );
            if wiz_small_action_button(ui, &ex.profile_save_btn, wt).clicked()
                && !wiz.profile_name_buf.trim().is_empty()
            {
                let cfg = snapshot_wizard_profile(wiz, &app.document);
                let tname = app
                    .document
                    .schema
                    .type_def(wiz.target_type)
                    .map(|t| t.name.clone())
                    .unwrap_or_default();
                app.save_import_profile(&wiz.profile_name_buf, &tname, &cfg);
            }
            if wiz_small_action_button(ui, &ex.profile_export_json, wt).clicked() {
                let cfg = snapshot_wizard_profile(wiz, &app.document);
                if let Ok(raw) = export_profile_json(&cfg) {
                    if let Some(jp) = app
                        .new_file_dialog()
                        .set_file_name(&ex.default_profile_json_name)
                        .add_filter("JSON", &["json"])
                        .save_file()
                    {
                        if let Err(err) = std::fs::write(jp, raw) {
                            let msg = app.format_store_error(&nestor_store::StoreError::Io(err));
                            wiz.error = Some(msg.clone());
                            app.error_banner = Some(msg);
                        }
                    }
                }
            }
        });
    });
}

#[derive(Clone)]
struct OriginLoadMsgs {
    no_source_selected: String,
    dirty_merged_summary: String,
    dirty_totals_summary: String,
    dirty_hidden_summary: String,
}

impl OriginLoadMsgs {
    fn from_excel(ex: &ExcelStrings) -> Self {
        Self {
            no_source_selected: ex.no_source_selected.clone(),
            dirty_merged_summary: ex.dirty_merged_summary.clone(),
            dirty_totals_summary: ex.dirty_totals_summary.clone(),
            dirty_hidden_summary: ex.dirty_hidden_summary.clone(),
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn prepare_origin_data(
    file_path: &Path,
    checked_sources: &[ExcelSourceInfo],
    has_header: bool,
    header_row: Option<usize>,
    dirty_opts: &DirtySheetOptions,
    fallback_col: &str,
    root_type: TypeId,
    msgs: &OriginLoadMsgs,
) -> Result<PreparedOriginData, String> {
    if checked_sources.is_empty() {
        return Err(msgs.no_source_selected.clone());
    }
    if checked_sources.len() == 1 {
        let src = &checked_sources[0].source;
        let mut dirty_notes = Vec::new();
        let single_preview = if src.kind == ExcelSourceKind::Sheet {
            let extras = preview_excel_sheet_dirty(
                file_path,
                &src.sheet_name,
                has_header,
                header_row,
                fallback_col,
                dirty_opts,
            )
            .map_err(|e| e.to_string())?;
            if extras.merged_cells_expanded > 0 {
                dirty_notes.push(fmt1(
                    &msgs.dirty_merged_summary,
                    extras.merged_cells_expanded,
                ));
            }
            if extras.ignored_total_rows > 0 {
                dirty_notes.push(fmt1(&msgs.dirty_totals_summary, extras.ignored_total_rows));
            }
            if extras.ignored_hidden_rows > 0 {
                dirty_notes.push(fmt1(&msgs.dirty_hidden_summary, extras.ignored_hidden_rows));
            }
            extras.preview
        } else {
            Some(
                preview_excel_source(file_path, src, has_header, header_row, fallback_col)
                    .map_err(|e| e.to_string())?,
            )
        };
        return Ok(PreparedOriginData {
            single_preview,
            dirty_notes,
            first_preview: None,
            multi_previews: Vec::new(),
            multi_specs: Vec::new(),
            multi_link_index: MultiSourceLinkIndex::default(),
        });
    }

    let refs: Vec<ExcelSourceRef> = checked_sources.iter().map(|s| s.source.clone()).collect();
    let (previews, link_index) = load_multi_source_previews_and_index(
        file_path,
        &refs,
        has_header,
        header_row,
        fallback_col,
    )
    .map_err(|e| e.to_string())?;
    let first_preview = previews.first().cloned();
    let mut multi = Vec::with_capacity(checked_sources.len());
    for (order_i, (info, prev)) in checked_sources.iter().zip(previews.iter()).enumerate() {
        let clean_name = info
            .source
            .table_name
            .as_deref()
            .and_then(|t| t.strip_prefix("tb"))
            .unwrap_or(&info.source.display_name)
            .to_string();
        multi.push(MultiSourceSpec {
            source: info.source.clone(),
            block_name: clean_name,
            has_header,
            header_row_1based: header_row,
            role: if order_i == 0 {
                MultiSourceRole::Root
            } else {
                MultiSourceRole::ChildOfImported {
                    parent_source_idx: 0,
                }
            },
            columns: prev.columns.clone(),
            existing_target_type: Some(root_type),
            append_columns: Vec::new(),
            link_source_col_idx: None,
            parent_key_col_idx: None,
            keep_unmatched_link_as_data: false,
            orphan_policy: OrphanPolicy::CreateEmptyParent,
        });
    }
    suggest_multi_source_relations_with_index(&link_index, &mut multi);
    Ok(PreparedOriginData {
        single_preview: None,
        dirty_notes: Vec::new(),
        first_preview,
        multi_previews: previews,
        multi_specs: multi,
        multi_link_index: link_index,
    })
}

fn apply_prepared_origin_data(wiz: &mut ExcelImportWizardState, data: PreparedOriginData) {
    wiz.preview = data.single_preview.or(data.first_preview);
    wiz.dirty_notes = data.dirty_notes;
    wiz.multi_previews = data.multi_previews;
    wiz.multi_specs = data.multi_specs;
    wiz.multi_link_index = data.multi_link_index;
    wiz.active_multi_col_tab = 0;
    wiz.active_multi_preview_tab = 0;
    wiz.merge_keys_seeded = false;
    wiz.preview_error = None;
    wiz.rebuild_multi_col_options();
    wiz.recompute_multi_link_summaries();
}

fn start_origin_load_worker(
    wiz: &mut ExcelImportWizardState,
    doc: &Document,
    fallback_col: &str,
    ex: &ExcelStrings,
    ctx: egui::Context,
) {
    let checked_indices: Vec<usize> = wiz
        .source_checked
        .iter()
        .enumerate()
        .filter_map(|(i, &c)| c.then_some(i))
        .collect();
    if checked_indices.is_empty() {
        return;
    }
    if checked_indices.len() == 1 {
        wiz.selected_sheet_idx = checked_indices[0];
    }
    let checked_sources: Vec<ExcelSourceInfo> = checked_indices
        .iter()
        .map(|&i| wiz.sources[i].clone())
        .collect();

    let (tx, rx) = mpsc::channel();
    wiz.worker_rx = Some(rx);
    wiz.origin_loading = true;
    wiz.preview_error = None;
    wiz.error = None;

    let path = wiz.file_path.clone();
    let has_header = wiz.has_header;
    let header_row = wiz.parsed_header_row();
    let dirty_opts = wiz.dirty_opts.clone();
    let fallback = fallback_col.to_string();
    let root_type = doc.schema.root_type;
    let msgs = OriginLoadMsgs::from_excel(ex);

    std::thread::spawn(move || {
        let res = prepare_origin_data(
            &path,
            &checked_sources,
            has_header,
            header_row,
            &dirty_opts,
            &fallback,
            root_type,
            &msgs,
        );
        let _ = tx.send(ExcelImportWorkerMsg::OriginLoaded(Box::new(res)));
        ctx.request_repaint();
    });
}

fn load_origin_previews(
    wiz: &mut ExcelImportWizardState,
    doc: &Document,
    fallback_col: &str,
    ex: &ExcelStrings,
) {
    let checked_indices: Vec<usize> = wiz
        .source_checked
        .iter()
        .enumerate()
        .filter_map(|(i, &c)| c.then_some(i))
        .collect();
    if checked_indices.is_empty() {
        return;
    }
    if checked_indices.len() == 1 {
        wiz.selected_sheet_idx = checked_indices[0];
    }
    let checked_sources: Vec<ExcelSourceInfo> = checked_indices
        .iter()
        .map(|&i| wiz.sources[i].clone())
        .collect();
    let msgs = OriginLoadMsgs::from_excel(ex);
    match prepare_origin_data(
        &wiz.file_path,
        &checked_sources,
        wiz.has_header,
        wiz.parsed_header_row(),
        &wiz.dirty_opts,
        fallback_col,
        doc.schema.root_type,
        &msgs,
    ) {
        Ok(data) => apply_prepared_origin_data(wiz, data),
        Err(err) => wiz.preview_error = Some(err),
    }
}

fn should_emit_progress(
    last_emit: &std::sync::Mutex<std::time::Instant>,
    done: usize,
    total: usize,
) -> bool {
    if done >= total {
        return true;
    }
    let now = std::time::Instant::now();
    last_emit
        .lock()
        .map(|mut prev| {
            if now.duration_since(*prev) >= std::time::Duration::from_millis(33) {
                *prev = now;
                true
            } else {
                false
            }
        })
        .unwrap_or(true)
}

fn start_multi_import_worker(
    wiz: &mut ExcelImportWizardState,
    currency_sym: &str,
    is_en: bool,
    default_sheet_name: &str,
    ctx: egui::Context,
) {
    wiz.cancel_flag = Arc::new(AtomicBool::new(false));
    let cancel = wiz.cancel_flag.clone();
    let (tx, rx) = mpsc::channel();
    wiz.worker_rx = Some(rx);
    wiz.error = None;
    wiz.step = ExcelImportStep::Running;

    let path = wiz.file_path.clone();
    let title = wiz
        .file_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(default_sheet_name)
        .to_string();
    let specs = wiz.multi_specs.clone();
    let curr = currency_sym.to_string();

    std::thread::spawn(move || {
        let last_emit =
            std::sync::Mutex::new(std::time::Instant::now() - std::time::Duration::from_secs(1));
        let res = import_excel_multi_new_document(
            &path,
            &title,
            &specs,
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
        let _ = tx.send(ExcelImportWorkerMsg::FinishedNew(Box::new(res)));
        ctx.request_repaint();
    });
}

fn start_multi_append_worker(
    wiz: &mut ExcelImportWizardState,
    doc: &Document,
    currency_sym: &str,
    is_en: bool,
    ctx: egui::Context,
) {
    wiz.cancel_flag = Arc::new(AtomicBool::new(false));
    let cancel = wiz.cancel_flag.clone();
    let (tx, rx) = mpsc::channel();
    wiz.worker_rx = Some(rx);
    wiz.error = None;
    wiz.step = ExcelImportStep::Running;

    let path = wiz.file_path.clone();
    let doc_clone = doc.clone();
    let specs = wiz.multi_specs.clone();
    let sel_rec = wiz.selected_grid_record;
    let curr = currency_sym.to_string();

    std::thread::spawn(move || {
        let last_emit =
            std::sync::Mutex::new(std::time::Instant::now() - std::time::Duration::from_secs(1));
        let res = build_multi_append_import_plan(
            &doc_clone,
            &path,
            &specs,
            sel_rec,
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
        let _ = tx.send(ExcelImportWorkerMsg::FinishedMultiAppend(Box::new(res)));
        ctx.request_repaint();
    });
}

fn start_import_worker(
    wiz: &mut ExcelImportWizardState,
    currency_sym: &str,
    is_en: bool,
    ctx: egui::Context,
) {
    let Some(prev) = &wiz.preview else {
        return;
    };
    wiz.cancel_flag = Arc::new(AtomicBool::new(false));
    let cancel = wiz.cancel_flag.clone();
    let (tx, rx) = mpsc::channel();
    wiz.worker_rx = Some(rx);
    wiz.error = None;
    wiz.step = ExcelImportStep::Running;

    let path = wiz.file_path.clone();
    let sheet = prev.sheet_name.clone();
    let block_name = wiz.root_block_name.clone();
    let has_header = wiz.has_header;
    let header_row = wiz.parsed_header_row();
    let cols = prev.columns.clone();
    let curr = currency_sym.to_string();

    std::thread::spawn(move || {
        let last_emit =
            std::sync::Mutex::new(std::time::Instant::now() - std::time::Duration::from_secs(1));
        let res = import_excel_new_document(
            &path,
            &sheet,
            &block_name,
            has_header,
            header_row,
            &cols,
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
        let _ = tx.send(ExcelImportWorkerMsg::FinishedNew(Box::new(res)));
        ctx.request_repaint();
    });
}

fn start_append_worker(
    wiz: &mut ExcelImportWizardState,
    doc: &Document,
    currency_sym: &str,
    is_en: bool,
    ctx: egui::Context,
) {
    let parent_id = doc
        .schema
        .parent_of_type(wiz.target_type)
        .and_then(|(ptid, _)| resolve_parent_for_child_block(doc, wiz.selected_grid_record, ptid));

    wiz.cancel_flag = Arc::new(AtomicBool::new(false));
    let cancel = wiz.cancel_flag.clone();
    let (tx, rx) = mpsc::channel();
    wiz.worker_rx = Some(rx);
    wiz.error = None;
    wiz.step = ExcelImportStep::Running;

    let path = wiz.file_path.clone();
    let doc_clone = doc.clone();
    let spec = AppendImportSpec {
        sheet_name: wiz.selected_sheet_name().to_string(),
        has_header: wiz.has_header,
        header_row_1based: wiz.parsed_header_row(),
        target_type: wiz.target_type,
        parent_id,
        position: wiz.position,
        replace_all_formulas: wiz.replace_all_formulas,
        currency_symbol: currency_sym.to_string(),
        is_en,
        columns: wiz.append_mappings.clone(),
    };

    std::thread::spawn(move || {
        let last_emit =
            std::sync::Mutex::new(std::time::Instant::now() - std::time::Duration::from_secs(1));
        let res = build_append_import_plan(
            &doc_clone,
            &path,
            &spec,
            &|done, total| {
                if should_emit_progress(&last_emit, done, total) {
                    let _ = tx.send(ExcelImportWorkerMsg::Progress(done, total));
                    ctx.request_repaint();
                }
            },
            &cancel,
        );
        let _ = tx.send(ExcelImportWorkerMsg::FinishedAppend(Box::new(res)));
        ctx.request_repaint();
    });
}

fn start_export_worker(wiz: &mut ExcelExportWizardState, app: &EditorApp, ctx: egui::Context) {
    wiz.cancel_flag = Arc::new(AtomicBool::new(false));
    let cancel = wiz.cancel_flag.clone();
    let (tx, rx) = mpsc::channel();
    wiz.worker_rx = Some(rx);
    wiz.error = None;
    wiz.step = ExcelExportStep::Running;

    let doc = app.document.clone();
    let view = app.view.clone();
    let cache = app.view_cache.clone();
    let dest = wiz.dest_path.clone();
    let opts = wiz.opts.clone();

    std::thread::spawn(move || {
        let last_emit =
            std::sync::Mutex::new(std::time::Instant::now() - std::time::Duration::from_secs(1));
        let res = export_document_to_xlsx(
            &doc,
            &view,
            Some(&cache),
            &dest,
            &opts,
            &|done, total| {
                if should_emit_progress(&last_emit, done, total) {
                    let _ = tx.send(ExcelExportWorkerMsg::Progress(done, total));
                    ctx.request_repaint();
                }
            },
            &cancel,
        );
        let _ = tx.send(ExcelExportWorkerMsg::Finished(res));
        ctx.request_repaint();
    });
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
        version: 1,
        mode: mode.to_string(),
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
