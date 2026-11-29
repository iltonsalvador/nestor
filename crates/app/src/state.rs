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

//! Estado principal da aplicação e coordenação entre core, view, layout, store e IO.

use crate::fonts::UiFonts;
use crate::theme::{Palette, ThemeMode};
use nestor_core::synthetic::{build_demo_document, build_demo_document_en};
use nestor_core::{
    Alignment, CellAddress, ColorRgba, DataOp, DateFormat, Document, FieldId, Format, FormatOp,
    NaiveDate, NumberFormat, Operation, OperationError, RecordId, RecordSubtree, ScalarKind,
    SchemaError, TypeId, UndoHistory, Value,
};
use nestor_format::{format_value_with_locale, parse_user_input, resolve_format, NumberLocale};
use nestor_i18n::{fmt1, fmt2, Locale, Translations};
use nestor_import_export::{
    build_paste_batch, export_csv_block, export_json, import_csv_new_document_with_col_prefix,
    import_json, inspect_csv, inspect_json_with_root_name, parse_tsv_matrix,
    selection_to_tsv_with_locale, CsvPreview, ImportExportError, JsonImportOptions, JsonPreview,
    MAX_IMPORT_BYTES,
};
use nestor_layout::{
    move_visual, AnchorMemory, GridTarget, LayoutEngine, LeafKind, MoveDirection, MAX_ROW_HEIGHT,
    MIN_ROW_HEIGHT, ROW_HEIGHT,
};
use nestor_store::{
    detect_sync_or_network_path, DocumentLock, SqliteStore, Store, StoreError, SyncWarningKind,
    DOCUMENT_EXTENSION,
};
use nestor_view::{AggKind, FilterOp, Selection, ViewCache, ViewState};
use std::collections::HashSet;
use std::path::PathBuf;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum EditMode {
    Typing,
    Editing,
}

#[derive(Clone, Debug)]
pub struct EditSession {
    pub address: CellAddress,
    pub mode: EditMode,
    pub buffer: String,
    pub error_message: Option<String>,
    pub request_initial_focus: bool,
}

#[derive(Clone, Debug)]
pub struct FilterPopoverState {
    pub field_id: FieldId,
    pub anchor_pos: egui::Pos2,
    pub search_text: String,
    pub distinct_items: Vec<(String, usize)>,
    pub empty_count: usize,
    pub selected_distinct: HashSet<String>,
    pub include_empty: bool,
    pub all_selected: bool,
    pub show_empty_parents: bool,
    pub cond_op_idx: usize,
    pub cond_operand: String,
    pub just_opened: bool,
    pub last_combo_rect: Option<egui::Rect>,
}

#[derive(Clone, Debug)]
pub struct AggPopoverState {
    pub field_id: FieldId,
    pub anchor_pos: egui::Pos2,
    pub just_opened: bool,
}

#[derive(Clone, Debug)]
pub enum ContextTarget {
    Cell {
        address: CellAddress,
    },
    RecordBar {
        record_id: RecordId,
        type_id: TypeId,
    },
    HeaderColumn {
        type_id: TypeId,
        field_id: FieldId,
    },
    HeaderBlock {
        type_id: TypeId,
        collection_field: Option<FieldId>,
    },
}

#[derive(Clone, Debug)]
pub struct RowResizeState {
    pub record_id: RecordId,
    pub start_mouse_y: f32,
    pub start_height: i64,
    pub current_height: i64,
    pub guide_x_start: f32,
    pub guide_x_end: f32,
    pub is_root: bool,
}

pub type RecordDragAnchor = (Option<(RecordId, FieldId)>, TypeId, RecordId);

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum RibbonPopoverKind {
    ImportExport,
    TextColor,
    FillColor,
    NumberFormat,
    ExtraLevels,
    Totals,
    More,
    Language,
}

#[derive(Clone, Debug)]
pub struct RibbonPopoverState {
    pub kind: RibbonPopoverKind,
    pub anchor_pos: egui::Pos2,
    pub just_opened: bool,
    pub custom_hex: String,
    pub show_custom: bool,
}

#[derive(Clone, Debug)]
pub struct ContextMenuState {
    pub target: ContextTarget,
    pub pos: egui::Pos2,
    pub just_opened: bool,
}

#[derive(Clone, Debug)]
pub enum ActiveDialog {
    AddField {
        type_id: TypeId,
        name: String,
        kind: ScalarKind,
    },
    RenameField {
        type_id: TypeId,
        field_id: FieldId,
        name: String,
    },
    ChangeFieldKind {
        type_id: TypeId,
        field_id: FieldId,
        current_kind: ScalarKind,
        new_kind: ScalarKind,
    },
    AddCollection {
        parent_type_id: TypeId,
        name: String,
        first_col_name: String,
    },
    RenameBlock {
        type_id: TypeId,
        name: String,
    },
    ConfirmDeleteField {
        type_id: TypeId,
        field_id: FieldId,
        field_name: String,
        affected_values: usize,
    },
    JsonImportPreview {
        path: PathBuf,
        bytes: Vec<u8>,
        preview: JsonPreview,
        skip_scalar_arrays: bool,
    },
    CsvImportPreview {
        path: PathBuf,
        bytes: Vec<u8>,
        preview: CsvPreview,
        delimiter: char,
    },
    CsvExportPick {
        selected_type: TypeId,
        delimiter: char,
        only_visible: bool,
    },
    PasteConfirmExtra {
        start_cell: CellAddress,
        matrix: Vec<Vec<String>>,
        extra_rows: usize,
    },
    RecoveryPrompt {
        path: PathBuf,
    },
    SetRowHeight {
        record_id: RecordId,
        height_text: String,
    },
    About,
}

#[derive(Clone, Debug)]
pub struct HeaderRenameSession {
    pub type_id: TypeId,
    pub field_id: FieldId,
    pub buffer: String,
    pub request_focus: bool,
}

pub struct EditorApp {
    pub document: Document,
    pub history: UndoHistory,
    pub view: ViewState,
    pub view_cache: ViewCache,
    pub layout: LayoutEngine,
    pub anchor_memory: AnchorMemory,
    pub active_target: Option<GridTarget>,

    pub current_path: Option<PathBuf>,
    pub doc_lock: Option<DocumentLock>,
    pub sync_warning: Option<SyncWarningKind>,

    pub locale: Locale,
    pub theme_mode: ThemeMode,
    pub fonts: UiFonts,
    pub scroll_x: f32,
    pub scroll_y: f32,
    pub last_viewport_w: f32,
    pub last_viewport_h: f32,

    pub edit_session: Option<EditSession>,
    pub address_bar_buffer: String,
    pub address_bar_dirty: bool,
    pub header_rename: Option<HeaderRenameSession>,

    pub filter_popover: Option<FilterPopoverState>,
    pub agg_popover: Option<AggPopoverState>,
    pub context_menu: Option<ContextMenuState>,
    pub ribbon_popover: Option<RibbonPopoverState>,
    pub dialog: Option<ActiveDialog>,

    pub status_message: String,
    pub error_banner: Option<String>,
    pub quick_summary: Option<String>,
    pub drag_select_anchor: Option<CellAddress>,
    pub drag_select_record_anchor: Option<RecordDragAnchor>,
    pub resizing_col: Option<(FieldId, f32, f32)>,
    pub resizing_row: Option<RowResizeState>,
    pub dragging_col: Option<(TypeId, FieldId, f32)>,
    pub suppress_grid_click_until_release: bool,
    pub last_text_color: ColorRgba,
    pub last_fill_color: ColorRgba,
    pub active_level_filter: Option<usize>,
    pub last_window_title: String,

    pub clipboard: Option<arboard::Clipboard>,
    pub store: SqliteStore,
    pub last_recovery_ops: usize,
}

