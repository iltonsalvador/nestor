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

impl EditorApp {
    pub(crate) fn save_import_profile(
        &mut self,
        name: &str,
        target_block: &str,
        cfg: &nestor_import_export::ImportProfileConfig,
    ) {
        let Ok(config_json) = serde_json::to_string(cfg) else {
            return;
        };
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let now_str = format!("unix:{secs}");
        self.cancel_background_view_rebuild();
        let trimmed = name.trim().to_string();
        let profiles = &mut std::sync::Arc::make_mut(&mut self.document).import_profiles;
        if let Some(existing) = profiles
            .iter_mut()
            .find(|p| p.name.eq_ignore_ascii_case(&trimmed))
        {
            existing.target_block = target_block.to_string();
            existing.updated_at = now_str;
            existing.format_version = cfg.version;
            existing.config_json = config_json;
        } else {
            profiles.push(nestor_core::ImportProfileRecord {
                id: format!("prof-{}-{secs}", RecordId::new().0),
                name: trimmed,
                kind: "importacao".to_string(),
                target_block: target_block.to_string(),
                created_at: now_str.clone(),
                updated_at: now_str,
                format_version: cfg.version,
                config_json,
            });
        }
    }

    pub(crate) fn apply_excel_merge(
        &mut self,
        source_path: &Path,
        target_type: TypeId,
        outcome: nestor_import_export::MergeOutcome,
        highlight_changes: bool,
        profile_used: Option<String>,
        backup_path: Option<&Path>,
    ) {
        let lbl = self.t().excel.op_excel_merge.clone();
        self.last_excel_import_path = Some(source_path.to_path_buf());
        let block_name = self
            .document
            .schema
            .type_def(target_type)
            .map(|t| t.name.clone())
            .unwrap_or_default();
        self.cancel_background_view_rebuild();
        std::sync::Arc::make_mut(&mut self.document)
            .import_history
            .insert(
                0,
                nestor_import_export::make_import_history_entry(
                    source_path,
                    "mesclar",
                    vec![block_name],
                    outcome.inserted,
                    outcome.updated,
                    outcome.deleted,
                    outcome.ignored,
                    outcome.error_count,
                    profile_used,
                    backup_path,
                ),
            );
        if !outcome.operations.is_empty() {
            self.apply_op(Operation::Batch(outcome.operations), &lbl);
        }
        self.clear_merge_highlights();
        if highlight_changes {
            self.merge_highlight_cells
                .extend(outcome.changed_cells.iter().copied());
            self.merge_highlight_records
                .extend(outcome.inserted_record_ids.iter().copied());
        }
        if let Some(&first_rid) = outcome
            .inserted_record_ids
            .first()
            .or_else(|| outcome.changed_cells.first().map(|a| &a.record_id))
        {
            if let Some(root_id) = self.document.root_ancestor(first_rid) {
                if let Some(y_top) = self.layout.root_y_top(root_id) {
                    self.ensure_visible(0.0, y_top);
                }
            }
            self.update_quick_summary();
        }
    }

    pub(crate) fn apply_excel_append(
        &mut self,
        target_type: TypeId,
        outcome: nestor_import_export::AppendImportOutcome,
    ) -> (usize, usize) {
        let count = outcome.inserted_record_ids.len();
        let new_cols = outcome.created_column_count;
        let lbl = self.t().excel.op_excel_append.clone();
        if !outcome.operations.is_empty() {
            self.apply_op(Operation::Batch(outcome.operations), &lbl);
        }
        if let Some(&first_rid) = outcome.inserted_record_ids.first() {
            self.view.selection = Some(Selection::Records(outcome.inserted_record_ids));
            if let Some(first_fid) = self
                .document
                .schema
                .type_def(target_type)
                .and_then(|td| td.scalar_fields().next())
                .map(|f| f.id)
            {
                self.active_target = Some(GridTarget::Cell(CellAddress::new(first_rid, first_fid)));
            }
            let block_x = self
                .layout
                .columns
                .block_by_type
                .get(&target_type)
                .and_then(|&idx| self.layout.columns.blocks.get(idx))
                .map(|b| b.x)
                .unwrap_or(0.0);
            if let Some(root_id) = self.document.root_ancestor(first_rid) {
                if let Some(y_top) = self.layout.root_y_top(root_id) {
                    self.ensure_visible(block_x, y_top);
                }
            }
            self.update_quick_summary();
        }
        (count, new_cols)
    }

