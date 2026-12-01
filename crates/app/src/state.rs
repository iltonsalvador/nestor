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
use crate::prefs::{UserPrefs, MAX_UI_ZOOM, MIN_UI_ZOOM};
use crate::theme::{Palette, ThemeMode};
use nestor_core::synthetic::{build_demo_document, build_demo_document_en};
use nestor_core::{
    Alignment, BoolFormat, CellAddress, ColorRgba, ColumnGroup, ColumnGroupId, CustomFormatDef,
    CustomFormatId, DataOp, DateFormat, Document, FieldDef, FieldId, Format, FormatOp, ListOption,
    NaiveDate, NumberFormat, Operation, OperationError, RecordId, RecordSubtree, ScalarKind,
    SchemaError, SchemaOp, SpecialFormat, TypeDef, TypeId, UndoHistory, Value,
};
use nestor_format::{
    format_value_with_locale, parse_user_input, parse_user_input_with_format, resolve_format,
    NumberLocale,
};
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
use nestor_view::{AggKind, CellRange, FilterOp, Selection, ViewCache, ViewState};
use std::collections::{HashMap, HashSet};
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
    pub cond_expanded: bool,
    pub just_opened: bool,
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

#[derive(Clone, Debug)]
pub struct BlockResizeState {
    pub type_id: TypeId,
    pub start_mouse_x: f32,
    pub initial_widths: Vec<(FieldId, f32)>,
    pub initial_total_w: f32,
    pub guide_x: f32,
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
    pub active_submenu: Option<u8>,
}

#[derive(Clone, Debug)]
pub struct ContextMenuState {
    pub target: ContextTarget,
    pub pos: egui::Pos2,
    pub just_opened: bool,
    pub nav: crate::menu::MenuNavState,
}

#[derive(Clone, Debug)]
pub enum ActiveDialog {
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
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Default)]
pub enum AboutSubView {
    #[default]
    Main,
    LicenseText,
    ThirdPartyNotices,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum FocusedHeaderTarget {
    Column(TypeId, FieldId),
    Block(TypeId),
}

#[derive(Clone, Debug)]
pub enum InlineHeaderKind {
    Column {
        type_id: TypeId,
        field_id: FieldId,
        is_new: bool,
        insert_index: usize,
    },
    Block {
        type_id: TypeId,
        is_new: bool,
        first_col_id: Option<FieldId>,
    },
}

#[derive(Clone, Debug)]
pub struct HeaderRenameSession {
    pub kind: InlineHeaderKind,
    pub buffer: String,
    pub error_msg: Option<String>,
    pub request_focus: bool,
    pub select_all: bool,
}

#[derive(Clone, Debug)]
pub struct UndoToast {
    pub message: String,
    pub created_at: std::time::Instant,
}

#[derive(Clone, Debug)]
pub struct ColumnConfigPopoverState {
    pub type_id: TypeId,
    pub field_id: FieldId,
    pub anchor_pos: egui::Pos2,
    pub new_option_text: String,
    pub just_opened: bool,
}

#[derive(Clone, Debug)]
pub struct CustomFormatPopoverState {
    pub code_buffer: String,
    pub save_name_buffer: String,
    pub error_msg: Option<String>,
    pub anchor_pos: egui::Pos2,
    pub just_opened: bool,
}

#[derive(Clone, Debug)]
pub struct BlockDragState {
    pub parent_type: TypeId,
    pub collection_field: FieldId,
    pub title: String,
    pub start_x: f32,
    pub current_x: f32,
    pub active: bool,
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
    pub prefs: UserPrefs,
    pub env_fonts: UiFonts,
    pub fonts: UiFonts,
    pub show_ribbon_hints: bool,
    pub ui_zoom: f32,
    pub grid_font_size: Option<f32>,
    pub grid_monospace: bool,
    pub native_decorations: bool,
    pub number_locale_follow_system: bool,
    pub view_dirty: bool,
    pub scroll_x: f32,
    pub scroll_y: f32,
    pub last_viewport_w: f32,
    pub last_viewport_h: f32,

    pub edit_session: Option<EditSession>,
    pub address_bar_buffer: String,
    pub address_bar_dirty: bool,
    pub header_rename: Option<HeaderRenameSession>,
    pub focused_header: Option<FocusedHeaderTarget>,

    pub filter_popover: Option<FilterPopoverState>,
    pub agg_popover: Option<AggPopoverState>,
    pub context_menu: Option<ContextMenuState>,
    pub ribbon_popover: Option<RibbonPopoverState>,
    pub col_config_popover: Option<ColumnConfigPopoverState>,
    pub custom_format_popover: Option<CustomFormatPopoverState>,
    pub cell_list_dropdown: Option<(CellAddress, egui::Rect)>,
    pub dialog: Option<ActiveDialog>,

    pub show_about: bool,
    pub about_just_opened: bool,
    pub about_subview: AboutSubView,
    pub about_copied_flash: Option<std::time::Instant>,
    pub gpu_backend_info: String,
    pub show_dev_gallery: bool,

    pub undo_toast: Option<UndoToast>,
    pub status_message: String,
    pub error_banner: Option<String>,
    pub quick_summary: Option<String>,
    pub drag_select_anchor: Option<CellAddress>,
    pub drag_select_record_anchor: Option<RecordDragAnchor>,
    pub resizing_col: Option<(FieldId, f32, f32)>,
    pub resizing_row: Option<RowResizeState>,
    pub resizing_block: Option<BlockResizeState>,
    pub dragging_col: Option<(TypeId, FieldId, f32)>,
    pub dragging_block: Option<BlockDragState>,
    pub col_header_rects: HashMap<FieldId, egui::Rect>,
    pub suppress_grid_click_until_release: bool,
    pub last_text_color: ColorRgba,
    pub last_fill_color: ColorRgba,
    pub last_date_format: DateFormat,
    pub active_level_filter: Option<usize>,
    pub last_window_title: String,

