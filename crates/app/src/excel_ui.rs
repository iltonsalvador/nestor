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

use crate::menu::{primary_green_button, secondary_button};
use crate::state::EditorApp;
use crate::theme::Palette;
use nestor_core::{Document, FieldId, RecordId, TypeId};
use nestor_i18n::{fmt1, fmt2, fmt3, ExcelStrings, Locale};
use nestor_import_export::{
    build_append_import_plan, build_append_mappings, build_export_reimport_profile,
    build_merge_column_configs, build_merge_import_plan, build_multi_append_import_plan,
    count_append_key_duplicates, export_document_to_xlsx, export_profile_json,
    import_excel_multi_new_document, import_excel_new_document, import_profile_json,
    inspect_target_field_formula_kind, merge_diffs_to_csv, preflight_excel_export,
    preview_excel_sheet_dirty, preview_excel_source, reconcile_profile_with_sheet,
    suggest_merge_keys, suggest_multi_source_relations, validate_multi_source_link,
    validation_errors_to_csv, AppendColumnAction, AppendDuplicateCheck, AppendImportColumn,
    AppendImportOutcome, AppendImportSpec, DirtySheetOptions, ExcelColumnTypeChoice,
    ExcelExportOptions, ExcelExportResult, ExcelImportReport, ExcelSheetPreview, ExcelSourceInfo,
    ExcelSourceKind, FormulaImportPolicy, ImportErrorPolicy, ImportExportError,
    ImportProfileConfig, InsertPosition, MergeColumnConfig, MergeDuplicateDocPolicy,
    MergeDuplicateSheetPolicy, MergeExistingPolicy, MergeKeyColumn, MergeMissingPolicy,
    MergeNewPolicy, MergeOutcome, MergeSourceSpec, MultiAppendOutcome, MultiSourceRole,
    MultiSourceSpec, OrphanPolicy, ParentKeyFallback, ProfileColumnConfig, ProfileReconcileReport,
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

pub enum ExcelImportWorkerMsg {
    Progress(usize, usize),
    FinishedNew(Box<Result<ExcelImportReport, ImportExportError>>),
    FinishedAppend(Box<Result<AppendImportOutcome, ImportExportError>>),
    FinishedMultiAppend(Box<Result<MultiAppendOutcome, ImportExportError>>),
    FinishedMerge(Box<Result<MergeOutcome, ImportExportError>>),
}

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
    pub merge_preview_cache: Option<MergeOutcome>,
    pub highlight_merge_changes: bool,
    pub error_policy: ImportErrorPolicy,
    pub create_backup: bool,
    pub pending_backup_path: Option<PathBuf>,
    pub profile_name_buf: String,
    pub selected_profile_name: Option<String>,
    pub reconcile_report: Option<ProfileReconcileReport>,
    pub multi_specs: Vec<MultiSourceSpec>,
    pub active_multi_col_tab: usize,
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
            merge_preview_cache: None,
            highlight_merge_changes: true,
            error_policy: ImportErrorPolicy::AbortAll,
            create_backup: true,
            pending_backup_path: None,
            profile_name_buf: String::new(),
            selected_profile_name: None,
            reconcile_report: None,
            multi_specs: Vec::new(),
            active_multi_col_tab: 0,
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
}