impl EditorApp {
    #[must_use]
    pub fn new(start_with_demo: bool, locale: Locale) -> Self {
        let t = locale.strings();
        let mut view = ViewState::new();
        let (document, title_msg, active_level_filter) = if start_with_demo {
            let (d, ids) = match locale {
                Locale::PtBr => build_demo_document(),
                Locale::En => build_demo_document_en(),
            };
            view.collapsed_blocks.insert(ids.ped_anexos);
            view.aggregations.insert(ids.item_qtde, vec![AggKind::Sum]);
            view.aggregations.insert(ids.item_unit, vec![AggKind::Sum]);
            view.aggregations.insert(ids.lote_qtd, vec![AggKind::Sum]);
            view.aggregations.insert(ids.pag_val, vec![AggKind::Sum]);
            (d, t.messages.demo_loaded.clone(), Some(3))
        } else {
            (
                Document::new_empty_with_root(&t.app.untitled, &t.schema_defaults.root_type_name),
                t.messages.empty_doc_ready.clone(),
                None,
            )
        };
        let view_cache = ViewCache::build(&document, &view);
        let layout = LayoutEngine::build(&document, &view, &view_cache);
        let clipboard = arboard::Clipboard::new().ok();

        let mut app = Self {
            document,
            history: UndoHistory::new(),
            view,
            view_cache,
            layout,
            anchor_memory: AnchorMemory::default(),
            active_target: None,
            current_path: None,
            doc_lock: None,
            sync_warning: None,
            locale,
            theme_mode: ThemeMode::System,
            fonts: UiFonts::detect_from_environment(),
            scroll_x: 0.0,
            scroll_y: 0.0,
            last_viewport_w: 1100.0,
            last_viewport_h: 520.0,
            edit_session: None,
            address_bar_buffer: String::new(),
            address_bar_dirty: false,
            header_rename: None,
            filter_popover: None,
            agg_popover: None,
            context_menu: None,
            ribbon_popover: None,
            dialog: None,
            status_message: title_msg,
            error_banner: None,
            quick_summary: None,
            drag_select_anchor: None,
            drag_select_record_anchor: None,
            resizing_col: None,
            resizing_row: None,
            dragging_col: None,
            suppress_grid_click_until_release: false,
            last_text_color: ColorRgba::new(196, 43, 28, 255),
            last_fill_color: ColorRgba::new(255, 244, 206, 255),
            active_level_filter,
            last_window_title: String::new(),
            clipboard,
            store: SqliteStore::new(),
            last_recovery_ops: 0,
        };
        app.select_first_cell();
        app
    }

