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
//!
//! Orquestra `Document`, `UndoHistory`, `ViewState`, `ViewCache`, `LayoutEngine`,
//! sessão de edição/fórmula e preferências locais sem acoplar o domínio ao `egui`.

use crate::excel_ui::{ExcelExportWizardState, ExcelImportWizardState};
use crate::fonts::UiFonts;
use crate::formula_ui::{
    clamp_byte_to_char_boundary, FormulaEditSession, FormulaHelpState, FormulaTarget,
    FxBrowserState, PendingFormulaRemoval,
};
use crate::prefs::{AppSessionState, UserPrefs, MAX_UI_ZOOM, MIN_UI_ZOOM};
use crate::theme::{Palette, ThemeMode};
use nestor_core::{
    Alignment, BoolFormat, CellAddress, CellOverride, ColorRgba, ColumnGroup, ColumnGroupId,
    CustomFormatDef, CustomFormatId, DataOp, DateFormat, Document, FieldDef, FieldId, FieldKind,
    Format, FormatOp, ListOption, NaiveDate, NumberFormat, Operation, OperationError, RecordId,
    RecordSubtree, ScalarKind, SchemaError, SchemaOp, SpecialFormat, TypeDef, TypeId, UndoHistory,
    Value,
};
use nestor_format::{
    format_value_with_locale, parse_user_input, parse_user_input_with_format, resolve_format,
    NumberLocale,
};
use nestor_formulas::{
    canonical_to_display, compile_user_formula, completion_context, extract_formula_references,
    format_click_reference, infer_formula_kind_and_format, minimal_unique_block_display,
    remap_formula_field_id, DependencyGraph, FormulaLocale, FuncId, FuncMeta,
};
use nestor_i18n::{fmt1, fmt2, Locale, Translations};
use nestor_import_export::{
    build_import_blocks_from_eda_plan, build_paste_batch, decode_text_bytes_auto, export_csv_block,
    export_json, import_clipboard_table_new_document, import_delimited_with_options, import_json,
    import_profile_json, inspect_csv, inspect_excel_sources, inspect_json_with_locale,
    parse_tsv_matrix, selection_to_tsv_with_locale, CsvPreview, ImportExportError,
    JsonImportOptions, JsonPreview, MAX_IMPORT_BYTES,
};
use nestor_layout::{
    move_visual, AnchorMemory, CellBounds, GridTarget, LayoutEngine, LeafKind, MoveDirection,
    MAX_ROW_HEIGHT, MIN_ROW_HEIGHT, ROW_HEIGHT,
};
use nestor_store::{
    detect_sync_or_network_path, DocumentLock, SqliteStore, Store, StoreError, SyncWarningKind,
    DOCUMENT_EXTENSION,
};
use nestor_view::{AggKind, CellRange, FilterOp, Selection, ViewCache, ViewState};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Conjunto de destaque de parentesco hierárquico em memória.
///
/// Pré-computa `seed_ancestors` para identificar ancestrais e descendentes em `O(1)`
/// por linha visível durante a pintura sem destacar irmãos colaterais.
#[derive(Clone, Debug, Default)]
pub struct RelatedHighlight {
    seeds: HashSet<RecordId>,
    seed_ancestors: HashSet<RecordId>,
}

impl RelatedHighlight {
    #[must_use]
    pub fn from_seeds(doc: &Document, seeds: impl IntoIterator<Item = RecordId>) -> Self {
        let seeds: HashSet<RecordId> = seeds.into_iter().collect();
        let mut seed_ancestors = HashSet::new();
        for &sid in &seeds {
            let mut cur = doc.record(sid).and_then(|r| r.parent.map(|(p, _)| p));
            let mut guard = 0usize;
            while let Some(pid) = cur {
                if !seed_ancestors.insert(pid) {
                    break;
                }
                cur = doc.record(pid).and_then(|r| r.parent.map(|(p, _)| p));
                guard += 1;
                if guard > 64 {
                    break;
                }
            }
        }
        Self {
            seeds,
            seed_ancestors,
        }
    }