impl ExcelExportWizardState {
    #[must_use]
    pub fn new(dest_path: PathBuf, is_en: bool, doc: &Document) -> Self {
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
        let stem = dest_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("planilha");
        let save_profile_name = if is_en {
            format!("Reimport {stem}")
        } else {
            format!("Reimportar {stem}")
        };
        Self {
            step: ExcelExportStep::Options,
            dest_path,
            opts: ExcelExportOptions {
                is_en,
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
    let is_en = app.locale == Locale::En;
    let fallback_col = t.schema_defaults.fallback_column_prefix.clone();
    let currency_sym = t.ribbon.currency_symbol.clone();
    let has_dirty = app.has_unsaved_changes();

    let Some(mut wiz) = app.excel_import.take() else {
        return;
    };

    let mut finished_new: Option<Result<ExcelImportReport, ImportExportError>> = None;
    let mut finished_append: Option<Result<AppendImportOutcome, ImportExportError>> = None;
    let mut finished_multi_append: Option<Result<MultiAppendOutcome, ImportExportError>> = None;
    let mut finished_merge: Option<Result<MergeOutcome, ImportExportError>> = None;
    if let Some(rx) = &wiz.worker_rx {
        while let Ok(msg) = rx.try_recv() {
            match msg {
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
        ctx.request_repaint();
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

    let title = ex.imp_title.clone();
    egui::Window::new(title)
        .id(egui::Id::new("excel_import_wizard_win"))
        .order(egui::Order::Foreground)
        .collapsible(false)
        .resizable(true)
        .default_size([740.0, 520.0])
        .min_width(560.0)
        .min_height(420.0)
        .show(ctx, |ui| {
            ui.label(
                egui::RichText::new(wiz.file_path.display().to_string())
                    .size(pal.fonts.small)
                    .color(pal.text_muted),
            );
            ui.add_space(4.0);
            draw_step_strip(
                ui,
                &[
                    (ex.step_origin.as_str(), wiz.step == ExcelImportStep::Origin),
                    (
                        ex.step_destination.as_str(),
                        wiz.step == ExcelImportStep::Destination,
                    ),
                    (
                        ex.step_columns.as_str(),
                        wiz.step == ExcelImportStep::Columns,
                    ),
                    (
                        ex.step_preview.as_str(),
                        wiz.step == ExcelImportStep::Preview
                            || wiz.step == ExcelImportStep::Running,
                    ),
                    (ex.step_done.as_str(), wiz.step == ExcelImportStep::Done),
                ],
                pal,
            );
            ui.separator();

            if let Some(err) = &wiz.error {
                ui.colored_label(pal.invalid_fg, err);
                ui.add_space(4.0);
            }

            match wiz.step {
                ExcelImportStep::Origin => {
                    let selected_cnt = wiz.source_checked.iter().filter(|&&c| c).count();
                    ui.strong(fmt1(&ex.multi_source_title, selected_cnt));
                    ui.add_space(4.0);
                    egui::ScrollArea::vertical()
                        .max_height(210.0)
                        .show(ui, |ui| {
                            let mut current_sheet: Option<String> = None;
                            for idx in 0..wiz.sources.len() {
                                let info = &wiz.sources[idx];
                                let is_table = info.source.kind == ExcelSourceKind::Table;
                                if current_sheet.as_deref() != Some(&info.source.sheet_name) {
                                    current_sheet = Some(info.source.sheet_name.clone());
                                }
                                let kind_badge = if is_table {
                                    &ex.source_kind_table
                                } else {
                                    &ex.source_kind_sheet
                                };
                                let label = format!(
                                    "[{}] {} ({}×{})",
                                    kind_badge,
                                    info.source.display_name,
                                    info.used_rows,
                                    info.used_cols
                                );
                                ui.horizontal(|ui| {
                                    if is_table {
                                        ui.add_space(18.0);
                                    }
                                    if ui.checkbox(&mut wiz.source_checked[idx], label).changed() {
                                        if let Some(first_checked) =
                                            wiz.source_checked.iter().position(|&c| c)
                                        {
                                            wiz.selected_sheet_idx = first_checked;
                                            let first_info = &wiz.sources[first_checked];
                                            wiz.root_block_name = first_info
                                                .source
                                                .table_name
                                                .as_deref()
                                                .and_then(|t| t.strip_prefix("tb"))
                                                .unwrap_or(&first_info.source.display_name)
                                                .to_string();
                                            wiz.header_row_text =
                                                first_info.first_row_1based.to_string();
                                        }
                                        wiz.preview = None;
                                        wiz.append_mappings.clear();
                                        wiz.multi_specs.clear();
                                    }
                                });
                            }
                        });
                    ui.add_space(6.0);
                    if ui.checkbox(&mut wiz.has_header, &ex.has_header).changed() {
                        wiz.preview = None;
                        wiz.append_mappings.clear();
                        wiz.multi_specs.clear();
                    }
                    ui.add_enabled_ui(wiz.has_header, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(&ex.header_row_label);
                            if ui
                                .add(
                                    egui::TextEdit::singleline(&mut wiz.header_row_text)
                                        .desired_width(64.0),
                                )
                                .changed()
                            {
                                wiz.preview = None;
                                wiz.append_mappings.clear();
                                wiz.multi_specs.clear();
                            }
                        });
                    });
                    ui.add_space(4.0);
                    ui.label(egui::RichText::new(&ex.dirty_opts_label).size(pal.fonts.small));
                    ui.horizontal_wrapped(|ui| {
                        ui.checkbox(&mut wiz.dirty_opts.expand_merged_cells, &ex.dirty_merged);
                        ui.checkbox(
                            &mut wiz.dirty_opts.merge_double_header,
                            &ex.dirty_double_header,
                        );
                        ui.checkbox(&mut wiz.dirty_opts.ignore_total_rows, &ex.dirty_totals);
                        ui.checkbox(&mut wiz.dirty_opts.ignore_hidden_rows, &ex.dirty_hidden);
                        ui.checkbox(
                            &mut wiz.dirty_opts.preserve_leading_zeros_text,
                            &ex.dirty_leading_zeros,
                        );
                    });

                    // Perfis salvos no .eda + JSON portátil (`I78`, `I104`)
                    if !app.document.import_profiles.is_empty() || true {
                        ui.add_space(4.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.label(&ex.profile_load_label);
                            let cur_p = wiz
                                .selected_profile_name
                                .as_deref()
                                .unwrap_or("-");
                            let saved_profiles = app.document.import_profiles.clone();
                            egui::ComboBox::from_id_salt("xl_saved_profile_pick")
                                .selected_text(cur_p)
                                .show_ui(ui, |ui| {
                                    for p in &saved_profiles {
                                        if ui
                                            .selectable_label(
                                                wiz.selected_profile_name.as_deref()
                                                    == Some(p.name.as_str()),
                                                &p.name,
                                            )
                                            .clicked()
                                        {
                                            if let Ok(cfg) = import_profile_json(&p.config_json) {
                                                apply_profile_config_to_wizard(
                                                    &mut wiz,
                                                    &app.document,
                                                    &p.name,
                                                    &cfg,
                                                    &fallback_col,
                                                );
                                            }
                                        }
                                    }
                                });
                            if secondary_button(ui, &ex.profile_import_json, pal).clicked() {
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
                                                    .unwrap_or("Perfil");
                                                apply_profile_config_to_wizard(
                                                    &mut wiz,
                                                    &app.document,
                                                    nm,
                                                    &cfg,
                                                    &fallback_col,
                                                );
                                            }
                                            Err(e) => wiz.error = Some(app.format_ie_error(&e)),
                                        }
                                    }
                                }
                            }
                        });
                    }
                    if let Some(rec_rep) = &wiz.reconcile_report {
                        if !rec_rep.new_sheet_columns.is_empty()
                            || !rec_rep.missing_sheet_columns.is_empty()
                            || !rec_rep.missing_schema_targets.is_empty()
                        {
                            ui.colored_label(
                                pal.text_muted,
                                format!(
                                    "Reconciliação: +{} nova(s), -{} ausente(s), {} alvo(s) removido(s).",
                                    rec_rep.new_sheet_columns.len(),
                                    rec_rep.missing_sheet_columns.len(),
                                    rec_rep.missing_schema_targets.len()
                                ),
                            );
                        }
                    }

                    ui.add_space(8.0);
                    ui.separator();
                    let can_origin_next = wiz.source_checked.iter().any(|&c| c);
                    ui.horizontal(|ui| {
                        if secondary_button(ui, &ex.cancel, pal).clicked() {
                            keep_open = false;
                        }
                        ui.add_enabled_ui(can_origin_next, |ui| {
                            if primary_green_button(ui, &ex.next, pal).clicked() {
                                load_origin_previews(&mut wiz, &app.document, &fallback_col);
                                if wiz.preview_error.is_none() {
                                    wiz.step = ExcelImportStep::Destination;
                                }
                            }
                        });
                    });
                    if let Some(perr) = &wiz.preview_error {
                        ui.colored_label(pal.invalid_fg, perr);
                    }
                }
                ExcelImportStep::Destination => {
                    ui.horizontal(|ui| {
                        ui.radio_value(&mut wiz.mode, ExcelImportMode::NewFile, &ex.mode_new_file);
                        ui.radio_value(
                            &mut wiz.mode,
                            ExcelImportMode::AppendCurrent,
                            &ex.mode_append,
                        );
                        ui.radio_value(&mut wiz.mode, ExcelImportMode::Merge, &ex.mode_merge);
                    });
                    ui.add_space(8.0);

                    let mut can_next = true;
                    match wiz.mode {
                        ExcelImportMode::NewFile => {
                            if !wiz.is_multi() {
                                ui.horizontal(|ui| {
                                    ui.label(&ex.block_name_label);
                                    ui.add(
                                        egui::TextEdit::singleline(&mut wiz.root_block_name)
                                            .desired_width(240.0),
                                    );
                                });
                            }
                        }
                        ExcelImportMode::AppendCurrent => {
                            if !wiz.is_multi() {
                                let ordered = app.document.schema.preorder_types();
                                let cur_label = app
                                    .document
                                    .schema
                                    .block_path(wiz.target_type)
                                    .join(" › ");
                                ui.horizontal(|ui| {
                                    ui.label(&ex.target_block_label);
                                    egui::ComboBox::from_id_salt("xl_append_target_block")
                                        .selected_text(cur_label)
                                        .show_ui(ui, |ui| {
                                            for (tid, _) in &ordered {
                                                let path_lbl =
                                                    app.document.schema.block_path(*tid).join(" › ");
                                                if ui
                                                    .selectable_value(
                                                        &mut wiz.target_type,
                                                        *tid,
                                                        path_lbl,
                                                    )
                                                    .clicked()
                                                {
                                                    wiz.append_mappings.clear();
                                                    wiz.dup_check_col_idx = None;
                                                    wiz.dup_check_count = 0;
                                                }
                                            }
                                        });
                                });

                                if let Some((parent_tid, _)) =
                                    app.document.schema.parent_of_type(wiz.target_type)
                                {
                                    let parent_rec_opt = resolve_parent_for_child_block(
                                        &app.document,
                                        wiz.selected_grid_record,
                                        parent_tid,
                                    );
                                    if let Some(pid) = parent_rec_opt {
                                        let p_label = app.document.readable_record_address(pid);
                                        ui.label(
                                            egui::RichText::new(fmt1(
                                                &ex.under_selected_parent,
                                                p_label,
                                            ))
                                            .color(pal.text_accent),
                                        );
                                    } else {
                                        can_next = false;
                                        let pname = app
                                            .document
                                            .schema
                                            .type_def(parent_tid)
                                            .map(|t| t.name.clone())
                                            .unwrap_or_default();
                                        ui.colored_label(
                                            pal.invalid_fg,
                                            fmt1(&ex.missing_parent_warn, pname),
                                        );
                                    }
                                }

                                ui.add_space(4.0);
                                let selected_same_block = wiz.selected_grid_record.filter(|&rid| {
                                    app.document
                                        .record(rid)
                                        .is_some_and(|r| r.type_id == wiz.target_type)
                                });
                                ui.horizontal(|ui| {
                                    ui.label(&ex.insert_pos_label);
                                    if ui
                                        .radio(
                                            matches!(wiz.position, InsertPosition::EndOfBlock),
                                            &ex.insert_at_end,
                                        )
                                        .clicked()
                                    {
                                        wiz.position = InsertPosition::EndOfBlock;
                                    }
                                    if let Some(srid) = selected_same_block {
                                        if ui
                                            .radio(
                                                matches!(
                                                    wiz.position,
                                                    InsertPosition::AfterRecord(_)
                                                ),
                                                &ex.insert_after_sel,
                                            )
                                            .clicked()
                                        {
                                            wiz.position = InsertPosition::AfterRecord(srid);
                                        }
                                    }
                                });
                            }
                        }
                        ExcelImportMode::Merge => {
                            let ordered = app.document.schema.preorder_types();
                            let cur_label =
                                app.document.schema.block_path(wiz.target_type).join(" › ");
                            ui.horizontal(|ui| {
                                ui.label(&ex.target_block_label);
                                egui::ComboBox::from_id_salt("xl_merge_target_block")
                                    .selected_text(cur_label)
                                    .show_ui(ui, |ui| {
                                        for (tid, _) in &ordered {
                                            let path_lbl =
                                                app.document.schema.block_path(*tid).join(" › ");
                                            if ui
                                                .selectable_value(
                                                    &mut wiz.target_type,
                                                    *tid,
                                                    path_lbl,
                                                )
                                                .clicked()
                                            {
                                                wiz.merge_cols.clear();
                                                wiz.merge_keys.clear();
                                                wiz.merge_preview_cache = None;
                                            }
                                        }
                                    });
                            });
                            ui.add_space(4.0);
                            if let Some(prev) = &wiz.preview {
                                if wiz.merge_keys.is_empty() {
                                    wiz.merge_keys = suggest_merge_keys(
                                        &app.document,
                                        wiz.target_type,
                                        &prev.columns,
                                    );
                                }
                                let target_fields: Vec<(FieldId, String)> = app
                                    .document
                                    .schema
                                    .type_def(wiz.target_type)
                                    .map(|td| {
                                        td.scalar_fields()
                                            .map(|f| (f.id, f.name.clone()))
                                            .collect()
                                    })
                                    .unwrap_or_default();
                                ui.label(&ex.match_keys_label);
                                ui.horizontal_wrapped(|ui| {
                                    for c in &prev.columns {
                                        let active_pos = wiz
                                            .merge_keys
                                            .iter()
                                            .position(|k| k.source_index == c.source_index);
                                        let mut checked = active_pos.is_some();
                                        if ui.checkbox(&mut checked, &c.source_name).changed() {
                                            wiz.merge_preview_cache = None;
                                            if checked {
                                                let matched_fid = if c
                                                    .source_name
                                                    .trim()
                                                    .eq_ignore_ascii_case("uid")
                                                {
                                                    None
                                                } else {
                                                    target_fields
                                                        .iter()
                                                        .find(|(_, nm)| {
                                                            nm.eq_ignore_ascii_case(
                                                                c.source_name.trim(),
                                                            )
                                                        })
                                                        .map(|(fid, _)| *fid)
                                                        .or_else(|| {
                                                            target_fields
                                                                .first()
                                                                .map(|(fid, _)| *fid)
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
                                                            .find(|(id, _)| *id == fid)
                                                            .map(|(_, nm)| nm.as_str())
                                                    })
                                                    .unwrap_or(ex.match_key_uid.as_str());
                                                egui::ComboBox::from_id_salt(("mk_tf", pi))
                                                    .selected_text(cur_tf)
                                                    .show_ui(ui, |ui| {
                                                        ui.selectable_value(
                                                            &mut wiz.merge_keys[pi].target_field,
                                                            None,
                                                            &ex.match_key_uid,
                                                        );
                                                        for (fid, nm) in &target_fields {
                                                            ui.selectable_value(
                                                                &mut wiz.merge_keys[pi].target_field,
                                                                Some(*fid),
                                                                nm,
                                                            );
                                                        }
                                                    });
                                            }
                                        }
                                    }
                                });
                                if wiz.merge_keys.is_empty() {
                                    can_next = false;
                                }
                            }
                            ui.add_space(4.0);
                            ui.horizontal_wrapped(|ui| {
                                ui.label(&ex.merge_existing_label);
                                for (pol, lbl) in [
                                    (MergeExistingPolicy::OverwriteAll, &ex.merge_ex_overwrite_all),
                                    (
                                        MergeExistingPolicy::OverwriteNonEmpty,
                                        &ex.merge_ex_overwrite_non_empty,
                                    ),
                                    (MergeExistingPolicy::FillEmptyOnly, &ex.merge_ex_fill_empty),
                                    (MergeExistingPolicy::DoNotChange, &ex.merge_ex_keep),
                                ] {
                                    if ui
                                        .radio(wiz.merge_existing_policy == pol, lbl)
                                        .clicked()
                                    {
                                        wiz.merge_existing_policy = pol;
                                        wiz.merge_preview_cache = None;
                                    }
                                }
                            });
                            ui.horizontal(|ui| {
                                ui.label(&ex.merge_new_label);
                                if ui
                                    .radio(
                                        wiz.merge_new_policy == MergeNewPolicy::Create,
                                        &ex.merge_new_create,
                                    )
                                    .clicked()
                                {
                                    wiz.merge_new_policy = MergeNewPolicy::Create;
                                    wiz.merge_preview_cache = None;
                                }
                                if ui
                                    .radio(
                                        wiz.merge_new_policy == MergeNewPolicy::Ignore,
                                        &ex.merge_new_ignore,
                                    )
                                    .clicked()
                                {
                                    wiz.merge_new_policy = MergeNewPolicy::Ignore;
                                    wiz.merge_preview_cache = None;
                                }
                            });
                            ui.horizontal(|ui| {
                                ui.label(&ex.merge_missing_label);
                                if ui
                                    .radio(
                                        wiz.merge_missing_policy == MergeMissingPolicy::Keep,
                                        &ex.merge_miss_keep,
                                    )
                                    .clicked()
                                {
                                    wiz.merge_missing_policy = MergeMissingPolicy::Keep;
                                    wiz.merge_preview_cache = None;
                                }
                                if ui
                                    .radio(
                                        wiz.merge_missing_policy == MergeMissingPolicy::Delete,
                                        &ex.merge_miss_delete,
                                    )
                                    .clicked()
                                {
                                    wiz.merge_missing_policy = MergeMissingPolicy::Delete;
                                    wiz.create_backup = true;
                                    wiz.merge_delete_confirmed = false;
                                    wiz.merge_preview_cache = None;
                                }
                            });
                            ui.horizontal(|ui| {
                                ui.label(&ex.error_policy_label);
                                ui.radio_value(
                                    &mut wiz.error_policy,
                                    ImportErrorPolicy::AbortAll,
                                    &ex.err_pol_abort,
                                );
                                ui.radio_value(
                                    &mut wiz.error_policy,
                                    ImportErrorPolicy::ImportValidOnly,
                                    &ex.err_pol_valid,
                                );
                            });
                            let force_bak = wiz.merge_missing_policy == MergeMissingPolicy::Delete;
                            if force_bak {
                                wiz.create_backup = true;
                            }
                            ui.add_enabled(
                                !force_bak,
                                egui::Checkbox::new(&mut wiz.create_backup, &ex.auto_backup_check),
                            );
                        }
                    }

                    if wiz.is_multi() {
                        ui.label(
                            egui::RichText::new(&ex.single_root_hint)
                                .size(pal.fonts.small)
                                .color(pal.text_muted),
                        );
                        ui.add_space(4.0);
                        let src_names: Vec<String> = wiz
                            .multi_specs
                            .iter()
                            .map(|s| s.block_name.clone())
                            .collect();
                        let doc_types = app.document.schema.preorder_types();
                        let len = wiz.multi_specs.len();
                        let mut new_root_idx: Option<usize> = None;
                        egui::ScrollArea::vertical()
                            .max_height(240.0)
                            .show(ui, |ui| {
                                for idx in 0..len {
                                    ui.group(|ui| {
                                        let disp = wiz.multi_specs[idx]
                                            .source
                                            .display_name
                                            .clone();
                                        ui.horizontal(|ui| {
                                            ui.strong(&disp);
                                            if wiz.mode == ExcelImportMode::NewFile {
                                                ui.label(&ex.block_name_label);
                                                ui.add(
                                                    egui::TextEdit::singleline(
                                                        &mut wiz.multi_specs[idx].block_name,
                                                    )
                                                    .desired_width(140.0),
                                                );
                                            } else {
                                                let cur_tid = wiz.multi_specs[idx]
                                                    .existing_target_type
                                                    .unwrap_or(app.document.schema.root_type);
                                                let lbl = app
                                                    .document
                                                    .schema
                                                    .block_path(cur_tid)
                                                    .join(" › ");
                                                egui::ComboBox::from_id_salt((
                                                    "xl_multi_dst",
                                                    idx,
                                                ))
                                                .selected_text(lbl)
                                                .show_ui(ui, |ui| {
                                                    for (tid, _) in &doc_types {
                                                        let path_lbl = app
                                                            .document
                                                            .schema
                                                            .block_path(*tid)
                                                            .join(" › ");
                                                        let mut sel = cur_tid;
                                                        if ui
                                                            .selectable_value(
                                                                &mut sel,
                                                                *tid,
                                                                path_lbl,
                                                            )
                                                            .clicked()
                                                        {
                                                            wiz.multi_specs[idx]
                                                                .existing_target_type = Some(*tid);
                                                            wiz.multi_specs[idx]
                                                                .append_columns =
                                                                build_append_mappings(
                                                                    &app.document,
                                                                    *tid,
                                                                    &wiz.multi_specs[idx].columns,
                                                                );
                                                        }
                                                    }
                                                });
                                            }
                                            ui.label(&ex.role_label);
                                            let is_root = matches!(
                                                wiz.multi_specs[idx].role,
                                                MultiSourceRole::Root
                                            );
                                            let role_lbl = if is_root {
                                                fmt1(
                                                    &ex.role_root,
                                                    wiz.multi_specs[idx].block_name.as_str(),
                                                )
                                            } else {
                                                ex.role_child_of.clone()
                                            };
                                            egui::ComboBox::from_id_salt(("xl_multi_role", idx))
                                                .selected_text(role_lbl)
                                                .show_ui(ui, |ui| {
                                                    if ui
                                                        .selectable_label(
                                                            is_root,
                                                            fmt1(
                                                                &ex.role_root,
                                                                wiz.multi_specs[idx]
                                                                    .block_name
                                                                    .as_str(),
                                                            ),
                                                        )
                                                        .clicked()
                                                    {
                                                        new_root_idx = Some(idx);
                                                    }
                                                    if ui
                                                        .selectable_label(
                                                            !is_root,
                                                            &ex.role_child_of,
                                                        )
                                                        .clicked()
                                                        && is_root
                                                        && len > 1
                                                    {
                                                        let other = usize::from(idx == 0);
                                                        wiz.multi_specs[idx].role =
                                                            MultiSourceRole::ChildOfImported {
                                                                parent_source_idx: other,
                                                            };
                                                    }
                                                });
                                        });

                                        if let MultiSourceRole::ChildOfImported {
                                            parent_source_idx,
                                        } = wiz.multi_specs[idx].role
                                        {
                                            let p_idx = parent_source_idx.min(len - 1);
                                            let link_col_names: Vec<(usize, String)> = wiz
                                                .multi_specs[idx]
                                                .columns
                                                .iter()
                                                .map(|c| (c.source_index, c.target_name.clone()))
                                                .collect();
                                            let pkey_col_names: Vec<(usize, String)> = wiz
                                                .multi_specs[p_idx]
                                                .columns
                                                .iter()
                                                .map(|c| (c.source_index, c.target_name.clone()))
                                                .collect();
                                            ui.horizontal_wrapped(|ui| {
                                                ui.label(&ex.parent_source_label);
                                                let mut next_parent = p_idx;
                                                egui::ComboBox::from_id_salt((
                                                    "xl_multi_par",
                                                    idx,
                                                ))
                                                .selected_text(&src_names[p_idx])
                                                .show_ui(ui, |ui| {
                                                    for (pi, pnm) in
                                                        src_names.iter().enumerate()
                                                    {
                                                        if pi != idx {
                                                            ui.selectable_value(
                                                                &mut next_parent,
                                                                pi,
                                                                pnm,
                                                            );
                                                        }
                                                    }
                                                });
                                                if next_parent != p_idx {
                                                    wiz.multi_specs[idx].role =
                                                        MultiSourceRole::ChildOfImported {
                                                            parent_source_idx: next_parent,
                                                        };
                                                }

                                                ui.label(&ex.link_col_source);
                                                let cur_l = wiz.multi_specs[idx]
                                                    .link_source_col_idx
                                                    .and_then(|si| {
                                                        link_col_names
                                                            .iter()
                                                            .find(|(c, _)| *c == si)
                                                            .map(|(_, n)| n.as_str())
                                                    })
                                                    .unwrap_or("-");
                                                egui::ComboBox::from_id_salt((
                                                    "xl_multi_lcol",
                                                    idx,
                                                ))
                                                .selected_text(cur_l)
                                                .show_ui(ui, |ui| {
                                                    for (si, nm) in &link_col_names {
                                                        ui.selectable_value(
                                                            &mut wiz.multi_specs[idx]
                                                                .link_source_col_idx,
                                                            Some(*si),
                                                            nm,
                                                        );
                                                    }
                                                });

                                                ui.label(&ex.link_col_parent);
                                                let cur_pk = wiz.multi_specs[idx]
                                                    .parent_key_col_idx
                                                    .and_then(|si| {
                                                        pkey_col_names
                                                            .iter()
                                                            .find(|(c, _)| *c == si)
                                                            .map(|(_, n)| n.as_str())
                                                    })
                                                    .unwrap_or("-");
                                                egui::ComboBox::from_id_salt((
                                                    "xl_multi_pcol",
                                                    idx,
                                                ))
                                                .selected_text(cur_pk)
                                                .show_ui(ui, |ui| {
                                                    for (si, nm) in &pkey_col_names {
                                                        ui.selectable_value(
                                                            &mut wiz.multi_specs[idx]
                                                                .parent_key_col_idx,
                                                            Some(*si),
                                                            nm,
                                                        );
                                                    }
                                                });
                                            });
                                            let val_sum = validate_multi_source_link(
                                                &wiz.file_path,
                                                &wiz.multi_specs[idx],
                                                &wiz.multi_specs[p_idx],
                                            );
                                            ui.horizontal(|ui| {
                                                ui.label(
                                                    egui::RichText::new(fmt2(
                                                        &ex.link_match_stats,
                                                        val_sum.matched_rows,
                                                        val_sum.total_child_rows,
                                                    ))
                                                    .size(pal.fonts.small)
                                                    .color(if val_sum.orphan_rows == 0 {
                                                        pal.text_accent
                                                    } else {
                                                        pal.text_muted
                                                    }),
                                                );
                                                ui.label(&ex.orphan_policy_label);
                                                let o_lbl = match wiz.multi_specs[idx]
                                                    .orphan_policy
                                                {
                                                    OrphanPolicy::CreateEmptyParent => {
                                                        &ex.orphan_create
                                                    }
                                                    OrphanPolicy::Ignore => &ex.orphan_ignore,
                                                    OrphanPolicy::Error => &ex.orphan_error,
                                                };
                                                egui::ComboBox::from_id_salt((
                                                    "xl_multi_orph",
                                                    idx,
                                                ))
                                                .selected_text(o_lbl)
                                                .show_ui(ui, |ui| {
                                                    ui.selectable_value(
                                                        &mut wiz.multi_specs[idx].orphan_policy,
                                                        OrphanPolicy::CreateEmptyParent,
                                                        &ex.orphan_create,
                                                    );
                                                    ui.selectable_value(
                                                        &mut wiz.multi_specs[idx].orphan_policy,
                                                        OrphanPolicy::Ignore,
                                                        &ex.orphan_ignore,
                                                    );
                                                    ui.selectable_value(
                                                        &mut wiz.multi_specs[idx].orphan_policy,
                                                        OrphanPolicy::Error,
                                                        &ex.orphan_error,
                                                    );
                                                });
                                            });
                                        }
                                    });
                                }
                            });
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
                        }
                        if !wiz
                            .multi_specs
                            .iter()
                            .any(|s| matches!(s.role, MultiSourceRole::Root))
                        {
                            can_next = false;
                        }
                    }

                    ui.separator();
                    ui.horizontal(|ui| {
                        if secondary_button(ui, &ex.back, pal).clicked() {
                            wiz.step = ExcelImportStep::Origin;
                        }
                        ui.add_enabled_ui(can_next, |ui| {
                            if primary_green_button(ui, &ex.next, pal).clicked() {
                                if !wiz.is_multi()
                                    && wiz.mode == ExcelImportMode::AppendCurrent
                                    && wiz.append_mappings.is_empty()
                                {
                                    if let Some(prev) = &wiz.preview {
                                        wiz.append_mappings = build_append_mappings(
                                            &app.document,
                                            wiz.target_type,
                                            &prev.columns,
                                        );
                                    }
                                } else if !wiz.is_multi() && wiz.mode == ExcelImportMode::Merge {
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
                                    wiz.merge_preview_cache = None;
                                } else if wiz.is_multi()
                                    && wiz.mode == ExcelImportMode::AppendCurrent
                                {
                                    for sp in &mut wiz.multi_specs {
                                        if sp.append_columns.is_empty() {
                                            let tid = sp
                                                .existing_target_type
                                                .unwrap_or(app.document.schema.root_type);
                                            sp.existing_target_type = Some(tid);
                                            sp.append_columns = build_append_mappings(
                                                &app.document,
                                                tid,
                                                &sp.columns,
                                            );
                                        }
                                    }
                                }
                                wiz.step = ExcelImportStep::Columns;
                            }
                        });
                        if secondary_button(ui, &ex.cancel, pal).clicked() {
                            keep_open = false;
                        }
                    });
                }
                ExcelImportStep::Columns => {
                    if wiz.is_multi() && !wiz.multi_specs.is_empty() {
                        ui.horizontal_wrapped(|ui| {
                            for (mi, sp) in wiz.multi_specs.iter().enumerate() {
                                if ui
                                    .selectable_label(
                                        wiz.active_multi_col_tab == mi,
                                        &sp.block_name,
                                    )
                                    .clicked()
                                {
                                    wiz.active_multi_col_tab = mi;
                                }
                            }
                        });
                        ui.separator();
                    }
                    match (wiz.is_multi(), wiz.mode) {
                        (_, ExcelImportMode::Merge) => {
                            let target_fields: Vec<(FieldId, String)> = app
                                .document
                                .schema
                                .type_def(wiz.target_type)
                                .map(|td| {
                                    td.scalar_fields()
                                        .map(|f| (f.id, f.name.clone()))
                                        .collect()
                                })
                                .unwrap_or_default();
                            egui::ScrollArea::vertical()
                                .max_height(280.0)
                                .show(ui, |ui| {
                                    egui::Grid::new("xl_merge_cols_grid")
                                        .num_columns(5)
                                        .striped(true)
                                        .spacing([10.0, 6.0])
                                        .show(ui, |ui| {
                                            ui.strong(&ex.import_check);
                                            ui.strong(&ex.allow_update_col);
                                            ui.strong(&ex.source_col);
                                            ui.strong(&ex.action_col);
                                            ui.strong(&ex.col_type);
                                            ui.end_row();
                                            for (ci, col) in wiz.merge_cols.iter_mut().enumerate() {
                                                let is_key = wiz
                                                    .merge_keys
                                                    .iter()
                                                    .any(|k| k.source_index == col.source_index);
                                                ui.add_enabled(
                                                    !is_key,
                                                    egui::Checkbox::new(&mut col.include, ""),
                                                );
                                                ui.add_enabled(
                                                    col.include,
                                                    egui::Checkbox::new(&mut col.allow_update, ""),
                                                );
                                                ui.label(if is_key {
                                                    format!("{} [🔑]", col.source_name)
                                                } else {
                                                    col.source_name.clone()
                                                });
                                                ui.add_enabled_ui(col.include, |ui| {
                                                    let act_lbl = match col.action {
                                                        AppendColumnAction::MapToExisting(fid) => {
                                                            target_fields
                                                                .iter()
                                                                .find(|(id, _)| *id == fid)
                                                                .map(|(_, n)| n.clone())
                                                                .unwrap_or_else(|| {
                                                                    ex.action_create_new.clone()
                                                                })
                                                        }
                                                        AppendColumnAction::CreateNewColumn => {
                                                            ex.action_create_new.clone()
                                                        }
                                                        AppendColumnAction::Ignore => {
                                                            ex.action_ignore.clone()
                                                        }
                                                    };
                                                    egui::ComboBox::from_id_salt(("xl_mg_act", ci))
                                                        .selected_text(act_lbl)
                                                        .show_ui(ui, |ui| {
                                                            for (fid, nm) in &target_fields {
                                                                ui.selectable_value(
                                                                    &mut col.action,
                                                                    AppendColumnAction::MapToExisting(
                                                                        *fid,
                                                                    ),
                                                                    nm,
                                                                );
                                                            }
                                                            ui.selectable_value(
                                                                &mut col.action,
                                                                AppendColumnAction::CreateNewColumn,
                                                                &ex.action_create_new,
                                                            );
                                                            ui.selectable_value(
                                                                &mut col.action,
                                                                AppendColumnAction::Ignore,
                                                                &ex.action_ignore,
                                                            );
                                                        });
                                                });
                                                if let AppendColumnAction::MapToExisting(fid) =
                                                    col.action
                                                {
                                                    let (is_c, _) = inspect_target_field_formula_kind(
                                                        &app.document,
                                                        fid,
                                                    );
                                                    if is_c && col.include {
                                                        let pol_lbl = match col.formula_policy {
                                                            FormulaImportPolicy::KeepFormula => {
                                                                &ex.formula_keep
                                                            }
                                                            FormulaImportPolicy::ReplaceWithValue => {
                                                                &ex.formula_replace
                                                            }
                                                        };
                                                        egui::ComboBox::from_id_salt(("xl_mg_f", ci))
                                                            .selected_text(pol_lbl)
                                                            .show_ui(ui, |ui| {
                                                                ui.selectable_value(
                                                                    &mut col.formula_policy,
                                                                    FormulaImportPolicy::KeepFormula,
                                                                    &ex.formula_keep,
                                                                );
                                                                ui.selectable_value(
                                                                    &mut col.formula_policy,
                                                                    FormulaImportPolicy::ReplaceWithValue,
                                                                    &ex.formula_replace,
                                                                );
                                                            });
                                                    } else {
                                                        ui.label("-");
                                                    }
                                                } else {
                                                    ui.label("-");
                                                }
                                                ui.end_row();
                                            }
                                        });
                                });
                        }
                        (true, ExcelImportMode::NewFile) => {
                            let tab = wiz.active_multi_col_tab.min(wiz.multi_specs.len().saturating_sub(1));
                            if let Some(sp) = wiz.multi_specs.get_mut(tab) {
                                let link_idx = if matches!(sp.role, MultiSourceRole::ChildOfImported { .. }) && !sp.keep_unmatched_link_as_data {
                                    sp.link_source_col_idx
                                } else {
                                    None
                                };
                                egui::ScrollArea::vertical()
                                    .max_height(280.0)
                                    .show(ui, |ui| {
                                        egui::Grid::new(("xl_multi_cols_grid", tab))
                                            .num_columns(4)
                                            .striped(true)
                                            .spacing([12.0, 6.0])
                                            .show(ui, |ui| {
                                                ui.strong(&ex.import_check);
                                                ui.strong(&ex.source_col);
                                                ui.strong(&ex.target_col);
                                                ui.strong(&ex.col_type);
                                                ui.end_row();
                                                for (ci, col) in sp.columns.iter_mut().enumerate() {
                                                    let is_link = link_idx == Some(col.source_index);
                                                    ui.add_enabled(!is_link, egui::Checkbox::new(&mut col.include, ""));
                                                    ui.label(if col.source_name.trim().is_empty() {
                                                        format!("({})", col.source_index + 1)
                                                    } else if is_link {
                                                        format!("{} [🔗]", col.source_name)
                                                    } else {
                                                        col.source_name.clone()
                                                    });
                                                    ui.add_enabled_ui(!is_link && col.include, |ui| {
                                                        ui.add(
                                                            egui::TextEdit::singleline(&mut col.target_name)
                                                                .desired_width(160.0),
                                                        );
                                                    });
                                                    ui.add_enabled_ui(!is_link && col.include, |ui| {
                                                        egui::ComboBox::from_id_salt(("xl_mcol_type", tab, ci))
                                                            .selected_text(type_choice_label(col.choice, ex))
                                                            .show_ui(ui, |ui| {
                                                                for &choice in ExcelColumnTypeChoice::all() {
                                                                    ui.selectable_value(
                                                                        &mut col.choice,
                                                                        choice,
                                                                        type_choice_label(choice, ex),
                                                                    );
                                                                }
                                                            });
                                                    });
                                                    ui.end_row();
                                                }
                                            });
                                    });
                            }
                        }
                        (true, ExcelImportMode::AppendCurrent) => {
                            let tab = wiz.active_multi_col_tab.min(wiz.multi_specs.len().saturating_sub(1));
                            if let Some(sp) = wiz.multi_specs.get_mut(tab) {
                                let target_tid = sp
                                    .existing_target_type
                                    .unwrap_or(app.document.schema.root_type);
                                let target_fields: Vec<(FieldId, String)> = app
                                    .document
                                    .schema
                                    .type_def(target_tid)
                                    .map(|td| {
                                        td.scalar_fields()
                                            .map(|f| (f.id, f.name.clone()))
                                            .collect()
                                    })
                                    .unwrap_or_default();
                                let link_idx = sp.link_source_col_idx;
                                egui::ScrollArea::vertical()
                                    .max_height(280.0)
                                    .show(ui, |ui| {
                                        egui::Grid::new(("xl_mapp_cols_grid", tab))
                                            .num_columns(3)
                                            .striped(true)
                                            .spacing([10.0, 6.0])
                                            .show(ui, |ui| {
                                                ui.strong(&ex.import_check);
                                                ui.strong(&ex.source_col);
                                                ui.strong(&ex.action_col);
                                                ui.end_row();
                                                for (ci, col) in sp.append_columns.iter_mut().enumerate() {
                                                    let is_link = link_idx == Some(col.source_index);
                                                    ui.add_enabled(!is_link, egui::Checkbox::new(&mut col.include, ""));
                                                    ui.label(if is_link {
                                                        format!("{} [🔗]", col.source_name)
                                                    } else {
                                                        col.source_name.clone()
                                                    });
                                                    ui.add_enabled_ui(!is_link && col.include, |ui| {
                                                        let lbl = match col.action {
                                                            AppendColumnAction::MapToExisting(fid) => target_fields
                                                                .iter()
                                                                .find(|(id, _)| *id == fid)
                                                                .map(|(_, n)| n.clone())
                                                                .unwrap_or_else(|| ex.action_create_new.clone()),
                                                            AppendColumnAction::CreateNewColumn => ex.action_create_new.clone(),
                                                            AppendColumnAction::Ignore => ex.action_ignore.clone(),
                                                        };
                                                        egui::ComboBox::from_id_salt(("xl_mact", tab, ci))
                                                            .selected_text(lbl)
                                                            .show_ui(ui, |ui| {
                                                                for (fid, nm) in &target_fields {
                                                                    ui.selectable_value(
                                                                        &mut col.action,
                                                                        AppendColumnAction::MapToExisting(*fid),
                                                                        nm,
                                                                    );
                                                                }
                                                                ui.selectable_value(
                                                                    &mut col.action,
                                                                    AppendColumnAction::CreateNewColumn,
                                                                    &ex.action_create_new,
                                                                );
                                                                ui.selectable_value(
                                                                    &mut col.action,
                                                                    AppendColumnAction::Ignore,
                                                                    &ex.action_ignore,
                                                                );
                                                            });
                                                    });
                                                    ui.end_row();
                                                }
                                            });
                                    });
                            }
                        }
                        (false, ExcelImportMode::NewFile) => {
                            if let Some(prev) = &mut wiz.preview {
                                egui::ScrollArea::vertical()
                                    .max_height(310.0)
                                    .show(ui, |ui| {
                                        egui::Grid::new("xl_cols_grid")
                                            .num_columns(3)
                                            .striped(true)
                                            .spacing([12.0, 6.0])
                                            .show(ui, |ui| {
                                                ui.strong(&ex.source_col);
                                                ui.strong(&ex.target_col);
                                                ui.strong(&ex.col_type);
                                                ui.end_row();

                                                for (ci, col) in prev.columns.iter_mut().enumerate() {
                                                    ui.label(if col.source_name.trim().is_empty() {
                                                        format!("({})", col.source_index + 1)
                                                    } else {
                                                        col.source_name.clone()
                                                    });
                                                    ui.add(
                                                        egui::TextEdit::singleline(
                                                            &mut col.target_name,
                                                        )
                                                        .desired_width(180.0),
                                                    );
                                                    egui::ComboBox::from_id_salt(("xl_col_type", ci))
                                                        .selected_text(type_choice_label(
                                                            col.choice, ex,
                                                        ))
                                                        .show_ui(ui, |ui| {
                                                            for &choice in
                                                                ExcelColumnTypeChoice::all()
                                                            {
                                                                ui.selectable_value(
                                                                    &mut col.choice,
                                                                    choice,
                                                                    type_choice_label(choice, ex),
                                                                );
                                                            }
                                                        });
                                                    ui.end_row();
                                                }
                                            });
                                    });
                            }
                        }
                        (false, ExcelImportMode::AppendCurrent) => {
                            ui.horizontal(|ui| {
                                if secondary_button(ui, &ex.select_all_cols, pal).clicked() {
                                    for c in &mut wiz.append_mappings {
                                        c.include = true;
                                        if c.action == AppendColumnAction::Ignore {
                                            c.action = AppendColumnAction::CreateNewColumn;
                                        }
                                    }
                                }
                                if secondary_button(ui, &ex.deselect_all_cols, pal).clicked() {
                                    for c in &mut wiz.append_mappings {
                                        c.include = false;
                                    }
                                }
                            });
                            let formula_col_count = wiz
                                .append_mappings
                                .iter()
                                .filter(|c| {
                                    c.include
                                        && matches!(
                                            c.action,
                                            AppendColumnAction::MapToExisting(fid)
                                                if inspect_target_field_formula_kind(&app.document, fid).0
                                        )
                                })
                                .count();
                            if formula_col_count > 0 {
                                ui.checkbox(
                                    &mut wiz.replace_all_formulas,
                                    fmt1(&ex.replace_all_formulas, formula_col_count),
                                );
                            }
                            let target_fields: Vec<(FieldId, String, bool, bool)> = app
                                .document
                                .schema
                                .type_def(wiz.target_type)
                                .map(|td| {
                                    td.scalar_fields()
                                        .map(|f| {
                                            let (is_c, is_m) = inspect_target_field_formula_kind(
                                                &app.document,
                                                f.id,
                                            );
                                            (f.id, f.name.clone(), is_c, is_m)
                                        })
                                        .collect()
                                })
                                .unwrap_or_default();

                            egui::ScrollArea::vertical()
                                .max_height(280.0)
                                .show(ui, |ui| {
                                    egui::Grid::new("xl_append_cols_grid")
                                        .num_columns(4)
                                        .striped(true)
                                        .spacing([10.0, 6.0])
                                        .show(ui, |ui| {
                                            ui.strong(&ex.import_check);
                                            ui.strong(&ex.source_col);
                                            ui.strong(&ex.action_col);
                                            ui.strong(&ex.col_type);
                                            ui.end_row();

                                            for (ci, col) in
                                                wiz.append_mappings.iter_mut().enumerate()
                                            {
                                                ui.checkbox(&mut col.include, "");
                                                ui.label(if col.source_name.trim().is_empty() {
                                                    format!("({})", col.source_index + 1)
                                                } else {
                                                    col.source_name.clone()
                                                });
                                                ui.add_enabled_ui(col.include, |ui| {
                                                    let cur_action_lbl = match col.action {
                                                        AppendColumnAction::MapToExisting(fid) => {
                                                            target_fields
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
                                                                .unwrap_or_else(|| {
                                                                    ex.action_create_new.clone()
                                                                })
                                                        }
                                                        AppendColumnAction::CreateNewColumn => {
                                                            ex.action_create_new.clone()
                                                        }
                                                        AppendColumnAction::Ignore => {
                                                            ex.action_ignore.clone()
                                                        }
                                                    };
                                                    egui::ComboBox::from_id_salt(("xl_act", ci))
                                                        .selected_text(cur_action_lbl)
                                                        .show_ui(ui, |ui| {
                                                            for (fid, nm, is_c, is_m) in
                                                                &target_fields
                                                            {
                                                                let lbl = if *is_c {
                                                                    format!("{nm} [{}]", ex.formula_col_badge)
                                                                } else if *is_m {
                                                                    format!("{nm} [{}]", ex.mixed_col_badge)
                                                                } else {
                                                                    nm.clone()
                                                                };
                                                                ui.selectable_value(
                                                                    &mut col.action,
                                                                    AppendColumnAction::MapToExisting(
                                                                        *fid,
                                                                    ),
                                                                    lbl,
                                                                );
                                                            }
                                                            ui.selectable_value(
                                                                &mut col.action,
                                                                AppendColumnAction::CreateNewColumn,
                                                                &ex.action_create_new,
                                                            );
                                                            ui.selectable_value(
                                                                &mut col.action,
                                                                AppendColumnAction::Ignore,
                                                                &ex.action_ignore,
                                                            );
                                                        });
                                                });

                                                if let AppendColumnAction::MapToExisting(fid) =
                                                    col.action
                                                {
                                                    let (is_c, _) = inspect_target_field_formula_kind(
                                                        &app.document,
                                                        fid,
                                                    );
                                                    if is_c && col.include && !wiz.replace_all_formulas {
                                                        let pol_lbl = match col.formula_policy {
                                                            FormulaImportPolicy::KeepFormula => {
                                                                &ex.formula_keep
                                                            }
                                                            FormulaImportPolicy::ReplaceWithValue => {
                                                                &ex.formula_replace
                                                            }
                                                        };
                                                        egui::ComboBox::from_id_salt(("xl_fpol", ci))
                                                            .selected_text(pol_lbl)
                                                            .show_ui(ui, |ui| {
                                                                ui.selectable_value(
                                                                    &mut col.formula_policy,
                                                                    FormulaImportPolicy::KeepFormula,
                                                                    &ex.formula_keep,
                                                                );
                                                                ui.selectable_value(
                                                                    &mut col.formula_policy,
                                                                    FormulaImportPolicy::ReplaceWithValue,
                                                                    &ex.formula_replace,
                                                                );
                                                            });
                                                    } else {
                                                        ui.label("-");
                                                    }
                                                } else if col.include
                                                    && col.action
                                                        == AppendColumnAction::CreateNewColumn
                                                {
                                                    egui::ComboBox::from_id_salt(("xl_ntype", ci))
                                                        .selected_text(type_choice_label(
                                                            col.choice, ex,
                                                        ))
                                                        .show_ui(ui, |ui| {
                                                            for &choice in
                                                                ExcelColumnTypeChoice::all()
                                                            {
                                                                ui.selectable_value(
                                                                    &mut col.choice,
                                                                    choice,
                                                                    type_choice_label(choice, ex),
                                                                );
                                                            }
                                                        });
                                                } else {
                                                    ui.label("-");
                                                }
                                                ui.end_row();
                                            }
                                        });
                                });
                        }
                    }

                    ui.separator();
                    ui.horizontal(|ui| {
                        if secondary_button(ui, &ex.back, pal).clicked() {
                            wiz.step = ExcelImportStep::Destination;
                        }
                        if primary_green_button(ui, &ex.next, pal).clicked() {
                            wiz.step = ExcelImportStep::Preview;
                        }
                        if secondary_button(ui, &ex.cancel, pal).clicked() {
                            keep_open = false;
                        }
                    });
                }
                ExcelImportStep::Preview => {
                    if wiz.is_multi() && !wiz.multi_specs.is_empty() {
                        let root_cnt = wiz
                            .multi_specs
                            .iter()
                            .filter(|s| matches!(s.role, MultiSourceRole::Root))
                            .count();
                        let child_cnt = wiz.multi_specs.len().saturating_sub(root_cnt);
                        ui.strong(fmt2(&ex.tree_preview_label, root_cnt, child_cnt));
                        ui.add_space(4.0);
                        egui::ScrollArea::vertical()
                            .max_height(210.0)
                            .show(ui, |ui| {
                                draw_multi_tree_preview(ui, &wiz.multi_specs, pal);
                            });
                    } else if let Some(prev) = &wiz.preview {
                        ui.label(fmt1(&ex.preview_rows_info, prev.total_data_rows));
                        ui.add_space(4.0);
                        egui::ScrollArea::both()
                            .max_height(220.0)
                            .show(ui, |ui| {
                                egui::Grid::new("xl_sample_grid")
                                    .num_columns(prev.columns.len().max(1))
                                    .striped(true)
                                    .show(ui, |ui| {
                                        for col in &prev.columns {
                                            ui.strong(&col.target_name);
                                        }
                                        ui.end_row();
                                        for row in &prev.sample_rows {
                                            for cell in row {
                                                ui.label(cell);
                                            }
                                            ui.end_row();
                                        }
                                    });
                            });
                    }

                    if !wiz.is_multi() && wiz.mode == ExcelImportMode::AppendCurrent {
                        ui.add_space(6.0);
                        let mapped_candidates: Vec<(usize, String, FieldId, ExcelColumnTypeChoice)> =
                            wiz.append_mappings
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
                            let cur_dup_lbl = wiz
                                .dup_check_col_idx
                                .and_then(|i| mapped_candidates.iter().find(|(mi, _, _, _)| *mi == i))
                                .map(|(_, nm, _, _)| nm.as_str())
                                .unwrap_or(ex.dup_check_none.as_str());
                            ui.horizontal(|ui| {
                                ui.label(&ex.dup_check_label);
                                egui::ComboBox::from_id_salt("xl_dup_check_col")
                                    .selected_text(cur_dup_lbl)
                                    .show_ui(ui, |ui| {
                                        if ui
                                            .selectable_value(
                                                &mut wiz.dup_check_col_idx,
                                                None,
                                                &ex.dup_check_none,
                                            )
                                            .clicked()
                                        {
                                            wiz.dup_check_count = 0;
                                        }
                                        for (mi, nm, fid, ch) in &mapped_candidates {
                                            if ui
                                                .selectable_value(
                                                    &mut wiz.dup_check_col_idx,
                                                    Some(*mi),
                                                    nm,
                                                )
                                                .clicked()
                                            {
                                                wiz.dup_check_count = count_append_key_duplicates(
                                                    &AppendDuplicateCheck {
                                                        doc: &app.document,
                                                        path: &wiz.file_path,
                                                        sheet_name: wiz.selected_sheet_name(),
                                                        has_header: wiz.has_header,
                                                        header_row_1based: wiz.parsed_header_row(),
                                                        source_col_index: wiz.append_mappings[*mi]
                                                            .source_index,
                                                        target_type: wiz.target_type,
                                                        target_field: *fid,
                                                        choice: *ch,
                                                    },
                                                );
                                            }
                                        }
                                    });
                            });
                            if wiz.dup_check_count > 0 {
                                ui.horizontal(|ui| {
                                    ui.colored_label(
                                        pal.invalid_fg,
                                        fmt2(&ex.dup_found_warn, wiz.dup_check_count, cur_dup_lbl),
                                    );
                                    if secondary_button(ui, &ex.switch_to_merge, pal).clicked() {
                                        switch_append_to_merge(&mut wiz, &app.document);
                                    }
                                });
                            }
                        }
                    } else if wiz.mode == ExcelImportMode::Merge {
                        if wiz.merge_preview_cache.is_none() {
                            wiz.merge_preview_cache = build_single_merge_outcome(
                                &wiz,
                                &app.document,
                                &currency_sym,
                                is_en,
                            )
                            .ok();
                        }
                        if let Some(m) = &wiz.merge_preview_cache {
                            ui.add_space(6.0);
                            let summary_txt = fmt3(
                                &ex.merge_summary_fmt,
                                m.inserted,
                                m.updated,
                                m.deleted,
                            )
                            .replace("{3}", &m.error_count.to_string());
                            ui.strong(summary_txt);
                            ui.checkbox(
                                &mut wiz.highlight_merge_changes,
                                &ex.highlight_changes_check,
                            );
                            if m.delete_half_count_warning {
                                ui.colored_label(pal.invalid_fg, &ex.merge_delete_half_warn);
                            }
                            if wiz.merge_missing_policy == MergeMissingPolicy::Delete {
                                if !m.delete_safeguard_ok {
                                    ui.colored_label(
                                        pal.invalid_fg,
                                        "Exclusão bloqueada: chave vazia ou duplicada na planilha.",
                                    );
                                } else {
                                    let c_lbl = fmt2(
                                        &ex.merge_delete_confirm,
                                        m.deleted,
                                        m.deleted_children,
                                    );
                                    ui.checkbox(&mut wiz.merge_delete_confirmed, c_lbl);
                                }
                            }
                            if !m.validation_errors.is_empty() {
                                ui.horizontal(|ui| {
                                    ui.colored_label(
                                        pal.invalid_fg,
                                        format!("{} erro(s) de validação", m.validation_errors.len()),
                                    );
                                    if secondary_button(ui, &ex.export_errors_csv, pal).clicked() {
                                        if let Some(sp) = app
                                            .new_file_dialog()
                                            .set_file_name("erros-importacao.csv")
                                            .add_filter("CSV", &["csv"])
                                            .save_file()
                                        {
                                            let csv = validation_errors_to_csv(
                                                &m.validation_errors,
                                                if is_en { ',' } else { ';' },
                                            );
                                            let _ = std::fs::write(sp, csv);
                                        }
                                    }
                                });
                                egui::ScrollArea::vertical()
                                    .max_height(80.0)
                                    .show(ui, |ui| {
                                        for ve in m.validation_errors.iter().take(25) {
                                            ui.label(format!(
                                                "L{}: {} = '{}' ({})",
                                                ve.row_1based, ve.col_name, ve.raw_value, ve.reason
                                            ));
                                        }
                                    });
                            } else if !m.diffs.is_empty() {
                                egui::ScrollArea::vertical()
                                    .max_height(90.0)
                                    .show(ui, |ui| {
                                        for d in m.diffs.iter().take(25) {
                                            ui.label(format!(
                                                "L{} [{}] {}: '{}' → '{}'",
                                                d.row_1based,
                                                d.block_name,
                                                d.col_name,
                                                d.old_value,
                                                d.new_value
                                            ));
                                        }
                                    });
                            }
                        }
                    } else if has_dirty && !wiz.dirty_confirmed {
                        ui.add_space(6.0);
                        ui.colored_label(pal.invalid_fg, &ex.unsaved_confirm);
                        ui.checkbox(&mut wiz.dirty_confirmed, &ex.finish_import);
                    }

                    ui.separator();
                    let can_start =
                        wiz.mode == ExcelImportMode::AppendCurrent || !has_dirty || wiz.dirty_confirmed;
                    ui.horizontal(|ui| {
                        if secondary_button(ui, &ex.back, pal).clicked() {
                            wiz.step = ExcelImportStep::Columns;
                        }
                        let block_merge_delete = wiz.mode == ExcelImportMode::Merge
                            && wiz.merge_missing_policy == MergeMissingPolicy::Delete
                            && !wiz.merge_delete_confirmed;
                        let block_abort_errors = wiz.mode == ExcelImportMode::Merge
                            && wiz.error_policy == ImportErrorPolicy::AbortAll
                            && wiz
                                .merge_preview_cache
                                .as_ref()
                                .is_some_and(|m| m.error_count > 0);
                        ui.add_enabled_ui(
                            can_start && !block_merge_delete && !block_abort_errors,
                            |ui| {
                                if primary_green_button(ui, &ex.finish_import, pal).clicked() {
                                    match (wiz.is_multi(), wiz.mode) {
                                        (_, ExcelImportMode::Merge) => {
                                            let mandatory_bak = wiz.merge_missing_policy
                                                == MergeMissingPolicy::Delete;
                                            wiz.pending_backup_path = if wiz.create_backup
                                                || mandatory_bak
                                            {
                                                app.create_auto_backup(mandatory_bak)
                                            } else {
                                                None
                                            };
                                            start_merge_worker(
                                                &mut wiz,
                                                &app.document,
                                                &currency_sym,
                                                is_en,
                                                ctx.clone(),
                                            );
                                        }
                                        (true, ExcelImportMode::NewFile) => {
                                            start_multi_import_worker(
                                                &mut wiz,
                                                &currency_sym,
                                                is_en,
                                                ctx.clone(),
                                            );
                                        }
                                        (true, ExcelImportMode::AppendCurrent) => {
                                            wiz.pending_backup_path = if wiz.create_backup {
                                                app.create_auto_backup(false)
                                            } else {
                                                None
                                            };
                                            start_multi_append_worker(
                                                &mut wiz,
                                                &app.document,
                                                &currency_sym,
                                                is_en,
                                                ctx.clone(),
                                            );
                                        }
                                        (false, ExcelImportMode::NewFile) => {
                                            start_import_worker(
                                                &mut wiz,
                                                &currency_sym,
                                                is_en,
                                                ctx.clone(),
                                            );
                                        }
                                        (false, ExcelImportMode::AppendCurrent) => {
                                            wiz.pending_backup_path = if wiz.create_backup {
                                                app.create_auto_backup(false)
                                            } else {
                                                None
                                            };
                                            start_append_worker(
                                                &mut wiz,
                                                &app.document,
                                                &currency_sym,
                                                is_en,
                                                ctx.clone(),
                                            );
                                        }
                                    }
                                }
                            },
                        );
                        if secondary_button(ui, &ex.cancel, pal).clicked() {
                            keep_open = false;
                        }
                    });
                }
                ExcelImportStep::Running => {
                    let (done, total) = wiz.progress;
                    let frac = (done as f32 / total.max(1) as f32).clamp(0.0, 1.0);
                    ui.label(fmt2(&ex.processing, done, total));
                    ui.add(egui::ProgressBar::new(frac).show_percentage());
                    ui.add_space(8.0);
                    if secondary_button(ui, &ex.cancel, pal).clicked() {
                        wiz.cancel_flag.store(true, Ordering::Relaxed);
                    }
                }
                ExcelImportStep::Done => {
                    if let Some((rows, cols)) = wiz.summary_new {
                        ui.label(
                            egui::RichText::new(fmt2(&ex.imp_summary, rows, cols))
                                .color(pal.text_accent)
                                .strong(),
                        );
                    }
                    if let Some((rows, new_cols)) = wiz.summary_append {
                        ui.label(
                            egui::RichText::new(fmt2(&ex.append_summary, rows, new_cols))
                                .color(pal.text_accent)
                                .strong(),
                        );
                    }
                    if let Some(m) = &wiz.summary_merge {
                        let summary_txt = fmt3(
                            &ex.merge_summary_fmt,
                            m.inserted,
                            m.updated,
                            m.deleted,
                        )
                        .replace("{3}", &m.error_count.to_string());
                        ui.label(egui::RichText::new(summary_txt).color(pal.text_accent).strong());
                        ui.horizontal(|ui| {
                            if !m.diffs.is_empty()
                                && secondary_button(ui, &ex.export_diffs_csv, pal).clicked()
                            {
                                if let Some(sp) = app
                                    .new_file_dialog()
                                    .set_file_name("diferencas-mesclagem.csv")
                                    .add_filter("CSV", &["csv"])
                                    .save_file()
                                {
                                    let csv = merge_diffs_to_csv(
                                        &m.diffs,
                                        if is_en { ',' } else { ';' },
                                    );
                                    let _ = std::fs::write(sp, csv);
                                }
                            }
                            if !m.validation_errors.is_empty()
                                && secondary_button(ui, &ex.export_errors_csv, pal).clicked()
                            {
                                if let Some(sp) = app
                                    .new_file_dialog()
                                    .set_file_name("erros-importacao.csv")
                                    .add_filter("CSV", &["csv"])
                                    .save_file()
                                {
                                    let csv = validation_errors_to_csv(
                                        &m.validation_errors,
                                        if is_en { ',' } else { ';' },
                                    );
                                    let _ = std::fs::write(sp, csv);
                                }
                            }
                            if app.history.can_undo()
                                && secondary_button(ui, &ex.undo_import_btn, pal).clicked()
                            {
                                app.undo();
                            }
                        });
                    } else if wiz.summary_append.is_some()
                        && app.history.can_undo()
                        && secondary_button(ui, &ex.undo_import_btn, pal).clicked()
                    {
                        app.undo();
                    }
                    for w in &wiz.warnings {
                        ui.colored_label(pal.text_muted, w);
                    }
                    ui.separator();
                    // Salvar / exportar perfil de importação (`I77`, `I104`, `I105`)
                    if wiz.profile_name_buf.is_empty() {
                        wiz.profile_name_buf = app
                            .document
                            .schema
                            .type_def(wiz.target_type)
                            .map(|t| format!("Perfil {}", t.name))
                            .unwrap_or_else(|| "Perfil Excel".to_string());
                    }
                    ui.horizontal(|ui| {
                        ui.label(&ex.profile_section);
                        ui.add(
                            egui::TextEdit::singleline(&mut wiz.profile_name_buf).desired_width(160.0),
                        );
                        if secondary_button(ui, &ex.profile_save_btn, pal).clicked()
                            && !wiz.profile_name_buf.trim().is_empty()
                        {
                            let cfg = snapshot_wizard_profile(&wiz, &app.document);
                            let tname = app
                                .document
                                .schema
                                .type_def(wiz.target_type)
                                .map(|t| t.name.clone())
                                .unwrap_or_default();
                            app.save_import_profile(&wiz.profile_name_buf, &tname, &cfg);
                        }
                        if secondary_button(ui, &ex.profile_export_json, pal).clicked() {
                            let cfg = snapshot_wizard_profile(&wiz, &app.document);
                            if let Ok(raw) = export_profile_json(&cfg) {
                                if let Some(jp) = app
                                    .new_file_dialog()
                                    .set_file_name("perfil-importacao.json")
                                    .add_filter("JSON", &["json"])
                                    .save_file()
                                {
                                    let _ = std::fs::write(jp, raw);
                                }
                            }
                        }
                    });
                    ui.separator();
                    if primary_green_button(ui, &ex.close, pal).clicked() {
                        keep_open = false;
                    }
                }
            }
        });

    if keep_open {
        app.excel_import = Some(wiz);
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
        ctx.request_repaint();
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

    let title = ex.exp_title.clone();
    egui::Window::new(title)
        .id(egui::Id::new("excel_export_wizard_win"))
        .order(egui::Order::Foreground)
        .collapsible(false)
        .resizable(true)
        .default_size([540.0, 440.0])
        .min_width(420.0)
        .show(ctx, |ui| {
            ui.label(
                egui::RichText::new(wiz.dest_path.display().to_string())
                    .size(pal.fonts.small)
                    .color(pal.text_muted),
            );
            ui.separator();

            if let Some(err) = &wiz.error {
                ui.colored_label(pal.invalid_fg, err);
                ui.add_space(4.0);
            }

            match wiz.step {
                ExcelExportStep::Options => {
                    ui.strong(&ex.exp_options_title);
                    ui.add_space(4.0);
                    ui.checkbox(&mut wiz.opts.only_visible_records, &ex.only_visible_rows);
                    ui.checkbox(&mut wiz.opts.only_visible_columns, &ex.only_visible_cols);
                    ui.checkbox(&mut wiz.opts.exclude_calculated_fields, &ex.skip_calculated);
                    ui.checkbox(&mut wiz.opts.export_uid_for_all_blocks, &ex.export_uid_all);
                    ui.checkbox(&mut wiz.opts.low_memory, &ex.export_low_mem);
                    ui.add_space(6.0);
                    ui.strong(&ex.exp_what_label);
                    let ordered = app.document.schema.preorder_types();
                    egui::ScrollArea::vertical()
                        .max_height(190.0)
                        .show(ui, |ui| {
                            for (tid, _) in &ordered {
                                let depth = app.document.schema.type_depth(*tid);
                                let indent = (depth.saturating_sub(1)) as f32 * 16.0;
                                let block_name = app
                                    .document
                                    .schema
                                    .type_def(*tid)
                                    .map(|td| td.name.as_str())
                                    .unwrap_or("Bloco");
                                let b_checked = wiz.block_checks.entry(*tid).or_insert(true);
                                ui.horizontal(|ui| {
                                    ui.add_space(indent);
                                    ui.checkbox(b_checked, block_name);
                                });
                                if *b_checked {
                                    if let Some(td) = app.document.schema.type_def(*tid) {
                                        let fchecks = wiz.field_checks.entry(*tid).or_default();
                                        ui.horizontal_wrapped(|ui| {
                                            ui.add_space(indent + 20.0);
                                            for f in td.scalar_fields() {
                                                let fc = fchecks.entry(f.id).or_insert(true);
                                                ui.checkbox(fc, &f.name);
                                            }
                                        });
                                    }
                                }
                            }
                        });

                    let synced = wiz.synced_options();
                    let preflight = preflight_excel_export(&app.document, &synced);
                    if preflight.omitted_override_cells > 0 {
                        ui.colored_label(
                            pal.invalid_fg,
                            fmt1(&ex.exp_warn_overrides, preflight.omitted_override_cells),
                        );
                    }
                    if !preflight.orphaned_checked_blocks.is_empty() {
                        ui.colored_label(
                            pal.text_muted,
                            fmt1(
                                &ex.exp_warn_orphans,
                                preflight.orphaned_checked_blocks.join(", "),
                            ),
                        );
                    }
                    for lw in &preflight.limit_warnings {
                        ui.colored_label(pal.invalid_fg, lw);
                        ui.checkbox(
                            &mut wiz.opts.truncate_to_excel_limits,
                            "Truncar aos limites do Excel",
                        );
                    }
                    for dec in &preflight.parent_keys {
                        if dec.empty_key_count > 0 {
                            ui.colored_label(
                                pal.invalid_fg,
                                fmt3(
                                    &ex.exp_warn_empty_keys,
                                    &dec.parent_block_name,
                                    dec.empty_key_count,
                                    &dec.key_col_name,
                                ),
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
                                .color(pal.text_muted),
                            );
                        } else if dec.candidates.len() > 1 {
                            ui.horizontal(|ui| {
                                ui.label(
                                    egui::RichText::new(fmt2(
                                        &ex.exp_parent_key_note,
                                        &dec.key_col_name,
                                        &dec.parent_block_name,
                                    ))
                                    .size(pal.fonts.small),
                                );
                                let cur = wiz
                                    .opts
                                    .explicit_parent_keys
                                    .get(&dec.parent_type_id)
                                    .copied()
                                    .unwrap_or(dec.key_field_id);
                                egui::ComboBox::from_id_salt(("xl_exp_pkey", dec.parent_type_id.0))
                                    .selected_text(&dec.key_col_name)
                                    .show_ui(ui, |ui| {
                                        for (fid, nm) in &dec.candidates {
                                            if ui.selectable_label(cur == Some(*fid), nm).clicked()
                                            {
                                                wiz.opts
                                                    .explicit_parent_keys
                                                    .insert(dec.parent_type_id, Some(*fid));
                                            }
                                        }
                                        if ui
                                            .selectable_label(cur.is_none(), "uid (UUID)")
                                            .clicked()
                                        {
                                            wiz.opts
                                                .explicit_parent_keys
                                                .insert(dec.parent_type_id, None);
                                            wiz.opts.parent_key_fallback = ParentKeyFallback::Uid;
                                        }
                                        if ui.selectable_label(false, "id (1, 2, 3...)").clicked() {
                                            wiz.opts
                                                .explicit_parent_keys
                                                .insert(dec.parent_type_id, None);
                                            wiz.opts.parent_key_fallback =
                                                ParentKeyFallback::SequentialId;
                                        }
                                    });
                            });
                        }
                    }

                    ui.separator();
                    let any_block = wiz.block_checks.values().any(|&v| v);
                    ui.horizontal(|ui| {
                        ui.add_enabled_ui(any_block, |ui| {
                            if primary_green_button(ui, &ex.start_export, pal).clicked() {
                                wiz.opts = synced;
                                start_export_worker(&mut wiz, app, ctx.clone());
                            }
                        });
                        if secondary_button(ui, &ex.cancel, pal).clicked() {
                            keep_open = false;
                        }
                    });
                }
                ExcelExportStep::Running => {
                    let (done, total) = wiz.progress;
                    let frac = (done as f32 / total.max(1) as f32).clamp(0.0, 1.0);
                    ui.label(fmt2(&ex.processing, done, total));
                    ui.add(egui::ProgressBar::new(frac).show_percentage());
                    ui.add_space(8.0);
                    if secondary_button(ui, &ex.cancel, pal).clicked() {
                        wiz.cancel_flag.store(true, Ordering::Relaxed);
                    }
                }
                ExcelExportStep::Done => {
                    if let Some(res) = &wiz.result {
                        ui.label(
                            egui::RichText::new(fmt3(
                                &ex.exp_summary,
                                res.sheets_exported,
                                res.tables_exported,
                                res.rows_exported,
                            ))
                            .color(pal.text_accent)
                            .strong(),
                        );
                        for w in &res.warnings {
                            ui.colored_label(pal.text_muted, w);
                        }
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            ui.add(
                                egui::TextEdit::singleline(&mut wiz.save_profile_name)
                                    .desired_width(190.0),
                            );
                            if !wiz.save_profile_done
                                && secondary_button(ui, &ex.save_reimport_profile, pal).clicked()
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
                            ui.checkbox(&mut wiz.show_export_log, "Log");
                            if wiz.show_export_log {
                                egui::ScrollArea::vertical()
                                    .max_height(80.0)
                                    .show(ui, |ui| {
                                        for line in &res.export_log {
                                            ui.label(
                                                egui::RichText::new(line).size(pal.fonts.small),
                                            );
                                        }
                                    });
                            }
                        }
                    }
                    ui.separator();
                    ui.horizontal(|ui| {
                        if secondary_button(ui, &ex.open_folder, pal).clicked() {
                            open_parent_folder(&wiz.dest_path);
                        }
                        if primary_green_button(ui, &ex.close, pal).clicked() {
                            keep_open = false;
                        }
                    });
                }
            }
        });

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