    pub(crate) fn apply_excel_multi_append(
        &mut self,
        outcome: nestor_import_export::MultiAppendOutcome,
    ) -> (usize, usize) {
        let count = outcome.inserted_record_ids.len();
        let new_cols = outcome.created_column_count;
        let lbl = self.t().excel.op_excel_append.clone();
        if !outcome.operations.is_empty() {
            self.apply_op(Operation::Batch(outcome.operations), &lbl);
        }
        if let Some(&first_rid) = outcome.inserted_record_ids.first() {
            let first_tid = self
                .document
                .record(first_rid)
                .map(|r| r.type_id)
                .unwrap_or(self.document.schema.root_type);
            self.view.selection = Some(Selection::Records(outcome.inserted_record_ids));
            if let Some(first_fid) = self
                .document
                .schema
                .type_def(first_tid)
                .and_then(|td| td.scalar_fields().next())
                .map(|f| f.id)
            {
                self.active_target = Some(GridTarget::Cell(CellAddress::new(first_rid, first_fid)));
            }
            if let Some(root_id) = self.document.root_ancestor(first_rid) {
                if let Some(y_top) = self.layout.root_y_top(root_id) {
                    self.ensure_visible(0.0, y_top);
                }
            }
            self.update_quick_summary();
        }
        (count, new_cols)
    }

    #[must_use]
    pub fn format_op_error(&self, err: &OperationError) -> String {
        let e = &self.t().errors;
        match err {
            OperationError::RecordNotFound(rid) => fmt1(&e.op_record_not_found, rid),
            OperationError::Schema(se) => fmt1(&e.op_schema, self.format_schema_error(se)),
            OperationError::UniqueViolation {
                type_id,
                field_id,
                value,
            } => {
                let col_name = self
                    .document
                    .schema
                    .type_def(*type_id)
                    .and_then(|td| td.field(*field_id))
                    .map(|f| f.name.as_str())
                    .unwrap_or("?");
                fmt2(&e.op_unique_violation, value, col_name)
            }
            OperationError::Invalid(s) => fmt1(&e.op_invalid, s),
        }
    }

    #[must_use]
    pub fn format_schema_error(&self, err: &SchemaError) -> String {
        let e = &self.t().errors;
        match err {
            SchemaError::TypeNotFound(tid) => fmt1(&e.schema_type_not_found, tid),
            SchemaError::FieldNotFound(fid, tid) => fmt2(&e.schema_field_not_found, fid, tid),
            SchemaError::GlobalFieldNotFound(fid) => fmt1(&e.schema_global_field_not_found, fid),
            SchemaError::CannotRemoveRootType => e.schema_cannot_remove_root.clone(),
            SchemaError::CycleDetected(tid) => fmt1(&e.schema_cycle_detected, tid),
            SchemaError::SharedTypeNotAllowed(tid) => fmt1(&e.schema_shared_type_not_allowed, tid),
            SchemaError::EmptyName => e.schema_empty_name.clone(),
            SchemaError::DuplicateFieldName(name) => fmt1(&e.schema_duplicate_field_name, name),
            SchemaError::IncompatibleFieldKind => e.schema_incompatible_field_kind.clone(),
        }
    }

    #[must_use]
    pub fn palette(&self, ctx: &egui::Context) -> Palette {
        let dark = match self.theme_mode {
            ThemeMode::System => ctx.style().visuals.dark_mode,
            ThemeMode::Light => false,
            ThemeMode::Dark => true,
        };
        Palette::from_dark_with_fonts(dark, self.fonts)
    }

    pub fn select_first_cell(&mut self) {
        if let Some(&root_id) = self.view_cache.visible_roots.first() {
            let first_fid = self
                .document
                .schema
                .type_def(self.document.schema.root_type)
                .and_then(|td| td.scalar_fields().next().map(|f| f.id));
            if let Some(fid) = first_fid {
                let addr = CellAddress::new(root_id, fid);
                self.set_active_cell(addr);
                return;
            }
        }
        self.active_target = None;
        self.view.selection = None;
        self.address_bar_buffer.clear();
        self.quick_summary = None;
    }

    pub fn set_active_cell(&mut self, addr: CellAddress) {
        self.active_target = Some(GridTarget::Cell(addr));
        self.view.selection = Some(Selection::Cell(addr));
        self.sync_address_bar_from_cell(addr);
        self.update_quick_summary();
    }

