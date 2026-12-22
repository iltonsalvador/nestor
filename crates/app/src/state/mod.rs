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
    format_value_with_locale, parse_user_input_with_format, resolve_format, NumberLocale,
};
use nestor_formulas::{
    canonical_to_display, compile_user_formula, completion_context, extract_formula_references,
    format_click_reference, infer_formula_kind_and_format, minimal_unique_block_display,
    remap_formula_field_id, DependencyGraph, FormulaLocale, FuncId, FuncMeta,
};
use nestor_i18n::{fmt1, fmt2, fmt3, Locale, Translations};
use nestor_import_export::{
    build_import_blocks_from_eda_plan, decode_text_bytes_auto, export_csv_block, export_json,
    import_clipboard_table_new_document, import_delimited_with_options, import_json,
    import_profile_json, inspect_csv, inspect_excel_sources, inspect_json_with_locale,
    parse_tsv_matrix, CsvPreview, ImportExportError, JsonImportOptions, JsonPreview,
    MAX_IMPORT_BYTES,
};
use nestor_layout::{
    move_visual, AnchorMemory, CellBounds, GridTarget, LayoutEngine, LeafKind, MoveDirection,
    MAX_ROW_HEIGHT, MIN_ROW_HEIGHT, ROW_HEIGHT,
};
use nestor_store::{
    detect_sync_or_network_path, DocumentLock, SqliteStore, Store, StoreError, SyncWarningKind,
    DOCUMENT_EXTENSION,
};
use nestor_view::{AggKind, FilterOp, Selection, ViewCache, ViewState};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

mod auto_format;
mod io_bridge;
mod navigation;
mod ops;

/// Conjunto de destaque de parentesco hierárquico em memória.
///
/// Pré-computa `seed_ancestors` para identificar ancestrais e descendentes em `O(1)`
/// por linha visível durante a pintura sem destacar irmãos colaterais.
#[derive(Clone, Debug, Default)]
pub struct RelatedHighlight {
    all_records: bool,
    seeds: HashSet<RecordId>,
    seed_ancestors: HashSet<RecordId>,
}

impl RelatedHighlight {
    #[must_use]
    pub fn all() -> Self {
        Self {
            all_records: true,
            seeds: HashSet::new(),
            seed_ancestors: HashSet::new(),
        }
    }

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
            all_records: false,
            seeds,
            seed_ancestors,
        }
    }

    #[must_use]
    pub fn contains(&self, doc: &Document, record_id: RecordId) -> bool {
        if self.all_records {
            return true;
        }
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
    PasteSpecial,
    FontFamily,
    FontSize,
    Underline,
    FontDetails,
    TextColor,
    FillColor,
    NumberFormat,
    ConditionalFormat,
    Charts,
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
    pub font_search: String,
    pub font_size_input: String,
}

#[derive(Clone, Debug)]
pub struct ContextMenuState {
    pub target: ContextTarget,
    pub pos: egui::Pos2,
    pub just_opened: bool,
    pub nav: crate::menu::MenuNavState,
    pub missing_children_count: Option<usize>,
}

impl ContextMenuState {
    #[must_use]
    pub fn open(target: ContextTarget, pos: egui::Pos2) -> Self {
        Self {
            target,
            pos,
            just_opened: true,
            nav: crate::menu::MenuNavState::default(),
            missing_children_count: None,
        }
    }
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
    PasteValidationConflict {
        source: Box<crate::clipboard::PasteSource>,
        target_selection: Selection,
        mode: crate::clipboard::PasteSpecialMode,
        issues: Vec<crate::clipboard::PasteTypeIssue>,
        valid_count: usize,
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

pub const ASYNC_VIEW_REBUILD_MIN_ROOTS: usize = 25_000;
pub const ASYNC_OPEN_MIN_BYTES: u64 = 5 * 1024 * 1024;

struct BackgroundSaveResult {
    path: PathBuf,
    revision: u64,
    history_pos: (usize, usize),
    is_save_as: bool,
    new_lock: Option<DocumentLock>,
    saved_identity: Option<nestor_store::DocumentIdentity>,
    result: Result<Option<StoreError>, StoreError>,
}

struct BackgroundSaveHandle {
    rx: std::sync::mpsc::Receiver<BackgroundSaveResult>,
    join: std::thread::JoinHandle<()>,
}

struct BackgroundOpenResult {
    path: PathBuf,
    lock: DocumentLock,
    has_recovery: bool,
    identity: Option<nestor_store::DocumentIdentity>,
    result: Result<(Document, ViewState), StoreError>,
}

struct BackgroundOpenHandle {
    rx: std::sync::mpsc::Receiver<BackgroundOpenResult>,
    join: std::thread::JoinHandle<()>,
}

struct BackgroundRecoveryHandle {
    rx: std::sync::mpsc::Receiver<Result<(), StoreError>>,
    join: std::thread::JoinHandle<()>,
}

struct BackgroundViewRebuildResult {
    generation: u64,
    doc_revision: u64,
    view_cache: ViewCache,
    layout: LayoutEngine,
}

struct BackgroundViewRebuildHandle {
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    rx: std::sync::mpsc::Receiver<Option<BackgroundViewRebuildResult>>,
    join: std::thread::JoinHandle<()>,
    prev_status: String,
}

pub(super) struct BackgroundQuickSummaryResult {
    pub(super) generation: u64,
    pub(super) doc_revision: u64,
    pub(super) quick_summary: Option<String>,
}

pub(super) struct BackgroundQuickSummaryHandle {
    pub(super) cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    pub(super) rx: std::sync::mpsc::Receiver<Option<BackgroundQuickSummaryResult>>,
    pub(super) join: std::thread::JoinHandle<()>,
}

const MAX_FORMATTED_CACHE_ENTRIES: usize = 32_768;

#[derive(Clone, Debug)]
pub struct CachedFormattedCell {
    pub styled: nestor_format::FormattedValue,
    pub is_invalid_value: bool,
    pub eval_err: Option<nestor_formulas::FormulaError>,
    pub is_calc_or_override: bool,
}

#[derive(Debug, Default)]
pub struct FormattedCellCache {
    entries: HashMap<CellAddress, CachedFormattedCell>,
    locale_key: Option<(Locale, bool)>,
    hits: u64,
    misses: u64,
}

impl FormattedCellCache {
    pub fn clear(&mut self) {
        self.entries.clear();
    }

    pub fn ensure_locale(&mut self, locale: Locale, follow_system: bool) {
        let key = Some((locale, follow_system));
        if self.locale_key != key {
            self.entries.clear();
            self.locale_key = key;
        }
    }

    #[cfg(test)]
    #[must_use]
    pub fn stats(&self) -> (u64, u64) {
        (self.hits, self.misses)
    }

    #[cfg(test)]
    pub fn reset_stats(&mut self) {
        self.hits = 0;
        self.misses = 0;
    }

    pub fn invalidate_on_change(&mut self, inv: &nestor_core::ChangeInvalidation) {
        if self.entries.is_empty() {
            return;
        }
        if inv.full_rebuild || inv.schema_changed {
            self.entries.clear();
            return;
        }
        let mut touched_rec_set: HashSet<RecordId> =
            HashSet::with_capacity(inv.touched_records.len() + inv.inserted_records.len() + 2);
        touched_rec_set.extend(inv.touched_records.iter().copied());
        touched_rec_set.extend(inv.inserted_records.iter().map(|&(_, id)| id));
        touched_rec_set.extend(inv.removed_records.iter().map(|&(_, id)| id));
        touched_rec_set.extend(inv.touched_collections.iter().filter_map(|&(pid, _)| pid));

        let col_wide_fields: HashSet<FieldId> =
            if inv.touched_records.is_empty() && !inv.touched_fields.is_empty() {
                inv.touched_fields.iter().copied().collect()
            } else {
                HashSet::new()
            };

        self.entries.retain(|addr, entry| {
            !entry.is_calc_or_override
                && !touched_rec_set.contains(&addr.record_id)
                && !col_wide_fields.contains(&addr.field_id)
        });
    }

    #[allow(clippy::too_many_arguments)]
    pub fn get_or_format(
        &mut self,
        doc: &Document,
        view_cache: &ViewCache,
        addr: CellAddress,
        resolved: &nestor_format::ResolvedFormat,
        is_calc_col: bool,
        has_override: bool,
        locale: Locale,
        num_locale: NumberLocale,
        follow_system: bool,
    ) -> &CachedFormattedCell {
        self.ensure_locale(locale, follow_system);
        if self.entries.contains_key(&addr) {
            self.hits += 1;
            return &self.entries[&addr];
        }
        self.misses += 1;
        if self.entries.len() >= MAX_FORMATTED_CACHE_ENTRIES {
            self.entries.clear();
        }
        let is_en = locale == Locale::En;
        let eval_res = view_cache.eval_cell_locale(doc, addr, is_en);
        let eval_err = eval_res.as_error();
        let eval_val = eval_res.to_core_value_locale(is_en);
        let is_invalid_value = eval_val.is_invalid();
        let mut styled = nestor_format::format_value_styled(&eval_val, resolved, num_locale);
        if eval_err.is_some() {
            styled.color_override = None;
            styled.is_checkbox = None;
            styled.is_link = false;
        }
        self.entries.entry(addr).or_insert(CachedFormattedCell {
            styled,
            is_invalid_value,
            eval_err,
            is_calc_or_override: is_calc_col || has_override,
        })
    }
}

#[derive(Clone, Debug)]
pub(crate) struct FieldRenderMeta {
    pub(crate) is_calc: bool,
    pub(crate) has_list_opts: bool,
    pub(crate) col_fmt: Format,
    pub(crate) default_resolved: nestor_format::ResolvedFormat,
}

impl FieldRenderMeta {
    pub(crate) fn map_from_schema(schema: &nestor_core::Schema) -> HashMap<FieldId, Self> {
        let mut map = HashMap::new();
        for td in schema.types.values() {
            for f in td.scalar_fields() {
                if let Some(sk) = f.scalar_kind() {
                    map.insert(
                        f.id,
                        Self {
                            is_calc: f.is_calculated(),
                            has_list_opts: !f.list_options.is_empty(),
                            col_fmt: f.format.clone(),
                            default_resolved: resolve_format(None, Some(&f.format), sk),
                        },
                    );
                }
            }
        }
        map
    }

    pub(crate) fn resolve_cell_format<'a>(
        &'a self,
        cell_formats: &HashMap<CellAddress, Format>,
        addr: &CellAddress,
        scalar_kind: ScalarKind,
    ) -> std::borrow::Cow<'a, nestor_format::ResolvedFormat> {
        if cell_formats.is_empty() {
            return std::borrow::Cow::Borrowed(&self.default_resolved);
        }
        if let Some(cf) = cell_formats.get(addr) {
            std::borrow::Cow::Owned(resolve_format(Some(cf), Some(&self.col_fmt), scalar_kind))
        } else {
            std::borrow::Cow::Borrowed(&self.default_resolved)
        }
    }
}