fn draw_step_strip(ui: &mut egui::Ui, steps: &[(&str, bool)], pal: &Palette) {
    ui.horizontal_wrapped(|ui| {
        for (idx, &(label, active)) in steps.iter().enumerate() {
            if idx > 0 {
                ui.label(egui::RichText::new("›").color(pal.text_muted));
            }
            let rt = egui::RichText::new(label).size(pal.fonts.small);
            let rt = if active {
                rt.strong().color(pal.text_accent)
            } else {
                rt.color(pal.text_muted)
            };
            ui.label(rt);
        }
    });
}

fn draw_multi_tree_preview(ui: &mut egui::Ui, specs: &[MultiSourceSpec], pal: &Palette) {
    fn draw_node(
        ui: &mut egui::Ui,
        specs: &[MultiSourceSpec],
        idx: usize,
        depth: usize,
        pal: &Palette,
    ) {
        let sp = &specs[idx];
        let col_cnt = sp
            .columns
            .iter()
            .filter(|c| c.include && sp.link_source_col_idx != Some(c.source_index))
            .count();
        ui.horizontal(|ui| {
            ui.add_space(depth as f32 * 18.0);
            let txt = format!("• {} ({} cols)", sp.block_name, col_cnt);
            if depth == 0 {
                ui.label(egui::RichText::new(txt).strong().color(pal.text_accent));
            } else {
                ui.label(txt);
            }
        });
        for (ci, child) in specs.iter().enumerate() {
            if matches!(child.role, MultiSourceRole::ChildOfImported { parent_source_idx } if parent_source_idx == idx)
            {
                draw_node(ui, specs, ci, depth + 1, pal);
            }
        }
    }
    for (i, sp) in specs.iter().enumerate() {
        if matches!(sp.role, MultiSourceRole::Root) {
            draw_node(ui, specs, i, 0, pal);
        }
    }
}

