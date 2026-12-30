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

use super::*;

#[derive(Clone)]
pub(super) struct OriginLoadMsgs {
    pub(super) no_source_selected: String,
    pub(super) dirty_merged_summary: String,
    pub(super) dirty_totals_summary: String,
    pub(super) dirty_hidden_summary: String,
}

impl OriginLoadMsgs {
    pub(super) fn from_excel(ex: &ExcelStrings) -> Self {
        Self {
            no_source_selected: ex.no_source_selected.clone(),
            dirty_merged_summary: ex.dirty_merged_summary.clone(),
            dirty_totals_summary: ex.dirty_totals_summary.clone(),
            dirty_hidden_summary: ex.dirty_hidden_summary.clone(),
        }
    }
}

pub(super) struct OriginPrepRequest<'a> {
    pub(super) has_header: bool,
    pub(super) header_row: Option<usize>,
    pub(super) dirty_opts: &'a DirtySheetOptions,
    pub(super) fallback_col: &'a str,
    pub(super) root_type: TypeId,
    pub(super) msgs: &'a OriginLoadMsgs,
}

pub(super) fn prepare_origin_data(
    file_path: &Path,
    checked_sources: &[ExcelSourceInfo],
    req: &OriginPrepRequest<'_>,
) -> Result<PreparedOriginData, String> {
    let OriginPrepRequest {
        has_header,
        header_row,
        dirty_opts,
        fallback_col,
        root_type,
        msgs,
    } = *req;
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

pub(super) fn apply_prepared_origin_data(
    wiz: &mut ExcelImportWizardState,
    data: PreparedOriginData,
) {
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

pub(super) fn start_origin_load_worker(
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
        let req = OriginPrepRequest {
            has_header,
            header_row,
            dirty_opts: &dirty_opts,
            fallback_col: &fallback,
            root_type,
            msgs: &msgs,
        };
        let res = prepare_origin_data(&path, &checked_sources, &req);
        let _ = tx.send(ExcelImportWorkerMsg::OriginLoaded(Box::new(res)));
        ctx.request_repaint();
    });
}

pub(super) fn load_origin_previews(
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
    let req = OriginPrepRequest {
        has_header: wiz.has_header,
        header_row: wiz.parsed_header_row(),
        dirty_opts: &wiz.dirty_opts,
        fallback_col,
        root_type: doc.schema.root_type,
        msgs: &msgs,
    };
    match prepare_origin_data(&wiz.file_path, &checked_sources, &req) {
        Ok(data) => apply_prepared_origin_data(wiz, data),
        Err(err) => wiz.preview_error = Some(err),
    }
}

pub(super) fn should_emit_progress(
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

pub(super) fn start_multi_import_worker(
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

pub(super) fn start_multi_append_worker(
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

pub(super) fn start_import_worker(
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

pub(super) fn start_append_worker(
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

pub(super) fn start_export_worker(
    wiz: &mut ExcelExportWizardState,
    app: &EditorApp,
    ctx: egui::Context,
) {
    wiz.cancel_flag = Arc::new(AtomicBool::new(false));
    let cancel = wiz.cancel_flag.clone();
    let (tx, rx) = mpsc::channel();
    wiz.worker_rx = Some(rx);
    wiz.error = None;
    wiz.step = ExcelExportStep::Running;

    let dest = wiz.dest_path.clone();
    let opts = wiz.opts.clone();
    let export_all = wiz.export_all_sheets && app.sheets.len() > 1;

    if export_all {
        let (wb, views) = app.snapshot_workbook_and_views();
        let active_sid = app.active_sheet_id;
        let active_cache = app.view_cache.clone();
        std::thread::spawn(move || {
            let last_emit = std::sync::Mutex::new(
                std::time::Instant::now() - std::time::Duration::from_secs(1),
            );
            let default_view = ViewState::new();
            let inputs: Vec<MultiSheetExportInput<'_>> = wb
                .sheets
                .iter()
                .filter(|s| s.meta.kind.is_data())
                .map(|s| MultiSheetExportInput {
                    sheet_name: &s.meta.name,
                    doc: &s.doc,
                    view: views.get(&s.meta.id).unwrap_or(&default_view),
                    cache: (s.meta.id == active_sid).then_some(&active_cache),
                })
                .collect();
            let res = export_workbook_to_xlsx(
                &inputs,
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
    } else {
        let doc = app.document.clone();
        let view = app.view.clone();
        let cache = app.view_cache.clone();
        std::thread::spawn(move || {
            let last_emit = std::sync::Mutex::new(
                std::time::Instant::now() - std::time::Duration::from_secs(1),
            );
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
}