pub struct EditorApp {
    pub document: std::sync::Arc<Document>,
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
    pub font_source: crate::prefs::FontSource,
    system_ui_font: Option<crate::fonts::ResolvedSystemFont>,
    system_font_rx: Option<std::sync::mpsc::Receiver<Option<crate::fonts::ResolvedSystemFont>>>,
    cjk_fallback_font: Option<std::sync::Arc<[u8]>>,
    pub(crate) cell_fonts: crate::fonts::CellFontRegistry,
    system_font_probed: bool,
    font_metrics_dirty: bool,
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
    /// Área de transferência interna (TSV tipado + tipos, fórmulas, formatação e subárvores).
    pub internal_clipboard: Option<crate::clipboard::InternalClipboard>,
    /// Texto TSV pendente para envio ao clipboard nativo da janela via `egui::Context::copy_text`.
    pub pending_os_clipboard_text: Option<String>,
    /// Colunas recém-inseridas aguardando a primeira entrada de dado para auto-inferir tipo e formato.
    pub pending_auto_infer_columns: HashSet<FieldId>,
    pub store: SqliteStore,
    pub(super) doc_identity: Option<nestor_store::DocumentIdentity>,
    pub(super) oplog_seq: u64,
    pub(super) last_lock_heartbeat: Option<std::time::Instant>,
    pub(crate) doc_revision: u64,
    background_save: Option<BackgroundSaveHandle>,
    background_open: Option<BackgroundOpenHandle>,
    background_recovery: Option<BackgroundRecoveryHandle>,
    background_view_rebuild: Option<BackgroundViewRebuildHandle>,
    pub(super) view_rebuild_generation: u64,
    pub(super) background_quick_summary: Option<BackgroundQuickSummaryHandle>,
    pub(super) quick_summary_generation: u64,
    pub(crate) formatted_cell_cache: FormattedCellCache,
    pub merge_highlight_cells: HashSet<CellAddress>,
    pub merge_highlight_records: HashSet<RecordId>,
    /// Caminho da última planilha importada apenas nesta sessão (I98: nunca gravado em disco).
    pub last_excel_import_path: Option<PathBuf>,
    pub show_import_history: bool,
    pub import_history_filter: String,
    /// Painel lateral direito não modal de gerenciamento de regras condicionais (`0.4.0`).
    pub show_cf_panel: bool,
    /// `None` = mostrar regras de todo o documento; `Some(fid)` = filtrar pela coluna.
    pub cf_panel_field: Option<FieldId>,
    pub cf_panel_selected: Option<nestor_core::ConditionalFormatId>,
    pub cf_formula_draft: String,
    pub cf_formula_err: Option<String>,
    /// Painel lateral direito não modal de configuração de gráficos de irmãos (`0.4.0`).
    pub show_charts_panel: bool,
    pub charts_panel_type: Option<TypeId>,
    pub charts_panel_selected: Option<nestor_core::ChartId>,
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
        Self::new_inner(
            locale,
            prefs,
            session_state,
            native_decorations_override,
            false,
        )
    }

    #[must_use]
    pub(crate) fn new_headless_bench(locale: Locale) -> Self {
        Self::new_inner(
            locale,
            UserPrefs::default(),
            AppSessionState::default(),
            None,
            true,
        )
    }

    fn new_inner(
        locale: Locale,
        prefs: UserPrefs,
        session_state: AppSessionState,
        native_decorations_override: Option<bool>,
        headless: bool,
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
        let clipboard = if headless {
            None
        } else {
            arboard::Clipboard::new().ok()
        };
        let env_fonts = if headless {
            UiFonts::fallback()
        } else {
            UiFonts::detect_from_environment()
        };
        let fonts = UiFonts::with_user_override(env_fonts, prefs.grid_font_size);
        let font_source = if headless || cfg!(test) {
            crate::prefs::FontSource::Embedded
        } else {
            prefs.font_source
        };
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
            document: std::sync::Arc::new(document),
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
            font_source,
            system_ui_font: None,
            system_font_rx: None,
            cjk_fallback_font: None,
            cell_fonts: crate::fonts::CellFontRegistry::default(),
            system_font_probed: false,
            font_metrics_dirty: false,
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
            internal_clipboard: None,
            pending_os_clipboard_text: None,
            pending_auto_infer_columns: HashSet::new(),
            store: SqliteStore::new(),
            doc_identity: None,
            oplog_seq: 0,
            last_lock_heartbeat: None,
            doc_revision: 0,
            background_save: None,
            background_open: None,
            background_recovery: None,
            background_view_rebuild: None,
            view_rebuild_generation: 0,
            background_quick_summary: None,
            quick_summary_generation: 0,
            formatted_cell_cache: FormattedCellCache::default(),
            merge_highlight_cells: HashSet::new(),
            merge_highlight_records: HashSet::new(),
            last_excel_import_path: None,
            show_import_history: false,
            import_history_filter: String::new(),
            show_cf_panel: false,
            cf_panel_field: None,
            cf_panel_selected: None,
            cf_formula_draft: String::new(),
            cf_formula_err: None,
            show_charts_panel: false,
            charts_panel_type: None,
            charts_panel_selected: None,
        };
        app.select_first_cell();
        app
    }

    #[cfg(test)]
    pub fn reset_formatted_cell_cache_stats(&mut self) {
        self.formatted_cell_cache.reset_stats();
    }

    #[cfg(test)]
    #[must_use]
    pub fn formatted_cell_cache_stats(&self) -> (u64, u64) {
        self.formatted_cell_cache.stats()
    }

    #[cfg(test)]
    pub fn formatted_cell_entry(
        &mut self,
        addr: CellAddress,
        scalar_kind: ScalarKind,
    ) -> &CachedFormattedCell {
        let (col_fmt, is_calc_col) = self
            .document
            .schema
            .find_field(addr.field_id)
            .map(|(_, f)| (Some(&f.format), f.is_calculated()))
            .unwrap_or((None, false));
        let resolved = resolve_format(self.document.cell_formats.get(&addr), col_fmt, scalar_kind);
        let has_override = self.document.cell_overrides.contains_key(&addr);
        let num_locale = self.number_locale();
        self.formatted_cell_cache.get_or_format(
            &self.document,
            &self.view_cache,
            addr,
            &resolved,
            is_calc_col,
            has_override,
            self.locale,
            num_locale,
            self.number_locale_follow_system,
        )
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
            self.cancel_background_view_rebuild();
            let doc = std::sync::Arc::make_mut(&mut self.document);
            doc.title = next_t.app.untitled.clone();
            if let Some(root_td) = doc.schema.type_def_mut(doc.schema.root_type) {
                if root_td.name == prev_t.schema_defaults.root_type_name {
                    root_td.name = next_t.schema_defaults.root_type_name.clone();
                }
            }
            self.rebuild_view_and_layout();
        }
        self.locale = locale;
        self.formatted_cell_cache.clear();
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
        self.prefs.font_source = self.font_source;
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

    pub fn sync_layout_font_metrics(&mut self, ctx: &egui::Context) -> bool {
        let row_h = ctx.fonts(|f| {
            let body = f.row_height(&self.fonts.body_font());
            let mono = f.row_height(&self.fonts.mono_font());
            let small = f.row_height(&self.fonts.small_font());
            body.max(mono).max(small)
        });
        let target_h = Self::row_height_for_font_px(row_h);
        self.layout.set_font_row_heights(
            &self.document,
            &self.view,
            &self.view_cache,
            target_h,
            target_h,
        )
    }

    #[must_use]
    pub(crate) fn row_height_for_font_px(font_row_h: f32) -> i64 {
        let px = if font_row_h.is_finite() {
            (font_row_h.ceil() as i64).saturating_add(8)
        } else {
            ROW_HEIGHT
        };
        px.clamp(ROW_HEIGHT, MAX_ROW_HEIGHT)
    }

    pub fn init_fonts_on_startup(&mut self, ctx: &egui::Context) {
        self.cjk_fallback_font = crate::fonts::load_cjk_fallback_font_arc();
        // A janela abre imediatamente com a fonte embutida (+ fallback CJK, se existir).
        ctx.set_fonts(crate::fonts::build_font_definitions(
            None,
            self.cjk_fallback_font.as_ref(),
        ));
        self.fonts.apply_to_context(ctx);
        // `ctx.fonts(...)` só fica disponível após o primeiro `Context::run()`,
        // quando `egui` carrega `new_font_definitions` em `begin_pass`.
        self.font_metrics_dirty = true;
        if self.font_source == crate::prefs::FontSource::System && !self.system_font_probed {
            self.system_font_probed = true;
            self.system_font_rx = Some(crate::fonts::spawn_system_font_detection(ctx.clone()));
        }
    }

    #[must_use]
    pub fn system_ui_font_family(&self) -> Option<&str> {
        if self.font_source == crate::prefs::FontSource::System {
            self.system_ui_font.as_ref().map(|sf| sf.family.as_str())
        } else {
            None
        }
    }

    pub fn apply_active_font_definitions(&self, ctx: &egui::Context) {
        let sys = match self.font_source {
            crate::prefs::FontSource::System => self.system_ui_font.as_ref(),
            crate::prefs::FontSource::Embedded => None,
        };
        if let Some(sf) = &self.system_ui_font {
            if self.font_source == crate::prefs::FontSource::System {
                tracing::debug!(family = %sf.family, path = ?sf.path, index = sf.index, "aplicando fonte de interface do sistema");
            }
        }
        ctx.set_fonts(crate::fonts::build_font_definitions_with_extras(
            sys,
            self.cjk_fallback_font.as_ref(),
            &self.cell_fonts.loaded_faces,
        ));
        self.fonts.apply_to_context(ctx);
    }

    pub fn poll_system_font_task(&mut self, ctx: &egui::Context) {
        self.cell_fonts.sync_active_families(ctx);
        if self.font_metrics_dirty {
            self.font_metrics_dirty = false;
            self.sync_layout_font_metrics(ctx);
        }
        if self.cell_fonts.poll() {
            self.apply_active_font_definitions(ctx);
            ctx.request_repaint();
        }
        let Some(rx) = self.system_font_rx.take() else {
            return;
        };
        match rx.try_recv() {
            Ok(resolved) => {
                self.system_ui_font = resolved;
                if self.font_source == crate::prefs::FontSource::System
                    && self.system_ui_font.is_some()
                {
                    self.apply_active_font_definitions(ctx);
                    self.font_metrics_dirty = true;
                    ctx.request_repaint();
                }
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                self.system_font_rx = Some(rx);
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {}
        }
    }

    pub fn set_font_source(&mut self, ctx: &egui::Context, source: crate::prefs::FontSource) {
        if self.font_source == source {
            return;
        }
        self.font_source = source;
        if source == crate::prefs::FontSource::System
            && !self.system_font_probed
            && self.system_ui_font.is_none()
        {
            self.system_font_probed = true;
            self.system_font_rx = Some(crate::fonts::spawn_system_font_detection(ctx.clone()));
        }
        self.apply_active_font_definitions(ctx);
        self.font_metrics_dirty = true;
        self.save_prefs();
        ctx.request_repaint();
    }

    pub fn set_grid_font_override(&mut self, ctx: &egui::Context, size: Option<f32>, mono: bool) {
        self.grid_font_size =
            size.map(|s| s.clamp(crate::fonts::MIN_FONT_PT, crate::fonts::MAX_FONT_PT));
        self.grid_monospace = mono;
        self.fonts = UiFonts::with_user_override(self.env_fonts, self.grid_font_size);
        self.fonts.apply_to_context(ctx);
        self.sync_layout_font_metrics(ctx);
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
        let rounded = Some(w.round() as u32);
        self.view.column_widths.insert(field_id, w);
        let needs_doc_update = self
            .document
            .schema
            .find_field(field_id)
            .is_some_and(|(_, f)| f.width != rounded);
        if needs_doc_update {
            self.cancel_background_view_rebuild();
            if std::sync::Arc::make_mut(&mut self.document)
                .schema
                .set_field_width(field_id, rounded)
            {
                self.view_dirty = true;
                self.doc_revision = self.doc_revision.wrapping_add(1);
            }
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
                self.document = std::sync::Arc::new(rep.document);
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
                Some(Selection::AllVisible) => self.view_cache.visible_roots.first().copied(),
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
        app.document = std::sync::Arc::new(demo_doc);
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
        app.document = std::sync::Arc::new(demo_doc);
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
        app.document = std::sync::Arc::new(doc);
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
        app.document = std::sync::Arc::new(doc);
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
        app.document = std::sync::Arc::new(demo_doc);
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
        assert!(app.recovery_in_flight() || SqliteStore::has_recovery(&doc_path));
        app.flush_background_tasks();
        assert!(
            nestor_store::oplog_path_for(&doc_path).exists(),
            ".recovery.oplog gravado em segundo plano deve existir após flush"
        );
        assert!(app.error_banner.is_none());

        // Verifica que `load_recovery` reaplica as 5 operações gravadas no .recovery.oplog
        let (recovered_doc, _) = app.store.load_recovery(&doc_path).unwrap().unwrap();
        assert_eq!(
            recovered_doc.cell_value(CellAddress::new(r0, f0)),
            &Value::Text("Valor 4".into())
        );

        app.save();
        app.flush_background_tasks();
        assert!(!app.has_unsaved_changes());
        assert!(app.error_banner.is_none());
        assert!(!SqliteStore::has_recovery(&doc_path));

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
        app.document = std::sync::Arc::new(demo_doc);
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

    #[test]
    fn ctrl_a_selection_visible_highlight_and_quick_summary_match_c04() {
        use nestor_core::synthetic::build_synthetic_benchmark;

        let mut app = EditorApp::new_with_prefs(
            Locale::PtBr,
            UserPrefs::default(),
            AppSessionState::default(),
            None,
        );
        // > 256 raízes para exercitar também o fast-path de grandes seleções sem alocações globais.
        let (doc, ids) = build_synthetic_benchmark(320, 42);
        app.document = std::sync::Arc::new(doc);
        app.rebuild_view_and_layout();

        let plan = app.layout.viewport(
            &app.document,
            &app.view,
            &app.view_cache,
            0.0,
            0.0,
            2000.0,
            900.0,
        );

        app.select_all_visible_in_block(ids.root_type);
        let vis_all = crate::grid_widget::VisibleSelection::compute(&app, &plan);
        assert_eq!(vis_all.selected_cells.len(), plan.cells.len());
        for bar in &plan.record_bars {
            assert!(vis_all.selected_records.contains(&bar.record_id));
        }
        for band in &plan.bands {
            assert!(vis_all.selected_records.contains(&band.root_id));
        }

        let hl_all = app.related_highlight(&vis_all.selected_cells);
        for cell in &plan.cells {
            assert!(hl_all.contains(&app.document, cell.address.record_id));
        }
        let summary_all = app.quick_summary.clone().expect("quick_summary ativo");
        assert!(summary_all.contains("Contagem:") || summary_all.contains("Soma:"));

        // Confirma equivalência exata com cálculo via `eval_cell_locale` sobre `selected_cell_addresses`.
        let mut expected_count = 0usize;
        let mut expected_sum = nestor_core::Decimal::ZERO;
        let is_en = !app.locale.uses_decimal_comma();
        for addr in app.selected_cell_addresses() {
            let v = app
                .view_cache
                .eval_cell_locale(&app.document, addr, is_en)
                .to_core_value_for_locale(app.locale);
            if !v.is_null() {
                expected_count += 1;
                if let Some(d) = v.as_number() {
                    if let Ok(next) = expected_sum.checked_add(d) {
                        expected_sum = next;
                    }
                }
            }
        }
        let expected_sum_str = nestor_format::format_value_with_locale(
            &Value::Number(expected_sum),
            &nestor_format::resolve_format(None, None, nestor_core::ScalarKind::Number),
            app.number_locale(),
        );
        assert_eq!(
            summary_all,
            nestor_i18n::fmt2(
                &app.t().status_bar.quick_count_sum,
                expected_count,
                expected_sum_str
            )
        );

        // Seleção parcial (2 raízes) deve selecionar apenas seus respectivos descendentes.
        let r0 = app.view_cache.visible_roots[0];
        let r1 = app.view_cache.visible_roots[1];
        let r_last = *app.view_cache.visible_roots.last().unwrap();
        app.view.selection = Some(Selection::Records(vec![r0, r1]));
        app.update_quick_summary();
        let vis_part = crate::grid_widget::VisibleSelection::compute(&app, &plan);
        assert!(vis_part
            .selected_cells
            .contains(&CellAddress::new(r0, ids.ped_cliente)));
        assert!(!vis_part.selected_records.contains(&r_last));
        assert!(app.quick_summary.is_some());
        assert_ne!(app.quick_summary.as_ref(), Some(&summary_all));
    }

    #[test]
    fn background_view_rebuild_completes_and_cancels_cleanly_c05() {
        use nestor_core::synthetic::build_synthetic_benchmark;

        let mut app = EditorApp::new_with_prefs(
            Locale::PtBr,
            UserPrefs::default(),
            AppSessionState::default(),
            None,
        );
        let (doc, ids) = build_synthetic_benchmark(64, 91);
        app.document = std::sync::Arc::new(doc);
        app.rebuild_view_and_layout();
        let orig_len = app.view_cache.visible_roots.len();

        // Filtro ativo em segundo plano mantém a grade antiga até terminar, e cancelamento descarta o anterior.
        app.view.filters.insert(
            ids.item_qtde,
            nestor_view::ColumnFilter {
                condition: Some(nestor_view::FilterCondition {
                    op: nestor_view::FilterOp::Ge,
                    operand: "99".into(),
                }),
                show_empty_parents: false,
                ..Default::default()
            },
        );
        app.spawn_background_view_rebuild(None);
        assert!(app.has_background_tasks());
        // Enquanto em andamento, a grade antiga ainda permanece visível.
        assert_eq!(app.view_cache.visible_roots.len(), orig_len);

        // Nova requisição cancela a anterior e prevalece com filtro real.
        app.view.filters.insert(
            ids.item_qtde,
            nestor_view::ColumnFilter {
                condition: Some(nestor_view::FilterCondition {
                    op: nestor_view::FilterOp::Ge,
                    operand: "5".into(),
                }),
                show_empty_parents: false,
                ..Default::default()
            },
        );
        app.spawn_background_view_rebuild(None);
        app.flush_background_tasks();
        assert!(!app.has_background_tasks());

        let expected = ViewCache::build(&app.document, &app.view);
        assert_eq!(app.view_cache.visible_roots, expected.visible_roots);
        assert_eq!(app.view_cache.grand_totals, expected.grand_totals);
    }

    #[test]
    fn sync_layout_font_metrics_preserves_24_for_default_and_grows_on_larger_font_d10() {
        let mut app = EditorApp::new_headless_bench(Locale::PtBr);
        let (doc, _ids) = nestor_core::synthetic::build_demo_document();
        app.document = std::sync::Arc::new(doc);
        app.rebuild_view_and_layout();
        let ctx = crate::fonts::new_embedded_only_egui_context(&app.fonts);
        // Garante ao menos um frame de layout de fontes no egui headless.
        let _ = ctx.run(egui::RawInput::default(), |_| {});

        assert!(!app.sync_layout_font_metrics(&ctx));
        assert_eq!(app.layout.default_row_height(), ROW_HEIGHT);
        let base_total = app.layout.total_height();
        assert!(base_total > 0);

        // Aumentar o tamanho para 20pt exige linhas maiores e invalida o layout imediatamente.
        app.set_grid_font_override(&ctx, Some(20.0), false);
        assert!(app.layout.default_row_height() > ROW_HEIGHT);
        assert!(app.layout.total_height() > base_total);

        // Restaurar para o padrão volta exatamente a 24 px.
        app.set_grid_font_override(&ctx, None, false);
        assert_eq!(app.layout.default_row_height(), ROW_HEIGHT);
        assert_eq!(app.layout.total_height(), base_total);
    }

    #[test]
    fn font_source_toggle_invalidates_layout_and_preserves_embedded_determinism_d11() {
        let mut app = EditorApp::new_headless_bench(Locale::PtBr);
        assert_eq!(app.font_source, crate::prefs::FontSource::Embedded);
        let (doc, _ids) = nestor_core::synthetic::build_demo_document();
        app.document = std::sync::Arc::new(doc);
        app.rebuild_view_and_layout();
        let base_total = app.layout.total_height();

        let ctx = crate::fonts::new_embedded_only_egui_context(&app.fonts);
        let _ = ctx.run(egui::RawInput::default(), |_| {});

        // Injeta uma fonte simulada em memória (Liberation Mono substituindo proporcional) e alterna na hora.
        let ttf = include_bytes!("../../assets/fonts/LiberationMono-Regular.ttf");
        app.system_ui_font = Some(crate::fonts::ResolvedSystemFont {
            family: "SimSystem".to_owned(),
            path: std::path::PathBuf::from("sim_system.ttf"),
            index: 0,
            bytes: std::sync::Arc::from(ttf.as_slice()),
        });
        app.system_font_probed = true;

        app.set_font_source(&ctx, crate::prefs::FontSource::System);
        let _ = ctx.run(egui::RawInput::default(), |c| {
            app.poll_system_font_task(c);
            let _ = c.fonts(|f| f.row_height(&app.fonts.body_font()));
        });
        assert_eq!(app.font_source, crate::prefs::FontSource::System);

        // Alterna para Embutida na hora sem reiniciar e mantém total_height determinístico.
        app.set_font_source(&ctx, crate::prefs::FontSource::Embedded);
        let _ = ctx.run(egui::RawInput::default(), |c| {
            app.poll_system_font_task(c);
        });
        assert_eq!(app.font_source, crate::prefs::FontSource::Embedded);
        assert_eq!(app.layout.total_height(), base_total);

        // Determinismo do texto de licença embutida ("Sobre"): SIL OFL 1.1 intacta.
        assert!(crate::about::LIBERATION_FONTS_OFL_LICENSE.contains("SIL OPEN FONT LICENSE"));
        let bench_app = EditorApp::new_headless_bench(Locale::PtBr);
        assert_eq!(bench_app.font_source, crate::prefs::FontSource::Embedded);
    }

    #[test]
    fn init_fonts_on_startup_does_not_panic_before_first_egui_pass_d13() {
        let mut app = EditorApp::new_headless_bench(Locale::PtBr);
        let (doc, _ids) = nestor_core::synthetic::build_demo_document();
        app.document = std::sync::Arc::new(doc);
        app.rebuild_view_and_layout();

        // Contexto recém-criado sem nenhuma chamada prévia a Context::run() (igual ao callback do eframe).
        let ctx = egui::Context::default();
        app.init_fonts_on_startup(&ctx);
        assert!(app.font_metrics_dirty);

        let _ = ctx.run(egui::RawInput::default(), |c| {
            app.poll_system_font_task(c);
        });
        assert!(!app.font_metrics_dirty);
        assert_eq!(app.layout.default_row_height(), ROW_HEIGHT);
    }

    #[test]
    fn cell_system_font_loaded_mid_frame_waits_for_next_egui_pass_without_panicking() {
        let mut app = EditorApp::new_headless_bench(Locale::PtBr);
        let ctx = egui::Context::default();
        app.init_fonts_on_startup(&ctx);
        app.system_font_probed = true;
        app.set_font_source(&ctx, crate::prefs::FontSource::System);

        // Passe inicial para instalar as definições base no contexto do egui.
        let _ = ctx.run(egui::RawInput::default(), |c| {
            app.poll_system_font_task(c);
        });

        // Simula término da thread de carregamento da fonte de célula antes do passe N+1.
        let ttf = include_bytes!("../../assets/fonts/LiberationMono-Regular.ttf");
        app.cell_fonts.inject_loaded_face_via_channel(
            "DejaVu Sans Mono",
            crate::fonts::FontVariant::Regular,
            crate::fonts::ResolvedSystemFont {
                family: "DejaVu Sans Mono".to_owned(),
                path: std::path::PathBuf::from("DejaVuSansMono.ttf"),
                index: 0,
                bytes: std::sync::Arc::from(ttf.as_slice()),
            },
        );

        let query = crate::fonts::CellFontQuery {
            family: Some("DejaVu Sans Mono"),
            monospace: false,
            bold: false,
            italic: false,
            system_ui_family: None,
            allow_system_fonts: true,
        };

        // Passe N+1: poll_system_font_task recebe a face e chama ctx.set_fonts(...),
        // mas o egui só ativará a nova família no passe N+2. Não pode dar panic!
        let mut pass1_family = None;
        let _ = ctx.run(egui::RawInput::default(), |c| {
            app.poll_system_font_task(c);
            let (fam, _, _) = app.cell_fonts.resolve_for_cell(query, c);
            pass1_family = Some(fam.clone());
            c.fonts(|f| {
                let _ = f.layout_no_wrap(
                    "Teste".to_owned(),
                    egui::FontId::new(12.0, fam),
                    egui::Color32::WHITE,
                );
            });
        });
        assert_eq!(pass1_family, Some(egui::FontFamily::Proportional));

        // Passe N+2: agora o egui vinculou `cell::DejaVu Sans Mono::reg` no begin_pass().
        let mut pass2_family = None;
        let _ = ctx.run(egui::RawInput::default(), |c| {
            app.poll_system_font_task(c);
            let (fam, _, _) = app.cell_fonts.resolve_for_cell(query, c);
            pass2_family = Some(fam.clone());
            c.fonts(|f| {
                let _ = f.layout_no_wrap(
                    "Teste".to_owned(),
                    egui::FontId::new(12.0, fam),
                    egui::Color32::WHITE,
                );
            });
        });
        assert_eq!(
            pass2_family,
            Some(egui::FontFamily::Name(std::sync::Arc::from(
                "cell::DejaVu Sans Mono::reg"
            )))
        );
    }

    #[test]
    fn arc_snapshot_shares_allocation_and_open_close_cycles_preserve_state_e01() {
        use nestor_core::synthetic::build_synthetic_benchmark;
        use nestor_store::Store;

        let mut app = EditorApp::new_headless_bench(Locale::PtBr);
        let (doc, ids) = build_synthetic_benchmark(80, 42);
        app.document = std::sync::Arc::new(doc);
        app.rebuild_view_and_layout();
        let doc_ptr = std::sync::Arc::as_ptr(&app.document);
        assert_eq!(std::sync::Arc::strong_count(&app.document), 1);

        // Snapshot em segundo plano deve compartilhar o mesmo Arc<Document>, sem clonar todo o documento.
        app.view.sorts.insert(
            ids.root_type,
            nestor_view::BlockSort {
                field_id: ids.ped_cliente,
                direction: nestor_view::SortDirection::Asc,
            },
        );
        app.spawn_background_view_rebuild(None);
        assert!(std::sync::Arc::strong_count(&app.document) >= 2);
        assert_eq!(std::sync::Arc::as_ptr(&app.document), doc_ptr);
        app.flush_background_tasks();
        assert_eq!(std::sync::Arc::strong_count(&app.document), 1);

        // Edição após concluir o worker muta in-place sem realocar Arc.
        let r0 = app.document.root_records[0];
        app.apply_op(
            Operation::Data(DataOp::SetCellValue {
                address: CellAddress::new(r0, ids.ped_cliente),
                value: Value::Text("Cliente Arc".into()),
            }),
            "edit e01",
        );
        assert_eq!(std::sync::Arc::as_ptr(&app.document), doc_ptr);

        // 20 ciclos de salvar/abrir/construir visão+layout/descartar mantendo integridade.
        let tmp_dir =
            std::env::temp_dir().join(format!("nestor_e01_cycles_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&tmp_dir);
        let eda_path = tmp_dir.join("cycle.eda");
        let store = nestor_store::SqliteStore::new();
        store.save(&eda_path, &app.document, &app.view).unwrap();
        let expected_records = app.document.total_records();
        let expected_roots = app.document.root_records.len();
        for _ in 0..20 {
            let (loaded, lview) = store.load(&eda_path).unwrap();
            assert_eq!(loaded.total_records(), expected_records);
            assert_eq!(loaded.root_records.len(), expected_roots);
            let vc = ViewCache::build(&loaded, &lview);
            let _ly = LayoutEngine::build(&loaded, &lview, &vc);
        }
        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn ctrl_a_activation_is_fast_and_materializes_only_on_consume_e03() {
        use nestor_core::synthetic::build_synthetic_benchmark;
        use nestor_import_export::selection_to_tsv_with_locale;

        let mut app = EditorApp::new_headless_bench(Locale::PtBr);
        let (doc, _ids) = build_synthetic_benchmark(10_000, 42);
        app.document = std::sync::Arc::new(doc);
        app.rebuild_view_and_layout();
        app.select_first_cell();

        let t0 = std::time::Instant::now();
        app.select_all_smart();
        app.select_all_smart();
        let dt = t0.elapsed();
        assert!(matches!(app.view.selection, Some(Selection::AllVisible)));
        assert!(
            dt < std::time::Duration::from_millis(5),
            "Ctrl+A em 10k deve ser O(1) (< 5ms), levou {dt:?}"
        );
        app.flush_background_tasks();

        // Equivalência ao materializar apenas sob demanda (TSV e células selecionadas) em doc menor.
        let (small_doc, _sids) = build_synthetic_benchmark(25, 42);
        let mut app_all = EditorApp::new_headless_bench(Locale::PtBr);
        app_all.document = std::sync::Arc::new(small_doc);
        app_all.rebuild_view_and_layout();
        app_all.select_first_cell();
        app_all.select_all_smart();
        app_all.select_all_smart();
        assert!(matches!(
            app_all.view.selection,
            Some(Selection::AllVisible)
        ));

        let mut app_rec = EditorApp::new_headless_bench(Locale::PtBr);
        app_rec.document = std::sync::Arc::clone(&app_all.document);
        app_rec.rebuild_view_and_layout();
        app_rec.view.selection = Some(Selection::Records(app_rec.view_cache.visible_roots.clone()));
        app_rec.update_quick_summary();

        assert_eq!(
            app_all.selected_cell_addresses(),
            app_rec.selected_cell_addresses()
        );
        assert_eq!(app_all.quick_summary, app_rec.quick_summary);
        let tsv_all = selection_to_tsv_with_locale(
            &app_all.document,
            &app_all.view,
            &app_all.view_cache,
            &[],
            app_all.number_locale(),
        );
        let tsv_rec = selection_to_tsv_with_locale(
            &app_rec.document,
            &app_rec.view,
            &app_rec.view_cache,
            &[],
            app_rec.number_locale(),
        );
        assert_eq!(tsv_all, tsv_rec);

        app_all.apply_format_to_selection(|f| f.bold = Some(true));
        app_rec.apply_format_to_selection(|f| f.bold = Some(true));
        assert_eq!(app_all.document.cell_formats, app_rec.document.cell_formats);
    }

    #[test]
    fn formatted_cell_cache_reuses_between_frames_and_invalidates_on_edit_e04() {
        use nestor_core::synthetic::build_synthetic_benchmark;
        use nestor_core::Decimal;

        let (mut doc, ids) = build_synthetic_benchmark(20, 42);
        let mut hist = UndoHistory::new();
        let mut total_ped_def = FieldDef::scalar("TotalPed", ScalarKind::Number);
        let total_ped = total_ped_def.id;
        let dag0 = DependencyGraph::from_schema(&doc.schema);
        total_ped_def.formula = Some(
            compile_user_formula(
                "=SOMA(Itens[Qtde])",
                ids.root_type,
                Some(total_ped),
                &doc.schema,
                &dag0,
                FormulaLocale::PtBr,
            )
            .unwrap()
            .canonical,
        );
        hist.apply(
            &mut doc,
            Operation::Schema(SchemaOp::AddField {
                type_id: ids.root_type,
                index: 1,
                field: total_ped_def,
            }),
            "calc total",
        )
        .unwrap();

        let mut acum_def = FieldDef::scalar("Acum", ScalarKind::Number);
        let acum_fid = acum_def.id;
        let dag1 = DependencyGraph::from_schema(&doc.schema);
        acum_def.formula = Some(
            compile_user_formula(
                "=ACUMULADO([TotalPed])",
                ids.root_type,
                Some(acum_fid),
                &doc.schema,
                &dag1,
                FormulaLocale::PtBr,
            )
            .unwrap()
            .canonical,
        );
        hist.apply(
            &mut doc,
            Operation::Schema(SchemaOp::AddField {
                type_id: ids.root_type,
                index: 2,
                field: acum_def,
            }),
            "calc acum",
        )
        .unwrap();

        let mut app = EditorApp::new_headless_bench(Locale::PtBr);
        app.document = std::sync::Arc::new(doc);
        app.rebuild_view_and_layout();
        app.reset_formatted_cell_cache_stats();

        let plan = app.layout.viewport(
            &app.document,
            &app.view,
            &app.view_cache,
            0.0,
            0.0,
            1280.0,
            600.0,
        );
        assert!(!plan.cells.is_empty());

        // 1º passe: popula o cache de texto formatado.
        for c in &plan.cells {
            let _ = app.formatted_cell_entry(c.address, c.scalar_kind);
        }
        let (hits1, misses1) = app.formatted_cell_cache_stats();
        assert_eq!(hits1, 0);
        assert_eq!(misses1, plan.cells.len() as u64);

        // 2º passe (mesmo viewport, sem edições): 100% cache hit.
        for c in &plan.cells {
            let _ = app.formatted_cell_entry(c.address, c.scalar_kind);
        }
        let (hits2, misses2) = app.formatted_cell_cache_stats();
        assert_eq!(hits2, plan.cells.len() as u64);
        assert_eq!(misses2, misses1);

        // Edita Qtde do 1º item e verifica que TotalPed e ACUMULADO atualizam enquanto células não afetadas permanecem em cache.
        let r0 = app.document.root_records[0];
        let item0 = app.document.record(r0).unwrap().children(ids.ped_itens)[0];
        let acum_r1 = app.document.root_records[1];
        let before_acum_r1 = app
            .formatted_cell_entry(CellAddress::new(acum_r1, acum_fid), ScalarKind::Number)
            .styled
            .text
            .clone();

        app.apply_op(
            Operation::Data(DataOp::SetCellValue {
                address: CellAddress::new(item0, ids.item_qtde),
                value: Value::Number(Decimal::from_i64(500)),
            }),
            "edit qtde",
        );

        let after_acum_r1 = app
            .formatted_cell_entry(CellAddress::new(acum_r1, acum_fid), ScalarKind::Number)
            .styled
            .text
            .clone();
        assert_ne!(before_acum_r1, after_acum_r1);

        // Alterar formato de célula invalida o cache.
        let cli_addr = CellAddress::new(r0, ids.ped_cliente);
        app.view.selection = Some(Selection::Cell(cli_addr));
        app.apply_format_to_selection(|f| f.bold = Some(true));
        let (hits_pre, _) = app.formatted_cell_cache_stats();
        let _ = app.formatted_cell_entry(cli_addr, ScalarKind::Text);
        let (hits_post, _) = app.formatted_cell_cache_stats();
        assert_eq!(
            hits_pre, hits_post,
            "mudança de formato deve invalidar entrada"
        );
    }

    /// Monta um documento de teste com 3 níveis (`Pedido -> Itens -> Subitens`) para validar
    /// criação de filhos nos pais sem filho, filtros, edição de fórmula e desfazer.
    struct ThreeLevelFormulaFixture {
        root_tid: TypeId,
        root_val: FieldId,
        items_coll: FieldId,
        items_tid: TypeId,
        item_name: FieldId,
        item_calc: FieldId,
        subs_coll: FieldId,
        subs_tid: TypeId,
        sub_calc: FieldId,
    }

    fn build_three_level_fixture() -> (Document, ThreeLevelFormulaFixture) {
        let mut root_td = TypeDef::new("Pedido", Vec::new());
        let root_val = FieldDef::scalar("Valor", ScalarKind::Number);
        let root_val_id = root_val.id;
        root_td.fields.push(root_val);

        let mut items_td = TypeDef::new("Itens", Vec::new());
        let item_name = FieldDef::scalar("Nome", ScalarKind::Text);
        let item_calc = FieldDef::scalar("Calculado", ScalarKind::Number);
        let item_name_id = item_name.id;
        let item_calc_id = item_calc.id;
        items_td.fields.push(item_name);
        items_td.fields.push(item_calc);

        let mut subs_td = TypeDef::new("Subitens", Vec::new());
        let sub_calc = FieldDef::scalar("SubCalc", ScalarKind::Number);
        let sub_calc_id = sub_calc.id;
        subs_td.fields.push(sub_calc);

        let subs_tid = subs_td.id;
        let subs_coll = FieldDef::list("Subitens", subs_tid);
        let subs_coll_id = subs_coll.id;
        items_td.fields.push(subs_coll);

        let items_tid = items_td.id;
        let items_coll = FieldDef::list("Itens", items_tid);
        let items_coll_id = items_coll.id;
        root_td.fields.push(items_coll);

        let root_tid = root_td.id;
        let mut types = HashMap::new();
        types.insert(root_tid, root_td);
        types.insert(items_tid, items_td);
        types.insert(subs_tid, subs_td);
        let doc = Document::from_parts(
            "TesteFormulaFilhos",
            nestor_core::Schema::from_types(root_tid, types),
        );
        (
            doc,
            ThreeLevelFormulaFixture {
                root_tid,
                root_val: root_val_id,
                items_coll: items_coll_id,
                items_tid,
                item_name: item_name_id,
                item_calc: item_calc_id,
                subs_coll: subs_coll_id,
                subs_tid,
                sub_calc: sub_calc_id,
            },
        )
    }

    #[test]
    fn column_formula_create_missing_children_covers_empty_existing_filtered_edit_and_undo() {
        use nestor_core::Decimal;
        use nestor_formulas::VisibilityScope;
        let (mut doc, fx) = build_three_level_fixture();

        // Pai 1: sem filho
        let p1_id = RecordId::new();
        let mut p1 = RecordSubtree::new_empty(p1_id, fx.root_tid);
        p1.scalar_values
            .insert(fx.root_val, Value::Number(Decimal::from_i64(10)));
        doc.insert_subtree_at(None, 0, p1);

        // Pai 2: já possui 1 filho
        let p2_id = RecordId::new();
        let p2_child_id = RecordId::new();
        let mut p2_child = RecordSubtree::new_empty(p2_child_id, fx.items_tid);
        p2_child
            .scalar_values
            .insert(fx.item_name, Value::Text("Visível".into()));
        let mut p2 = RecordSubtree::new_empty(p2_id, fx.root_tid);
        p2.scalar_values
            .insert(fx.root_val, Value::Number(Decimal::from_i64(20)));
        p2.children.insert(fx.items_coll, vec![p2_child]);
        doc.insert_subtree_at(None, 1, p2);

        // Pai 3: possui 1 filho que será ocultado por filtro E bloco recolhido
        let p3_id = RecordId::new();
        let p3_child_id = RecordId::new();
        let mut p3_child = RecordSubtree::new_empty(p3_child_id, fx.items_tid);
        p3_child
            .scalar_values
            .insert(fx.item_name, Value::Text("Oculto".into()));
        let mut p3 = RecordSubtree::new_empty(p3_id, fx.root_tid);
        p3.scalar_values
            .insert(fx.root_val, Value::Number(Decimal::from_i64(30)));
        p3.children.insert(fx.items_coll, vec![p3_child]);
        doc.insert_subtree_at(None, 2, p3);

        let mut app = EditorApp::new_headless_bench(Locale::PtBr);
        app.document = std::sync::Arc::new(doc);
        // Oculta o filho de p3 via filtro e também recolhe o bloco Itens
        app.view.filters.insert(
            fx.item_name,
            nestor_view::ColumnFilter {
                allowed_distinct: Some(std::iter::once("visível".to_owned()).collect()),
                include_empty_in_distinct: false,
                condition: None,
                show_empty_parents: true,
            },
        );
        app.view.collapsed_blocks.insert(fx.items_coll);
        app.rebuild_view_and_layout();

        // Verifica que p3_child está oculto pelo filtro na view_cache, mas conta como existente!
        assert!(
            app.view_cache
                .visible_children(&app.document, p3_id, fx.items_coll)
                .is_empty(),
            "filho de p3 deve estar oculto pelo filtro na visão"
        );
        // Bloco raiz: sempre 0 (opção oculta)
        assert_eq!(app.document.count_parents_without_child(fx.root_tid), 0);
        // Apenas p1 não tem filho (p2 tem filho visível, p3 tem filho oculto por filtro/recolhido)
        assert_eq!(app.document.count_parents_without_child(fx.items_tid), 1);

        // 1) Abrir edição de fórmula na coluna filha: caixa desmarcada por padrão, N = 1
        app.start_formula_edit(
            FormulaTarget::Column {
                type_id: fx.items_tid,
                field_id: fx.item_calc,
            },
            Some("=Pedido[Valor] * 2".into()),
        );
        let sess = app.formula_edit.as_ref().expect("sessão ativa");
        assert!(
            !sess.create_missing_children,
            "deve vir desmarcada por padrão"
        );
        assert_eq!(sess.missing_children_count, 1);

        // 2) Marcar a opção e confirmar -> fórmula + inserção em UMA única operação de desfazer
        app.formula_edit.as_mut().unwrap().create_missing_children = true;
        let undo_before = app.history.position().0;
        assert!(app.commit_formula_edit());
        assert_eq!(
            app.history.position().0,
            undo_before + 1,
            "fórmula + inserções devem formar uma única operação de desfazer"
        );

        // Pai 1 ganhou exatamente 1 filho; pais 2 e 3 permaneceram com 1 filho cada
        let p1_children = app.document.record(p1_id).unwrap().children(fx.items_coll);
        assert_eq!(p1_children.len(), 1);
        assert_eq!(
            app.document
                .record(p2_id)
                .unwrap()
                .children(fx.items_coll)
                .len(),
            1
        );
        assert_eq!(
            app.document
                .record(p3_id)
                .unwrap()
                .children(fx.items_coll)
                .len(),
            1
        );
        let created_child_id = p1_children[0];
        // Demais colunas do novo filho ficam vazias
        assert!(app
            .document
            .record(created_child_id)
            .unwrap()
            .get_scalar(fx.item_name)
            .is_null());
        // Novo filho herda e avalia a fórmula da coluna (10 * 2 = 20)
        let eval_val = app.view_cache.eval_cell_locale(
            &app.document,
            CellAddress::new(created_child_id, fx.item_calc),
            false,
        );
        assert_eq!(
            eval_val,
            nestor_formulas::EvalValue::Number(Decimal::from_i64(20))
        );
        // Agora N = 0
        assert_eq!(app.document.count_parents_without_child(fx.items_tid), 0);

        // 3) Desfazer único reverte tanto os filhos inseridos quanto a fórmula da coluna
        app.undo();
        assert!(app
            .document
            .record(p1_id)
            .unwrap()
            .children(fx.items_coll)
            .is_empty());
        assert!(!app
            .document
            .schema
            .find_field(fx.item_calc)
            .unwrap()
            .1
            .is_calculated());

        // Refazer restaura ambos
        app.redo();
        assert_eq!(
            app.document
                .record(p1_id)
                .unwrap()
                .children(fx.items_coll)
                .len(),
            1
        );
        assert!(app
            .document
            .schema
            .find_field(fx.item_calc)
            .unwrap()
            .1
            .is_calculated());

        // 4) Novo pai criado depois NÃO recebe filho automaticamente
        let p4_id = RecordId::new();
        let mut p4 = RecordSubtree::new_empty(p4_id, fx.root_tid);
        p4.scalar_values
            .insert(fx.root_val, Value::Number(Decimal::from_i64(40)));
        app.apply_op(
            Operation::Data(DataOp::InsertRecord {
                record: p4,
                index: 3,
            }),
            "novo pai",
        );
        assert!(app
            .document
            .record(p4_id)
            .unwrap()
            .children(fx.items_coll)
            .is_empty());
        assert_eq!(app.document.count_parents_without_child(fx.items_tid), 1);

        // 5) Editar fórmula existente com a caixa DESMARCADA não cria filhos
        app.start_formula_edit(
            FormulaTarget::Column {
                type_id: fx.items_tid,
                field_id: fx.item_calc,
            },
            Some("=Pedido[Valor] * 3".into()),
        );
        assert_eq!(app.formula_edit.as_ref().unwrap().missing_children_count, 1);
        assert!(!app.formula_edit.as_ref().unwrap().create_missing_children);
        assert!(app.commit_formula_edit());
        assert!(
            app.document
                .record(p4_id)
                .unwrap()
                .children(fx.items_coll)
                .is_empty(),
            "editar fórmula com caixa desmarcada não deve criar filho"
        );

        // 6) Ação pelo menu da coluna cria o filho como operação própria de desfazer
        let undo_before_menu = app.history.position().0;
        let created_n = app.create_missing_children_for_type(fx.items_tid);
        assert_eq!(created_n, 1);
        assert_eq!(app.history.position().0, undo_before_menu + 1);
        let p4_child = app.document.record(p4_id).unwrap().children(fx.items_coll)[0];
        let p4_eval = app.view_cache.eval_cell_locale(
            &app.document,
            CellAddress::new(p4_child, fx.item_calc),
            false,
        );
        assert_eq!(
            p4_eval,
            nestor_formulas::EvalValue::Number(Decimal::from_i64(120))
        );

        // Desfazer a ação do menu remove o filho, mas mantém a fórmula editada na coluna!
        app.undo();
        assert!(app
            .document
            .record(p4_id)
            .unwrap()
            .children(fx.items_coll)
            .is_empty());
        assert!(app
            .document
            .schema
            .find_field(fx.item_calc)
            .unwrap()
            .1
            .is_calculated());

        // 7) 3 níveis: criar filho em Subitens cria apenas sob Itens existentes, sem criar Item sob p4!
        let existing_items_count = 3usize; // p1, p2, p3 têm 1 item cada; p4 não tem item
        assert_eq!(
            app.document.count_parents_without_child(fx.subs_tid),
            existing_items_count
        );
        app.start_formula_edit(
            FormulaTarget::Column {
                type_id: fx.subs_tid,
                field_id: fx.sub_calc,
            },
            Some("=1".into()),
        );
        app.formula_edit.as_mut().unwrap().create_missing_children = true;
        assert!(app.commit_formula_edit());
        assert!(
            app.document
                .record(p4_id)
                .unwrap()
                .children(fx.items_coll)
                .is_empty(),
            "não pode criar cadeia intermediária sob pai sem item"
        );
        assert_eq!(
            app.document
                .record(p2_child_id)
                .unwrap()
                .children(fx.subs_coll)
                .len(),
            1,
            "item existente deve receber 1 subitem direto"
        );
        assert_eq!(app.document.count_parents_without_child(fx.subs_tid), 0);
    }

    #[test]
    fn create_missing_children_scales_linearly_for_10k_parents() {
        use nestor_core::Decimal;
        let (mut doc, fx) = build_three_level_fixture();
        const N_PARENTS: usize = 10_000;
        doc.reserve_records(N_PARENTS);
        for i in 0..N_PARENTS {
            let pid = RecordId::new();
            let mut sub = RecordSubtree::new_empty(pid, fx.root_tid);
            sub.scalar_values
                .insert(fx.root_val, Value::Number(Decimal::from_i64(i as i64)));
            doc.insert_subtree_at(None, i, sub);
        }

        let mut app = EditorApp::new_headless_bench(Locale::PtBr);
        app.document = std::sync::Arc::new(doc);
        app.rebuild_view_and_layout();

        let t0 = std::time::Instant::now();
        let missing = app.document.count_parents_without_child(fx.items_tid);
        let count_ms = t0.elapsed().as_millis();
        assert_eq!(missing, N_PARENTS);
        assert!(
            count_ms < 250,
            "contagem de 10k pais deve ser rápida (levou {count_ms} ms)"
        );

        let t1 = std::time::Instant::now();
        app.start_formula_edit(
            FormulaTarget::Column {
                type_id: fx.items_tid,
                field_id: fx.item_calc,
            },
            Some("=Pedido[Valor] + 1".into()),
        );
        app.formula_edit.as_mut().unwrap().create_missing_children = true;
        assert!(app.commit_formula_edit());
        let apply_ms = t1.elapsed().as_millis();
        assert_eq!(app.document.count_parents_without_child(fx.items_tid), 0);
        assert_eq!(app.document.total_records(), N_PARENTS * 2);

        // Desfazer único remove os 10k filhos e a fórmula
        let t2 = std::time::Instant::now();
        app.undo();
        let undo_ms = t2.elapsed().as_millis();
        assert_eq!(app.document.total_records(), N_PARENTS);
        assert_eq!(
            app.document.count_parents_without_child(fx.items_tid),
            N_PARENTS
        );

        // Ação pelo menu (sem schema_changed) também deve ser O(N) e não O(N²)
        app.start_formula_edit(
            FormulaTarget::Column {
                type_id: fx.items_tid,
                field_id: fx.item_calc,
            },
            Some("=Pedido[Valor] + 1".into()),
        );
        assert!(app.commit_formula_edit());
        let t3 = std::time::Instant::now();
        assert_eq!(
            app.create_missing_children_for_type(fx.items_tid),
            N_PARENTS
        );
        let menu_ms = t3.elapsed().as_millis();
        assert_eq!(app.document.total_records(), N_PARENTS * 2);

        let t4 = std::time::Instant::now();
        app.undo();
        let menu_undo_ms = t4.elapsed().as_millis();
        assert_eq!(app.document.total_records(), N_PARENTS);

        // Limite generoso para build debug (em release fica na casa de dezenas de ms)
        assert!(
            apply_ms < 5_000 && undo_ms < 5_000 && menu_ms < 5_000 && menu_undo_ms < 5_000,
            "regressão de desempenho 10k: apply={apply_ms}ms undo={undo_ms}ms menu={menu_ms}ms menu_undo={menu_undo_ms}ms"
        );
    }
}