fn load_origin_previews(wiz: &mut ExcelImportWizardState, doc: &Document, fallback_col: &str) {
    let header_row = wiz.parsed_header_row();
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
        let idx = checked_indices[0];
        wiz.selected_sheet_idx = idx;
        wiz.multi_specs.clear();
        wiz.dirty_notes.clear();
        let src = &wiz.sources[idx].source;
        if src.kind == ExcelSourceKind::Sheet {
            match preview_excel_sheet_dirty(
                &wiz.file_path,
                &src.sheet_name,
                wiz.has_header,
                header_row,
                fallback_col,
                &wiz.dirty_opts,
            ) {
                Ok(extras) => {
                    wiz.preview_error = None;
                    if extras.merged_cells_expanded > 0 {
                        wiz.dirty_notes.push(format!(
                            "{} célula(s) mesclada(s) expandida(s).",
                            extras.merged_cells_expanded
                        ));
                    }
                    if extras.ignored_total_rows > 0 {
                        wiz.dirty_notes.push(format!(
                            "{} linha(s) de total ignorada(s).",
                            extras.ignored_total_rows
                        ));
                    }
                    if extras.ignored_hidden_rows > 0 {
                        wiz.dirty_notes.push(format!(
                            "{} linha(s) oculta(s) ignorada(s).",
                            extras.ignored_hidden_rows
                        ));
                    }
                    wiz.preview = extras.preview;
                }
                Err(e) => {
                    wiz.preview_error = Some(e.to_string());
                }
            }
            return;
        }
        match preview_excel_source(
            &wiz.file_path,
            src,
            wiz.has_header,
            header_row,
            fallback_col,
        ) {
            Ok(p) => {
                wiz.preview_error = None;
                wiz.preview = Some(p);
            }
            Err(e) => {
                wiz.preview_error = Some(e.to_string());
            }
        }
        return;
    }

    let mut multi = Vec::with_capacity(checked_indices.len());
    for (order_i, &idx) in checked_indices.iter().enumerate() {
        let info = &wiz.sources[idx];
        let prev = match preview_excel_source(
            &wiz.file_path,
            &info.source,
            wiz.has_header,
            header_row,
            fallback_col,
        ) {
            Ok(p) => p,
            Err(e) => {
                wiz.preview_error = Some(e.to_string());
                return;
            }
        };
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
            has_header: wiz.has_header,
            header_row_1based: header_row,
            role: if order_i == 0 {
                MultiSourceRole::Root
            } else {
                MultiSourceRole::ChildOfImported {
                    parent_source_idx: 0,
                }
            },
            columns: prev.columns,
            existing_target_type: Some(doc.schema.root_type),
            append_columns: Vec::new(),
            link_source_col_idx: None,
            parent_key_col_idx: None,
            keep_unmatched_link_as_data: false,
            orphan_policy: OrphanPolicy::CreateEmptyParent,
        });
    }
    suggest_multi_source_relations(&wiz.file_path, &mut multi);
    wiz.multi_specs = multi;
    wiz.active_multi_col_tab = 0;
    wiz.preview_error = None;
}