    #[must_use]
    pub fn t(&self) -> &'static Translations {
        self.locale.strings()
    }

    #[must_use]
    pub const fn number_locale(&self) -> NumberLocale {
        match self.locale {
            Locale::PtBr => NumberLocale::PT_BR,
            Locale::En => NumberLocale::EN,
        }
    }

    #[must_use]
    pub fn scalar_kind_label(&self, kind: ScalarKind) -> &str {
        let t = self.t();
        match kind {
            ScalarKind::Text => &t.app.kind_text,
            ScalarKind::Number => &t.app.kind_number,
            ScalarKind::Date => &t.app.kind_date,
            ScalarKind::Boolean => &t.app.kind_boolean,
        }
    }

    #[must_use]
    pub fn agg_kind_label(&self, kind: AggKind) -> &str {
        let t = self.t();
        match kind {
            AggKind::Count => &t.aggregations.count,
            AggKind::Sum => &t.aggregations.sum,
            AggKind::Avg => &t.aggregations.avg,
            AggKind::Min => &t.aggregations.min,
            AggKind::Max => &t.aggregations.max,
            AggKind::Distinct => &t.aggregations.distinct,
        }
    }

    #[must_use]
    pub fn agg_kind_short_label(&self, kind: AggKind) -> &str {
        let t = self.t();
        match kind {
            AggKind::Count => &t.aggregations.short_count,
            AggKind::Sum => &t.aggregations.short_sum,
            AggKind::Avg => &t.aggregations.short_avg,
            AggKind::Min => &t.aggregations.short_min,
            AggKind::Max => &t.aggregations.short_max,
            AggKind::Distinct => &t.aggregations.short_distinct,
        }
    }

    #[must_use]
    pub fn filter_op_label(&self, op: FilterOp) -> &str {
        let t = self.t();
        match op {
            FilterOp::Eq => &t.filter.op_eq,
            FilterOp::Ne => &t.filter.op_ne,
            FilterOp::Gt => &t.filter.op_gt,
            FilterOp::Ge => &t.filter.op_ge,
            FilterOp::Lt => &t.filter.op_lt,
            FilterOp::Le => &t.filter.op_le,
            FilterOp::Contains => &t.filter.op_contains,
            FilterOp::IsEmpty => &t.filter.op_is_empty,
            FilterOp::NotEmpty => &t.filter.op_not_empty,
        }
    }

    pub fn set_locale(&mut self, locale: Locale) {
        if self.locale == locale {
            return;
        }
        let prev_t = self.locale.strings();
        let next_t = locale.strings();
        if self.current_path.is_none()
            && self.document.root_records.is_empty()
            && self.document.title == prev_t.app.untitled
        {
            self.document.title = next_t.app.untitled.clone();
            if let Some(root_td) = self
                .document
                .schema
                .type_def_mut(self.document.schema.root_type)
            {
                if root_td.name == prev_t.schema_defaults.root_type_name {
                    root_td.name = next_t.schema_defaults.root_type_name.clone();
                }
            }
            self.rebuild_view_and_layout();
        }
        self.locale = locale;
        self.update_quick_summary();
        self.status_message = fmt1(&next_t.messages.language_changed, locale.native_name());
    }

    #[must_use]
    pub fn format_store_error(&self, err: &StoreError) -> String {
        let e = &self.t().errors;
        match err {
            StoreError::LockedByAnotherInstance { detail } => fmt1(&e.store_locked, detail),
            StoreError::UnsupportedFutureVersion(v) => fmt1(&e.store_future_version, v),
            StoreError::InvalidFileFormat => e.store_invalid_format.clone(),
            StoreError::CorruptedDocument(msg) => fmt1(&e.store_corrupted, msg),
            StoreError::Io(io) => fmt1(&e.store_io, io),
            StoreError::Sqlite(sq) => fmt1(&e.store_sqlite, sq),
            StoreError::Serde(se) => fmt1(&e.store_serde, se),
        }
    }

    #[must_use]
    pub fn format_ie_error(&self, err: &ImportExportError) -> String {
        let e = &self.t().errors;
        match err {
            ImportExportError::SizeLimitExceeded { limit } => fmt1(&e.ie_size_limit, limit),
            ImportExportError::Json(je) => fmt1(&e.ie_json, je),
            ImportExportError::UnsupportedStructure(s) => fmt1(&e.ie_unsupported, s),
            ImportExportError::InvalidCsv(s) => fmt1(&e.ie_csv, s),
            ImportExportError::TypeNotFound => e.ie_type_not_found.clone(),
        }
    }

    #[must_use]
    pub fn format_op_error(&self, err: &OperationError) -> String {
        let e = &self.t().errors;
        match err {
            OperationError::RecordNotFound(rid) => fmt1(&e.op_record_not_found, rid),
            OperationError::Schema(se) => fmt1(&e.op_schema, self.format_schema_error(se)),
            OperationError::Invalid(s) => fmt1(&e.op_invalid, s),
        }
    }

    #[must_use]
    pub fn format_schema_error(&self, err: &SchemaError) -> String {
        err.to_string()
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
        self.address_bar_buffer = self.document.cell_value(addr).to_raw_string();
        self.address_bar_dirty = false;
    }

    pub fn apply_op(&mut self, op: Operation, label: &str) {
        match self.history.apply(&mut self.document, op, label) {
            Ok(inv) => {
                self.view_cache
                    .apply_invalidation(&self.document, &self.view, &inv);
                self.layout
                    .apply_invalidation(&self.document, &self.view, &self.view_cache, &inv);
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
                self.maybe_write_recovery();
            }
            Err(e) => {
                self.error_banner = Some(self.format_op_error(&e));
            }
        }
    }

    pub fn undo(&mut self) {
        self.edit_session = None;
        match self.history.undo(&mut self.document) {
            Ok(Some(inv)) => {
                self.view_cache
                    .apply_invalidation(&self.document, &self.view, &inv);
                self.layout
                    .apply_invalidation(&self.document, &self.view, &self.view_cache, &inv);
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
        self.edit_session = None;
        match self.history.redo(&mut self.document) {
            Ok(Some(inv)) => {
                self.view_cache
                    .apply_invalidation(&self.document, &self.view, &inv);
                self.layout
                    .apply_invalidation(&self.document, &self.view, &self.view_cache, &inv);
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
        self.view_cache.rebuild(&self.document, &self.view);
        self.layout
            .rebuild(&self.document, &self.view, &self.view_cache);
        self.update_quick_summary();
    }

    pub fn new_document(&mut self) {
        self.release_current_lock();
        let t = self.t();
        self.document =
            Document::new_empty_with_root(&t.app.untitled, &t.schema_defaults.root_type_name);
        self.history.clear();
        self.view = ViewState::new();
        self.current_path = None;
        self.sync_warning = None;
        self.edit_session = None;
        self.active_level_filter = None;
        self.scroll_x = 0.0;
        self.scroll_y = 0.0;
        self.rebuild_view_and_layout();
        self.select_first_cell();
        self.status_message = self.t().messages.new_doc_created.clone();
        self.error_banner = None;
    }

    pub fn load_demo(&mut self) {
        self.release_current_lock();
        let (doc, ids) = match self.locale {
            Locale::PtBr => build_demo_document(),
            Locale::En => build_demo_document_en(),
        };
        self.document = doc;
        self.history.clear();
        self.view = ViewState::new();
        self.view.collapsed_blocks.insert(ids.ped_anexos);
        self.view
            .aggregations
            .insert(ids.item_qtde, vec![nestor_view::AggKind::Sum]);
        self.view
            .aggregations
            .insert(ids.item_unit, vec![nestor_view::AggKind::Sum]);
        self.view
            .aggregations
            .insert(ids.lote_qtd, vec![nestor_view::AggKind::Sum]);
        self.view
            .aggregations
            .insert(ids.pag_val, vec![nestor_view::AggKind::Sum]);
        self.current_path = None;
        self.sync_warning = None;
        self.edit_session = None;
        self.active_level_filter = Some(3);
        self.scroll_x = 0.0;
        self.scroll_y = 0.0;
        self.rebuild_view_and_layout();
        self.select_first_cell();
        self.status_message = self.t().messages.demo_loaded_short.clone();
        self.error_banner = None;
    }

    pub fn open_dialog(&mut self) {
        let filter_name = self.t().app.file_filter_name.clone();
        if let Some(path) = rfd::FileDialog::new()
            .add_filter(&filter_name, &[DOCUMENT_EXTENSION])
            .pick_file()
        {
            self.open_path(path);
        }
    }

    pub fn open_path(&mut self, path: PathBuf) {
        match DocumentLock::acquire(&path) {
            Ok(lock) => {
                let has_recovery = SqliteStore::recovery_path_for(&path).exists();
                match self.store.load(&path) {
                    Ok((doc, view)) => {
                        self.release_current_lock();
                        self.doc_lock = Some(lock);
                        self.sync_warning = detect_sync_or_network_path(&path);
                        self.document = doc;
                        self.view = view;
                        self.history.clear();
                        self.current_path = Some(path.clone());
                        self.edit_session = None;
                        self.scroll_x = 0.0;
                        self.scroll_y = 0.0;
                        self.rebuild_view_and_layout();
                        self.select_first_cell();
                        self.status_message = fmt1(&self.t().messages.opened_path, path.display());
                        self.error_banner = None;
                        if has_recovery {
                            self.dialog = Some(ActiveDialog::RecoveryPrompt { path });
                        }
                    }
                    Err(e) => {
                        lock.release();
                        self.error_banner = Some(self.format_store_error(&e));
                    }
                }
            }
            Err(e) => {
                self.error_banner = Some(self.format_store_error(&e));
            }
        }
    }

    pub fn save(&mut self) {
        if let Some(path) = self.current_path.clone() {
            match self.store.save(&path, &self.document, &self.view) {
                Ok(()) => {
                    let _ = self.store.clear_recovery(&path);
                    self.history.mark_saved();
                    self.status_message = fmt1(&self.t().messages.saved_path, path.display());
                    self.error_banner = None;
                }
                Err(e) => self.error_banner = Some(self.format_store_error(&e)),
            }
        } else {
            self.save_as();
        }
    }

    pub fn save_as(&mut self) {
        let suggested = format!("{}.{}", self.document.title, DOCUMENT_EXTENSION);
        let filter_name = self.t().app.file_filter_name.clone();
        if let Some(mut path) = rfd::FileDialog::new()
            .set_file_name(&suggested)
            .add_filter(&filter_name, &[DOCUMENT_EXTENSION])
            .save_file()
        {
            if path.extension().is_none() {
                path.set_extension(DOCUMENT_EXTENSION);
            }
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
                self.document.title = stem.to_string();
            }
            match self.store.save(&path, &self.document, &self.view) {
                Ok(()) => {
                    let _ = self.store.clear_recovery(&path);
                    if let Some(l) = new_lock {
                        self.release_current_lock();
                        self.doc_lock = Some(l);
                    }
                    self.current_path = Some(path.clone());
                    self.sync_warning = detect_sync_or_network_path(&path);
                    self.history.mark_saved();
                    self.status_message = fmt1(&self.t().messages.saved_as_path, path.display());
                    self.error_banner = None;
                }
                Err(e) => {
                    if let Some(l) = new_lock {
                        l.release();
                    }
                    self.error_banner = Some(self.format_store_error(&e));
                }
            }
        }
    }

    fn release_current_lock(&mut self) {
        if let Some(path) = &self.current_path {
            let _ = self.store.clear_recovery(path);
        }
        if let Some(lock) = self.doc_lock.take() {
            lock.release();
        }
    }

    fn maybe_write_recovery(&mut self) {
        if let Some(path) = &self.current_path {
            self.last_recovery_ops += 1;
            if self.last_recovery_ops >= 5 {
                self.last_recovery_ops = 0;
                let _ = self.store.save_recovery(path, &self.document, &self.view);
            }
        }
    }

    pub fn start_cell_edit(
        &mut self,
        addr: CellAddress,
        mode: EditMode,
        initial_text: Option<String>,
    ) {
        let original_raw = self.document.cell_value(addr).to_raw_string();
        let buffer = match (mode, initial_text) {
            (EditMode::Typing, Some(t)) => t,
            (EditMode::Typing, None) => String::new(),
            (EditMode::Editing, _) => original_raw.clone(),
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
        let kind = self
            .document
            .schema
            .find_field(session.address.field_id)
            .and_then(|(_, f)| f.scalar_kind())
            .unwrap_or(ScalarKind::Text);
        let year = NaiveDate::current_system_year();
        let parsed = parse_user_input(&session.buffer, kind, year);
        if parsed.is_invalid() {
            session.error_message = Some(fmt2(
                &self.t().messages.invalid_cell_inline,
                self.scalar_kind_label(kind),
                &session.buffer,
            ));
            session.request_initial_focus = true;
            self.edit_session = Some(session);
            return false;
        }
        let current = self.document.cell_value(session.address);
        if current != &parsed {
            let lbl = self.t().messages.op_edit_cell.clone();
            self.apply_op(
                Operation::Data(DataOp::SetCellValue {
                    address: session.address,
                    value: parsed,
                }),
                &lbl,
            );
        }
        true
    }

    pub fn cancel_cell_edit(&mut self) {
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

    fn selection_anchor_cell(&self) -> Option<CellAddress> {
        match &self.view.selection {
            Some(Selection::Cell(a)) => Some(*a),
            Some(Selection::VisualRange { anchor, .. }) => Some(*anchor),
            _ => None,
        }
    }

    pub fn ensure_visible(&mut self, x: f32, y_top: i64) {
        let y_f = y_top as f32;
        if y_f < self.scroll_y {
            self.scroll_y = y_f;
        } else if y_f + (ROW_HEIGHT as f32) > self.scroll_y + self.last_viewport_h - 10.0 {
            self.scroll_y = (y_f + (ROW_HEIGHT as f32) - self.last_viewport_h + 24.0).max(0.0);
        }
        if x < self.scroll_x {
            self.scroll_x = x;
        } else if x + 140.0 > self.scroll_x + self.last_viewport_w {
            self.scroll_x = (x + 160.0 - self.last_viewport_w).max(0.0);
        }
    }

    pub fn insert_root_record(&mut self) {
        let new_id = RecordId::new();
        let sub = RecordSubtree::new_empty(new_id, self.document.schema.root_type);
        let idx = self.document.root_records.len();
        let lbl = self.t().messages.op_new_root.clone();
        self.apply_op(
            Operation::Data(DataOp::InsertRecord {
                record: sub,
                index: idx,
            }),
            &lbl,
        );
        let first_fid = self
            .document
            .schema
            .type_def(self.document.schema.root_type)
            .and_then(|td| td.scalar_fields().next().map(|f| f.id));
        if let Some(fid) = first_fid {
            self.set_active_cell(CellAddress::new(new_id, fid));
        }
    }

    pub fn insert_child_record(
        &mut self,
        parent_id: RecordId,
        collection_field: FieldId,
        child_type: TypeId,
    ) {
        let new_id = RecordId::new();
        let sub = RecordSubtree::new_empty(new_id, child_type);
        let idx = self
            .document
            .record(parent_id)
            .map(|r| r.children(collection_field).len())
            .unwrap_or(0);
        let lbl = self.t().messages.op_new_child.clone();
        self.apply_op(
            Operation::Data(DataOp::InsertChildRecord {
                parent_id,
                collection_field,
                record: sub,
                index: idx,
            }),
            &lbl,
        );
        let first_fid = self
            .document
            .schema
            .type_def(child_type)
            .and_then(|td| td.scalar_fields().next().map(|f| f.id));
        if let Some(fid) = first_fid {
            self.set_active_cell(CellAddress::new(new_id, fid));
        }
    }

    pub fn clear_selected_cells(&mut self) {
        let addrs = self.selected_cell_addresses();
        if addrs.is_empty() {
            return;
        }
        if addrs.len() == 1 {
            let lbl = self.t().messages.op_clear_cell.clone();
            self.apply_op(
                Operation::Data(DataOp::ClearCellValue { address: addrs[0] }),
                &lbl,
            );
        } else {
            let lbl = self.t().messages.op_clear_cells.clone();
            let ops = addrs
                .into_iter()
                .map(|address| Operation::Data(DataOp::ClearCellValue { address }))
                .collect();
            self.apply_op(Operation::Batch(ops), &lbl);
        }
    }

    #[must_use]
    pub fn selected_cell_addresses(&self) -> Vec<CellAddress> {
        let Some(sel) = &self.view.selection else {
            return Vec::new();
        };
        match sel {
            Selection::Cell(a) => vec![*a],
            Selection::VisualRange { anchor, focus } => {
                let plan = self.layout.viewport(
                    &self.document,
                    &self.view,
                    &self.view_cache,
                    0.0,
                    0.0,
                    self.layout.total_width() + 200.0,
                    (self.layout.total_height() as f32).max(2000.0),
                );
                let a_c = plan.cells.iter().find(|c| c.address == *anchor);
                let f_c = plan.cells.iter().find(|c| c.address == *focus);
                if let (Some(a), Some(f)) = (a_c, f_c) {
                    let min_x = a.x.min(f.x) - 1.0;
                    let max_x = a.x.max(f.x) + 1.0;
                    let min_y = a.y_top.min(f.y_top);
                    let max_y = a.y_top.max(f.y_top);
                    plan.cells
                        .iter()
                        .filter(|c| {
                            c.x >= min_x && c.x <= max_x && c.y_top >= min_y && c.y_top <= max_y
                        })
                        .map(|c| c.address)
                        .collect()
                } else {
                    vec![*focus]
                }
            }
            Selection::Records(rids) => {
                let mut out = Vec::new();
                for &rid in rids {
                    if let Some(rec) = self.document.record(rid) {
                        if let Some(td) = self.document.schema.type_def(rec.type_id) {
                            for f in td.scalar_fields() {
                                out.push(CellAddress::new(rid, f.id));
                            }
                        }
                    }
                }
                out
            }
            Selection::Columns { type_id, fields } => {
                let Some(td) = self.document.schema.type_def(*type_id) else {
                    return Vec::new();
                };
                let ordered_fields: Vec<FieldId> = td
                    .scalar_fields()
                    .filter(|f| fields.contains(&f.id))
                    .map(|f| f.id)
                    .collect();
                if ordered_fields.is_empty() {
                    return Vec::new();
                }
                let rids = self.visible_records_of_type(*type_id);
                let mut out = Vec::with_capacity(rids.len() * ordered_fields.len());
                for rid in rids {
                    for &fid in &ordered_fields {
                        out.push(CellAddress::new(rid, fid));
                    }
                }
                out
            }
        }
    }

    pub fn apply_format_to_selection(&mut self, mutate: impl Fn(&mut Format)) {
        if let Some(Selection::Columns { type_id, fields }) = self.view.selection.clone() {
            let mut ops = Vec::new();
            for &fid in &fields {
                if let Some((tid, fdef)) = self.document.schema.find_field(fid) {
                    if tid == type_id {
                        let mut fmt = fdef.format.clone();
                        mutate(&mut fmt);
                        ops.push(Operation::Format(FormatOp::SetColumnFormat {
                            type_id: tid,
                            field_id: fid,
                            format: fmt,
                        }));
                    }
                }
            }
            let override_addrs: Vec<CellAddress> = self
                .document
                .cell_formats
                .keys()
                .filter(|addr| fields.contains(&addr.field_id))
                .copied()
                .collect();
            for addr in override_addrs {
                if let Some(existing) = self.document.cell_formats.get(&addr) {
                    let mut updated = existing.clone();
                    mutate(&mut updated);
                    ops.push(Operation::Format(FormatOp::SetCellFormat {
                        address: addr,
                        format: updated,
                    }));
                }
            }
            if !ops.is_empty() {
                let lbl = self.t().messages.op_format_col.clone();
                self.apply_op(Operation::Batch(ops), &lbl);
            }
            return;
        }

        let addrs = self.selected_cell_addresses();
        if addrs.is_empty() {
            return;
        }
        let mut ops = Vec::with_capacity(addrs.len());
        for addr in addrs {
            let mut fmt = self
                .document
                .cell_formats
                .get(&addr)
                .cloned()
                .unwrap_or_default();
            mutate(&mut fmt);
            ops.push(Operation::Format(FormatOp::SetCellFormat {
                address: addr,
                format: fmt,
            }));
        }
        if ops.len() == 1 {
            let lbl = self.t().messages.op_format_cell.clone();
            self.apply_op(ops.remove(0), &lbl);
        } else {
            let lbl = self.t().messages.op_format_sel.clone();
            self.apply_op(Operation::Batch(ops), &lbl);
        }
    }

    pub fn apply_number_format_to_selection(&mut self, nf: NumberFormat) {
        self.apply_format_to_selection(|f| f.number_format = Some(nf.clone()));
    }

    pub fn apply_date_format_to_selection(&mut self, df: DateFormat) {
        self.apply_format_to_selection(|f| f.date_format = Some(df));
    }

    pub fn clear_selection_formats(&mut self) {
        if let Some(Selection::Columns { type_id, fields }) = self.view.selection.clone() {
            let mut ops = Vec::new();
            for &fid in &fields {
                ops.push(Operation::Format(FormatOp::SetColumnFormat {
                    type_id,
                    field_id: fid,
                    format: Format::default(),
                }));
            }
            let override_addrs: Vec<CellAddress> = self
                .document
                .cell_formats
                .keys()
                .filter(|addr| fields.contains(&addr.field_id))
                .copied()
                .collect();
            for addr in override_addrs {
                ops.push(Operation::Format(FormatOp::ClearCellFormat {
                    address: addr,
                }));
            }
            if !ops.is_empty() {
                let lbl = self.t().messages.op_clear_col_fmt.clone();
                self.apply_op(Operation::Batch(ops), &lbl);
            }
            return;
        }

        let addrs = self.selected_cell_addresses();
        if addrs.is_empty() {
            return;
        }
        let ops: Vec<Operation> = addrs
            .into_iter()
            .map(|address| Operation::Format(FormatOp::ClearCellFormat { address }))
            .collect();
        let lbl = self.t().messages.op_clear_fmt.clone();
        self.apply_op(Operation::Batch(ops), &lbl);
    }

    pub fn copy_selection(&mut self) {
        let plan = self.layout.viewport(
            &self.document,
            &self.view,
            &self.view_cache,
            0.0,
            0.0,
            self.layout.total_width() + 200.0,
            (self.layout.total_height() as f32).max(2000.0),
        );
        let snap: Vec<(CellAddress, f32, i64)> = plan
            .cells
            .iter()
            .map(|c| (c.address, c.x, c.y_top))
            .collect();
        let tsv = selection_to_tsv_with_locale(
            &self.document,
            &self.view,
            &self.view_cache,
            &snap,
            self.number_locale(),
        );
        if tsv.is_empty() {
            return;
        }
        let copied_msg = self.t().messages.copied_tsv.clone();
        let err_tpl = self.t().messages.copy_error.clone();
        if let Some(cb) = &mut self.clipboard {
            if let Err(e) = cb.set_text(tsv) {
                self.error_banner = Some(fmt1(&err_tpl, e));
            } else {
                self.status_message = copied_msg;
            }
        }
    }

    pub fn paste_from_clipboard(&mut self) {
        let Some(selection) = self.view.selection.clone() else {
            return;
        };
        let err_tpl = self.t().messages.clipboard_read_error.clone();
        let text = match &mut self.clipboard {
            Some(cb) => match cb.get_text() {
                Ok(t) => t,
                Err(e) => {
                    self.error_banner = Some(fmt1(&err_tpl, e));
                    return;
                }
            },
            None => return,
        };
        let matrix = parse_tsv_matrix(&text);
        if matrix.is_empty() {
            return;
        }
        let year = NaiveDate::current_system_year();

        // Caso 1x1 para múltipla seleção (intervalo, linhas ou colunas): preenche todas as células selecionadas.
        if matrix.len() == 1 && matrix[0].len() == 1 {
            let addrs = self.selected_cell_addresses();
            if addrs.len() > 1 {
                let raw = &matrix[0][0];
                let ops: Vec<Operation> = addrs
                    .into_iter()
                    .map(|addr| {
                        let sk = self
                            .document
                            .schema
                            .find_field(addr.field_id)
                            .and_then(|(_, f)| f.scalar_kind())
                            .unwrap_or(ScalarKind::Text);
                        let val = parse_user_input(raw, sk, year);
                        Operation::Data(DataOp::SetCellValue {
                            address: addr,
                            value: val,
                        })
                    })
                    .collect();
                let lbl = self.t().messages.op_paste_sel.clone();
                self.apply_op(Operation::Batch(ops), &lbl);
                return;
            }
        }

        match selection {
            Selection::Columns { type_id, fields } => {
                let Some(td) = self.document.schema.type_def(type_id) else {
                    return;
                };
                let ordered: Vec<(FieldId, ScalarKind)> = td
                    .scalar_fields()
                    .filter(|f| fields.contains(&f.id))
                    .map(|f| (f.id, f.scalar_kind().unwrap_or(ScalarKind::Text)))
                    .collect();
                let vis_recs = self.visible_records_of_type(type_id);
                if ordered.is_empty() || vis_recs.is_empty() {
                    return;
                }
                let mut ops = Vec::new();
                if matrix.len() == 1 {
                    for rid in vis_recs {
                        for (c_off, &(fid, sk)) in ordered.iter().enumerate() {
                            if let Some(raw) = matrix[0].get(c_off) {
                                ops.push(Operation::Data(DataOp::SetCellValue {
                                    address: CellAddress::new(rid, fid),
                                    value: parse_user_input(raw, sk, year),
                                }));
                            }
                        }
                    }
                } else {
                    for (r_off, row_vals) in matrix.iter().take(vis_recs.len()).enumerate() {
                        let rid = vis_recs[r_off];
                        for (c_off, &(fid, sk)) in ordered.iter().enumerate() {
                            if let Some(raw) = row_vals.get(c_off) {
                                ops.push(Operation::Data(DataOp::SetCellValue {
                                    address: CellAddress::new(rid, fid),
                                    value: parse_user_input(raw, sk, year),
                                }));
                            }
                        }
                    }
                }
                if !ops.is_empty() {
                    let lbl = self.t().messages.op_paste_col.clone();
                    self.apply_op(Operation::Batch(ops), &lbl);
                }
            }
            Selection::Records(rids) => {
                if rids.is_empty() {
                    return;
                }
                if matrix.len() == 1 && rids.len() > 1 {
                    let mut ops = Vec::new();
                    for rid in rids {
                        if let Some(rec) = self.document.record(rid) {
                            if let Some(td) = self.document.schema.type_def(rec.type_id) {
                                for (c_off, f) in td.scalar_fields().enumerate() {
                                    if let Some(raw) = matrix[0].get(c_off) {
                                        let sk = f.scalar_kind().unwrap_or(ScalarKind::Text);
                                        ops.push(Operation::Data(DataOp::SetCellValue {
                                            address: CellAddress::new(rid, f.id),
                                            value: parse_user_input(raw, sk, year),
                                        }));
                                    }
                                }
                            }
                        }
                    }
                    if !ops.is_empty() {
                        let lbl = self.t().messages.op_paste_rows.clone();
                        self.apply_op(Operation::Batch(ops), &lbl);
                    }
                    return;
                }
                let Some(start_cell) = self.document.record(rids[0]).and_then(|rec| {
                    self.document
                        .schema
                        .type_def(rec.type_id)
                        .and_then(|td| td.scalar_fields().next())
                        .map(|f| CellAddress::new(rids[0], f.id))
                }) else {
                    return;
                };
                self.paste_from_start_cell(start_cell, matrix);
            }
            Selection::Cell(addr) => {
                self.paste_from_start_cell(addr, matrix);
            }
            Selection::VisualRange { anchor, focus } => {
                let start_cell = self.top_left_cell_in_range(anchor, focus).unwrap_or(focus);
                self.paste_from_start_cell(start_cell, matrix);
            }
        }
    }

    fn paste_from_start_cell(&mut self, start_cell: CellAddress, matrix: Vec<Vec<String>>) {
        if let Some(plan) =
            build_paste_batch(&self.document, &self.view_cache, start_cell, &matrix, false)
        {
            if plan.extra_rows_needed > 0 {
                self.dialog = Some(ActiveDialog::PasteConfirmExtra {
                    start_cell,
                    matrix,
                    extra_rows: plan.extra_rows_needed,
                });
            } else if !plan.operations.is_empty() {
                let lbl = self.t().messages.op_paste_tsv.clone();
                self.apply_op(Operation::Batch(plan.operations), &lbl);
            }
        }
    }

    fn top_left_cell_in_range(
        &self,
        anchor: CellAddress,
        focus: CellAddress,
    ) -> Option<CellAddress> {
        let plan = self.layout.viewport(
            &self.document,
            &self.view,
            &self.view_cache,
            0.0,
            0.0,
            self.layout.total_width() + 200.0,
            (self.layout.total_height() as f32).max(2000.0),
        );
        let a = plan.cells.iter().find(|c| c.address == anchor)?;
        let f = plan.cells.iter().find(|c| c.address == focus)?;
        let min_x = a.x.min(f.x) - 1.0;
        let max_x = a.x.max(f.x) + 1.0;
        let min_y = a.y_top.min(f.y_top);
        let max_y = a.y_top.max(f.y_top);
        plan.cells
            .iter()
            .filter(|c| c.x >= min_x && c.x <= max_x && c.y_top >= min_y && c.y_top <= max_y)
            .min_by(|c1, c2| c1.y_top.cmp(&c2.y_top).then(c1.x.total_cmp(&c2.x)))
            .map(|c| c.address)
    }

    pub fn update_quick_summary(&mut self) {
        let addrs = self.selected_cell_addresses();
        if addrs.len() <= 1 {
            self.quick_summary = None;
            return;
        }
        let non_null: Vec<&Value> = addrs
            .iter()
            .map(|a| self.document.cell_value(*a))
            .filter(|v| !v.is_null())
            .collect();
        let count = non_null.len();
        let mut sum = nestor_core::Decimal::ZERO;
        let mut num_count = 0usize;
        for v in non_null {
            if let Some(d) = v.as_number() {
                if let Ok(next) = sum.checked_add(d) {
                    sum = next;
                    num_count += 1;
                }
            }
        }
        if num_count > 0 {
            let fmt = resolve_format(None, None, ScalarKind::Number);
            let sum_str = format_value_with_locale(&Value::Number(sum), &fmt, self.number_locale());
            self.quick_summary = Some(fmt2(&self.t().status_bar.quick_count_sum, count, sum_str));
        } else {
            self.quick_summary = Some(fmt1(&self.t().status_bar.quick_count, count));
        }
    }

    pub fn open_filter_popover(&mut self, field_id: FieldId, pos: egui::Pos2) {
        self.agg_popover = None;
        self.context_menu = None;
        self.ribbon_popover = None;
        let (distinct_items, empty_count) =
            self.view_cache
                .distinct_values_for_column(&self.document, &self.view, field_id);
        let existing = self
            .view
            .filters
            .get(&field_id)
            .cloned()
            .unwrap_or_default();
        let (selected_distinct, all_selected, include_empty) =
            if let Some(allowed) = &existing.allowed_distinct {
                (allowed.clone(), false, existing.include_empty_in_distinct)
            } else {
                let all: HashSet<String> = distinct_items.iter().map(|(s, _)| s.clone()).collect();
                (all, true, true)
            };
        let (cond_op_idx, cond_operand) = if let Some(c) = &existing.condition {
            let idx = nestor_view::FilterOp::all()
                .iter()
                .position(|op| *op == c.op)
                .unwrap_or(0);
            (idx + 1, c.operand.clone())
        } else {
            (0, String::new())
        };
        self.filter_popover = Some(FilterPopoverState {
            field_id,
            anchor_pos: pos,
            search_text: String::new(),
            distinct_items,
            empty_count,
            selected_distinct,
            include_empty,
            all_selected,
            show_empty_parents: existing.show_empty_parents,
            cond_op_idx,
            cond_operand,
            just_opened: true,
            last_combo_rect: None,
        });
    }

    pub fn open_ribbon_popover(&mut self, kind: RibbonPopoverKind, anchor_pos: egui::Pos2) {
        if self.ribbon_popover.as_ref().is_some_and(|p| p.kind == kind) {
            self.ribbon_popover = None;
            return;
        }
        self.filter_popover = None;
        self.agg_popover = None;
        self.context_menu = None;
        self.ribbon_popover = Some(RibbonPopoverState {
            kind,
            anchor_pos,
            just_opened: true,
            custom_hex: String::new(),
            show_custom: false,
        });
    }

    #[must_use]
    pub fn has_open_overlay(&self) -> bool {
        self.filter_popover.is_some()
            || self.agg_popover.is_some()
            || self.context_menu.is_some()
            || self.ribbon_popover.is_some()
            || self.dialog.is_some()
    }

    pub fn start_json_import(&mut self) {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("JSON", &["json"])
            .pick_file()
        {
            let root_name = self.t().schema_defaults.root_type_name.clone();
            match std::fs::read(&path) {
                Ok(bytes) => {
                    match inspect_json_with_root_name(&bytes, MAX_IMPORT_BYTES, &root_name) {
                        Ok(preview) => {
                            self.dialog = Some(ActiveDialog::JsonImportPreview {
                                path,
                                bytes,
                                preview,
                                skip_scalar_arrays: false,
                            });
                        }
                        Err(e) => self.error_banner = Some(self.format_ie_error(&e)),
                    }
                }
                Err(e) => self.error_banner = Some(e.to_string()),
            }
        }
    }

    pub fn confirm_json_import(&mut self, path: PathBuf, bytes: Vec<u8>, skip_scalar_arrays: bool) {
        let t = self.t();
        let title = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(&t.schema_defaults.imported_title)
            .to_string();
        match import_json(
            &bytes,
            MAX_IMPORT_BYTES,
            &JsonImportOptions {
                title,
                root_type_name: t.schema_defaults.root_type_name.clone(),
                skip_scalar_arrays,
            },
        ) {
            Ok((doc, report)) => {
                self.release_current_lock();
                self.document = doc;
                self.history.clear();
                self.view = ViewState::new();
                self.current_path = None;
                self.sync_warning = None;
                self.rebuild_view_and_layout();
                self.select_first_cell();
                self.status_message = fmt2(
                    &self.t().messages.json_imported,
                    report.imported_records,
                    report.warnings.len(),
                );
                self.error_banner = None;
            }
            Err(e) => self.error_banner = Some(self.format_ie_error(&e)),
        }
    }

    pub fn export_json_dialog(&mut self, only_visible: bool) {
        if let Some(mut path) = rfd::FileDialog::new()
            .set_file_name(format!("{}.json", self.document.title))
            .add_filter("JSON", &["json"])
            .save_file()
        {
            if path.extension().is_none() {
                path.set_extension("json");
            }
            let cache_ref = if only_visible {
                Some(&self.view_cache)
            } else {
                None
            };
            match export_json(&self.document, cache_ref) {
                Ok(text) => {
                    if let Err(e) = std::fs::write(&path, text) {
                        self.error_banner = Some(e.to_string());
                    } else {
                        self.status_message =
                            fmt1(&self.t().messages.json_exported, path.display());
                    }
                }
                Err(e) => self.error_banner = Some(self.format_ie_error(&e)),
            }
        }
    }

    pub fn start_csv_import(&mut self) {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("CSV", &["csv", "txt"])
            .pick_file()
        {
            match std::fs::read(&path) {
                Ok(bytes) => match inspect_csv(&bytes, MAX_IMPORT_BYTES, None) {
                    Ok(preview) => {
                        let delimiter = preview.delimiter;
                        self.dialog = Some(ActiveDialog::CsvImportPreview {
                            path,
                            bytes,
                            preview,
                            delimiter,
                        });
                    }
                    Err(e) => self.error_banner = Some(self.format_ie_error(&e)),
                },
                Err(e) => self.error_banner = Some(e.to_string()),
            }
        }
    }

    pub fn confirm_csv_import(&mut self, path: PathBuf, bytes: Vec<u8>, delimiter: char) {
        let t = self.t();
        let title = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("csv")
            .to_string();
        match import_csv_new_document_with_col_prefix(
            &bytes,
            MAX_IMPORT_BYTES,
            title,
            &t.schema_defaults.root_type_name,
            &t.schema_defaults.fallback_column_prefix,
            Some(delimiter),
        ) {
            Ok((doc, count)) => {
                self.release_current_lock();
                self.document = doc;
                self.history.clear();
                self.view = ViewState::new();
                self.current_path = None;
                self.sync_warning = None;
                self.rebuild_view_and_layout();
                self.select_first_cell();
                self.status_message = fmt1(&self.t().messages.csv_imported, count);
                self.error_banner = None;
            }
            Err(e) => self.error_banner = Some(self.format_ie_error(&e)),
        }
    }

    pub fn confirm_csv_export(&mut self, target_type: TypeId, delimiter: char, only_visible: bool) {
        let cache_ref = if only_visible {
            Some(&self.view_cache)
        } else {
            None
        };
        match export_csv_block(&self.document, cache_ref, target_type, delimiter) {
            Ok(res) => {
                if let Some(mut path) = rfd::FileDialog::new()
                    .set_file_name(format!("{}.csv", self.document.title))
                    .add_filter("CSV", &["csv"])
                    .save_file()
                {
                    if path.extension().is_none() {
                        path.set_extension("csv");
                    }
                    if let Err(e) = std::fs::write(&path, res.csv_text) {
                        self.error_banner = Some(e.to_string());
                    } else {
                        let t = self.t();
                        let omitted_info = if res.omitted_relations.is_empty() {
                            String::new()
                        } else {
                            fmt1(&t.messages.csv_omitted, res.omitted_relations.join(", "))
                        };
                        self.status_message =
                            fmt2(&t.messages.csv_exported, res.rows_exported, omitted_info);
                    }
                }
            }
            Err(e) => self.error_banner = Some(self.format_ie_error(&e)),
        }
    }

    pub fn toggle_column_agg(&mut self, field_id: FieldId, agg: AggKind) {
        let list = self.view.aggregations.entry(field_id).or_default();
        if let Some(pos) = list.iter().position(|a| *a == agg) {
            list.remove(pos);
            if list.is_empty() {
                self.view.aggregations.remove(&field_id);
            }
        } else {
            list.push(agg);
        }
        self.rebuild_view_and_layout();
    }

    /// Formata cor RGBA do núcleo para `Color32`.
    #[must_use]
    pub fn to_color32(c: ColorRgba) -> egui::Color32 {
        egui::Color32::from_rgba_unmultiplied(c.0[0], c.0[1], c.0[2], c.0[3])
    }

    /// Obtém formatação efetiva atual da seleção (célula, intervalo, registro ou coluna).
    #[must_use]
    pub fn active_resolved_format(&self) -> Option<nestor_format::ResolvedFormat> {
        match &self.view.selection {
            Some(Selection::Cell(addr)) | Some(Selection::VisualRange { focus: addr, .. }) => {
                let (_, fdef) = self.document.schema.find_field(addr.field_id)?;
                let sk = fdef.scalar_kind()?;
                Some(resolve_format(
                    self.document.cell_formats.get(addr),
                    Some(&fdef.format),
                    sk,
                ))
            }
            Some(Selection::Records(rids)) => {
                let rid = *rids.first()?;
                let rec = self.document.record(rid)?;
                let fdef = self
                    .document
                    .schema
                    .type_def(rec.type_id)?
                    .scalar_fields()
                    .next()?;
                let sk = fdef.scalar_kind()?;
                let addr = CellAddress::new(rid, fdef.id);
                Some(resolve_format(
                    self.document.cell_formats.get(&addr),
                    Some(&fdef.format),
                    sk,
                ))
            }
            Some(Selection::Columns { fields, .. }) => {
                let fid = *fields.first()?;
                let (_, fdef) = self.document.schema.find_field(fid)?;
                let sk = fdef.scalar_kind()?;
                Some(resolve_format(None, Some(&fdef.format), sk))
            }
            None => None,
        }
    }

    #[must_use]
    pub fn active_scalar_kind(&self) -> Option<ScalarKind> {
        let fid = match &self.view.selection {
            Some(Selection::Columns { fields, .. }) => fields.first().copied(),
            _ => match self.active_target {
                Some(GridTarget::Cell(addr)) => Some(addr.field_id),
                _ => None,
            },
        }?;
        self.document
            .schema
            .find_field(fid)
            .and_then(|(_, f)| f.scalar_kind())
    }

    /// Garante referência sem aviso de unused caso algum helper seja usado apenas em contexto específico.
    pub fn set_active_alignment(&mut self, alignment: Alignment) {
        self.apply_format_to_selection(|f| f.alignment = Some(alignment));
    }

    pub fn insert_sibling_record(&mut self, reference_id: RecordId, after: bool) {
        let Some(rec) = self.document.record(reference_id) else {
            return;
        };
        let tid = rec.type_id;
        let is_sorted = self.view.sorts.contains_key(&tid);
        let Some((parent, phys_idx)) = self.document.record_position_in_parent(reference_id) else {
            return;
        };

        let new_id = RecordId::new();
        let sub = RecordSubtree::new_empty(new_id, tid);
        let t = self.t();
        match parent {
            None => {
                let idx = if is_sorted {
                    self.document.root_records.len()
                } else if after {
                    phys_idx + 1
                } else {
                    phys_idx
                };
                let lbl = if is_sorted {
                    t.messages.op_insert_root_sorted.clone()
                } else if after {
                    t.messages.op_insert_root_after.clone()
                } else {
                    t.messages.op_insert_root_before.clone()
                };
                self.apply_op(
                    Operation::Data(DataOp::InsertRecord {
                        record: sub,
                        index: idx,
                    }),
                    &lbl,
                );
            }
            Some((pid, fid)) => {
                let len = self
                    .document
                    .record(pid)
                    .map(|p| p.children(fid).len())
                    .unwrap_or(0);
                let idx = if is_sorted {
                    len
                } else if after {
                    phys_idx + 1
                } else {
                    phys_idx
                };
                let lbl = if is_sorted {
                    t.messages.op_insert_child_sorted.clone()
                } else if after {
                    t.messages.op_insert_child_after.clone()
                } else {
                    t.messages.op_insert_child_before.clone()
                };
                self.apply_op(
                    Operation::Data(DataOp::InsertChildRecord {
                        parent_id: pid,
                        collection_field: fid,
                        record: sub,
                        index: idx,
                    }),
                    &lbl,
                );
            }
        }

        if let Some(first_fid) = self
            .document
            .schema
            .type_def(tid)
            .and_then(|td| td.scalar_fields().next().map(|f| f.id))
        {
            self.set_active_cell(CellAddress::new(new_id, first_fid));
        }
    }

    pub fn select_record(&mut self, record_id: RecordId, extend_shift: bool, toggle_ctrl: bool) {
        let Some(rec) = self.document.record(record_id) else {
            return;
        };
        let parent = rec.parent;
        let tid = rec.type_id;

        if toggle_ctrl {
            let mut list = match &self.view.selection {
                Some(Selection::Records(existing)) => existing.clone(),
                _ => Vec::new(),
            };
            if let Some(pos) = list.iter().position(|id| *id == record_id) {
                list.remove(pos);
            } else {
                list.push(record_id);
            }
            self.view.selection = if list.is_empty() {
                None
            } else {
                Some(Selection::Records(list))
            };
        } else if extend_shift {
            let siblings: Vec<RecordId> = match parent {
                Some((pid, fid)) => self
                    .view_cache
                    .children_for(&self.document, pid, fid)
                    .to_vec(),
                None => self.view_cache.visible_roots.clone(),
            };
            let anchor_rid = self
                .drag_select_record_anchor
                .filter(|(p, t, _)| *p == parent && *t == tid)
                .map(|(_, _, a)| a)
                .or_else(|| match &self.view.selection {
                    Some(Selection::Records(existing)) => {
                        existing.first().copied().filter(|id| siblings.contains(id))
                    }
                    _ => None,
                });
            if let (Some(a_id), Some(p1), Some(p2)) = (
                anchor_rid,
                anchor_rid.and_then(|a| siblings.iter().position(|id| *id == a)),
                siblings.iter().position(|id| *id == record_id),
            ) {
                let _ = a_id;
                let lo = p1.min(p2);
                let hi = p1.max(p2);
                self.view.selection = Some(Selection::Records(siblings[lo..=hi].to_vec()));
            } else {
                self.view.selection = Some(Selection::Records(vec![record_id]));
            }
        } else {
            self.view.selection = Some(Selection::Records(vec![record_id]));
        }

        if let Some(first_fid) = self
            .document
            .schema
            .type_def(tid)
            .and_then(|td| td.scalar_fields().next().map(|f| f.id))
        {
            let addr = CellAddress::new(record_id, first_fid);
            self.active_target = Some(GridTarget::Cell(addr));
            self.sync_address_bar_from_cell(addr);
        } else {
            self.active_target = None;
            self.address_bar_buffer.clear();
        }
        self.update_quick_summary();
    }

    #[must_use]
    pub fn visible_records_of_type(&self, type_id: TypeId) -> Vec<RecordId> {
        let mut rids = Vec::new();
        if type_id == self.document.schema.root_type {
            rids = self.view_cache.visible_roots.clone();
        } else {
            for &root_id in &self.view_cache.visible_roots {
                self.collect_visible_records_of_type(root_id, type_id, &mut rids);
            }
        }
        rids
    }

    pub fn select_column(
        &mut self,
        type_id: TypeId,
        field_id: FieldId,
        extend_shift: bool,
        toggle_ctrl: bool,
    ) {
        let Some(td) = self.document.schema.type_def(type_id) else {
            return;
        };
        let all_fields: Vec<FieldId> = td.scalar_fields().map(|f| f.id).collect();
        if !all_fields.contains(&field_id) {
            return;
        }

        if toggle_ctrl {
            let mut list = match &self.view.selection {
                Some(Selection::Columns {
                    type_id: cur_tid,
                    fields,
                }) if *cur_tid == type_id => fields.clone(),
                _ => Vec::new(),
            };
            if let Some(pos) = list.iter().position(|id| *id == field_id) {
                list.remove(pos);
            } else {
                list.push(field_id);
            }
            self.view.selection = if list.is_empty() {
                None
            } else {
                Some(Selection::Columns {
                    type_id,
                    fields: list,
                })
            };
        } else if extend_shift {
            let anchor_fid = match &self.view.selection {
                Some(Selection::Columns {
                    type_id: cur_tid,
                    fields,
                }) if *cur_tid == type_id => fields.first().copied(),
                _ => match self.active_target {
                    Some(GridTarget::Cell(addr)) => self
                        .document
                        .schema
                        .find_field(addr.field_id)
                        .filter(|(tid, _)| *tid == type_id)
                        .map(|(_, f)| f.id),
                    _ => None,
                },
            };
            if let (Some(p1), Some(p2)) = (
                anchor_fid.and_then(|a| all_fields.iter().position(|f| *f == a)),
                all_fields.iter().position(|f| *f == field_id),
            ) {
                let lo = p1.min(p2);
                let hi = p1.max(p2);
                self.view.selection = Some(Selection::Columns {
                    type_id,
                    fields: all_fields[lo..=hi].to_vec(),
                });
            } else {
                self.view.selection = Some(Selection::Columns {
                    type_id,
                    fields: vec![field_id],
                });
            }
        } else {
            self.view.selection = Some(Selection::Columns {
                type_id,
                fields: vec![field_id],
            });
        }

        let vis_recs = self.visible_records_of_type(type_id);
        if let Some(&first_rid) = vis_recs.first() {
            let addr = CellAddress::new(first_rid, field_id);
            self.active_target = Some(GridTarget::Cell(addr));
            self.sync_address_bar_from_cell(addr);
        } else {
            self.active_target = None;
            self.address_bar_buffer.clear();
        }
        self.update_quick_summary();
    }

    pub fn select_all_visible_in_block(&mut self, type_id: TypeId) {
        let rids = self.visible_records_of_type(type_id);
        if rids.is_empty() {
            return;
        }
        let first_rid = rids[0];
        self.view.selection = Some(Selection::Records(rids));
        if let Some(first_fid) = self
            .document
            .schema
            .type_def(type_id)
            .and_then(|td| td.scalar_fields().next().map(|f| f.id))
        {
            let addr = CellAddress::new(first_rid, first_fid);
            self.active_target = Some(GridTarget::Cell(addr));
            self.sync_address_bar_from_cell(addr);
        }
        self.update_quick_summary();
    }

    fn collect_visible_records_of_type(
        &self,
        record_id: RecordId,
        target_type: TypeId,
        out: &mut Vec<RecordId>,
    ) {
        let Some(rec) = self.document.record(record_id) else {
            return;
        };
        if rec.type_id == target_type {
            out.push(record_id);
            return;
        }
        let Some(td) = self.document.schema.type_def(rec.type_id) else {
            return;
        };
        for f in td.list_fields() {
            for &cid in self
                .view_cache
                .children_for(&self.document, record_id, f.id)
            {
                self.collect_visible_records_of_type(cid, target_type, out);
            }
        }
    }

    pub fn set_row_height(&mut self, record_id: RecordId, height: i64) {
        let clamped = height.clamp(MIN_ROW_HEIGHT, MAX_ROW_HEIGHT);
        if clamped == ROW_HEIGHT {
            self.view.row_heights.remove(&record_id);
        } else {
            self.view.row_heights.insert(record_id, clamped);
        }
        self.layout.metrics.update_record_ancestors(
            &self.document,
            &self.view,
            &self.view_cache,
            record_id,
        );
    }

    pub fn auto_fit_row_height(&mut self, record_id: RecordId) {
        let Some(rec) = self.document.record(record_id) else {
            return;
        };
        let Some(td) = self.document.schema.type_def(rec.type_id) else {
            return;
        };
        let mut max_lines = 1usize;
        for f in td.scalar_fields() {
            let Some(sk) = f.scalar_kind() else {
                continue;
            };
            let addr = CellAddress::new(record_id, f.id);
            let resolved =
                resolve_format(self.document.cell_formats.get(&addr), Some(&f.format), sk);
            let txt =
                format_value_with_locale(rec.get_scalar(f.id), &resolved, self.number_locale());
            if txt.is_empty() {
                continue;
            }
            let col_w = self
                .layout
                .columns
                .leaves
                .iter()
                .find_map(|c| match c.kind {
                    LeafKind::Scalar { field_id, .. } if field_id == f.id => Some(c.width),
                    _ => None,
                })
                .unwrap_or(130.0);
            let usable_w = (col_w - 12.0).max(24.0);
            let chars_per_line = ((usable_w / 7.2).floor() as usize).max(1);
            let mut lines = 0usize;
            for part in txt.split('\n') {
                if resolved.wrap {
                    let count = part.chars().count().max(1);
                    lines += count.div_ceil(chars_per_line);
                } else {
                    lines += 1;
                }
            }
            max_lines = max_lines.max(lines.max(1));
        }
        let target_h = ((max_lines as i64) * 18 + 6).clamp(ROW_HEIGHT, MAX_ROW_HEIGHT);
        self.set_row_height(record_id, target_h);
        self.status_message = fmt1(&self.t().messages.row_height_adjusted, target_h);
    }

    pub fn hide_record(&mut self, record_id: RecordId) {
        self.view.hidden_records.insert(record_id);
        self.rebuild_view_and_layout();
        if self.active_record_id() == Some(record_id) {
            self.select_first_cell();
        }
        self.status_message = self.t().messages.row_hidden.clone();
    }

    pub fn unhide_all_records(&mut self) {
        self.view.unhide_all_records();
        self.rebuild_view_and_layout();
        self.status_message = self.t().messages.rows_unhidden.clone();
    }

    pub fn delete_record_or_selected(&mut self, fallback_record_id: Option<RecordId>) {
        let targets: Vec<RecordId> = match &self.view.selection {
            Some(Selection::Records(rids)) if !rids.is_empty() => rids.clone(),
            _ => fallback_record_id.into_iter().collect(),
        };
        if targets.is_empty() {
            return;
        }
        if targets.len() == 1 {
            let lbl = self.t().messages.op_delete_record.clone();
            self.apply_op(
                Operation::Data(DataOp::DeleteRecord {
                    record_id: targets[0],
                }),
                &lbl,
            );
        } else {
            let lbl = self.t().messages.op_delete_records.clone();
            let ops = targets
                .into_iter()
                .map(|record_id| Operation::Data(DataOp::DeleteRecord { record_id }))
                .collect();
            self.apply_op(Operation::Batch(ops), &lbl);
        }
    }

    #[must_use]
    pub fn active_record_id(&self) -> Option<RecordId> {
        if let Some(GridTarget::Cell(addr)) = self.active_target {
            return Some(addr.record_id);
        }
        if let Some(Selection::Records(rids)) = &self.view.selection {
            return rids.first().copied();
        }
        None
    }

    #[must_use]
    pub fn is_record_in_active_ancestry(&self, target_id: RecordId) -> bool {
        if let Some(Selection::Records(rids)) = &self.view.selection {
            if rids.contains(&target_id) {
                return true;
            }
        }
        let mut cur = self.active_record_id();
        let mut guard = 0;
        while let Some(rid) = cur {
            if rid == target_id {
                return true;
            }
            cur = self
                .document
                .record(rid)
                .and_then(|r| r.parent.map(|(p, _)| p));
            guard += 1;
            if guard > 64 {
                break;
            }
        }
        false
    }

    #[must_use]
    pub fn window_title_display(&self) -> String {
        let doc_name = self
            .current_path
            .as_ref()
            .and_then(|p| p.file_name().and_then(|n| n.to_str()))
            .map(ToString::to_string)
            .unwrap_or_else(|| format!("{}.eda", self.document.title));
        let dirty = if self.history.is_dirty() { "*" } else { "" };
        format!("{doc_name}{dirty} — nestor")
    }
}