    #[must_use]
    pub fn contains(&self, doc: &Document, record_id: RecordId) -> bool {
        if self.seeds.is_empty() {
            return false;
        }
        if self.seeds.contains(&record_id) || self.seed_ancestors.contains(&record_id) {
            return true;
        }
        let mut cur = doc.record(record_id).and_then(|r| r.parent.map(|(p, _)| p));
        let mut guard = 0usize;
        while let Some(pid) = cur {
            if self.seeds.contains(&pid) {
                return true;
            }
            cur = doc.record(pid).and_then(|r| r.parent.map(|(p, _)| p));
            guard += 1;
            if guard > 64 {
                break;
            }
        }
        false
    }
}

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
    StaleLockPrompt {
        path: PathBuf,
        detail: String,
        pid: u32,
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

struct BackgroundSaveResult {
    path: PathBuf,
    revision: u64,
    history_pos: (usize, usize),
    result: Result<Option<StoreError>, StoreError>,
}

struct BackgroundSaveHandle {
    rx: std::sync::mpsc::Receiver<BackgroundSaveResult>,
    join: std::thread::JoinHandle<()>,
}

struct BackgroundRecoveryHandle {
    rx: std::sync::mpsc::Receiver<Result<(), StoreError>>,
    join: std::thread::JoinHandle<()>,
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
    pub session_state: AppSessionState,
    pub env_fonts: UiFonts,
    pub fonts: UiFonts,
    pub show_ribbon_hints: bool,
    pub ui_zoom: f32,
    pub grid_font_size: Option<f32>,
    pub grid_monospace: bool,
    pub collapsed_block_width: f32,
    pub native_decorations: bool,
    pub native_decorations_cli_override: bool,
    pub number_locale_follow_system: bool,
    pub view_dirty: bool,
    pub scroll_x: f32,
    pub scroll_y: f64,
    pub last_viewport_w: f32,
    pub last_viewport_h: f32,

    pub edit_session: Option<EditSession>,
    pub formula_edit: Option<FormulaEditSession>,
    pub pending_formula_removal: Option<PendingFormulaRemoval>,
    pub fx_browser: Option<FxBrowserState>,
    pub formula_help: Option<FormulaHelpState>,
    pub edit_literal_override: bool,
    pub last_error_jump_idx: usize,
    pub cached_formula_errors: Vec<CellAddress>,
    pub formula_errors_dirty: bool,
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
    pub excel_import: Option<ExcelImportWizardState>,
    pub excel_export: Option<ExcelExportWizardState>,

    pub show_about: bool,
    pub about_just_opened: bool,
    pub about_subview: AboutSubView,
    pub about_copied_flash: Option<std::time::Instant>,
    pub about_logo_texture: Option<egui::TextureHandle>,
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
    pub resizing_collapsed_width: Option<(f32, f32, f32)>,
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
    pub(crate) doc_revision: u64,
    background_save: Option<BackgroundSaveHandle>,
    background_recovery: Option<BackgroundRecoveryHandle>,
    pub merge_highlight_cells: HashSet<CellAddress>,
    pub merge_highlight_records: HashSet<RecordId>,
    /// Caminho da última planilha importada apenas nesta sessão (I98: nunca gravado em disco).
    pub last_excel_import_path: Option<PathBuf>,
    pub show_import_history: bool,
    pub import_history_filter: String,
}

impl Drop for EditorApp {
    fn drop(&mut self) {
        self.flush_background_tasks();
    }
}

impl EditorApp {
    #[must_use]
    pub fn new_with_prefs(
        locale: Locale,
        prefs: UserPrefs,
        session_state: AppSessionState,
        native_decorations_override: Option<bool>,
    ) -> Self {
        let t = locale.strings();
        let view = ViewState::new();
        let document =
            Document::new_empty_with_root(&t.app.untitled, &t.schema_defaults.root_type_name);
        let title_msg = t.messages.empty_doc_ready.clone();
        let active_level_filter = None;
        let collapsed_block_width =
            nestor_layout::clamp_collapsed_block_width(prefs.collapsed_block_width);
        let view_cache = ViewCache::build(&document, &view);
        let layout = LayoutEngine::build_with_collapsed_width(
            &document,
            &view,
            &view_cache,
            collapsed_block_width,
        );
        let clipboard = arboard::Clipboard::new().ok();
        let env_fonts = UiFonts::detect_from_environment();
        let fonts = UiFonts::with_user_override(env_fonts, prefs.grid_font_size);
        let theme_mode = prefs.parsed_theme_mode();
        let show_ribbon_hints = prefs.show_ribbon_hints;
        let ui_zoom = prefs.clamped_zoom();
        let grid_font_size = prefs.grid_font_size;
        let grid_monospace = prefs.grid_monospace;
        let native_decorations_cli_override = native_decorations_override.is_some();
        let native_decorations = native_decorations_override.unwrap_or(prefs.native_decorations);
        let number_locale_follow_system = prefs.number_locale_follow_system;
        let last_text_color = prefs.quick_text_color;
        let last_fill_color = prefs.quick_fill_color;
        let last_date_format = prefs.quick_date_format.clone().unwrap_or(match locale {
            Locale::PtBr | Locale::Es | Locale::Fr => DateFormat::PtBr,
            Locale::En | Locale::ZhCn => DateFormat::Iso,
        });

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
            session_state,
            env_fonts,
            fonts,
            show_ribbon_hints,
            ui_zoom,
            grid_font_size,
            grid_monospace,
            collapsed_block_width,
            native_decorations,
            native_decorations_cli_override,
            number_locale_follow_system,
            view_dirty: false,
            scroll_x: 0.0,
            scroll_y: 0.0,
            last_viewport_w: 1100.0,
            last_viewport_h: 520.0,
            edit_session: None,
            formula_edit: None,
            pending_formula_removal: None,
            fx_browser: None,
            formula_help: None,
            edit_literal_override: false,
            last_error_jump_idx: 0,
            cached_formula_errors: Vec::new(),
            formula_errors_dirty: true,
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
            excel_import: None,
            excel_export: None,
            show_about: false,
            about_just_opened: false,
            about_subview: AboutSubView::Main,
            about_copied_flash: None,
            about_logo_texture: None,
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
            resizing_collapsed_width: None,
            dragging_col: None,
            dragging_block: None,
            col_header_rects: HashMap::new(),
            suppress_grid_click_until_release: false,
            last_text_color,
            last_fill_color,
            last_date_format,
            active_level_filter,
            last_window_title: String::new(),
            clipboard,
            store: SqliteStore::new(),
            last_recovery_ops: 0,
            doc_revision: 0,
            background_save: None,
            background_recovery: None,
            merge_highlight_cells: HashSet::new(),
            merge_highlight_records: HashSet::new(),
            last_excel_import_path: None,
            show_import_history: false,
            import_history_filter: String::new(),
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
            NumberLocale::from_locale(self.locale)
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
        self.formula_errors_dirty = true;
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
        self.prefs.collapsed_block_width = self.collapsed_block_width;
        if !self.native_decorations_cli_override {
            self.prefs.native_decorations = self.native_decorations;
        }
        self.prefs.number_locale_follow_system = self.number_locale_follow_system;
        self.prefs.quick_text_color = self.last_text_color;
        self.prefs.quick_fill_color = self.last_fill_color;
        self.prefs.save();
    }

    pub fn save_session_state(&self) {
        self.session_state.save();
    }

    pub fn set_native_decorations(&mut self, ctx: &egui::Context, enabled: bool) {
        self.native_decorations_cli_override = false;
        self.native_decorations = enabled;
        ctx.send_viewport_cmd(egui::ViewportCommand::Decorations(enabled));
        self.save_prefs();
    }

    pub fn set_quick_text_color(&mut self, col: ColorRgba) {
        self.last_text_color = col;
        self.save_prefs();
    }

    pub fn set_quick_fill_color(&mut self, col: ColorRgba) {
        self.last_fill_color = col;
        self.save_prefs();
    }

    pub fn clear_recent_files(&mut self) {
        self.session_state.clear_recent_files();
        self.save_session_state();
    }

    pub(crate) fn new_file_dialog(&self) -> rfd::FileDialog {
        let mut dlg = rfd::FileDialog::new();
        if let Some(dir) = self.session_state.effective_dialog_dir().or_else(|| {
            self.current_path
                .as_ref()
                .and_then(|p| p.parent())
                .filter(|d| d.is_dir())
                .map(std::path::Path::to_path_buf)
        }) {
            dlg = dlg.set_directory(dir);
        }
        dlg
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

    pub fn set_collapsed_block_width(&mut self, width: f32, persist: bool) {
        let clamped = nestor_layout::clamp_collapsed_block_width(width).round();
        if (self.collapsed_block_width - clamped).abs() >= 0.5 {
            self.collapsed_block_width = clamped;
            self.layout
                .set_collapsed_block_width(&self.document, &self.view, clamped);
        }
        if persist {
            self.save_prefs();
        }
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
            self.doc_revision = self.doc_revision.wrapping_add(1);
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
            ImportExportError::UnsupportedXlsFormat => e.ie_xls_unsupported.clone(),
            ImportExportError::PasswordProtected => e.ie_password_protected.clone(),
            ImportExportError::Cancelled => e.ie_cancelled.clone(),
            ImportExportError::Excel(s) => fmt1(&e.ie_excel, s),
            ImportExportError::Io(ioe) => fmt1(&e.ie_io, ioe),
        }
    }

    pub fn start_excel_import(&mut self) {
        let filter_name = self.t().excel.filter_name.clone();
        if let Some(path) = self
            .new_file_dialog()
            .add_filter(&filter_name, &["xlsx", "xlsm", "xls", "ods"])
            .pick_file()
        {
            self.session_state.record_dialog_path(&path);
            self.save_session_state();
            self.open_excel_import_path(path);
        }
    }

    pub fn open_excel_import_path(&mut self, path: PathBuf) {
        match inspect_excel_sources(&path) {
            Ok(sources) => {
                self.last_excel_import_path = Some(path.clone());
                let selected_rec = self.active_record_id_for_excel();
                let root_tid = self.document.schema.root_type;
                self.excel_import = Some(ExcelImportWizardState::new(
                    path,
                    sources,
                    root_tid,
                    selected_rec,
                ));
                self.error_banner = None;
            }
            Err(e) => {
                self.error_banner = Some(self.format_ie_error(&e));
            }
        }
    }

    /// Reabre o assistente usando o último arquivo importado em memória e aplica o perfil salvo (`I98`).
    pub fn quick_reimport_last_excel(&mut self) {
        let path = match self.last_excel_import_path.clone().filter(|p| p.exists()) {
            Some(p) => p,
            None => {
                let filter_name = self.t().excel.filter_name.clone();
                match self
                    .new_file_dialog()
                    .add_filter(&filter_name, &["xlsx", "xlsm", "xls", "ods"])
                    .pick_file()
                {
                    Some(p) => {
                        self.session_state.record_dialog_path(&p);
                        self.save_session_state();
                        p
                    }
                    None => return,
                }
            }
        };
        match inspect_excel_sources(&path) {
            Ok(sources) => {
                self.last_excel_import_path = Some(path.clone());
                let selected_rec = self.active_record_id_for_excel();
                let root_tid = self.document.schema.root_type;
                let mut wiz = ExcelImportWizardState::new(path, sources, root_tid, selected_rec);
                if let Some(prof) = self.document.import_profiles.first() {
                    if let Ok(cfg) = import_profile_json(&prof.config_json) {
                        let t = self.t();
                        crate::excel_ui::apply_profile_config_to_wizard(
                            &mut wiz,
                            &self.document,
                            &prof.name,
                            &cfg,
                            &t.schema_defaults.fallback_column_prefix,
                            &t.excel,
                        );
                    }
                } else {
                    self.status_message = self.t().excel.quick_reimport_no_profile.clone();
                }
                self.excel_import = Some(wiz);
                self.error_banner = None;
            }
            Err(e) => {
                self.error_banner = Some(self.format_ie_error(&e));
            }
        }
    }

    /// Importa diretamente tabela copiada da área de transferência (TSV/CSV) como novo documento (`I95`).
    pub fn start_clipboard_import(&mut self) {
        let raw = self
            .clipboard
            .as_mut()
            .and_then(|c| c.get_text().ok())
            .unwrap_or_default();
        if raw.trim().is_empty() {
            self.error_banner = Some(self.t().excel.clipboard_empty.clone());
            return;
        }
        let t = self.t();
        let decimal_comma = self.locale.uses_decimal_comma();
        match import_clipboard_table_new_document(
            &raw,
            &t.schema_defaults.imported_title,
            &t.schema_defaults.root_type_name,
            decimal_comma,
            &t.schema_defaults.fallback_column_prefix,
        ) {
            Ok(rep) => {
                let msg = fmt2(
                    &self.t().excel.imp_summary,
                    rep.rows_imported,
                    rep.cols_imported,
                );
                self.release_current_lock();
                self.document = rep.document;
                self.history.clear();
                self.view = ViewState::new();
                self.current_path = None;
                self.sync_warning = None;
                self.rebuild_view_and_layout();
                self.select_first_cell();
                self.status_message = msg;
                self.error_banner = None;
            }
            Err(e) => self.error_banner = Some(self.format_ie_error(&e)),
        }
    }

    /// Importa blocos (e registros filhos) de outro arquivo `.eda` sob o bloco raiz atual (`I97`).
    pub fn start_eda_blocks_import(&mut self) {
        let filter_name = self.t().app.file_filter_name.clone();
        let Some(path) = self
            .new_file_dialog()
            .add_filter(&filter_name, &[DOCUMENT_EXTENSION])
            .pick_file()
        else {
            return;
        };
        self.session_state.record_dialog_path(&path);
        self.save_session_state();
        match self.store.load(&path) {
            Ok((source_doc, _)) => {
                let type_ids: Vec<TypeId> = source_doc
                    .schema
                    .preorder_types()
                    .into_iter()
                    .map(|(tid, _)| tid)
                    .collect();
                let ops = build_import_blocks_from_eda_plan(&self.document, &source_doc, &type_ids);
                if ops.is_empty() {
                    self.status_message = fmt1(&self.t().excel.eda_blocks_none, path.display());
                    return;
                }
                let block_count = ops
                    .iter()
                    .filter(|op| matches!(op, Operation::Schema(SchemaOp::AddRecordType { .. })))
                    .count();
                let lbl = self.t().excel.imp_eda_blocks.clone();
                self.apply_op(Operation::Batch(ops), &lbl);
                self.status_message = fmt2(
                    &self.t().excel.eda_blocks_imported,
                    block_count,
                    path.display(),
                );
                self.error_banner = None;
            }
            Err(e) => self.error_banner = Some(self.format_store_error(&e)),
        }
    }

    pub fn start_excel_export(&mut self) {
        let filter_name = self.t().excel.filter_name.clone();
        let suggested = format!("{}.xlsx", self.document.title);
        if let Some(mut path) = self
            .new_file_dialog()
            .set_file_name(suggested)
            .add_filter(&filter_name, &["xlsx"])
            .save_file()
        {
            if path.extension().is_none() {
                path.set_extension("xlsx");
            }
            self.session_state.record_dialog_path(&path);
            self.save_session_state();
            self.excel_export = Some(ExcelExportWizardState::new(
                path,
                self.locale,
                &self.document,
            ));
            self.error_banner = None;
        }
    }

    pub(crate) fn active_record_id_for_excel(&self) -> Option<RecordId> {
        match &self.active_target {
            Some(GridTarget::Cell(addr)) => Some(addr.record_id),
            Some(GridTarget::AddChildSlot { parent_id, .. })
            | Some(GridTarget::CollapsedBadge { parent_id, .. }) => Some(*parent_id),
            None => match &self.view.selection {
                Some(Selection::Records(rids)) => rids.first().copied(),
                _ => self
                    .view
                    .selection
                    .as_ref()
                    .and_then(|s| s.primary_cell())
                    .map(|a| a.record_id),
            },
        }
    }

    pub fn clear_merge_highlights(&mut self) {
        self.merge_highlight_cells.clear();
        self.merge_highlight_records.clear();
    }

    #[must_use]
    pub fn backup_folder_path(&self) -> PathBuf {
        if let Some(dir) = &self.prefs.backup_dir {
            let trimmed = dir.trim();
            if !trimmed.is_empty() {
                return PathBuf::from(trimmed);
            }
        }
        if let Some(doc_path) = &self.current_path {
            if let Some(parent) = doc_path.parent() {
                return parent.join("nestor-backups");
            }
        }
        crate::prefs::AppPaths::detect()
            .map(|p| p.state_dir.join("backups"))
            .unwrap_or_else(std::env::temp_dir)
    }

    pub fn create_auto_backup(&self, mandatory: bool) -> Result<Option<PathBuf>, StoreError> {
        if !mandatory && !self.prefs.auto_backup_on_import {
            return Ok(None);
        }
        let dir = self.backup_folder_path();
        std::fs::create_dir_all(&dir)?;
        let stem = self
            .current_path
            .as_ref()
            .and_then(|p| p.file_stem())
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(&self.document.title);
        let safe_stem: String = stem
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let millis = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let bak_path = dir.join(format!("{safe_stem}.backup-{millis}.eda"));
        self.store.save(&bak_path, &self.document, &self.view)?;
        Ok(Some(bak_path))
    }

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
        let trimmed = name.trim().to_string();
        if let Some(existing) = self
            .document
            .import_profiles
            .iter_mut()
            .find(|p| p.name.eq_ignore_ascii_case(&trimmed))
        {
            existing.target_block = target_block.to_string();
            existing.updated_at = now_str;
            existing.format_version = cfg.version;
            existing.config_json = config_json;
        } else {
            self.document
                .import_profiles
                .push(nestor_core::ImportProfileRecord {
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
        self.document.import_history.insert(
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
                CellOverride::Literal(v) => v.to_raw_string(),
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
                self.document.cell_value(addr).to_raw_string()
            }
        } else {
            self.document.cell_value(addr).to_raw_string()
        };
        self.address_bar_dirty = false;
    }

    pub fn apply_op(&mut self, op: Operation, label: &str) {
        match self.history.apply(&mut self.document, op, label) {
            Ok(inv) => {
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
        self.edit_session = None;
        match self.history.redo(&mut self.document) {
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
        self.view_cache.rebuild(&self.document, &self.view);
        self.layout
            .rebuild(&self.document, &self.view, &self.view_cache);
        self.formula_errors_dirty = true;
        self.update_quick_summary();
    }

    pub fn new_document(&mut self) {
        self.flush_background_tasks();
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

    fn finish_open_path(&mut self, path: PathBuf, lock: DocumentLock) {
        self.flush_background_tasks();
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
                self.session_state.record_recent_file(&path);
                self.save_session_state();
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
            self.flush_background_tasks();
            let doc_snap = self.document.clone();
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
                let _ = tx.send(BackgroundSaveResult {
                    path: path_bg,
                    revision,
                    history_pos,
                    result: res,
                });
            });
            self.background_save = Some(BackgroundSaveHandle { rx, join });
        } else {
            self.save_as();
        }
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
                self.document.title = stem.to_string();
            }
            match self.store.save(&path, &self.document, &self.view) {
                Ok(()) => {
                    let rec_err = self.store.clear_recovery(&path).err();
                    if let Some(l) = new_lock {
                        self.release_current_lock();
                        self.doc_lock = Some(l);
                    }
                    self.current_path = Some(path.clone());
                    self.sync_warning = detect_sync_or_network_path(&path);
                    self.history.mark_saved();
                    self.view_dirty = false;
                    self.session_state.record_recent_file(&path);
                    self.save_session_state();
                    self.status_message = fmt1(&self.t().messages.saved_as_path, path.display());
                    if let Some(err) = rec_err {
                        self.error_banner = Some(self.format_store_error(&err));
                    } else {
                        self.error_banner = None;
                    }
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
    pub fn has_background_tasks(&self) -> bool {
        self.background_save.is_some() || self.background_recovery.is_some()
    }

    fn apply_background_save_result(&mut self, res: BackgroundSaveResult) {
        match res.result {
            Ok(rec_err) => {
                if self.doc_revision == res.revision && self.history.position() == res.history_pos {
                    self.history.mark_saved();
                    self.view_dirty = false;
                }
                self.status_message = fmt1(&self.t().messages.saved_path, res.path.display());
                self.error_banner = rec_err.map(|e| self.format_store_error(&e));
            }
            Err(e) => self.error_banner = Some(self.format_store_error(&e)),
        }
    }

    pub fn poll_background_tasks(&mut self) {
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

    pub fn flush_background_tasks(&mut self) {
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
    }

    fn maybe_write_recovery(&mut self) {
        self.poll_background_tasks();
        if self.has_background_tasks() {
            return;
        }
        if let Some(path) = self.current_path.clone() {
            self.last_recovery_ops += 1;
            if self.last_recovery_ops >= 5 {
                self.last_recovery_ops = 0;
                let doc_snap = self.document.clone();
                let view_snap = self.view.clone();
                let (tx, rx) = std::sync::mpsc::channel();
                let join = std::thread::spawn(move || {
                    let res = SqliteStore::new().save_recovery(&path, &doc_snap, &view_snap);
                    let _ = tx.send(res);
                });
                self.background_recovery = Some(BackgroundRecoveryHandle { rx, join });
            }
        }
    }

    pub fn start_cell_edit(
        &mut self,
        addr: CellAddress,
        mode: EditMode,
        initial_text: Option<String>,
    ) {
        let original_raw = match self.document.cell_overrides.get(&addr) {
            Some(CellOverride::Literal(v)) => v.to_raw_string(),
            _ => self.document.cell_value(addr).to_raw_string(),
        };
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
        let is_calc = self
            .document
            .schema
            .find_field(session.address.field_id)
            .is_some_and(|(_, f)| f.is_calculated());
        if is_calc || self.edit_literal_override {
            let lbl = self.t().formulas.op_set_override.clone();
            self.edit_literal_override = false;
            self.apply_op(
                Operation::Data(DataOp::SetCellOverride {
                    address: session.address,
                    override_val: CellOverride::Literal(parsed),
                }),
                &lbl,
            );
            return true;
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

    fn selection_anchor_cell(&self) -> Option<CellAddress> {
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
        if y_f < self.scroll_y {
            self.scroll_y = y_f;
        } else if y_f + (ROW_HEIGHT as f64) > self.scroll_y + vp_h - 10.0 {
            self.scroll_y = (y_f + (ROW_HEIGHT as f64) - vp_h + 24.0).max(0.0);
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
        let mut ops = Vec::new();
        let mut any_cleared_override = false;
        for addr in addrs {
            let is_calc = self
                .document
                .schema
                .find_field(addr.field_id)
                .is_some_and(|(_, f)| f.is_calculated());
            if is_calc {
                if self.document.cell_overrides.contains_key(&addr) {
                    any_cleared_override = true;
                    ops.push(Operation::Data(DataOp::ClearCellOverride { address: addr }));
                }
            } else {
                ops.push(Operation::Data(DataOp::ClearCellValue { address: addr }));
            }
        }
        if ops.is_empty() {
            self.status_message = self.t().formulas.readonly_tooltip.clone();
            return;
        }
        if ops.len() == 1 {
            let lbl = if any_cleared_override {
                self.t().formulas.op_clear_override.clone()
            } else {
                self.t().messages.op_clear_cell.clone()
            };
            self.apply_op(ops.into_iter().next().unwrap(), &lbl);
        } else {
            let lbl = self.t().messages.op_clear_cells.clone();
            self.apply_op(Operation::Batch(ops), &lbl);
        }
    }

    #[must_use]
    pub fn is_cell_selected(&self, addr: CellAddress) -> bool {
        let Some(sel) = &self.view.selection else {
            return false;
        };
        match sel {
            Selection::Cell(a) => *a == addr,
            Selection::Columns(cols) => self
                .document
                .record(addr.record_id)
                .is_some_and(|r| cols.contains(&(r.type_id, addr.field_id))),
            Selection::Records(rids) => {
                if rids.is_empty() {
                    return false;
                }
                let mut cur = Some(addr.record_id);
                let mut guard = 0usize;
                while let Some(rid) = cur {
                    if rids.contains(&rid) {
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
            Selection::VisualRange { anchor, focus } => {
                self.is_cell_in_range(addr, *anchor, *focus)
            }
            Selection::MultiRanges(ranges) => ranges
                .iter()
                .any(|r| self.is_cell_in_range(addr, r.anchor, r.focus)),
        }
    }

    fn is_cell_in_range(&self, addr: CellAddress, anchor: CellAddress, focus: CellAddress) -> bool {
        if addr == focus {
            return true;
        }
        let Some(cb) = self
            .layout
            .cell_bounds(&self.document, &self.view, &self.view_cache, addr)
        else {
            return false;
        };
        let Some(ab) =
            self.layout
                .cell_bounds(&self.document, &self.view, &self.view_cache, anchor)
        else {
            return false;
        };
        let Some(fb) = self
            .layout
            .cell_bounds(&self.document, &self.view, &self.view_cache, focus)
        else {
            return false;
        };
        let rect = ab.range_rect(fb);
        CellBounds::rect_intersects(rect, cb.x, cb.width, cb.y_top, cb.height)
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
        let a_b = self
            .layout
            .cell_bounds(&self.document, &self.view, &self.view_cache, anchor);
        let f_b = self
            .layout
            .cell_bounds(&self.document, &self.view, &self.view_cache, focus);
        if let (Some(a), Some(f)) = (a_b, f_b) {
            let rect = a.range_rect(f);
            let scroll_x = rect.0.max(0.0);
            let scroll_y = rect.2.max(0) as f64;
            let vp_w = (rect.1 - scroll_x + 64.0).max(1.0);
            let vp_h = ((rect.3 - rect.2.max(0)) as f32 + nestor_layout::ROW_HEIGHT as f32 * 2.0)
                .max(nestor_layout::ROW_HEIGHT as f32);
            let plan = self.layout.viewport(
                &self.document,
                &self.view,
                &self.view_cache,
                scroll_x,
                scroll_y,
                vp_w,
                vp_h,
            );
            for c in &plan.cells {
                if CellBounds::rect_intersects(rect, c.x, c.width, c.y_top, c.height)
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
        self.prefs.quick_date_format = Some(df.clone());
        self.save_prefs();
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
                type ColumnBlockGroup = (Vec<(FieldId, ScalarKind, bool)>, Vec<RecordId>);
                let mut groups: Vec<ColumnBlockGroup> = Vec::new();
                let mut total_cols = 0usize;
                for (tid, _) in self.document.schema.preorder_types() {
                    let Some(td) = self.document.schema.type_def(tid) else {
                        continue;
                    };
                    let ordered: Vec<(FieldId, ScalarKind, bool)> = td
                        .scalar_fields()
                        .filter(|f| cols.contains(&(tid, f.id)))
                        .map(|f| {
                            (
                                f.id,
                                f.scalar_kind().unwrap_or(ScalarKind::Text),
                                f.is_calculated(),
                            )
                        })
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
                        fmt1(&self.t().messages.cols_short_count, total_cols),
                    ));
                    return;
                }
                let mut ops = Vec::new();
                let mut skipped_calc = false;
                if m_rows == 1 {
                    for (ordered, vis_recs) in &groups {
                        let col_offset = 0usize;
                        let _ = col_offset;
                        for &rid in vis_recs {
                            let mut c_cursor = 0usize;
                            for (g_ord, _) in &groups {
                                if std::ptr::eq(g_ord, ordered) {
                                    for (idx, &(fid, sk, is_calc)) in ordered.iter().enumerate() {
                                        if let Some(raw) = matrix[0].get(c_cursor + idx) {
                                            if is_calc {
                                                skipped_calc = true;
                                                continue;
                                            }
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
                                for (idx, &(fid, sk, is_calc)) in ordered.iter().enumerate() {
                                    if let Some(raw) = row_vals.get(c_cursor + idx) {
                                        if is_calc {
                                            skipped_calc = true;
                                            continue;
                                        }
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
                if skipped_calc {
                    self.status_message = self.t().formulas.paste_skipped_readonly.clone();
                }
            }
            Selection::Records(rids) => {
                if rids.is_empty() {
                    return;
                }
                if matrix.len() == 1 && rids.len() > 1 {
                    let mut ops = Vec::new();
                    let mut skipped_calc = false;
                    for rid in rids {
                        if let Some(rec) = self.document.record(rid) {
                            if let Some(td) = self.document.schema.type_def(rec.type_id) {
                                for (c_off, f) in td.scalar_fields().enumerate() {
                                    if let Some(raw) = matrix[0].get(c_off) {
                                        if f.is_calculated() {
                                            skipped_calc = true;
                                            continue;
                                        }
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
                    if skipped_calc {
                        self.status_message = self.t().formulas.paste_skipped_readonly.clone();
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
                let rect = (
                    a.x.min(f.x),
                    (a.x + a.width).max(f.x + f.width),
                    a.y_top.min(f.y_top),
                    (a.y_top + a.height).max(f.y_top + f.height),
                );
                for c in &plan.cells {
                    if CellBounds::rect_intersects(rect, c.x, c.width, c.y_top, c.height) {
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
        let mut skipped_calc = false;
        if all_match_shape {
            for g in &grids {
                for (r_idx, row_addrs) in g.iter().enumerate() {
                    for (c_idx, &addr) in row_addrs.iter().enumerate() {
                        if let Some(raw) = matrix[r_idx].get(c_idx) {
                            let field_info = self.document.schema.find_field(addr.field_id);
                            if field_info.is_some_and(|(_, f)| f.is_calculated()) {
                                skipped_calc = true;
                                continue;
                            }
                            let sk = field_info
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
                            let field_info = self.document.schema.find_field(addr.field_id);
                            if field_info.is_some_and(|(_, f)| f.is_calculated()) {
                                skipped_calc = true;
                                continue;
                            }
                            let sk = field_info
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
        if skipped_calc {
            self.status_message = self.t().formulas.paste_skipped_readonly.clone();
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
        let rect = (
            a.x.min(f.x),
            (a.x + a.width).max(f.x + f.width),
            a.y_top.min(f.y_top),
            (a.y_top + a.height).max(f.y_top + f.height),
        );
        plan.cells
            .iter()
            .filter(|c| CellBounds::rect_intersects(rect, c.x, c.width, c.y_top, c.height))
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
        let is_en = !self.locale.uses_decimal_comma();
        for addr in addrs {
            let ev = self
                .view_cache
                .eval_cell_locale(&self.document, addr, is_en);
            let is_err = ev.as_error().is_some();
            let v = ev.to_core_value_for_locale(self.locale);
            if v.is_null() {
                continue;
            }
            count += 1;
            if is_err {
                continue;
            }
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
            || self.fx_browser.is_some()
            || self.formula_help.is_some()
            || self.dialog.is_some()
            || self.show_about
            || self.excel_import.is_some()
            || self.excel_export.is_some()
            || self.show_import_history
    }

    pub fn close_all_popovers(&mut self) {
        self.filter_popover = None;
        self.agg_popover = None;
        self.context_menu = None;
        self.ribbon_popover = None;
        self.col_config_popover = None;
        self.custom_format_popover = None;
        self.cell_list_dropdown = None;
        self.fx_browser = None;
        self.formula_help = None;
    }

    pub fn start_json_import(&mut self) {
        if let Some(path) = self
            .new_file_dialog()
            .add_filter("JSON", &["json"])
            .pick_file()
        {
            self.session_state.record_dialog_path(&path);
            self.save_session_state();
            self.open_json_import_path(path);
        }
    }

    pub fn open_json_import_path(&mut self, path: PathBuf) {
        let root_name = self.t().schema_defaults.root_type_name.clone();
        match std::fs::read(&path) {
            Ok(bytes) => {
                match inspect_json_with_locale(&bytes, MAX_IMPORT_BYTES, &root_name, self.locale) {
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
                locale: Some(self.locale),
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
        if let Some(mut path) = self
            .new_file_dialog()
            .set_file_name(format!("{}.json", self.document.title))
            .add_filter("JSON", &["json"])
            .save_file()
        {
            if path.extension().is_none() {
                path.set_extension("json");
            }
            self.session_state.record_dialog_path(&path);
            self.save_session_state();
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
        if let Some(path) = self
            .new_file_dialog()
            .add_filter("CSV / TSV", &["csv", "tsv", "txt"])
            .pick_file()
        {
            self.session_state.record_dialog_path(&path);
            self.save_session_state();
            self.open_csv_import_path(path);
        }
    }

    pub fn open_csv_import_path(&mut self, path: PathBuf) {
        match std::fs::read(&path) {
            Ok(bytes) => {
                let (decoded, _) = decode_text_bytes_auto(&bytes);
                let forced_sep = path
                    .extension()
                    .and_then(|s| s.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("tsv"))
                    .then_some('\t');
                match inspect_csv(decoded.as_bytes(), MAX_IMPORT_BYTES, forced_sep) {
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
                }
            }
            Err(e) => self.error_banner = Some(e.to_string()),
        }
    }

    pub fn confirm_csv_import(&mut self, path: PathBuf, bytes: Vec<u8>, delimiter: char) {
        let t = self.t();
        let title = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("csv")
            .to_string();
        let decimal_comma = self.locale.uses_decimal_comma() || delimiter == ';';
        match import_delimited_with_options(
            &bytes,
            &title,
            &t.schema_defaults.root_type_name,
            Some(delimiter),
            decimal_comma,
            &t.schema_defaults.fallback_column_prefix,
        ) {
            Ok(rep) => {
                let count = rep.rows_imported;
                self.release_current_lock();
                self.document = rep.document;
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
                if let Some(mut path) = self
                    .new_file_dialog()
                    .set_file_name(format!("{}.csv", self.document.title))
                    .add_filter("CSV", &["csv"])
                    .save_file()
                {
                    if path.extension().is_none() {
                        path.set_extension("csv");
                    }
                    self.session_state.record_dialog_path(&path);
                    self.save_session_state();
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
            let val = self.view_cache.eval_cell_as_value(&self.document, addr);
            let txt = format_value_with_locale(&val, &resolved, self.number_locale());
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
    pub fn related_highlight(&self, selected_cells: &HashSet<CellAddress>) -> RelatedHighlight {
        match &self.view.selection {
            None | Some(Selection::Columns(_)) => RelatedHighlight::default(),
            Some(Selection::Cell(addr)) => {
                RelatedHighlight::from_seeds(&self.document, std::iter::once(addr.record_id))
            }
            Some(Selection::Records(rids)) => {
                RelatedHighlight::from_seeds(&self.document, rids.iter().copied())
            }
            Some(Selection::VisualRange { .. } | Selection::MultiRanges(_)) => {
                RelatedHighlight::from_seeds(
                    &self.document,
                    selected_cells.iter().map(|a| a.record_id),
                )
            }
        }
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
        if self.has_broken_formula_refs() {
            self.status_message = self.t().formulas.warn_broken_refs.clone();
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
        if self.has_broken_formula_refs() {
            self.status_message = self.t().formulas.warn_broken_refs.clone();
        }
        self.focused_header = None;
    }

    #[must_use]
    pub fn formula_locale(&self) -> FormulaLocale {
        FormulaLocale::from_i18n(self.locale)
    }

    #[must_use]
    pub fn is_cell_overridden(&self, addr: CellAddress) -> bool {
        self.document.cell_overrides.contains_key(&addr)
    }

    #[must_use]
    fn has_broken_formula_refs(&self) -> bool {
        let loc = self.formula_locale();
        for (tid, td) in &self.document.schema.types {
            for f in &td.fields {
                if let Some(canon) = &f.formula {
                    if canonical_to_display(canon, *tid, &self.document.schema, loc)
                        .contains("#REF!")
                    {
                        return true;
                    }
                }
            }
        }
        for (addr, ov) in &self.document.cell_overrides {
            if let CellOverride::Formula(canon) = ov {
                if let Some(rec) = self.document.record(addr.record_id) {
                    if canonical_to_display(canon, rec.type_id, &self.document.schema, loc)
                        .contains("#REF!")
                    {
                        return true;
                    }
                }
            }
        }
        false
    }

    pub fn start_formula_edit(&mut self, target: FormulaTarget, initial_buffer: Option<String>) {
        self.edit_session = None;
        self.edit_literal_override = false;
        self.pending_formula_removal = None;
        let loc = self.formula_locale();

        let (field_id, default_whole_col, display_formula) = match target {
            FormulaTarget::Column { type_id, field_id } => {
                let existing = self
                    .document
                    .schema
                    .find_field(field_id)
                    .and_then(|(_, f)| f.formula.as_ref())
                    .map(|canon| canonical_to_display(canon, type_id, &self.document.schema, loc))
                    .unwrap_or_else(|| "=".to_string());
                (field_id, true, existing)
            }
            FormulaTarget::Cell { address, type_id } => {
                let is_col_calc = self
                    .document
                    .schema
                    .find_field(address.field_id)
                    .is_some_and(|(_, f)| f.is_calculated());
                let default_whole = if self.document.cell_overrides.contains_key(&address) {
                    false
                } else if is_col_calc {
                    true
                } else {
                    !self.document.column_has_any_data(address.field_id)
                };
                let existing = match self.document.cell_overrides.get(&address) {
                    Some(CellOverride::Formula(canon)) => {
                        canonical_to_display(canon, type_id, &self.document.schema, loc)
                    }
                    Some(CellOverride::Literal(v)) => format!("={}", v.to_raw_string()),
                    None => self
                        .document
                        .schema
                        .find_field(address.field_id)
                        .and_then(|(_, f)| f.formula.as_ref())
                        .map(|canon| {
                            canonical_to_display(canon, type_id, &self.document.schema, loc)
                        })
                        .unwrap_or_else(|| "=".to_string()),
                };
                (address.field_id, default_whole, existing)
            }
        };

        let buffer = initial_buffer.unwrap_or(display_formula);
        let cursor_byte = buffer.len();
        let show_keep_overrides_option = self
            .document
            .schema
            .find_field(field_id)
            .is_some_and(|(_, f)| !f.is_calculated())
            && self.document.column_has_any_data(field_id);

        self.formula_edit = Some(FormulaEditSession {
            target,
            buffer,
            cursor_byte,
            apply_whole_column: default_whole_col,
            keep_existing_as_overrides: true,
            show_keep_overrides_option,
            error: None,
            request_focus: true,
            set_cursor_to: Some(cursor_byte),
            selected_completion: 0,
            completion_dismissed: false,
            active_refs: Vec::new(),
        });
        self.revalidate_formula_edit();
    }

    pub fn revalidate_formula_edit(&mut self) {
        let loc = self.formula_locale();
        let Some(mut session) = self.formula_edit.take() else {
            return;
        };
        let ctx_type = session.target.context_type();
        let field_id = match session.target {
            FormulaTarget::Column { field_id, .. } => Some(field_id),
            FormulaTarget::Cell { address, .. } => {
                session.apply_whole_column.then_some(address.field_id)
            }
        };
        session.active_refs =
            extract_formula_references(&session.buffer, ctx_type, &self.document.schema, loc);
        let dag = DependencyGraph::from_schema(&self.document.schema);
        session.error = compile_user_formula(
            &session.buffer,
            ctx_type,
            field_id,
            &self.document.schema,
            &dag,
            loc,
        )
        .err();
        self.formula_edit = Some(session);
    }

    pub fn commit_formula_edit(&mut self) -> bool {
        self.revalidate_formula_edit();
        let Some(mut session) = self.formula_edit.take() else {
            return true;
        };
        let trimmed = session.buffer.trim();
        if trimmed.is_empty() || trimmed == "=" {
            if let FormulaTarget::Cell { address, .. } = session.target {
                self.sync_address_bar_from_cell(address);
            }
            return true;
        }
        if session.error.is_some() {
            session.request_focus = true;
            self.formula_edit = Some(session);
            return false;
        }

        let loc = self.formula_locale();
        let ctx_type = session.target.context_type();
        let (type_id, field_id) = match session.target {
            FormulaTarget::Column { type_id, field_id } => (type_id, field_id),
            FormulaTarget::Cell { address, type_id } => (type_id, address.field_id),
        };
        let target_field = session.apply_whole_column.then_some(field_id);
        let dag = DependencyGraph::from_schema(&self.document.schema);
        let compiled = match compile_user_formula(
            &session.buffer,
            ctx_type,
            target_field,
            &self.document.schema,
            &dag,
            loc,
        ) {
            Ok(c) => c,
            Err(err) => {
                session.error = Some(err);
                session.request_focus = true;
                self.formula_edit = Some(session);
                return false;
            }
        };

        if session.apply_whole_column {
            let preserve = session.show_keep_overrides_option && session.keep_existing_as_overrides;
            let (current_kind, current_fmt_is_default) = self
                .document
                .schema
                .find_field(field_id)
                .map(|(_, f)| (f.scalar_kind(), f.format == Format::default()))
                .unwrap_or((None, false));
            let (inferred_kind, inferred_fmt) =
                infer_formula_kind_and_format(&compiled.expr, ctx_type, &self.document.schema);
            let mut ops = Vec::new();
            ops.push(Operation::Schema(SchemaOp::SetFieldFormula {
                type_id,
                field_id,
                formula: Some(compiled.canonical),
                preserve_existing_as_overrides: preserve,
                frozen_values: Vec::new(),
            }));
            if current_kind != Some(inferred_kind) {
                ops.push(Operation::Schema(SchemaOp::ChangeFieldKind {
                    type_id,
                    field_id,
                    new_kind: FieldKind::Scalar(inferred_kind),
                    default_year: NaiveDate::current_system_year(),
                }));
            }
            if current_fmt_is_default {
                if let Some(fmt) = inferred_fmt {
                    ops.push(Operation::Format(FormatOp::SetColumnFormat {
                        type_id,
                        field_id,
                        format: fmt,
                    }));
                }
            }
            let lbl = self.t().formulas.op_set_formula.clone();
            if ops.len() == 1 {
                self.apply_op(ops.into_iter().next().unwrap(), &lbl);
            } else {
                self.apply_op(Operation::Batch(ops), &lbl);
            }
        } else if let FormulaTarget::Cell { address, .. } = session.target {
            let lbl = self.t().formulas.op_set_override.clone();
            self.apply_op(
                Operation::Data(DataOp::SetCellOverride {
                    address,
                    override_val: CellOverride::Formula(compiled.canonical),
                }),
                &lbl,
            );
        }

        if let Some(GridTarget::Cell(addr)) = self.active_target {
            self.sync_address_bar_from_cell(addr);
        }
        true
    }

    pub fn cancel_formula_edit(&mut self) {
        self.formula_edit = None;
        if let Some(GridTarget::Cell(addr)) = self.active_target {
            self.sync_address_bar_from_cell(addr);
        }
    }

    pub fn insert_formula_header_reference(
        &mut self,
        clicked_type: TypeId,
        clicked_field: FieldId,
    ) {
        let loc = self.formula_locale();
        let Some(mut session) = self.formula_edit.take() else {
            return;
        };
        let comp = completion_context(
            &session.buffer,
            session.cursor_byte,
            session.target.context_type(),
            &self.document.schema,
            loc,
        );
        let inside_scope_wrapper = comp.active_func.is_some_and(|(m, arg_idx)| {
            arg_idx == 0 && matches!(m.id, FuncId::All | FuncId::SameParent)
        });
        let ref_str_opt = if inside_scope_wrapper {
            self.document
                .schema
                .type_def(clicked_type)
                .and_then(|td| td.field(clicked_field))
                .filter(|f| f.is_scalar())
                .map(|f| {
                    if clicked_type == session.target.context_type() {
                        format!("[{}]", f.name)
                    } else {
                        let blk = minimal_unique_block_display(clicked_type, &self.document.schema);
                        format!("{blk}[{}]", f.name)
                    }
                })
        } else {
            format_click_reference(
                session.target.context_type(),
                clicked_type,
                clicked_field,
                &self.document.schema,
                loc,
            )
        };
        let Some(ref_str) = ref_str_opt else {
            self.formula_edit = Some(session);
            return;
        };

        let cpos = clamp_byte_to_char_boundary(&session.buffer, session.cursor_byte);
        let mut updated = String::with_capacity(session.buffer.len() + ref_str.len());
        updated.push_str(&session.buffer[..cpos]);
        updated.push_str(&ref_str);
        updated.push_str(&session.buffer[cpos..]);
        let next_pos = cpos + ref_str.len();

        session.buffer = updated;
        session.cursor_byte = next_pos;
        session.set_cursor_to = Some(next_pos);
        session.request_focus = true;
        session.completion_dismissed = false;
        self.formula_edit = Some(session);
        self.revalidate_formula_edit();
    }

    pub fn insert_function_into_formula(&mut self, meta: &'static FuncMeta) {
        let call_prefix = format!("{}(", meta.name_for_locale(self.locale));
        if let Some(mut session) = self.formula_edit.take() {
            let cpos = clamp_byte_to_char_boundary(&session.buffer, session.cursor_byte);
            let mut updated = String::with_capacity(session.buffer.len() + call_prefix.len());
            updated.push_str(&session.buffer[..cpos]);
            updated.push_str(&call_prefix);
            updated.push_str(&session.buffer[cpos..]);
            let next_pos = cpos + call_prefix.len();
            session.buffer = updated;
            session.cursor_byte = next_pos;
            session.set_cursor_to = Some(next_pos);
            session.request_focus = true;
            session.completion_dismissed = false;
            self.formula_edit = Some(session);
            self.revalidate_formula_edit();
            return;
        }
        if let Some(FocusedHeaderTarget::Column(type_id, field_id)) = self.focused_header {
            self.start_formula_edit(
                FormulaTarget::Column { type_id, field_id },
                Some(format!("={call_prefix}")),
            );
            return;
        }
        if let Some(GridTarget::Cell(addr)) = self.active_target {
            if let Some(rec) = self.document.record(addr.record_id) {
                self.start_formula_edit(
                    FormulaTarget::Cell {
                        address: addr,
                        type_id: rec.type_id,
                    },
                    Some(format!("={call_prefix}")),
                );
            }
        }
    }

    pub fn request_remove_column_formula(&mut self, type_id: TypeId, field_id: FieldId) {
        let field_name = self
            .document
            .schema
            .find_field(field_id)
            .map(|(_, f)| f.name.clone())
            .unwrap_or_default();
        self.pending_formula_removal = Some(PendingFormulaRemoval {
            type_id,
            field_id,
            field_name,
        });
    }

    pub fn remove_column_formula(
        &mut self,
        type_id: TypeId,
        field_id: FieldId,
        freeze_values: bool,
    ) {
        let is_en = !self.locale.uses_decimal_comma();
        let frozen_values = if freeze_values {
            self.document
                .iter_records()
                .filter(|r| r.type_id == type_id)
                .map(|r| {
                    let addr = CellAddress::new(r.id, field_id);
                    let v = self
                        .view_cache
                        .eval_cell_locale(&self.document, addr, is_en)
                        .to_core_value_for_locale(self.locale);
                    (r.id, v)
                })
                .filter(|(_, v)| !v.is_null())
                .collect()
        } else {
            Vec::new()
        };

        let mut ops = Vec::new();
        let override_addrs: Vec<CellAddress> = self
            .document
            .cell_overrides
            .keys()
            .filter(|a| a.field_id == field_id)
            .copied()
            .collect();
        for addr in override_addrs {
            ops.push(Operation::Data(DataOp::ClearCellOverride { address: addr }));
        }
        ops.push(Operation::Schema(SchemaOp::SetFieldFormula {
            type_id,
            field_id,
            formula: None,
            preserve_existing_as_overrides: false,
            frozen_values,
        }));
        let lbl = self.t().formulas.op_remove_formula.clone();
        if ops.len() == 1 {
            self.apply_op(ops.into_iter().next().unwrap(), &lbl);
        } else {
            self.apply_op(Operation::Batch(ops), &lbl);
        }
        self.pending_formula_removal = None;
    }

    pub fn duplicate_column(&mut self, type_id: TypeId, field_id: FieldId) {
        let Some((src_field, insert_idx)) = self.document.schema.type_def(type_id).and_then(|td| {
            td.fields
                .iter()
                .position(|f| f.id == field_id)
                .map(|idx| (td.fields[idx].clone(), idx + 1))
        }) else {
            return;
        };
        let copy_word = &self.t().formulas.copy_suffix;
        let mut new_name = format!("{} ({})", src_field.name, copy_word);
        let mut suffix_n = 2usize;
        while self
            .document
            .schema
            .has_duplicate_field_name(type_id, &new_name, None)
        {
            new_name = format!("{} ({} {})", src_field.name, copy_word, suffix_n);
            suffix_n += 1;
        }

        let new_field_id = FieldId::new();
        let new_formula = src_field.formula.as_ref().map(|canon| {
            remap_formula_field_id(
                canon,
                type_id,
                field_id,
                new_field_id,
                &self.document.schema,
            )
        });
        let new_field = FieldDef {
            id: new_field_id,
            name: new_name,
            kind: src_field.kind.clone(),
            width: src_field.width,
            format: src_field.format.clone(),
            list_options: src_field.list_options.clone(),
            formula: new_formula,
            unique_policy: nestor_core::UniquePolicy::None,
            unique_scope: nestor_core::UniqueScope::Block,
        };
        let lbl = self.t().formulas.op_duplicate_col.clone();
        self.apply_op(
            Operation::Schema(SchemaOp::DuplicateField {
                type_id,
                source_field_id: field_id,
                new_field,
                index: insert_idx,
            }),
            &lbl,
        );
        self.focused_header = Some(FocusedHeaderTarget::Column(type_id, new_field_id));
        self.view.selection = Some(Selection::Columns(vec![(type_id, new_field_id)]));
    }

    pub fn formula_error_cells(&mut self) -> &[CellAddress] {
        if self.formula_errors_dirty {
            self.cached_formula_errors = self
                .view_cache
                .collect_formula_error_cells(&self.document, 5_000);
            self.formula_errors_dirty = false;
        }
        &self.cached_formula_errors
    }

    pub fn jump_to_next_formula_error(&mut self) {
        let errs = self.formula_error_cells().to_vec();
        if errs.is_empty() {
            return;
        }
        let idx = self.last_error_jump_idx % errs.len();
        self.last_error_jump_idx = self.last_error_jump_idx.wrapping_add(1);
        let addr = errs[idx];
        self.active_target = Some(GridTarget::Cell(addr));
        self.view.selection = Some(Selection::Cell(addr));
        self.sync_address_bar_from_cell(addr);
        self.update_quick_summary();
        if let Some(cell) =
            self.layout
                .cell_bounds(&self.document, &self.view, &self.view_cache, addr)
        {
            self.ensure_visible(cell.x, cell.y_top);
        }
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
        self.doc_revision = self.doc_revision.wrapping_add(1);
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

    pub fn set_field_uniqueness(
        &mut self,
        type_id: TypeId,
        field_id: FieldId,
        unique_policy: nestor_core::UniquePolicy,
        unique_scope: nestor_core::UniqueScope,
    ) {
        let lbl = self.t().messages.op_field_uniqueness.clone();
        self.apply_op(
            Operation::Schema(SchemaOp::SetFieldUniqueness {
                type_id,
                field_id,
                unique_policy,
                unique_scope,
            }),
            &lbl,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nestor_core::synthetic::build_demo_document;

    #[test]
    fn related_highlight_tracks_ancestors_and_descendants_without_siblings() {
        let (doc, ids) = build_demo_document();
        let p501 = doc.root_records[0];
        let p502 = doc.root_records[1];

        let p501_items = doc.record(p501).unwrap().children(ids.ped_itens);
        let teclado = p501_items[0];
        let mouse = p501_items[1];
        let teclado_lotes = doc.record(teclado).unwrap().children(ids.item_lotes);
        let l101 = teclado_lotes[0];
        let l102 = teclado_lotes[1];
        let mouse_lote = doc.record(mouse).unwrap().children(ids.item_lotes)[0];
        let pix_pag = doc.record(p501).unwrap().children(ids.ped_pags)[0];
        let p502_item = doc.record(p502).unwrap().children(ids.ped_itens)[0];

        // Mid-level item selected ("Teclado Mecânico"): self, parent 501, child lots L-101 & L-102.
        let hl_mid = RelatedHighlight::from_seeds(&doc, [teclado]);
        assert!(!hl_mid.seeds.is_empty());
        assert!(hl_mid.contains(&doc, teclado));
        assert!(hl_mid.contains(&doc, p501));
        assert!(hl_mid.contains(&doc, l101));
        assert!(hl_mid.contains(&doc, l102));
        assert!(!hl_mid.contains(&doc, mouse));
        assert!(!hl_mid.contains(&doc, mouse_lote));
        assert!(!hl_mid.contains(&doc, pix_pag));
        assert!(!hl_mid.contains(&doc, p502));
        assert!(!hl_mid.contains(&doc, p502_item));

        // Leaf lot selected: self, parent item, grandparent order; excludes sibling lot & sibling item.
        let hl_leaf = RelatedHighlight::from_seeds(&doc, [l101]);
        assert!(hl_leaf.contains(&doc, l101));
        assert!(hl_leaf.contains(&doc, teclado));
        assert!(hl_leaf.contains(&doc, p501));
        assert!(!hl_leaf.contains(&doc, l102));
        assert!(!hl_leaf.contains(&doc, mouse));
        assert!(!hl_leaf.contains(&doc, pix_pag));
        assert!(!hl_leaf.contains(&doc, p502));

        // Root order selected: self and all descendants; excludes other orders.
        let hl_root = RelatedHighlight::from_seeds(&doc, [p501]);
        assert!(hl_root.contains(&doc, p501));
        assert!(hl_root.contains(&doc, teclado));
        assert!(hl_root.contains(&doc, mouse));
        assert!(hl_root.contains(&doc, l101));
        assert!(hl_root.contains(&doc, mouse_lote));
        assert!(hl_root.contains(&doc, pix_pag));
        assert!(!hl_root.contains(&doc, p502));
        assert!(!hl_root.contains(&doc, p502_item));

        // Multi-cell selection across records/bands: union of related lineages.
        let hl_multi = RelatedHighlight::from_seeds(&doc, [l101, p502_item]);
        assert!(hl_multi.contains(&doc, l101));
        assert!(hl_multi.contains(&doc, teclado));
        assert!(hl_multi.contains(&doc, p501));
        assert!(hl_multi.contains(&doc, p502));
        assert!(hl_multi.contains(&doc, p502_item));
        assert!(!hl_multi.contains(&doc, mouse));
        assert!(!hl_multi.contains(&doc, l102));

        // Empty seeds (cleared selection): highlights nothing.
        let hl_empty = RelatedHighlight::from_seeds(&doc, std::iter::empty());
        assert!(hl_empty.seeds.is_empty());
        assert!(!hl_empty.contains(&doc, p501));
        assert!(!hl_empty.contains(&doc, teclado));
        assert!(!hl_empty.contains(&doc, l101));
    }

    #[test]
    fn formula_edit_scope_kind_inference_duplicate_freeze_and_undo() {
        let mut app = EditorApp::new_with_prefs(
            Locale::PtBr,
            UserPrefs::default(),
            AppSessionState::default(),
            None,
        );
        let (demo_doc, _) = build_demo_document();
        app.document = demo_doc;
        app.rebuild_view_and_layout();
        let items_tid = app
            .document
            .schema
            .types
            .iter()
            .find_map(|(tid, td)| (td.name == "Itens").then_some(*tid))
            .expect("demo schema has Itens");
        let qtde_fid = app
            .document
            .schema
            .type_def(items_tid)
            .unwrap()
            .fields
            .iter()
            .find(|f| f.name == "Qtde")
            .expect("Qtde field")
            .id;
        let first_item_rid = app
            .document
            .iter_records()
            .find(|r| r.type_id == items_tid)
            .expect("item record")
            .id;

        // Populated non-calculated column defaults to "Só esta célula" (F20).
        app.start_formula_edit(
            FormulaTarget::Cell {
                address: CellAddress::new(first_item_rid, qtde_fid),
                type_id: items_tid,
            },
            None,
        );
        assert!(!app.formula_edit.as_ref().unwrap().apply_whole_column);
        app.cancel_formula_edit();

        // Add empty Text column and start formula edit on cell -> defaults to whole column (F20).
        let calc_field = FieldDef::scalar("SubtotalCalc", ScalarKind::Text);
        let calc_fid = calc_field.id;
        let idx = app
            .document
            .schema
            .type_def(items_tid)
            .unwrap()
            .fields
            .len();
        app.apply_op(
            Operation::Schema(SchemaOp::AddField {
                type_id: items_tid,
                field: calc_field,
                index: idx,
            }),
            "Add test calc column",
        );

        app.start_formula_edit(
            FormulaTarget::Cell {
                address: CellAddress::new(first_item_rid, calc_fid),
                type_id: items_tid,
            },
            None,
        );
        assert!(app.formula_edit.as_ref().unwrap().apply_whole_column);
        if let Some(s) = app.formula_edit.as_mut() {
            s.buffer = "=[Qtde] * [Unitário]".to_string();
        }
        assert!(app.commit_formula_edit());

        let updated_field = app.document.schema.find_field(calc_fid).unwrap().1;
        assert!(updated_field.is_calculated());
        assert_eq!(updated_field.scalar_kind(), Some(ScalarKind::Number));
        assert!(matches!(
            updated_field.format.number_format,
            Some(NumberFormat::Currency { .. })
        ));

        let computed = app
            .view_cache
            .eval_cell_as_value(&app.document, CellAddress::new(first_item_rid, calc_fid));
        assert!(matches!(computed, Value::Number(_)));

        // Duplicate calculated column keeps formula.
        app.duplicate_column(items_tid, calc_fid);
        let dup_fid = match app.focused_header {
            Some(FocusedHeaderTarget::Column(_, fid)) => fid,
            other => panic!("expected focused duplicated column, got {other:?}"),
        };
        assert!(app
            .document
            .schema
            .find_field(dup_fid)
            .unwrap()
            .1
            .is_calculated());

        // Freeze calculated values on original column, then undo back to calculated.
        app.remove_column_formula(items_tid, calc_fid, true);
        assert!(!app
            .document
            .schema
            .find_field(calc_fid)
            .unwrap()
            .1
            .is_calculated());
        assert_eq!(
            app.document
                .cell_value(CellAddress::new(first_item_rid, calc_fid)),
            &computed
        );

        app.undo();
        assert!(app
            .document
            .schema
            .find_field(calc_fid)
            .unwrap()
            .1
            .is_calculated());
    }

    #[test]
    fn cli_native_decorations_override_does_not_overwrite_saved_pref() {
        let mut prefs = UserPrefs::default();
        assert!(!prefs.native_decorations);
        prefs.quick_text_color = ColorRgba::new(11, 22, 33, 255);
        prefs.quick_fill_color = ColorRgba::new(200, 210, 220, 255);
        prefs.quick_date_format = Some(DateFormat::Iso);

        let mut app =
            EditorApp::new_with_prefs(Locale::PtBr, prefs, AppSessionState::default(), Some(true));
        assert!(app.native_decorations);
        assert!(app.native_decorations_cli_override);
        assert_eq!(app.last_text_color, ColorRgba::new(11, 22, 33, 255));
        assert_eq!(app.last_fill_color, ColorRgba::new(200, 210, 220, 255));
        assert_eq!(app.last_date_format, DateFormat::Iso);

        // Changing unrelated setting preserves saved prefs.native_decorations == false.
        app.ui_zoom = 1.1;
        app.prefs.set_theme_mode(ThemeMode::Dark);
        app.save_prefs();
        assert!(!app.prefs.native_decorations);
    }

    #[test]
    fn mandatory_backup_returns_error_when_backup_dir_unwritable() {
        let dir = std::env::temp_dir().join(format!("nestor_c07_bak_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file_as_dir = dir.join("not_a_dir");
        std::fs::write(&file_as_dir, b"blocking").unwrap();

        let prefs = UserPrefs {
            backup_dir: Some(file_as_dir.to_string_lossy().into_owned()),
            ..Default::default()
        };
        let app = EditorApp::new_with_prefs(Locale::PtBr, prefs, AppSessionState::default(), None);
        let err = app
            .create_auto_backup(true)
            .expect_err("mandatory backup failure must return Err, not None");
        assert!(!app.format_store_error(&err).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn wizard_and_history_block_grid_shortcuts_via_has_open_overlay_i08() {
        let mut app = EditorApp::new_with_prefs(
            Locale::PtBr,
            UserPrefs::default(),
            AppSessionState::default(),
            None,
        );
        let (demo_doc, ids) = build_demo_document();
        app.document = demo_doc;
        app.rebuild_view_and_layout();
        app.select_first_cell();
        let initial_target = app.active_target.clone();
        let r0 = app.document.root_records[0];
        let before_val = app
            .document
            .record(r0)
            .unwrap()
            .get_scalar(ids.ped_cliente)
            .clone();
        assert!(!before_val.is_null());

        // Simula uma edição anterior na pilha de undo
        app.apply_op(
            Operation::Data(DataOp::SetCellValue {
                address: CellAddress::new(r0, ids.ped_cliente),
                value: Value::Text("EditadoAntes".into()),
            }),
            "Edit",
        );
        assert!(app.history.can_undo());

        // Abre o assistente de importação Excel -> has_open_overlay precisa ser true
        app.excel_import = Some(crate::excel_ui::ExcelImportWizardState::new(
            PathBuf::from("dummy.xlsx"),
            Vec::new(),
            ids.root_type,
            None,
        ));
        assert!(app.has_open_overlay());

        // Dispara Delete, Ctrl+Z e ArrowDown em quadro headless sobre draw_grid
        let ctx = egui::Context::default();
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::pos2(0.0, 0.0),
                egui::vec2(1000.0, 600.0),
            )),
            events: vec![
                egui::Event::Key {
                    key: egui::Key::Delete,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                },
                egui::Event::Key {
                    key: egui::Key::Z,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::CTRL,
                },
                egui::Event::Key {
                    key: egui::Key::ArrowDown,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            ..Default::default()
        };
        let pal = app.palette(&ctx);
        let _ = ctx.run(raw, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                crate::grid_widget::draw_grid(ui, &mut app, &pal);
            });
        });

        assert_eq!(
            app.document.record(r0).unwrap().get_scalar(ids.ped_cliente),
            &Value::Text("EditadoAntes".into()),
            "Delete/Ctrl+Z não devem alterar a grade quando assistente estiver aberto"
        );
        assert_eq!(
            app.active_target, initial_target,
            "ArrowDown não deve mover a seleção da grade quando assistente estiver aberto"
        );

        app.excel_import = None;
        app.show_import_history = true;
        assert!(app.has_open_overlay());
    }

    #[test]
    fn formula_error_summary_caches_until_invalidation_d02() {
        let mut app = EditorApp::new_with_prefs(
            Locale::PtBr,
            UserPrefs::default(),
            AppSessionState::default(),
            None,
        );
        let (mut doc, ids) = build_demo_document();
        let mut div_f = FieldDef::scalar("Razao", ScalarKind::Number);
        let div_fid = div_f.id;
        div_f.formula = Some(format!("=10 / @F({})", ids.ped_num.0));
        doc.schema
            .type_def_mut(ids.root_type)
            .unwrap()
            .fields
            .push(div_f);
        app.document = doc;
        app.rebuild_view_and_layout();

        assert!(app.formula_error_cells().is_empty());
        assert!(!app.formula_errors_dirty);

        // Criar divisão por zero marca dirty e atualiza cache na próxima leitura
        let r0 = app.document.root_records[0];
        app.apply_op(
            Operation::Data(DataOp::SetCellValue {
                address: CellAddress::new(r0, ids.ped_num),
                value: Value::Number(nestor_core::Decimal::ZERO),
            }),
            "DivZero",
        );
        assert!(app.formula_errors_dirty);
        assert_eq!(app.formula_error_cells(), &[CellAddress::new(r0, div_fid)]);
        assert!(!app.formula_errors_dirty);

        // Undo limpa o erro e marca dirty novamente
        app.undo();
        assert!(app.formula_errors_dirty);
        assert!(app.formula_error_cells().is_empty());
        assert!(!app.formula_errors_dirty);
    }

    #[test]
    fn visible_selection_avoids_global_plan_and_handles_offscreen_ranges_d01() {
        let mut app = EditorApp::new_with_prefs(
            Locale::PtBr,
            UserPrefs::default(),
            AppSessionState::default(),
            None,
        );
        let (doc, ids) = nestor_core::synthetic::build_giant_band_benchmark(2500, 0);
        app.document = doc;
        app.rebuild_view_and_layout();

        let r0 = app.document.root_records[0];
        let r1200 = app.document.root_records[1200];
        let r2499 = app.document.root_records[2499];
        let scroll_y = app.layout.root_y_top(r1200).unwrap() as f64;
        let plan = app.layout.viewport(
            &app.document,
            &app.view,
            &app.view_cache,
            0.0,
            scroll_y,
            1200.0,
            300.0,
        );
        assert!(!plan.cells.is_empty() && plan.bands.len() < 50);

        // 1. Seleção de coluna inteira em 2.500 raízes produz apenas células visíveis no viewport
        app.view.selection = Some(Selection::Columns(vec![(ids.root_type, ids.ped_cliente)]));
        let vis_col = crate::grid_widget::VisibleSelection::compute(&app, &plan);
        assert!(
            !vis_col.selected_cells.is_empty() && vis_col.selected_cells.len() <= plan.bands.len(),
            "seleção de coluna por frame não deve alocar todas as 2.500 células: obteve {}",
            vis_col.selected_cells.len()
        );
        assert!(app.is_cell_selected(CellAddress::new(r2499, ids.ped_cliente)));
        assert!(!app.is_cell_selected(CellAddress::new(r2499, ids.ped_num)));

        // 2. Faixa visual com âncora acima e foco abaixo da janela destacam células visíveis no meio
        app.view.selection = Some(Selection::VisualRange {
            anchor: CellAddress::new(r0, ids.ped_num),
            focus: CellAddress::new(r2499, ids.ped_cliente),
        });
        let vis_range = crate::grid_widget::VisibleSelection::compute(&app, &plan);
        assert_eq!(vis_range.range_boxes.len(), 1);
        assert!(vis_range
            .selected_cells
            .contains(&CellAddress::new(r1200, ids.ped_cliente)));
        assert!(app.is_cell_selected(CellAddress::new(r1200, ids.ped_cliente)));
        assert!(!app.is_cell_selected(CellAddress::new(r1200, ids.ped_data)));
    }

    #[test]
    fn background_recovery_and_save_propagate_errors_and_flush_cleanly_d05() {
        let dir = std::env::temp_dir().join(format!("nestor_d05_bg_save_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let doc_path = dir.join("teste_d05.eda");

        let mut app = EditorApp::new_with_prefs(
            Locale::PtBr,
            UserPrefs::default(),
            AppSessionState::default(),
            None,
        );
        let (demo_doc, ids) = nestor_core::synthetic::build_demo_document();
        app.document = demo_doc;
        app.rebuild_view_and_layout();
        app.store.save(&doc_path, &app.document, &app.view).unwrap();
        app.current_path = Some(doc_path.clone());
        let r0 = app.document.root_records[0];
        let f0 = ids.ped_cliente;

        for i in 0..5 {
            app.apply_op(
                Operation::Data(DataOp::SetCellValue {
                    address: CellAddress::new(r0, f0),
                    value: Value::Text(format!("Valor {i}")),
                }),
                "Edit",
            );
        }
        assert!(app.recovery_in_flight() || SqliteStore::recovery_path_for(&doc_path).exists());
        app.flush_background_tasks();
        assert!(
            SqliteStore::recovery_path_for(&doc_path).exists(),
            "recovery gravado em segundo plano deve existir após flush"
        );
        assert!(app.error_banner.is_none());

        app.save();
        app.flush_background_tasks();
        assert!(!app.has_unsaved_changes());
        assert!(app.error_banner.is_none());

        let (_, _) = app.store.load(&doc_path).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn visible_selection_uses_layout_rect_overlap_for_tall_parent_cells_l04() {
        let mut app = EditorApp::new_with_prefs(
            Locale::PtBr,
            UserPrefs::default(),
            AppSessionState::default(),
            None,
        );
        let (demo_doc, ids) = nestor_core::synthetic::build_demo_document();
        app.document = demo_doc;
        app.rebuild_view_and_layout();

        let r0 = app.document.root_records[0];
        let items = app
            .view_cache
            .children_for(&app.document, r0, ids.ped_itens);
        assert!(items.len() >= 3);
        let item0 = items[0];
        let item2 = items[2];

        // Célula pai (r0, ped_cliente) ocupa altura total [0..72); item0 está em [0..24) e item2 em [48..72).
        // Pela área retangular em coordenadas de layout, selecionar entre item0 e ped_cliente deve incluir
        // toda a faixa vertical da célula alta (inclusive item2 em [48..72)).
        let plan = app.layout.viewport(
            &app.document,
            &app.view,
            &app.view_cache,
            0.0,
            0.0,
            2000.0,
            800.0,
        );
        app.view.selection = Some(Selection::VisualRange {
            anchor: CellAddress::new(item0, ids.item_prod),
            focus: CellAddress::new(r0, ids.ped_cliente),
        });
        let vis = crate::grid_widget::VisibleSelection::compute(&app, &plan);
        assert!(
            vis.selected_cells
                .contains(&CellAddress::new(item2, ids.item_prod)),
            "seleção que cobre célula pai alta [0..72) deve incluir item2 que a sobrepõe"
        );
        assert!(app.is_cell_selected(CellAddress::new(item2, ids.item_prod)));
        assert!(!vis
            .selected_cells
            .contains(&CellAddress::new(r0, ids.ped_num)));
        let &(min_x, max_x, min_y, max_y) = &vis.range_boxes[0];
        assert!(max_x - min_x > 20.0);
        assert!(max_y - min_y >= 3 * nestor_layout::ROW_HEIGHT);
    }

    #[test]
    fn schema_error_and_history_modes_are_localized_l05() {
        let app_en = EditorApp::new_with_prefs(
            Locale::En,
            UserPrefs::default(),
            AppSessionState::default(),
            None,
        );
        let msg = app_en.format_schema_error(&nestor_core::SchemaError::CannotRemoveRootType);
        assert!(
            !msg.contains("não é possível") && msg.to_ascii_lowercase().contains("root"),
            "SchemaError não foi traduzido em EN: {msg}"
        );
        let dup = app_en
            .format_schema_error(&nestor_core::SchemaError::DuplicateFieldName("Qtde".into()));
        assert!(
            !dup.contains("já existe") && dup.contains("Qtde"),
            "DuplicateFieldName não foi traduzido em EN: {dup}"
        );
        assert_eq!(
            crate::popovers::localized_import_history_mode("mesclar", &app_en.t().excel),
            "Merge"
        );
        assert_eq!(
            crate::popovers::localized_import_history_mode("cli-incrementar", &app_en.t().excel),
            "CLI · Append"
        );
        assert_eq!(
            crate::popovers::localized_import_history_mode("mesclar", &Locale::Fr.strings().excel),
            "Fusionner"
        );
    }
}