fn start_multi_import_worker(
    wiz: &mut ExcelImportWizardState,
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
    let title = wiz
        .file_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Planilha")
        .to_string();
    let specs = wiz.multi_specs.clone();
    let curr = currency_sym.to_string();

    std::thread::spawn(move || {
        let res = import_excel_multi_new_document(
            &path,
            &title,
            &specs,
            &curr,
            is_en,
            &|done, total| {
                let _ = tx.send(ExcelImportWorkerMsg::Progress(done, total));
                ctx.request_repaint();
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
        let res = build_multi_append_import_plan(
            &doc_clone,
            &path,
            &specs,
            sel_rec,
            &curr,
            is_en,
            &|done, total| {
                let _ = tx.send(ExcelImportWorkerMsg::Progress(done, total));
                ctx.request_repaint();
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
                let _ = tx.send(ExcelImportWorkerMsg::Progress(done, total));
                ctx.request_repaint();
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
        let res = build_append_import_plan(
            &doc_clone,
            &path,
            &spec,
            &|done, total| {
                let _ = tx.send(ExcelImportWorkerMsg::Progress(done, total));
                ctx.request_repaint();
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
        let res = export_document_to_xlsx(
            &doc,
            &view,
            Some(&cache),
            &dest,
            &opts,
            &|done, total| {
                let _ = tx.send(ExcelExportWorkerMsg::Progress(done, total));
                ctx.request_repaint();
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
    wiz.merge_preview_cache = None;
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

fn build_single_merge_outcome(
    wiz: &ExcelImportWizardState,
    doc: &Document,
    currency_sym: &str,
    is_en: bool,
) -> Result<MergeOutcome, ImportExportError> {
    let Some(spec) = build_single_merge_spec(wiz) else {
        return Err(ImportExportError::Excel("Origem inválida".to_string()));
    };
    let cancel = AtomicBool::new(false);
    build_merge_import_plan(
        doc,
        &wiz.file_path,
        &[spec],
        wiz.error_policy,
        currency_sym,
        is_en,
        &|_, _| {},
        &cancel,
    )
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
        let res = build_merge_import_plan(
            &doc_clone,
            &path,
            &[spec],
            err_pol,
            &curr,
            is_en,
            &|done, total| {
                let _ = tx.send(ExcelImportWorkerMsg::Progress(done, total));
                ctx.request_repaint();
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
        load_origin_previews(wiz, doc, fallback_col);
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