    pub clipboard: Option<arboard::Clipboard>,
    pub store: SqliteStore,
    pub last_recovery_ops: usize,
}

impl EditorApp {
    #[must_use]
    pub fn new_with_prefs(
        start_with_demo: bool,
        locale: Locale,
        prefs: UserPrefs,
        native_decorations_override: Option<bool>,
    ) -> Self {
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
            view.aggregations.insert(ids.pag_parc, vec![AggKind::Sum]);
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
        let env_fonts = UiFonts::detect_from_environment();
        let fonts = UiFonts::with_user_override(env_fonts, prefs.grid_font_size);
        let theme_mode = prefs.parsed_theme_mode();
        let show_ribbon_hints = prefs.show_ribbon_hints;
        let ui_zoom = prefs.clamped_zoom();
        let grid_font_size = prefs.grid_font_size;
        let grid_monospace = prefs.grid_monospace;
        let native_decorations = native_decorations_override.unwrap_or(prefs.native_decorations);
        let number_locale_follow_system = prefs.number_locale_follow_system;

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
            theme_mode,
            prefs,
            env_fonts,
            fonts,
            show_ribbon_hints,
            ui_zoom,
            grid_font_size,
            grid_monospace,
            native_decorations,
            number_locale_follow_system,
            view_dirty: false,
            scroll_x: 0.0,
            scroll_y: 0.0,
            last_viewport_w: 1100.0,
            last_viewport_h: 520.0,
            edit_session: None,
            address_bar_buffer: String::new(),
            address_bar_dirty: false,
            header_rename: None,
            focused_header: None,
            filter_popover: None,
            agg_popover: None,
            context_menu: None,
            ribbon_popover: None,
            col_config_popover: None,
            custom_format_popover: None,
            cell_list_dropdown: None,
            dialog: None,
            show_about: false,
            about_just_opened: false,
            about_subview: AboutSubView::Main,
            about_copied_flash: None,
            gpu_backend_info: "wgpu".to_string(),
            show_dev_gallery: false,
            undo_toast: None,
            status_message: title_msg,
            error_banner: None,
            quick_summary: None,
            drag_select_anchor: None,
            drag_select_record_anchor: None,
            resizing_col: None,
            resizing_row: None,
            resizing_block: None,
            dragging_col: None,
            dragging_block: None,
            col_header_rects: HashMap::new(),
            suppress_grid_click_until_release: false,
            last_text_color: ColorRgba::new(196, 43, 28, 255),
            last_fill_color: ColorRgba::new(255, 244, 206, 255),
            last_date_format: match locale {
                Locale::PtBr => DateFormat::PtBr,
                Locale::En => DateFormat::Iso,
            },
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
    pub fn number_locale(&self) -> NumberLocale {
        if self.number_locale_follow_system {
            NumberLocale::from_system()
        } else {
            match self.locale {
                Locale::PtBr => NumberLocale::PT_BR,
                Locale::En => NumberLocale::EN,
            }
        }
    }

    #[must_use]
    pub fn parse_for_field(&self, field_id: FieldId, raw: &str, year: i32) -> Value {
        let (kind, fmt) = self
            .document
            .schema
            .find_field(field_id)
            .map(|(_, f)| {
                (
                    f.scalar_kind().unwrap_or(ScalarKind::Text),
                    f.format.clone(),
                )
            })
            .unwrap_or((ScalarKind::Text, Format::default()));
        parse_user_input_with_format(raw, kind, Some(&fmt), year)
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
        self.save_prefs();
        self.status_message = fmt1(&next_t.messages.language_changed, locale.native_name());
    }

    pub fn save_prefs(&mut self) {
        self.prefs.set_theme_mode(self.theme_mode);
        self.prefs.set_locale(self.locale);
        self.prefs.show_ribbon_hints = self.show_ribbon_hints;
        self.prefs.ui_zoom = self.ui_zoom;
        self.prefs.grid_font_size = self.grid_font_size;
        self.prefs.grid_monospace = self.grid_monospace;
        self.prefs.native_decorations = self.native_decorations;
        self.prefs.number_locale_follow_system = self.number_locale_follow_system;
        self.prefs.save();
    }

    pub fn set_ui_zoom(&mut self, ctx: &egui::Context, zoom: f32) {
        let clamped = ((zoom.clamp(MIN_UI_ZOOM, MAX_UI_ZOOM) * 20.0).round()) / 20.0;
        if (self.ui_zoom - clamped).abs() > 0.001 {
            self.ui_zoom = clamped;
            ctx.set_zoom_factor(clamped);
            self.save_prefs();
        }
    }

    pub fn set_grid_font_override(&mut self, ctx: &egui::Context, size: Option<f32>, mono: bool) {
        self.grid_font_size =
            size.map(|s| s.clamp(crate::fonts::MIN_FONT_PT, crate::fonts::MAX_FONT_PT));
        self.grid_monospace = mono;
        self.fonts = UiFonts::with_user_override(self.env_fonts, self.grid_font_size);
        self.fonts.apply_to_context(ctx);
        self.save_prefs();
    }

    #[must_use]
    pub fn has_unsaved_changes(&self) -> bool {
        self.history.is_dirty() || self.view_dirty
    }

    pub fn set_column_width(&mut self, field_id: FieldId, width: f32) {
        let w = width.clamp(52.0, 600.0);
        self.view.column_widths.insert(field_id, w);
        if self
            .document
            .schema
            .set_field_width(field_id, Some(w.round() as u32))
        {
            self.view_dirty = true;
        }
        self.layout.rebuild_columns_only(&self.document, &self.view);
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
        self.undo_toast = None;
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
        self.view_dirty = false;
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
            .insert(ids.pag_parc, vec![nestor_view::AggKind::Sum]);
        self.view
            .aggregations
            .insert(ids.pag_val, vec![nestor_view::AggKind::Sum]);
        self.current_path = None;
        self.sync_warning = None;
        self.edit_session = None;
        self.view_dirty = false;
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
                        self.view_dirty = false;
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
                    self.view_dirty = false;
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
                    self.view_dirty = false;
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
        let parsed = self.parse_for_field(session.address.field_id, &session.buffer, year);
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
            Some(Selection::MultiRanges(ranges)) => ranges.last().map(|r| r.anchor),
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
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        match sel {
            Selection::Cell(a) => {
                out.push(*a);
            }
            Selection::VisualRange { anchor, focus } => {
                self.collect_range_cells(*anchor, *focus, &mut seen, &mut out);
            }
            Selection::MultiRanges(ranges) => {
                for r in ranges {
                    self.collect_range_cells(r.anchor, r.focus, &mut seen, &mut out);
                }
            }
            Selection::Records(rids) => {
                for &rid in rids {
                    self.collect_record_subtree_cells(rid, &mut seen, &mut out);
                }
            }
            Selection::Columns(cols) => {
                for (tid, _) in self.document.schema.preorder_types() {
                    let Some(td) = self.document.schema.type_def(tid) else {
                        continue;
                    };
                    let ordered_fields: Vec<FieldId> = td
                        .scalar_fields()
                        .filter(|f| cols.contains(&(tid, f.id)))
                        .map(|f| f.id)
                        .collect();
                    if ordered_fields.is_empty() {
                        continue;
                    }
                    for rid in self.visible_records_of_type(tid) {
                        for &fid in &ordered_fields {
                            let addr = CellAddress::new(rid, fid);
                            if seen.insert(addr) {
                                out.push(addr);
                            }
                        }
                    }
                }
            }
        }
        out
    }

    fn collect_range_cells(
        &self,
        anchor: CellAddress,
        focus: CellAddress,
        seen: &mut HashSet<CellAddress>,
        out: &mut Vec<CellAddress>,
    ) {
        let plan = self.layout.viewport(
            &self.document,
            &self.view,
            &self.view_cache,
            0.0,
            0.0,
            self.layout.total_width() + 200.0,
            (self.layout.total_height() as f32).max(2000.0),
        );
        let a_c = plan.cells.iter().find(|c| c.address == anchor);
        let f_c = plan.cells.iter().find(|c| c.address == focus);
        if let (Some(a), Some(f)) = (a_c, f_c) {
            let min_x = a.x.min(f.x) - 1.0;
            let max_x = a.x.max(f.x) + 1.0;
            let min_y = a.y_top.min(f.y_top);
            let max_y = a.y_top.max(f.y_top);
            for c in &plan.cells {
                if c.x >= min_x
                    && c.x <= max_x
                    && c.y_top >= min_y
                    && c.y_top <= max_y
                    && seen.insert(c.address)
                {
                    out.push(c.address);
                }
            }
        } else if seen.insert(focus) {
            out.push(focus);
        }
    }

    fn collect_record_subtree_cells(
        &self,
        record_id: RecordId,
        seen: &mut HashSet<CellAddress>,
        out: &mut Vec<CellAddress>,
    ) {
        let Some(rec) = self.document.record(record_id) else {
            return;
        };
        let Some(td) = self.document.schema.type_def(rec.type_id) else {
            return;
        };
        for f in td.scalar_fields() {
            let addr = CellAddress::new(record_id, f.id);
            if seen.insert(addr) {
                out.push(addr);
            }
        }
        for f in td.list_fields() {
            for &cid in self
                .view_cache
                .children_for(&self.document, record_id, f.id)
            {
                self.collect_record_subtree_cells(cid, seen, out);
            }
        }
    }

    pub fn apply_format_to_selection(&mut self, mutate: impl Fn(&mut Format)) {
        if let Some(Selection::Columns(cols)) = self.view.selection.clone() {
            let mut ops = Vec::new();
            let mut seen_fids = HashSet::new();
            for &(type_id, fid) in &cols {
                if !seen_fids.insert(fid) {
                    continue;
                }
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
                .filter(|addr| seen_fids.contains(&addr.field_id))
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
        self.apply_format_to_selection(|f| {
            f.number_format = Some(nf.clone());
            f.custom_format = None;
            f.force_text = None;
            f.special_format = None;
        });
    }

    pub fn apply_date_format_to_selection(&mut self, df: DateFormat) {
        self.last_date_format = df.clone();
        self.apply_format_to_selection(|f| {
            f.date_format = Some(df.clone());
            f.custom_format = None;
            f.force_text = None;
        });
    }

    pub fn apply_bool_format_to_selection(&mut self, bf: BoolFormat) {
        self.apply_format_to_selection(|f| {
            f.bool_format = Some(bf);
            f.custom_format = None;
            f.force_text = None;
        });
    }

    pub fn apply_special_format_to_selection(&mut self, sf: SpecialFormat) {
        self.apply_format_to_selection(|f| {
            f.special_format = Some(sf);
            f.custom_format = None;
            f.force_text = None;
        });
    }

    pub fn apply_force_text_to_selection(&mut self) {
        self.apply_format_to_selection(|f| {
            f.force_text = Some(true);
            f.number_format = None;
            f.custom_format = None;
            f.special_format = None;
        });
    }

    pub fn apply_custom_format_to_selection(&mut self, canonical: String) {
        self.apply_format_to_selection(|f| {
            f.custom_format = Some(canonical.clone());
            f.force_text = None;
        });
    }

    /// Aumenta (`delta > 0`) ou diminui (`delta < 0`) casas decimais do formato ativo (R113).
    pub fn adjust_decimals(&mut self, delta: i8) {
        let active_nf = self
            .active_column_format_for_toolbar()
            .and_then(|f| f.number_format);
        let next = match active_nf {
            Some(NumberFormat::Currency {
                symbol,
                decimals,
                position,
                negative,
            }) => NumberFormat::Currency {
                symbol,
                decimals: (decimals as i8 + delta).clamp(0, 8) as u8,
                position,
                negative,
            },
            Some(NumberFormat::Accounting { symbol, decimals }) => NumberFormat::Accounting {
                symbol,
                decimals: (decimals as i8 + delta).clamp(0, 8) as u8,
            },
            Some(NumberFormat::Percent { decimals }) => NumberFormat::Percent {
                decimals: (decimals as i8 + delta).clamp(0, 8) as u8,
            },
            Some(NumberFormat::Thousands { decimals, negative }) => NumberFormat::Thousands {
                decimals: (decimals as i8 + delta).clamp(0, 8) as u8,
                negative,
            },
            Some(NumberFormat::Scientific { decimals }) => NumberFormat::Scientific {
                decimals: (decimals as i8 + delta).clamp(0, 8) as u8,
            },
            Some(NumberFormat::Decimal(d)) => {
                NumberFormat::Decimal((d as i8 + delta).clamp(0, 8) as u8)
            }
            Some(NumberFormat::Integer) => {
                if delta > 0 {
                    NumberFormat::Decimal(1)
                } else {
                    NumberFormat::Integer
                }
            }
            _ => NumberFormat::Decimal(if delta > 0 { 2 } else { 0 }),
        };
        self.apply_number_format_to_selection(next);
    }

    #[must_use]
    pub fn active_column_format_for_toolbar(&self) -> Option<Format> {
        if let Some(Selection::Columns(cols)) = &self.view.selection {
            if let Some(&(_, fid)) = cols.first() {
                return self
                    .document
                    .schema
                    .find_field(fid)
                    .map(|(_, f)| f.format.clone());
            }
        }
        if let Some(GridTarget::Cell(addr)) = self.active_target {
            let col = self
                .document
                .schema
                .find_field(addr.field_id)
                .map(|(_, f)| f.format.clone())
                .unwrap_or_default();
            if let Some(cell) = self.document.cell_formats.get(&addr) {
                return Some(cell.over(&col));
            }
            return Some(col);
        }
        None
    }

    pub fn clear_selection_formats(&mut self) {
        if let Some(Selection::Columns(cols)) = self.view.selection.clone() {
            let mut ops = Vec::new();
            let mut seen_fids = HashSet::new();
            for &(type_id, fid) in &cols {
                if !seen_fids.insert(fid) {
                    continue;
                }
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
                .filter(|addr| seen_fids.contains(&addr.field_id))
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
            Selection::Columns(cols) => {
                if cols.is_empty() {
                    return;
                }
                let m_rows = matrix.len();
                let m_cols = matrix.iter().map(Vec::len).max().unwrap_or(0);
                // Agrupa colunas na ordem do schema (suporta único bloco ou múltiplos blocos).
                type ColumnBlockGroup = (Vec<(FieldId, ScalarKind)>, Vec<RecordId>);
                let mut groups: Vec<ColumnBlockGroup> = Vec::new();
                let mut total_cols = 0usize;
                for (tid, _) in self.document.schema.preorder_types() {
                    let Some(td) = self.document.schema.type_def(tid) else {
                        continue;
                    };
                    let ordered: Vec<(FieldId, ScalarKind)> = td
                        .scalar_fields()
                        .filter(|f| cols.contains(&(tid, f.id)))
                        .map(|f| (f.id, f.scalar_kind().unwrap_or(ScalarKind::Text)))
                        .collect();
                    if ordered.is_empty() {
                        continue;
                    }
                    total_cols += ordered.len();
                    let vis_recs = self.visible_records_of_type(tid);
                    groups.push((ordered, vis_recs));
                }
                if groups.is_empty() {
                    return;
                }
                if groups.len() > 1 && m_cols != total_cols {
                    self.error_banner = Some(fmt2(
                        &self.t().messages.paste_incompatible_shape,
                        format!("{m_rows}×{m_cols}"),
                        format!("{total_cols} col."),
                    ));
                    return;
                }
                let mut ops = Vec::new();
                if m_rows == 1 {
                    for (ordered, vis_recs) in &groups {
                        let col_offset = 0usize;
                        let _ = col_offset;
                        for &rid in vis_recs {
                            let mut c_cursor = 0usize;
                            for (g_ord, _) in &groups {
                                if std::ptr::eq(g_ord, ordered) {
                                    for (idx, &(fid, sk)) in ordered.iter().enumerate() {
                                        if let Some(raw) = matrix[0].get(c_cursor + idx) {
                                            ops.push(Operation::Data(DataOp::SetCellValue {
                                                address: CellAddress::new(rid, fid),
                                                value: parse_user_input(raw, sk, year),
                                            }));
                                        }
                                    }
                                    break;
                                }
                                c_cursor += g_ord.len();
                            }
                        }
                    }
                } else {
                    let max_recs = groups.iter().map(|(_, r)| r.len()).max().unwrap_or(0);
                    for (r_off, row_vals) in matrix.iter().take(max_recs).enumerate() {
                        let mut c_cursor = 0usize;
                        for (ordered, vis_recs) in &groups {
                            if let Some(&rid) = vis_recs.get(r_off) {
                                for (idx, &(fid, sk)) in ordered.iter().enumerate() {
                                    if let Some(raw) = row_vals.get(c_cursor + idx) {
                                        ops.push(Operation::Data(DataOp::SetCellValue {
                                            address: CellAddress::new(rid, fid),
                                            value: parse_user_input(raw, sk, year),
                                        }));
                                    }
                                }
                            }
                            c_cursor += ordered.len();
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
            Selection::MultiRanges(ranges) => {
                self.paste_into_multi_ranges(&ranges, matrix, year);
            }
        }
    }

    fn paste_into_multi_ranges(
        &mut self,
        ranges: &[CellRange],
        matrix: Vec<Vec<String>>,
        year: i32,
    ) {
        if ranges.is_empty() {
            return;
        }
        if ranges.len() == 1 {
            let r = ranges[0];
            let start = self
                .top_left_cell_in_range(r.anchor, r.focus)
                .unwrap_or(r.focus);
            self.paste_from_start_cell(start, matrix);
            return;
        }
        let m_rows = matrix.len();
        let m_cols = matrix.iter().map(Vec::len).max().unwrap_or(0);
        let plan = self.layout.viewport(
            &self.document,
            &self.view,
            &self.view_cache,
            0.0,
            0.0,
            self.layout.total_width() + 200.0,
            (self.layout.total_height() as f32).max(2000.0),
        );

        let mut grids: Vec<Vec<Vec<CellAddress>>> = Vec::with_capacity(ranges.len());
        for r in ranges {
            let a_c = plan.cells.iter().find(|c| c.address == r.anchor);
            let f_c = plan.cells.iter().find(|c| c.address == r.focus);
            let mut rows_map: std::collections::BTreeMap<i64, Vec<(f32, CellAddress)>> =
                std::collections::BTreeMap::new();
            if let (Some(a), Some(f)) = (a_c, f_c) {
                let min_x = a.x.min(f.x) - 1.0;
                let max_x = a.x.max(f.x) + 1.0;
                let min_y = a.y_top.min(f.y_top);
                let max_y = a.y_top.max(f.y_top);
                for c in &plan.cells {
                    if c.x >= min_x && c.x <= max_x && c.y_top >= min_y && c.y_top <= max_y {
                        rows_map.entry(c.y_top).or_default().push((c.x, c.address));
                    }
                }
            }
            let grid: Vec<Vec<CellAddress>> = rows_map
                .into_values()
                .map(|mut row| {
                    row.sort_by(|x, y| x.0.total_cmp(&y.0));
                    row.into_iter().map(|(_, addr)| addr).collect()
                })
                .collect();
            grids.push(grid);
        }

        let all_match_shape = grids
            .iter()
            .all(|g| g.len() == m_rows && g.iter().all(|row| row.len() == m_cols));
        let stacked_rows: usize = grids.iter().map(Vec::len).sum();
        let all_match_cols = grids
            .iter()
            .all(|g| g.iter().all(|row| row.len() == m_cols));

        let mut ops = Vec::new();
        if all_match_shape {
            for g in &grids {
                for (r_idx, row_addrs) in g.iter().enumerate() {
                    for (c_idx, &addr) in row_addrs.iter().enumerate() {
                        if let Some(raw) = matrix[r_idx].get(c_idx) {
                            let sk = self
                                .document
                                .schema
                                .find_field(addr.field_id)
                                .and_then(|(_, f)| f.scalar_kind())
                                .unwrap_or(ScalarKind::Text);
                            ops.push(Operation::Data(DataOp::SetCellValue {
                                address: addr,
                                value: parse_user_input(raw, sk, year),
                            }));
                        }
                    }
                }
            }
        } else if stacked_rows == m_rows && all_match_cols {
            let mut m_r = 0usize;
            for g in &grids {
                for row_addrs in g {
                    for (c_idx, &addr) in row_addrs.iter().enumerate() {
                        if let Some(raw) = matrix[m_r].get(c_idx) {
                            let sk = self
                                .document
                                .schema
                                .find_field(addr.field_id)
                                .and_then(|(_, f)| f.scalar_kind())
                                .unwrap_or(ScalarKind::Text);
                            ops.push(Operation::Data(DataOp::SetCellValue {
                                address: addr,
                                value: parse_user_input(raw, sk, year),
                            }));
                        }
                    }
                    m_r += 1;
                }
            }
        } else {
            self.error_banner = Some(fmt2(
                &self.t().messages.paste_incompatible_shape,
                format!("{m_rows}×{m_cols}"),
                format!("{}×", ranges.len()),
            ));
            return;
        }

        if !ops.is_empty() {
            let lbl = self.t().messages.op_paste_sel.clone();
            self.apply_op(Operation::Batch(ops), &lbl);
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
        let mut count = 0usize;
        let mut sum = nestor_core::Decimal::ZERO;
        let mut num_count = 0usize;
        let mut common_currency: Option<Option<NumberFormat>> = None;
        for addr in addrs {
            let v = self.document.cell_value(addr);
            if v.is_null() {
                continue;
            }
            count += 1;
            if let Some(d) = v.as_number() {
                if let Ok(next) = sum.checked_add(d) {
                    sum = next;
                    num_count += 1;
                    let col_fmt = self
                        .document
                        .schema
                        .find_field(addr.field_id)
                        .map(|(_, f)| &f.format);
                    let resolved = resolve_format(
                        self.document.cell_formats.get(&addr),
                        col_fmt,
                        ScalarKind::Number,
                    );
                    let nf = match resolved.number_format {
                        nf @ NumberFormat::Currency { .. } => Some(nf),
                        _ => None,
                    };
                    match &common_currency {
                        None => common_currency = Some(nf),
                        Some(prev) if prev == &nf => {}
                        Some(_) => common_currency = Some(None),
                    }
                }
            }
        }
        if num_count > 0 {
            let mut fmt = resolve_format(None, None, ScalarKind::Number);
            if let Some(Some(nf)) = common_currency {
                fmt.number_format = nf;
            }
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
            cond_expanded: false,
            just_opened: true,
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
            active_submenu: None,
        });
    }

    pub fn open_about(&mut self) {
        self.filter_popover = None;
        self.agg_popover = None;
        self.context_menu = None;
        self.ribbon_popover = None;
        self.col_config_popover = None;
        self.custom_format_popover = None;
        self.show_about = true;
        self.about_just_opened = true;
        self.about_subview = AboutSubView::Main;
    }

    pub fn toggle_about(&mut self) {
        if self.show_about {
            self.show_about = false;
            self.about_subview = AboutSubView::Main;
        } else {
            self.open_about();
        }
    }

    #[must_use]
    pub fn has_open_overlay(&self) -> bool {
        self.filter_popover.is_some()
            || self.agg_popover.is_some()
            || self.context_menu.is_some()
            || self.ribbon_popover.is_some()
            || self.col_config_popover.is_some()
            || self.custom_format_popover.is_some()
            || self.cell_list_dropdown.is_some()
            || self.dialog.is_some()
            || self.show_about
    }

    pub fn close_all_popovers(&mut self) {
        self.filter_popover = None;
        self.agg_popover = None;
        self.context_menu = None;
        self.ribbon_popover = None;
        self.col_config_popover = None;
        self.custom_format_popover = None;
        self.cell_list_dropdown = None;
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
            Some(Selection::MultiRanges(ranges)) => {
                let addr = ranges.last()?.focus;
                let (_, fdef) = self.document.schema.find_field(addr.field_id)?;
                let sk = fdef.scalar_kind()?;
                Some(resolve_format(
                    self.document.cell_formats.get(&addr),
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
            Some(Selection::Columns(cols)) => {
                let (_, fid) = *cols.first()?;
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
            Some(Selection::Columns(cols)) => cols.first().map(|&(_, f)| f),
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
        if td.field(field_id).is_none_or(|f| !f.is_scalar()) {
            return;
        }

        if toggle_ctrl {
            let mut list = match &self.view.selection {
                Some(Selection::Columns(existing)) => existing.clone(),
                _ => Vec::new(),
            };
            let key = (type_id, field_id);
            if let Some(pos) = list.iter().position(|item| *item == key) {
                list.remove(pos);
            } else {
                list.push(key);
            }
            self.view.selection = if list.is_empty() {
                None
            } else {
                Some(Selection::Columns(list))
            };
        } else if extend_shift {
            let ordered_cols: Vec<(TypeId, FieldId)> = self
                .layout
                .columns
                .leaves
                .iter()
                .filter_map(|c| match c.kind {
                    LeafKind::Scalar { field_id, .. } => Some((c.owner_type, field_id)),
                    _ => None,
                })
                .collect();
            let anchor_key = match &self.view.selection {
                Some(Selection::Columns(existing)) => existing.first().copied(),
                _ => match self.active_target {
                    Some(GridTarget::Cell(addr)) => self
                        .document
                        .schema
                        .find_field(addr.field_id)
                        .map(|(tid, f)| (tid, f.id)),
                    _ => None,
                },
            };
            let target_key = (type_id, field_id);
            if let (Some(p1), Some(p2)) = (
                anchor_key.and_then(|a| ordered_cols.iter().position(|item| *item == a)),
                ordered_cols.iter().position(|item| *item == target_key),
            ) {
                let lo = p1.min(p2);
                let hi = p1.max(p2);
                self.view.selection = Some(Selection::Columns(ordered_cols[lo..=hi].to_vec()));
            } else {
                self.view.selection = Some(Selection::Columns(vec![target_key]));
            }
        } else {
            self.view.selection = Some(Selection::Columns(vec![(type_id, field_id)]));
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

    pub fn select_all_smart(&mut self) {
        let active_tid = match &self.view.selection {
            Some(Selection::Columns(cols)) if !cols.is_empty() => Some(cols[0].0),
            Some(Selection::Records(rids)) if !rids.is_empty() => {
                self.document.record(rids[0]).map(|r| r.type_id)
            }
            _ => match self.active_target {
                Some(GridTarget::Cell(addr)) => self
                    .document
                    .record(addr.record_id)
                    .map(|r| r.type_id)
                    .or_else(|| {
                        self.document
                            .schema
                            .find_field(addr.field_id)
                            .map(|(tid, _)| tid)
                    }),
                _ => Some(self.document.schema.root_type),
            },
        };
        let Some(tid) = active_tid else {
            return;
        };
        let block_cols: Vec<(TypeId, FieldId)> = self
            .document
            .schema
            .type_def(tid)
            .map(|td| td.scalar_fields().map(|f| (tid, f.id)).collect())
            .unwrap_or_default();

        let already_block_selected = match &self.view.selection {
            Some(Selection::Columns(cols)) => {
                !block_cols.is_empty() && block_cols.iter().all(|c| cols.contains(c))
            }
            _ => false,
        };

        if already_block_selected || block_cols.is_empty() {
            let roots = self.view_cache.visible_roots.clone();
            if !roots.is_empty() {
                self.view.selection = Some(Selection::Records(roots));
                self.update_quick_summary();
            }
        } else {
            self.view.selection = Some(Selection::Columns(block_cols));
            self.update_quick_summary();
        }
    }

    pub fn insert_column_right_or_row_below(&mut self) {
        if let Some(Selection::Columns(cols)) = &self.view.selection {
            if let Some(&(tid, fid)) = cols.last() {
                if let Some(td) = self.document.schema.type_def(tid) {
                    let insert_idx = td
                        .fields
                        .iter()
                        .position(|f| f.id == fid)
                        .map(|p| p + 1)
                        .unwrap_or(td.fields.len());
                    self.start_insert_column_inline(tid, insert_idx);
                    return;
                }
            }
        }
        if let Some(rid) = self.active_record_id() {
            self.insert_sibling_record(rid, true);
        }
    }

    pub fn delete_selected_columns_or_rows(&mut self) {
        if let Some(Selection::Columns(cols)) = self.view.selection.clone() {
            let mut unique = Vec::new();
            for (tid, fid) in cols {
                if !unique.contains(&(tid, fid)) && self.document.schema.find_field(fid).is_some() {
                    unique.push((tid, fid));
                }
            }
            if !unique.is_empty() {
                self.delete_columns_with_toast(unique);
                return;
            }
        }
        self.delete_record_or_selected(self.active_record_id());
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
    pub fn find_ancestor_record_of_type(&self, target_tid: TypeId) -> Option<RecordId> {
        let mut cur = self.active_record_id();
        let mut guard = 0usize;
        while let Some(rid) = cur {
            if let Some(rec) = self.document.record(rid) {
                if rec.type_id == target_tid {
                    return Some(rid);
                }
                cur = rec.parent.map(|(p, _)| p);
            } else {
                break;
            }
            guard += 1;
            if guard > 64 {
                break;
            }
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
        let dirty = if self.has_unsaved_changes() { "*" } else { "" };
        format!("{doc_name}{dirty} — {}", self.t().app.display_title)
    }

    /// R44: cria nova coluna de texto na posição informada e entra em edição inline no cabeçalho.
    pub fn start_insert_column_inline(&mut self, type_id: TypeId, insert_index: usize) {
        let t = self.t();
        let prefix = t.grid.default_col_prefix.clone();
        let mut n = 1usize;
        let name = loop {
            let cand = format!("{prefix} {n}");
            if !self
                .document
                .schema
                .has_duplicate_field_name(type_id, &cand, None)
            {
                break cand;
            }
            n += 1;
        };
        let field = FieldDef::scalar(&name, ScalarKind::Text);
        let fid = field.id;
        let op_lbl = t.messages.op_add_col.clone();
        self.apply_op(
            Operation::Schema(SchemaOp::AddField {
                type_id,
                field,
                index: insert_index,
            }),
            &op_lbl,
        );
        self.focused_header = Some(FocusedHeaderTarget::Column(type_id, fid));
        self.view.selection = Some(Selection::Columns(vec![(type_id, fid)]));
        self.header_rename = Some(HeaderRenameSession {
            kind: InlineHeaderKind::Column {
                type_id,
                field_id: fid,
                is_new: true,
                insert_index,
            },
            buffer: name,
            error_msg: None,
            request_focus: true,
            select_all: true,
        });
    }

    /// R45: inicia renomeação inline do cabeçalho de coluna.
    pub fn start_rename_column_inline(&mut self, type_id: TypeId, field_id: FieldId) {
        let Some((_, f)) = self.document.schema.find_field(field_id) else {
            return;
        };
        let name = f.name.clone();
        let insert_index = self
            .document
            .schema
            .type_def(type_id)
            .and_then(|td| td.fields.iter().position(|x| x.id == field_id))
            .unwrap_or(0);
        self.focused_header = Some(FocusedHeaderTarget::Column(type_id, field_id));
        self.header_rename = Some(HeaderRenameSession {
            kind: InlineHeaderKind::Column {
                type_id,
                field_id,
                is_new: false,
                insert_index,
            },
            buffer: name,
            error_msg: None,
            request_focus: true,
            select_all: true,
        });
    }

    /// R46: cria coleção filha no fim do bloco pai e abre título + 1ª coluna para edição inline.
    pub fn start_insert_collection_inline(&mut self, parent_type_id: TypeId) {
        let t = self.t();
        let base_coll = t.grid.default_collection_name.clone();
        let first_col_name = t.context_menu.default_first_col_name.clone();
        let mut idx_n = 1usize;
        let existing_names: Vec<String> = self
            .document
            .schema
            .type_def(parent_type_id)
            .map(|td| td.fields.iter().map(|f| f.name.to_lowercase()).collect())
            .unwrap_or_default();
        let coll_name = loop {
            let cand = if idx_n == 1 {
                base_coll.clone()
            } else {
                format!("{base_coll} {idx_n}")
            };
            if !existing_names.contains(&cand.to_lowercase()) {
                break cand;
            }
            idx_n += 1;
        };
        let first_col = FieldDef::scalar(&first_col_name, ScalarKind::Text);
        let first_col_id = first_col.id;
        let new_type = TypeDef::new(&coll_name, vec![first_col]);
        let new_tid = new_type.id;
        let coll_field = FieldDef::list(&coll_name, new_tid);
        let field_index = self
            .document
            .schema
            .type_def(parent_type_id)
            .map(|td| td.fields.len())
            .unwrap_or(0);
        let op_lbl = t.messages.op_add_collection.clone();
        self.apply_op(
            Operation::Schema(SchemaOp::AddRecordType {
                parent_type_id,
                collection_field: coll_field,
                new_type,
                field_index,
            }),
            &op_lbl,
        );
        self.focused_header = Some(FocusedHeaderTarget::Block(new_tid));
        self.header_rename = Some(HeaderRenameSession {
            kind: InlineHeaderKind::Block {
                type_id: new_tid,
                is_new: true,
                first_col_id: Some(first_col_id),
            },
            buffer: coll_name,
            error_msg: None,
            request_focus: true,
            select_all: true,
        });
    }

    /// R47: inicia edição inline do nome (último trecho) de um bloco.
    pub fn start_rename_block_inline(&mut self, type_id: TypeId) {
        let Some(td) = self.document.schema.type_def(type_id) else {
            return;
        };
        let name = td.name.clone();
        self.focused_header = Some(FocusedHeaderTarget::Block(type_id));
        self.header_rename = Some(HeaderRenameSession {
            kind: InlineHeaderKind::Block {
                type_id,
                is_new: false,
                first_col_id: None,
            },
            buffer: name,
            error_msg: None,
            request_focus: true,
            select_all: true,
        });
    }

    /// Confirma edição inline de coluna ou bloco (`open_next` cria coluna seguinte ou edita 1ª coluna da nova coleção).
    pub fn commit_inline_header_edit(&mut self, open_next: bool) -> bool {
        let Some(mut hr) = self.header_rename.take() else {
            return true;
        };
        let t = self.t();
        let trimmed = hr.buffer.trim().to_string();
        match hr.kind {
            InlineHeaderKind::Column {
                type_id,
                field_id,
                is_new,
                insert_index,
            } => {
                if trimmed.is_empty() {
                    hr.error_msg = Some(t.grid.inline_col_empty_err.clone());
                    hr.request_focus = true;
                    self.header_rename = Some(hr);
                    return false;
                }
                if self
                    .document
                    .schema
                    .has_duplicate_field_name(type_id, &trimmed, Some(field_id))
                {
                    hr.error_msg = Some(t.grid.inline_col_dup_err.clone());
                    hr.request_focus = true;
                    self.header_rename = Some(hr);
                    return false;
                }
                let current_name = self
                    .document
                    .schema
                    .find_field(field_id)
                    .map(|(_, f)| f.name.clone())
                    .unwrap_or_default();
                if trimmed != current_name {
                    let lbl = t.messages.op_rename_col.clone();
                    self.apply_op(
                        Operation::Schema(SchemaOp::RenameField {
                            type_id,
                            field_id,
                            new_name: trimmed,
                        }),
                        &lbl,
                    );
                }
                if open_next && is_new {
                    let next_idx = self
                        .document
                        .schema
                        .type_def(type_id)
                        .and_then(|td| td.fields.iter().position(|f| f.id == field_id))
                        .map(|p| p + 1)
                        .unwrap_or(insert_index + 1);
                    self.start_insert_column_inline(type_id, next_idx);
                }
                true
            }
            InlineHeaderKind::Block {
                type_id,
                is_new,
                first_col_id,
            } => {
                if trimmed.is_empty() {
                    hr.error_msg = Some(t.grid.inline_block_empty_err.clone());
                    hr.request_focus = true;
                    self.header_rename = Some(hr);
                    return false;
                }
                let current_name = self
                    .document
                    .schema
                    .type_def(type_id)
                    .map(|td| td.name.clone())
                    .unwrap_or_default();
                if trimmed != current_name {
                    let lbl = t.messages.op_rename_block.clone();
                    self.apply_op(
                        Operation::Schema(SchemaOp::RenameRecordType {
                            type_id,
                            new_name: trimmed,
                        }),
                        &lbl,
                    );
                }
                if (open_next || is_new) && is_new {
                    if let Some(col_id) = first_col_id {
                        self.start_rename_column_inline(type_id, col_id);
                    }
                }
                true
            }
        }
    }

    pub fn cancel_inline_header_edit(&mut self) {
        let Some(hr) = self.header_rename.take() else {
            return;
        };
        let was_new = match hr.kind {
            InlineHeaderKind::Column { is_new, .. } | InlineHeaderKind::Block { is_new, .. } => {
                is_new
            }
        };
        if was_new {
            self.undo();
        }
    }

    /// R48: remove coluna(s) sem modal; exibe toast com ação Desfazer quando houver valores.
    pub fn delete_columns_with_toast(&mut self, cols: Vec<(TypeId, FieldId)>) {
        if cols.is_empty() {
            return;
        }
        let t = self.t();
        let affected: usize = cols
            .iter()
            .map(|&(tid, fid)| self.document.count_non_null_in_field(tid, fid))
            .sum();
        let first_name = self
            .document
            .schema
            .find_field(cols[0].1)
            .map(|(_, f)| f.name.clone())
            .unwrap_or_default();
        let count = cols.len();
        if count == 1 {
            let lbl = t.messages.op_remove_col.clone();
            self.apply_op(
                Operation::Schema(SchemaOp::RemoveField {
                    type_id: cols[0].0,
                    field_id: cols[0].1,
                }),
                &lbl,
            );
        } else {
            let lbl = t.messages.op_remove_cols.clone();
            let ops = cols
                .into_iter()
                .map(|(type_id, field_id)| {
                    Operation::Schema(SchemaOp::RemoveField { type_id, field_id })
                })
                .collect();
            self.apply_op(Operation::Batch(ops), &lbl);
        }
        if affected > 0 {
            let msg = if count == 1 {
                fmt2(&t.grid.toast_deleted_col, first_name, affected)
            } else {
                fmt2(&t.grid.toast_deleted_cols, count, affected)
            };
            self.undo_toast = Some(UndoToast {
                message: msg,
                created_at: std::time::Instant::now(),
            });
        }
        self.focused_header = None;
    }

    /// R48: remove bloco/coleção sem modal; exibe toast com ação Desfazer quando houver registros.
    pub fn delete_block_with_toast(&mut self, type_id: TypeId) {
        if type_id == self.document.schema.root_type {
            return;
        }
        let t = self.t();
        let block_name = self
            .document
            .schema
            .type_def(type_id)
            .map(|td| td.name.clone())
            .unwrap_or_default();
        let subtree_types = self.document.schema.subtree_types(type_id);
        let rec_count = self
            .document
            .iter_records()
            .filter(|r| subtree_types.contains(&r.type_id))
            .count();
        let lbl = t.messages.op_remove_collection.clone();
        self.apply_op(
            Operation::Schema(SchemaOp::RemoveRecordType { type_id }),
            &lbl,
        );
        if rec_count > 0 {
            self.undo_toast = Some(UndoToast {
                message: fmt2(&t.grid.toast_deleted_block, block_name, rec_count),
                created_at: std::time::Instant::now(),
            });
        }
        self.focused_header = None;
    }

    /// R63: agrupa colunas contíguas selecionadas dentro do mesmo bloco.
    pub fn group_selected_columns(&mut self) {
        let t = self.t();
        let Some(Selection::Columns(cols)) = &self.view.selection else {
            self.error_banner = Some(t.messages.group_invalid_sel.clone());
            return;
        };
        if cols.len() < 2 {
            self.error_banner = Some(t.messages.group_invalid_sel.clone());
            return;
        }
        let tid = cols[0].0;
        if !cols.iter().all(|(t_id, _)| *t_id == tid) {
            self.error_banner = Some(t.messages.group_invalid_sel.clone());
            return;
        }
        let Some(td) = self.document.schema.type_def(tid) else {
            return;
        };
        let hidden = self
            .view
            .hidden_fields_by_collapsed_groups(&self.document.schema);
        let visible_scalars: Vec<FieldId> = td
            .scalar_fields()
            .filter(|f| !hidden.contains(&f.id))
            .map(|f| f.id)
            .collect();
        let mut indices: Vec<usize> = cols
            .iter()
            .filter_map(|(_, fid)| visible_scalars.iter().position(|id| id == fid))
            .collect();
        indices.sort_unstable();
        indices.dedup();
        if indices.len() < 2 || indices.windows(2).any(|w| w[1] != w[0] + 1) {
            self.error_banner = Some(t.messages.group_invalid_sel.clone());
            return;
        }
        let grouped_fields: Vec<FieldId> =
            indices.into_iter().map(|i| visible_scalars[i]).collect();

        // Inclui campos intermediários que já estejam em subgrupos recolhidos dentro do intervalo.
        let mut full_fields: Vec<FieldId> = Vec::new();
        let all_scalars: Vec<FieldId> = td.scalar_fields().map(|f| f.id).collect();
        let first_pos = all_scalars
            .iter()
            .position(|f| Some(f) == grouped_fields.first())
            .unwrap_or(0);
        let last_pos = all_scalars
            .iter()
            .position(|f| Some(f) == grouped_fields.last())
            .unwrap_or(first_pos);
        for fid in &all_scalars[first_pos..=last_pos] {
            full_fields.push(*fid);
        }

        let mut next_groups = self.document.schema.column_groups.clone();
        if next_groups
            .iter()
            .any(|g| g.type_id == tid && g.fields == full_fields)
        {
            return;
        }
        next_groups.push(ColumnGroup {
            id: ColumnGroupId::new(),
            type_id: tid,
            fields: full_fields,
            summary_on_left: false,
        });
        let lbl = t.messages.op_group_cols.clone();
        self.apply_op(
            Operation::Schema(SchemaOp::SetColumnGroups {
                groups: next_groups,
            }),
            &lbl,
        );
        self.error_banner = None;
    }

    /// R63: desagrupa o grupo mais interno contendo as colunas selecionadas.
    pub fn ungroup_selected_columns(&mut self) {
        let t = self.t();
        let target_fids: Vec<(TypeId, FieldId)> = match &self.view.selection {
            Some(Selection::Columns(cols)) => cols.clone(),
            _ => match self.active_target {
                Some(GridTarget::Cell(addr)) => {
                    match self.document.schema.find_field(addr.field_id) {
                        Some((tid, _)) => vec![(tid, addr.field_id)],
                        None => Vec::new(),
                    }
                }
                _ => Vec::new(),
            },
        };
        if target_fids.is_empty() {
            return;
        }
        let mut next_groups = self.document.schema.column_groups.clone();
        let mut removed_any = false;
        for (tid, fid) in target_fids {
            if let Some(pos) = next_groups
                .iter()
                .enumerate()
                .filter(|(_, g)| g.type_id == tid && g.fields.contains(&fid))
                .min_by_key(|(_, g)| g.fields.len())
                .map(|(i, _)| i)
            {
                let gid = next_groups[pos].id;
                self.view.collapsed_column_groups.remove(&gid);
                next_groups.remove(pos);
                removed_any = true;
            }
        }
        if removed_any {
            let lbl = t.messages.op_ungroup_cols.clone();
            self.apply_op(
                Operation::Schema(SchemaOp::SetColumnGroups {
                    groups: next_groups,
                }),
                &lbl,
            );
        }
    }

    pub fn ungroup_all_in_block(&mut self, type_id: TypeId) {
        let mut next_groups = self.document.schema.column_groups.clone();
        let before = next_groups.len();
        for g in &next_groups {
            if g.type_id == type_id {
                self.view.collapsed_column_groups.remove(&g.id);
            }
        }
        next_groups.retain(|g| g.type_id != type_id);
        if next_groups.len() != before {
            let lbl = self.t().messages.op_ungroup_cols.clone();
            self.apply_op(
                Operation::Schema(SchemaOp::SetColumnGroups {
                    groups: next_groups,
                }),
                &lbl,
            );
        }
    }

    pub fn toggle_group_summary_side(&mut self, group_id: ColumnGroupId) {
        let mut next_groups = self.document.schema.column_groups.clone();
        if let Some(g) = next_groups.iter_mut().find(|g| g.id == group_id) {
            g.summary_on_left = !g.summary_on_left;
            let lbl = self.t().messages.op_group_cols.clone();
            self.apply_op(
                Operation::Schema(SchemaOp::SetColumnGroups {
                    groups: next_groups,
                }),
                &lbl,
            );
        }
    }

    /// R57–R61: move um bloco filho entre seus irmãos no mesmo pai (`delta = -1` esq., `+1` dir.).
    pub fn move_block_sibling(&mut self, type_id: TypeId, delta: isize) {
        let Some((parent_tid, coll_fid)) = self.document.schema.parent_of_type(type_id) else {
            return;
        };
        let Some(parent_td) = self.document.schema.type_def(parent_tid) else {
            return;
        };
        let list_positions: Vec<(usize, FieldId)> = parent_td
            .fields
            .iter()
            .enumerate()
            .filter(|(_, f)| !f.is_scalar())
            .map(|(i, f)| (i, f.id))
            .collect();
        let Some(l_idx) = list_positions.iter().position(|(_, id)| *id == coll_fid) else {
            return;
        };
        let target_l_idx =
            (l_idx as isize + delta).clamp(0, (list_positions.len() - 1) as isize) as usize;
        if target_l_idx == l_idx {
            return;
        }
        self.swap_list_fields_order(
            parent_tid,
            list_positions[l_idx].0,
            list_positions[target_l_idx].0,
        );
    }

    /// Reordena bloco irmão arrastado até antes/depois do bloco alvo do mesmo pai.
    pub fn reorder_block_sibling_to(
        &mut self,
        parent_tid: TypeId,
        moved_coll_fid: FieldId,
        target_coll_fid: FieldId,
        insert_after: bool,
    ) {
        if moved_coll_fid == target_coll_fid {
            return;
        }
        let Some(parent_td) = self.document.schema.type_def(parent_tid) else {
            return;
        };
        let mut order: Vec<FieldId> = parent_td.fields.iter().map(|f| f.id).collect();
        let Some(from_pos) = order.iter().position(|id| *id == moved_coll_fid) else {
            return;
        };
        order.remove(from_pos);
        let Some(target_pos) = order.iter().position(|id| *id == target_coll_fid) else {
            return;
        };
        let ins_pos = if insert_after {
            target_pos + 1
        } else {
            target_pos
        };
        order.insert(ins_pos.min(order.len()), moved_coll_fid);
        let lbl = self.t().messages.op_move_block.clone();
        self.apply_op(
            Operation::Schema(SchemaOp::ReorderFields {
                type_id: parent_tid,
                new_order: order,
            }),
            &lbl,
        );
    }

    fn swap_list_fields_order(&mut self, parent_tid: TypeId, pos_a: usize, pos_b: usize) {
        let Some(parent_td) = self.document.schema.type_def(parent_tid) else {
            return;
        };
        let mut order: Vec<FieldId> = parent_td.fields.iter().map(|f| f.id).collect();
        if pos_a < order.len() && pos_b < order.len() {
            order.swap(pos_a, pos_b);
            let lbl = self.t().messages.op_move_block.clone();
            self.apply_op(
                Operation::Schema(SchemaOp::ReorderFields {
                    type_id: parent_tid,
                    new_order: order,
                }),
                &lbl,
            );
        }
    }

    pub fn collapse_other_blocks(&mut self, keep_type_id: TypeId) {
        self.view
            .collapse_other_blocks(&self.document.schema, keep_type_id);
        self.view_dirty = true;
        self.rebuild_view_and_layout();
    }

    pub fn open_column_config_popover(
        &mut self,
        type_id: TypeId,
        field_id: FieldId,
        anchor_pos: egui::Pos2,
    ) {
        self.close_all_popovers();
        self.col_config_popover = Some(ColumnConfigPopoverState {
            type_id,
            field_id,
            anchor_pos,
            new_option_text: String::new(),
            just_opened: true,
        });
    }

    pub fn open_custom_format_popover(&mut self, anchor_pos: egui::Pos2) {
        self.close_all_popovers();
        let loc = self.number_locale();
        let existing_canon = self
            .active_column_format_for_toolbar()
            .and_then(
                |f| match (f.custom_format, f.number_format, f.date_format) {
                    (Some(c), _, _) => Some(c),
                    (_, Some(NumberFormat::Custom { canonical }), _) => Some(canonical),
                    (_, _, Some(DateFormat::Custom { canonical })) => Some(canonical),
                    _ => None,
                },
            )
            .unwrap_or_else(|| "#,##0.00".to_string());
        let code_buffer = nestor_format::canonical_to_localized(&existing_canon, loc);
        self.custom_format_popover = Some(CustomFormatPopoverState {
            code_buffer,
            save_name_buffer: String::new(),
            error_msg: None,
            anchor_pos,
            just_opened: true,
        });
    }

    pub fn save_custom_format(&mut self, name: String, canonical: String) {
        let def = CustomFormatDef {
            id: CustomFormatId::new(),
            name,
            canonical,
        };
        let lbl = self.t().messages.op_custom_format.clone();
        self.apply_op(Operation::Schema(SchemaOp::AddCustomFormat(def)), &lbl);
    }

    pub fn set_field_list_options(
        &mut self,
        type_id: TypeId,
        field_id: FieldId,
        options: Vec<ListOption>,
    ) {
        let lbl = self.t().messages.op_list_options.clone();
        self.apply_op(
            Operation::Schema(SchemaOp::SetFieldListOptions {
                type_id,
                field_id,
                options,
            }),
            &lbl,
        );
    }
}