    pub fn sync_address_bar_from_cell(&mut self, addr: CellAddress) {
        let loc = self.formula_locale();
        self.address_bar_buffer = if let Some(ov) = self.document.cell_overrides.get(&addr) {
            match ov {
                CellOverride::Literal(v) => self.format_cell_for_edit(addr, v),
                CellOverride::Formula(canon) => {
                    if let Some(rec) = self.document.record(addr.record_id) {
                        canonical_to_display(canon, rec.type_id, &self.document.schema, loc)
                    } else {
                        canon.clone()
                    }
                }
            }
        } else if let Some((tid, field)) = self.document.schema.find_field(addr.field_id) {
            if let Some(canon) = &field.formula {
                canonical_to_display(canon, tid, &self.document.schema, loc)
            } else {
                let val = self.document.cell_value(addr).clone();
                self.format_cell_for_edit(addr, &val)
            }
        } else {
            let val = self.document.cell_value(addr).clone();
            self.format_cell_for_edit(addr, &val)
        };
        self.address_bar_dirty = false;
    }

    pub fn apply_op(&mut self, op: Operation, label: &str) {
        self.cancel_background_view_rebuild();
        let op_for_oplog = self.current_path.as_ref().map(|_| op.clone());
        match self
            .history
            .apply(std::sync::Arc::make_mut(&mut self.document), op, label)
        {
            Ok(inv) => {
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
                self.doc_revision = self.doc_revision.wrapping_add(1);
                self.error_banner = None;
                self.status_message = label.to_string();
                if let Some(GridTarget::Cell(addr)) = self.active_target {
                    if self.document.record(addr.record_id).is_some() {
                        self.sync_address_bar_from_cell(addr);
                    } else {
                        self.select_first_cell();
                    }
                }
                self.update_quick_summary();
                self.maybe_refresh_lock_heartbeat();
                if let Some(op_delta) = op_for_oplog {
                    self.append_recovery_oplog_async(op_delta);
                }
            }
            Err(e) => {
                self.error_banner = Some(self.format_op_error(&e));
            }
        }
    }

    pub fn undo(&mut self) {
        self.cancel_background_view_rebuild();
        self.edit_session = None;
        self.undo_toast = None;
        match self
            .history
            .undo(std::sync::Arc::make_mut(&mut self.document))
        {
            Ok(Some(inv)) => {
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
                self.doc_revision = self.doc_revision.wrapping_add(1);
                self.status_message = self.t().messages.undone.clone();
                self.error_banner = None;
                if let Some(GridTarget::Cell(addr)) = self.active_target {
                    if self.document.record(addr.record_id).is_some() {
                        self.sync_address_bar_from_cell(addr);
                    } else {
                        self.select_first_cell();
                    }
                }
                self.update_quick_summary();
            }
            Ok(None) => {}
            Err(e) => self.error_banner = Some(self.format_op_error(&e)),
        }
    }

    pub fn redo(&mut self) {
        self.cancel_background_view_rebuild();
        self.edit_session = None;
        match self
            .history
            .redo(std::sync::Arc::make_mut(&mut self.document))
        {
            Ok(Some(inv)) => {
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
                self.doc_revision = self.doc_revision.wrapping_add(1);
                self.status_message = self.t().messages.redone.clone();
                self.error_banner = None;
                if let Some(GridTarget::Cell(addr)) = self.active_target {
                    if self.document.record(addr.record_id).is_some() {
                        self.sync_address_bar_from_cell(addr);
                    } else {
                        self.select_first_cell();
                    }
                }
                self.update_quick_summary();
            }
            Ok(None) => {}
            Err(e) => self.error_banner = Some(self.format_op_error(&e)),
        }
    }

    pub fn rebuild_view_and_layout(&mut self) {
        self.cancel_background_view_rebuild();
        self.view_cache.rebuild(&self.document, &self.view);
        self.layout
            .rebuild(&self.document, &self.view, &self.view_cache);
        self.formatted_cell_cache.clear();
        self.formula_errors_dirty = true;
        self.update_quick_summary();
    }

    pub fn cancel_background_view_rebuild(&mut self) {
        if let Some(handle) = self.background_view_rebuild.take() {
            handle
                .cancel
                .store(true, std::sync::atomic::Ordering::Relaxed);
            self.view_rebuild_generation = self.view_rebuild_generation.wrapping_add(1);
            let _ = handle.join.join();
            self.status_message = handle.prev_status;
        }
    }

    pub(super) fn cancel_background_quick_summary(&mut self) {
        if let Some(handle) = self.background_quick_summary.take() {
            handle
                .cancel
                .store(true, std::sync::atomic::Ordering::Relaxed);
            self.quick_summary_generation = self.quick_summary_generation.wrapping_add(1);
            let _ = handle.join.join();
        }
    }

    pub fn spawn_background_view_rebuild(&mut self, ctx: Option<&egui::Context>) {
        let prev_status = if let Some(old) = self.background_view_rebuild.take() {
            old.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
            let _ = old.join.join();
            old.prev_status
        } else {
            self.status_message.clone()
        };
        self.view_rebuild_generation = self.view_rebuild_generation.wrapping_add(1);
        let generation = self.view_rebuild_generation;
        let doc_revision = self.doc_revision;
        let doc_snap = std::sync::Arc::clone(&self.document);
        let view_snap = self.view.clone();
        let collapsed_w = self.collapsed_block_width;
        let row_h = self.layout.default_row_height();
        let sub_h = self.layout.subtotal_height();
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let cancel_bg = std::sync::Arc::clone(&cancel);
        let wake_ctx = ctx.cloned();
        let (tx, rx) = std::sync::mpsc::channel();
        self.status_message = self.t().messages.rebuilding_view.clone();

        let join = std::thread::spawn(move || {
            let mut new_cache = ViewCache::default();
            let res = if new_cache.rebuild_with_cancel(&doc_snap, &view_snap, &cancel_bg) {
                LayoutEngine::build_with_options_and_cancel(
                    &doc_snap,
                    &view_snap,
                    &new_cache,
                    collapsed_w,
                    row_h,
                    sub_h,
                    &cancel_bg,
                )
                .map(|new_layout| BackgroundViewRebuildResult {
                    generation,
                    doc_revision,
                    view_cache: new_cache,
                    layout: new_layout,
                })
            } else {
                None
            };
            let _ = tx.send(res);
            if let Some(c) = wake_ctx {
                c.request_repaint();
            }
        });

        self.background_view_rebuild = Some(BackgroundViewRebuildHandle {
            cancel,
            rx,
            join,
            prev_status,
        });
    }

    pub fn rebuild_view_and_layout_responsive(&mut self, ctx: Option<&egui::Context>) {
        if self.document.root_records.len() >= ASYNC_VIEW_REBUILD_MIN_ROOTS {
            self.spawn_background_view_rebuild(ctx);
        } else {
            self.rebuild_view_and_layout();
        }
    }

    pub fn new_document(&mut self) {
        self.cancel_background_quick_summary();
        self.flush_background_tasks();
        self.release_current_lock();
        let t = self.t();
        self.document = std::sync::Arc::new(Document::new_empty_with_root(
            &t.app.untitled,
            &t.schema_defaults.root_type_name,
        ));
        self.history.clear();
        self.doc_identity = None;
        self.oplog_seq = 0;
        self.last_lock_heartbeat = None;
        self.pending_auto_infer_columns.clear();
        self.internal_clipboard = None;
        self.view = ViewState::new();
        self.current_path = None;
        self.sync_warning = None;
        self.edit_session = None;
        self.view_dirty = false;
        self.active_level_filter = None;
        self.scroll_x = 0.0;
        self.scroll_y = 0.0;
        self.rebuild_view_and_layout();
        self.select_first_cell();
        self.status_message = self.t().messages.new_doc_created.clone();
        self.error_banner = None;
    }

    pub fn open_dialog(&mut self) {
        let filter_name = self.t().app.file_filter_name.clone();
        if let Some(path) = self
            .new_file_dialog()
            .add_filter(&filter_name, &[DOCUMENT_EXTENSION])
            .pick_file()
        {
            self.session_state.record_dialog_path(&path);
            self.save_session_state();
            self.open_path(path);
        }
    }

    pub fn open_path(&mut self, path: PathBuf) {
        match DocumentLock::acquire(&path) {
            Ok(lock) => self.finish_open_path(path, lock),
            Err(StoreError::LockedByAnotherInstance { detail }) => {
                if let Some(stale) = DocumentLock::inspect_stale_lock(&path) {
                    self.dialog = Some(ActiveDialog::StaleLockPrompt {
                        path,
                        detail,
                        pid: stale.pid,
                    });
                    self.error_banner = None;
                } else {
                    if !path.exists() {
                        self.session_state.remove_recent_file(&path);
                        self.save_session_state();
                    }
                    self.error_banner = Some(
                        self.format_store_error(&StoreError::LockedByAnotherInstance { detail }),
                    );
                }
            }
            Err(e) => {
                if !path.exists() {
                    self.session_state.remove_recent_file(&path);
                    self.save_session_state();
                }
                self.error_banner = Some(self.format_store_error(&e));
            }
        }
    }

    pub fn open_path_replacing_stale_lock(&mut self, path: PathBuf) {
        match DocumentLock::acquire_replacing_stale(&path) {
            Ok(lock) => self.finish_open_path(path, lock),
            Err(e) => {
                self.error_banner = Some(self.format_store_error(&e));
            }
        }
    }

    pub(super) fn finish_open_path(&mut self, path: PathBuf, lock: DocumentLock) {
        self.cancel_background_quick_summary();
        self.flush_background_tasks();
        let has_recovery = SqliteStore::has_recovery(&path);
        let file_bytes = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);

        if file_bytes >= ASYNC_OPEN_MIN_BYTES {
            let path_bg = path.clone();
            let (tx, rx) = std::sync::mpsc::channel();
            let join = std::thread::spawn(move || {
                let store = SqliteStore::new();
                let res = store.load(&path_bg);
                let identity = res
                    .as_ref()
                    .ok()
                    .and_then(|_| SqliteStore::read_document_identity(&path_bg));
                let _ = tx.send(BackgroundOpenResult {
                    path: path_bg,
                    lock,
                    has_recovery,
                    identity,
                    result: res,
                });
            });
            self.background_open = Some(BackgroundOpenHandle { rx, join });
            self.status_message = self.t().messages.opening_in_progress.clone();
            return;
        }

        let res = self.store.load(&path);
        let identity = res
            .as_ref()
            .ok()
            .and_then(|_| SqliteStore::read_document_identity(&path));
        self.apply_loaded_document(BackgroundOpenResult {
            path,
            lock,
            has_recovery,
            identity,
            result: res,
        });
    }

    fn apply_loaded_document(&mut self, loaded: BackgroundOpenResult) {
        let BackgroundOpenResult {
            path,
            lock,
            has_recovery,
            identity,
            result,
        } = loaded;
        match result {
            Ok((doc, view)) => {
                let t0 = std::time::Instant::now();
                self.release_current_lock();
                self.doc_lock = Some(lock);
                self.last_lock_heartbeat = Some(std::time::Instant::now());
                self.doc_identity = identity;
                self.oplog_seq = 0;
                self.sync_warning = detect_sync_or_network_path(&path);
                self.document = std::sync::Arc::new(doc);
                self.view = view;
                self.history.clear();
                self.pending_auto_infer_columns.clear();
                self.internal_clipboard = None;
                self.view_dirty = false;
                self.current_path = Some(path.clone());
                self.edit_session = None;
                self.scroll_x = 0.0;
                self.scroll_y = 0.0;
                self.session_state.record_recent_file(&path);
                self.save_session_state();
                self.rebuild_view_and_layout();
                self.select_first_cell();
                tracing::info!(
                    layout_ms = t0.elapsed().as_millis() as u64,
                    records = self.document.total_records(),
                    "applied opened document to UI"
                );
                self.status_message = fmt1(&self.t().messages.opened_path, path.display());
                self.error_banner = None;
                if has_recovery {
                    self.dialog = Some(ActiveDialog::RecoveryPrompt { path });
                }
            }
            Err(e) => {
                lock.release();
                if !path.exists() {
                    self.session_state.remove_recent_file(&path);
                    self.save_session_state();
                }
                self.error_banner = Some(self.format_store_error(&e));
            }
        }
    }

    pub fn save(&mut self) {
        if let Some(path) = self.current_path.clone() {
            self.spawn_background_save(path, None, false);
        } else {
            self.save_as();
        }
    }

    fn spawn_background_save(
        &mut self,
        path: PathBuf,
        new_lock: Option<DocumentLock>,
        is_save_as: bool,
    ) {
        self.flush_background_tasks();
        let doc_snap = std::sync::Arc::clone(&self.document);
        let view_snap = self.view.clone();
        let revision = self.doc_revision;
        let history_pos = self.history.position();
        let path_bg = path.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let join = std::thread::spawn(move || {
            let store = SqliteStore::new();
            let res = match store.save(&path_bg, &doc_snap, &view_snap) {
                Ok(()) => Ok(store.clear_recovery(&path_bg).err()),
                Err(e) => Err(e),
            };
            let saved_identity = res
                .as_ref()
                .ok()
                .and_then(|_| SqliteStore::read_document_identity(&path_bg));
            let _ = tx.send(BackgroundSaveResult {
                path: path_bg,
                revision,
                history_pos,
                is_save_as,
                new_lock,
                saved_identity,
                result: res,
            });
        });
        self.background_save = Some(BackgroundSaveHandle { rx, join });
        self.status_message = self.t().messages.saving_in_progress.clone();
    }

    pub fn save_as(&mut self) {
        self.flush_background_tasks();
        let suggested = format!("{}.{}", self.document.title, DOCUMENT_EXTENSION);
        let filter_name = self.t().app.file_filter_name.clone();
        if let Some(mut path) = self
            .new_file_dialog()
            .set_file_name(&suggested)
            .add_filter(&filter_name, &[DOCUMENT_EXTENSION])
            .save_file()
        {
            if path.extension().is_none() {
                path.set_extension(DOCUMENT_EXTENSION);
            }
            self.session_state.record_dialog_path(&path);
            let same_path = self.current_path.as_ref() == Some(&path);
            let new_lock = if same_path {
                None
            } else {
                match DocumentLock::acquire(&path) {
                    Ok(l) => Some(l),
                    Err(e) => {
                        self.error_banner = Some(self.format_store_error(&e));
                        return;
                    }
                }
            };
            if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                std::sync::Arc::make_mut(&mut self.document).title = stem.to_string();
            }
            self.spawn_background_save(path, new_lock, true);
        }
    }

    pub(crate) fn release_current_lock(&mut self) {
        self.flush_background_tasks();
        if let Some(path) = self.current_path.clone() {
            if let Err(err) = self.store.clear_recovery(&path) {
                self.error_banner = Some(self.format_store_error(&err));
            }
        }
        if let Some(lock) = self.doc_lock.take() {
            lock.release();
        }
    }

    #[cfg(test)]
    #[must_use]
    pub fn recovery_in_flight(&self) -> bool {
        self.background_recovery.is_some()
    }

    #[must_use]
    pub fn is_saving(&self) -> bool {
        self.background_save.is_some()
    }

    #[must_use]
    pub fn is_opening(&self) -> bool {
        self.background_open.is_some()
    }

    #[must_use]
    pub fn has_background_tasks(&self) -> bool {
        self.background_save.is_some()
            || self.background_open.is_some()
            || self.background_recovery.is_some()
            || self.background_view_rebuild.is_some()
            || self.background_quick_summary.is_some()
            || self.system_font_rx.is_some()
    }

    pub(super) fn apply_background_save_result(&mut self, res: BackgroundSaveResult) {
        match res.result {
            Ok(rec_err) => {
                if let Some(l) = res.new_lock {
                    self.release_current_lock();
                    self.doc_lock = Some(l);
                    self.last_lock_heartbeat = Some(std::time::Instant::now());
                }
                if res.is_save_as {
                    self.current_path = Some(res.path.clone());
                    self.sync_warning = detect_sync_or_network_path(&res.path);
                    self.session_state.record_recent_file(&res.path);
                    self.save_session_state();
                }
                self.doc_identity = res.saved_identity;
                self.oplog_seq = 0;
                if self.doc_revision == res.revision && self.history.position() == res.history_pos {
                    self.history.mark_saved();
                    self.view_dirty = false;
                }
                self.status_message = if res.is_save_as {
                    fmt1(&self.t().messages.saved_as_path, res.path.display())
                } else {
                    fmt1(&self.t().messages.saved_path, res.path.display())
                };
                self.error_banner = rec_err.map(|e| self.format_store_error(&e));
            }
            Err(e) => {
                if let Some(l) = res.new_lock {
                    l.release();
                }
                self.error_banner = Some(self.format_store_error(&e));
            }
        }
    }

    fn poll_background_file_io(&mut self) {
        if let Some(handle) = self.background_open.take() {
            match handle.rx.try_recv() {
                Ok(res) => {
                    let _ = handle.join.join();
                    self.apply_loaded_document(res);
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    self.background_open = Some(handle);
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    let _ = handle.join.join();
                }
            }
        }
        if let Some(handle) = self.background_save.take() {
            match handle.rx.try_recv() {
                Ok(res) => {
                    let _ = handle.join.join();
                    self.apply_background_save_result(res);
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    self.background_save = Some(handle);
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    let _ = handle.join.join();
                }
            }
        }
        if let Some(handle) = self.background_recovery.take() {
            match handle.rx.try_recv() {
                Ok(res) => {
                    let _ = handle.join.join();
                    if let Err(e) = res {
                        self.error_banner = Some(self.format_store_error(&e));
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    self.background_recovery = Some(handle);
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    let _ = handle.join.join();
                }
            }
        }
    }

    pub fn poll_background_tasks(&mut self) {
        self.poll_background_file_io();
        if let Some(handle) = self.background_view_rebuild.take() {
            match handle.rx.try_recv() {
                Ok(maybe_res) => {
                    let _ = handle.join.join();
                    self.status_message = handle.prev_status;
                    if let Some(res) = maybe_res {
                        self.apply_background_view_rebuild(res);
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    self.background_view_rebuild = Some(handle);
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    let _ = handle.join.join();
                    self.status_message = handle.prev_status;
                }
            }
        }
        if let Some(handle) = self.background_quick_summary.take() {
            match handle.rx.try_recv() {
                Ok(maybe_res) => {
                    let _ = handle.join.join();
                    if let Some(res) = maybe_res {
                        if res.generation == self.quick_summary_generation
                            && res.doc_revision == self.doc_revision
                        {
                            self.quick_summary = res.quick_summary;
                        }
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    self.background_quick_summary = Some(handle);
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    let _ = handle.join.join();
                }
            }
        }
    }

    fn apply_background_view_rebuild(&mut self, res: BackgroundViewRebuildResult) {
        if res.generation == self.view_rebuild_generation && res.doc_revision == self.doc_revision {
            self.view_cache = res.view_cache;
            self.layout = res.layout;
            self.formatted_cell_cache.clear();
            self.formula_errors_dirty = true;
            self.update_quick_summary();
        }
    }

    pub fn flush_background_tasks(&mut self) {
        if let Some(handle) = self.background_open.take() {
            let received = handle.rx.recv().ok();
            let _ = handle.join.join();
            if let Some(res) = received {
                self.apply_loaded_document(res);
            }
        }
        if let Some(handle) = self.background_save.take() {
            let received = handle.rx.recv().ok();
            let _ = handle.join.join();
            if let Some(res) = received {
                self.apply_background_save_result(res);
            }
        }
        if let Some(handle) = self.background_recovery.take() {
            let received = handle.rx.recv().ok();
            let _ = handle.join.join();
            if let Some(Err(e)) = received {
                self.error_banner = Some(self.format_store_error(&e));
            }
        }
        if let Some(handle) = self.background_view_rebuild.take() {
            let received = handle.rx.recv().ok().flatten();
            let _ = handle.join.join();
            self.status_message = handle.prev_status;
            if let Some(res) = received {
                self.apply_background_view_rebuild(res);
            }
        }
        if let Some(handle) = self.background_quick_summary.take() {
            let received = handle.rx.recv().ok().flatten();
            let _ = handle.join.join();
            if let Some(res) = received {
                if res.generation == self.quick_summary_generation
                    && res.doc_revision == self.doc_revision
                {
                    self.quick_summary = res.quick_summary;
                }
            }
        }
    }

    fn maybe_refresh_lock_heartbeat(&mut self) {
        let Some(lock) = &self.doc_lock else {
            return;
        };
        let now = std::time::Instant::now();
        let should_beat = self
            .last_lock_heartbeat
            .is_none_or(|prev| now.duration_since(prev).as_secs() >= 30);
        if should_beat {
            lock.refresh_heartbeat();
            self.last_lock_heartbeat = Some(now);
        }
    }

    /// Anexa o delta da operação em `.recovery.oplog` ($O(\Delta)$, Onda 2 de M7) em thread dedicada.
    fn append_recovery_oplog_async(&mut self, op: Operation) {
        let Some(path) = self.current_path.clone() else {
            return;
        };
        if self.doc_identity.is_none() {
            self.doc_identity = SqliteStore::read_document_identity(&path);
        }
        let Some(identity) = self.doc_identity else {
            return;
        };
        // Aguarda eventual gravação anterior de oplog (sub-milissegundo) para preservar ordem dos frames.
        if let Some(prev) = self.background_recovery.take() {
            let received = prev.rx.recv().ok();
            let _ = prev.join.join();
            if let Some(Err(e)) = received {
                self.error_banner = Some(self.format_store_error(&e));
            }
        }
        self.oplog_seq = self.oplog_seq.saturating_add(1);
        let seq = self.oplog_seq;
        let (tx, rx) = std::sync::mpsc::channel();
        let join = std::thread::spawn(move || {
            let res = nestor_store::append_oplog_operation(&path, identity, seq, &op);
            let _ = tx.send(res);
        });
        self.background_recovery = Some(BackgroundRecoveryHandle { rx, join });
    }

    pub fn start_cell_edit(
        &mut self,
        addr: CellAddress,
        mode: EditMode,
        initial_text: Option<String>,
    ) {
        let original_val = match self.document.cell_overrides.get(&addr) {
            Some(CellOverride::Literal(v)) => v.clone(),
            _ => self.document.cell_value(addr).clone(),
        };
        let original_raw = self.format_cell_for_edit(addr, &original_val);
        let buffer = match (mode, initial_text) {
            (EditMode::Typing, Some(t)) => t,
            (EditMode::Typing, None) => String::new(),
            (EditMode::Editing, _) => original_raw,
        };
        self.edit_session = Some(EditSession {
            address: addr,
            mode,
            buffer,
            error_message: None,
            request_initial_focus: true,
        });
    }

    /// Confirma edição inline; mantém editor aberto com aviso se valor for inválido para o tipo.
    pub fn commit_cell_edit(&mut self) -> bool {
        let Some(mut session) = self.edit_session.take() else {
            return true;
        };
        let lbl = self.t().messages.op_edit_cell.clone();
        if let Err(kind) = self.commit_cell_text_value(session.address, &session.buffer, &lbl) {
            session.error_message = Some(fmt2(
                &self.t().messages.invalid_cell_inline,
                self.scalar_kind_label(kind),
                &session.buffer,
            ));
            session.request_initial_focus = true;
            self.edit_session = Some(session);
            return false;
        }
        true
    }

    pub fn cancel_cell_edit(&mut self) {
        self.edit_literal_override = false;
        if let Some(session) = self.edit_session.take() {
            self.sync_address_bar_from_cell(session.address);
        }
    }

    pub fn navigate(&mut self, dir: MoveDirection, extend_selection: bool) {
        let current_target = self.active_target.clone();
        if let Some((next_target, y_top, x_pos)) = move_visual(
            &self.document,
            &self.view,
            &self.view_cache,
            &self.layout.columns,
            &self.layout.metrics,
            current_target.as_ref(),
            dir,
            &mut self.anchor_memory,
            self.last_viewport_h,
        ) {
            if extend_selection {
                if let (Some(anchor_cell), GridTarget::Cell(focus_cell)) =
                    (self.selection_anchor_cell(), &next_target)
                {
                    self.active_target = Some(next_target.clone());
                    self.view.selection = Some(Selection::VisualRange {
                        anchor: anchor_cell,
                        focus: *focus_cell,
                    });
                    self.sync_address_bar_from_cell(*focus_cell);
                    self.update_quick_summary();
                    self.ensure_visible(x_pos, y_top);
                    return;
                }
            }
            self.active_target = Some(next_target.clone());
            match next_target {
                GridTarget::Cell(addr) => {
                    self.view.selection = Some(Selection::Cell(addr));
                    self.sync_address_bar_from_cell(addr);
                }
                GridTarget::AddChildSlot { .. } | GridTarget::CollapsedBadge { .. } => {
                    self.view.selection = None;
                    self.address_bar_buffer.clear();
                }
            }
            self.update_quick_summary();
            self.ensure_visible(x_pos, y_top);
        }
    }

    pub(super) fn selection_anchor_cell(&self) -> Option<CellAddress> {
        match &self.view.selection {
            Some(Selection::Cell(a)) => Some(*a),
            Some(Selection::VisualRange { anchor, .. }) => Some(*anchor),
            Some(Selection::MultiRanges(ranges)) => ranges.last().map(|r| r.anchor),
            _ => None,
        }
    }

    pub fn ensure_visible(&mut self, x: f32, y_top: i64) {
        let y_f = y_top as f64;
        let vp_h = f64::from(self.last_viewport_h);
        let row_h = self.layout.default_row_height() as f64;
        if y_f < self.scroll_y {
            self.scroll_y = y_f;
        } else if y_f + row_h > self.scroll_y + vp_h - 10.0 {
            self.scroll_y = (y_f + row_h - vp_h + row_h).max(0.0);
        }
        if x < self.scroll_x {
            self.scroll_x = x;
        } else if x + 140.0 > self.scroll_x + self.last_viewport_w {
            self.scroll_x = (x + 160.0 - self.last_viewport_w).max(0.0);
        }
    }
}
