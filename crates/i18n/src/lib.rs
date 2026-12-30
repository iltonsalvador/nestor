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

//! Internacionalização (`pt-BR`, `en`, `es`, `fr` e `zh-CN`) para o aplicativo `nestor` (Nested Data Editor).
//!
//! Os pacotes JSON são embutidos no binário via `include_str!` e desserializados uma
//! única vez sob demanda com `OnceLock`, aplicando fallback automático para inglês (`en`)
//! em qualquer chave ausente.

use serde::{Deserialize, Serialize};
use std::sync::OnceLock;

const PT_BR_JSON: &str = include_str!("../locales/pt-BR.json");
const EN_JSON: &str = include_str!("../locales/en.json");
const ES_JSON: &str = include_str!("../locales/es.json");
const FR_JSON: &str = include_str!("../locales/fr.json");
const ZH_CN_JSON: &str = include_str!("../locales/zh-CN.json");

static PT_BR_BUNDLE: OnceLock<Translations> = OnceLock::new();
static EN_BUNDLE: OnceLock<Translations> = OnceLock::new();
static ES_BUNDLE: OnceLock<Translations> = OnceLock::new();
static FR_BUNDLE: OnceLock<Translations> = OnceLock::new();
static ZH_CN_BUNDLE: OnceLock<Translations> = OnceLock::new();

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum Locale {
    PtBr,
    En,
    Es,
    Fr,
    ZhCn,
}

impl Locale {
    #[must_use]
    pub const fn all() -> &'static [Self] {
        &[Self::PtBr, Self::En, Self::Es, Self::Fr, Self::ZhCn]
    }

    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::PtBr => "pt-BR",
            Self::En => "en",
            Self::Es => "es",
            Self::Fr => "fr",
            Self::ZhCn => "zh-CN",
        }
    }

    #[must_use]
    pub const fn short_badge(self) -> &'static str {
        match self {
            Self::PtBr => "PT-BR",
            Self::En => "EN",
            Self::Es => "ES",
            Self::Fr => "FR",
            Self::ZhCn => "ZH-CN",
        }
    }

    #[must_use]
    pub const fn native_name(self) -> &'static str {
        match self {
            Self::PtBr => "Português (Brasil)",
            Self::En => "English",
            Self::Es => "Español",
            Self::Fr => "Français",
            Self::ZhCn => "简体中文",
        }
    }

    #[must_use]
    pub const fn uses_decimal_comma(self) -> bool {
        matches!(self, Self::PtBr | Self::Es | Self::Fr)
    }

    #[must_use]
    pub const fn from_is_en(is_en: bool) -> Self {
        if is_en {
            Self::En
        } else {
            Self::PtBr
        }
    }

    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::PtBr => Self::En,
            Self::En => Self::Es,
            Self::Es => Self::Fr,
            Self::Fr => Self::ZhCn,
            Self::ZhCn => Self::PtBr,
        }
    }

    #[must_use]
    pub fn from_tag(tag: &str) -> Option<Self> {
        let norm = tag
            .trim()
            .split('.')
            .next()
            .unwrap_or("")
            .split('@')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase()
            .replace('_', "-");
        if norm == "pt" || norm.starts_with("pt-") {
            Some(Self::PtBr)
        } else if norm == "en" || norm.starts_with("en-") {
            Some(Self::En)
        } else if norm == "es" || norm.starts_with("es-") {
            Some(Self::Es)
        } else if norm == "fr" || norm.starts_with("fr-") {
            Some(Self::Fr)
        } else if norm == "zh" || norm.starts_with("zh-") {
            Some(Self::ZhCn)
        } else {
            None
        }
    }

    /// Detecta idioma por `--lang <tag>` / `--lang=<tag>` nos argumentos ou variáveis de ambiente (`NESTOR_LANG`, `LC_ALL`, `LC_MESSAGES`, `LANG`).
    #[must_use]
    pub fn detect(cli_args: &[String]) -> Self {
        let mut iter = cli_args.iter().skip(1);
        while let Some(arg) = iter.next() {
            if let Some(val) = arg.strip_prefix("--lang=") {
                if let Some(loc) = Self::from_tag(val) {
                    return loc;
                }
            } else if arg == "--lang" {
                if let Some(val) = iter.next() {
                    if let Some(loc) = Self::from_tag(val) {
                        return loc;
                    }
                }
            }
        }
        for var in ["NESTOR_LANG", "LC_ALL", "LC_MESSAGES", "LANG"] {
            if let Ok(val) = std::env::var(var) {
                if let Some(loc) = Self::from_tag(&val) {
                    return loc;
                }
            }
        }
        Self::En
    }

    #[must_use]
    pub fn strings(self) -> &'static Translations {
        match self {
            Self::PtBr => PT_BR_BUNDLE.get_or_init(|| {
                Translations::from_json_with_en_fallback(PT_BR_JSON)
                    .expect("valid pt-BR locale JSON")
            }),
            Self::En => EN_BUNDLE.get_or_init(|| {
                Translations::from_json_str(EN_JSON).expect("valid en locale JSON")
            }),
            Self::Es => ES_BUNDLE.get_or_init(|| {
                Translations::from_json_with_en_fallback(ES_JSON).expect("valid es locale JSON")
            }),
            Self::Fr => FR_BUNDLE.get_or_init(|| {
                Translations::from_json_with_en_fallback(FR_JSON).expect("valid fr locale JSON")
            }),
            Self::ZhCn => ZH_CN_BUNDLE.get_or_init(|| {
                Translations::from_json_with_en_fallback(ZH_CN_JSON)
                    .expect("valid zh-CN locale JSON")
            }),
        }
    }
}

#[must_use]
pub fn fmt1(template: &str, a: impl std::fmt::Display) -> String {
    template.replace("{0}", &a.to_string())
}

#[must_use]
pub fn fmt2(template: &str, a: impl std::fmt::Display, b: impl std::fmt::Display) -> String {
    template
        .replace("{0}", &a.to_string())
        .replace("{1}", &b.to_string())
}

#[must_use]
pub fn fmt3(
    template: &str,
    a: impl std::fmt::Display,
    b: impl std::fmt::Display,
    c: impl std::fmt::Display,
) -> String {
    template
        .replace("{0}", &a.to_string())
        .replace("{1}", &b.to_string())
        .replace("{2}", &c.to_string())
}

#[must_use]
pub fn fmt4(
    template: &str,
    a: impl std::fmt::Display,
    b: impl std::fmt::Display,
    c: impl std::fmt::Display,
    d: impl std::fmt::Display,
) -> String {
    template
        .replace("{0}", &a.to_string())
        .replace("{1}", &b.to_string())
        .replace("{2}", &c.to_string())
        .replace("{3}", &d.to_string())
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Translations {
    pub app: AppStrings,
    pub title_bar: TitleBarStrings,
    pub ribbon: RibbonStrings,
    pub address_bar: AddressBarStrings,
    pub grid: GridStrings,
    pub filter: FilterStrings,
    pub aggregations: AggregationStrings,
    pub context_menu: ContextMenuStrings,
    pub colors: ColorStrings,
    pub dialogs: DialogStrings,
    pub status_bar: StatusBarStrings,
    pub messages: MessageStrings,
    pub errors: ErrorStrings,
    pub schema_defaults: SchemaDefaultStrings,
    pub formulas: FormulaStrings,
    pub excel: ExcelStrings,
    pub format: FormatStrings,
    pub cli: CliStrings,
    pub font_ui: FontUiStrings,
    pub conditional: ConditionalStrings,
    pub charts: ChartStrings,
    pub clipboard: ClipboardStrings,
    pub tabs: TabStrings,
    pub dashboard: DashboardStrings,
}

impl Translations {
    pub fn from_json_str(raw: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(raw)
    }

    /// Desserializa um pacote de idioma aplicando fallback recursivo para o inglês (`en.json`)
    /// em qualquer chave ausente.
    pub fn from_json_with_en_fallback(raw: &str) -> Result<Self, serde_json::Error> {
        let mut base: serde_json::Value = serde_json::from_str(EN_JSON)?;
        let overlay: serde_json::Value = serde_json::from_str(raw)?;
        merge_json_values(&mut base, overlay);
        serde_json::from_value(base)
    }
}

fn merge_json_values(base: &mut serde_json::Value, overlay: serde_json::Value) {
    match (base, overlay) {
        (serde_json::Value::Object(b_map), serde_json::Value::Object(o_map)) => {
            for (k, o_val) in o_map {
                if o_val.is_null() {
                    continue;
                }
                if let Some(b_val) = b_map.get_mut(&k) {
                    merge_json_values(b_val, o_val);
                } else {
                    b_map.insert(k, o_val);
                }
            }
        }
        (_, serde_json::Value::Null) => {}
        (b, o) => *b = o,
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppStrings {
    pub name: String,
    pub display_title: String,
    pub description: String,
    pub untitled: String,
    pub file_filter_name: String,
    pub theme_system: String,
    pub theme_light: String,
    pub theme_dark: String,
    pub kind_text: String,
    pub kind_number: String,
    pub kind_date: String,
    pub kind_boolean: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TitleBarStrings {
    pub save_tooltip: String,
    pub undo_tooltip: String,
    pub redo_tooltip: String,
    pub theme_btn: String,
    pub theme_tooltip: String,
    pub lang_tooltip: String,
    pub min_tooltip: String,
    pub max_tooltip: String,
    pub restore_tooltip: String,
    pub close_tooltip: String,
    pub about_tooltip: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RibbonStrings {
    pub group_file: String,
    pub new: String,
    pub new_tip: String,
    pub open: String,
    pub open_tip: String,
    pub save: String,
    pub save_dirty: String,
    pub save_tip: String,
    pub imp_exp: String,
    pub imp_exp_tip: String,
    pub group_clipboard: String,
    pub copy: String,
    pub copy_tip: String,
    pub paste: String,
    pub paste_tip: String,
    pub group_font: String,
    pub bold_symbol: String,
    pub bold_tip: String,
    pub italic_symbol: String,
    pub italic_tip: String,
    pub text_color_apply_tip: String,
    pub text_color_pick_tip: String,
    pub fill_color_apply_tip: String,
    pub fill_color_pick_tip: String,
    pub clear_format: String,
    pub clear_format_tip: String,
    pub group_alignment: String,
    pub align_left_tip: String,
    pub align_center_tip: String,
    pub align_right_tip: String,
    pub wrap_text: String,
    pub wrap_text_tip: String,
    pub group_number: String,
    pub fmt_date: String,
    pub fmt_currency: String,
    pub fmt_decimal: String,
    pub fmt_integer: String,
    pub fmt_general: String,
    pub fmt_tip: String,
    pub decimal_btn: String,
    pub decimal_tip: String,
    pub date_btn: String,
    pub date_tip: String,
    pub group_nested: String,
    pub collapse_all: String,
    pub collapse_all_tip: String,
    pub expand_all: String,
    pub expand_all_tip: String,
    pub to_level: String,
    pub more_levels_tip: String,
    pub group_data_totals: String,
    pub totals: String,
    pub totals_tip: String,
    pub clear_filters: String,
    pub clear_filters_tip: String,
    pub more_options_tip: String,
    pub hint_edit_prefix: String,
    pub hint_edit_bold1: String,
    pub hint_edit_mid: String,
    pub hint_edit_bold2: String,
    pub hint_edit_suffix: String,
    pub hint_nav_prefix: String,
    pub hint_nav_bold1: String,
    pub hint_nav_mid: String,
    pub hint_ctx_prefix: String,
    pub hint_ctx_bold1: String,
    pub hint_ctx_mid: String,
    pub imp_excel: String,
    pub imp_json: String,
    pub imp_csv: String,
    pub exp_excel: String,
    pub exp_json_all: String,
    pub exp_json_visible: String,
    pub exp_csv_block: String,
    pub save_as: String,
    pub currency_brl: String,
    pub currency_usd: String,
    pub currency_eur: String,
    pub currency_gbp: String,
    pub color_no_fill: String,
    pub color_auto: String,
    pub color_theme: String,
    pub color_standard: String,
    pub color_more_hex: String,
    pub color_apply: String,
    pub num_general: String,
    pub num_integer: String,
    pub num_decimal_2: String,
    pub num_currency: String,
    pub currency_symbol: String,
    pub date_pt_br: String,
    pub date_month_year: String,
    pub date_iso: String,
    pub date_short_year: String,
    pub date_day_month_name: String,
    pub date_long: String,
    pub date_weekday: String,
    pub date_month_short_year: String,
    pub date_year_only: String,
    pub date_time_hm: String,
    pub date_time_hms: String,
    pub date_datetime: String,
    pub date_duration: String,
    pub pct_btn: String,
    pub pct_tip: String,
    pub thousands_btn: String,
    pub thousands_tip: String,
    pub dec_inc_tip: String,
    pub dec_dec_tip: String,
    pub num_thousands: String,
    pub num_percent: String,
    pub num_scientific: String,
    pub num_accounting: String,
    pub num_other_currencies: String,
    pub num_fraction: String,
    pub num_text: String,
    pub num_bool_yesno: String,
    pub num_bool_truefalse: String,
    pub num_bool_checkbox: String,
    pub num_specials: String,
    pub num_cpf: String,
    pub num_cnpj: String,
    pub num_cep: String,
    pub num_phone: String,
    pub num_url: String,
    pub num_my_formats: String,
    pub num_custom: String,
    pub num_scope_col: String,
    pub num_scope_cells: String,
    pub sec_general: String,
    pub sec_number: String,
    pub sec_currency: String,
    pub sec_date_time: String,
    pub sec_text_bool: String,
    pub sec_specials: String,
    pub sec_my_formats: String,
    pub group_cols: String,
    pub group_cols_tip: String,
    pub ungroup_cols: String,
    pub ungroup_cols_tip: String,
    pub level_up_to: String,
    pub new_root_record: String,
    pub totals_of: String,
    pub totals_select_hint: String,
    pub totals_include_hidden: String,
    pub more_unhide_rows: String,
    pub more_clear_all_filters: String,
    pub more_include_hidden_totals: String,
    pub more_toggle_hints: String,
    pub more_hide_hints_tip: String,
    pub more_native_decorations: String,
    pub more_grid_font: String,
    pub more_grid_font_reset: String,
    pub more_grid_mono: String,
    pub more_ui_font_source: String,
    pub more_ui_font_system: String,
    pub more_ui_font_embedded: String,
    pub more_number_system: String,
    pub more_zoom_label: String,
    pub more_language: String,
    pub more_about: String,
    pub sec_recent_files: String,
    pub recent_empty: String,
    pub clear_recent_files: String,
    pub more_collapsed_width: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AddressBarStrings {
    pub no_selection: String,
    pub selected_count: String,
    pub col_single: String,
    pub col_multi: String,
    pub fallback_column: String,
    pub fallback_collection: String,
    pub fallback_block: String,
    pub add_in: String,
    pub collapsed_item: String,
    pub value_label: String,
    pub input_hint: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GridStrings {
    pub subtotal_default: String,
    pub subtotal_named: String,
    pub subtotal_numbered: String,
    pub add_child_slot: String,
    pub fallback_item: String,
    pub height_badge: String,
    pub width_badge: String,
    pub empty_schema_hint: String,
    pub no_records_yet: String,
    pub add_first_record: String,
    pub block_collapsed_badge: String,
    pub add_column_placeholder: String,
    pub grand_total_with_hidden: String,
    pub grand_total_visible: String,
    pub new_collection_ghost: String,
    pub default_collection_name: String,
    pub default_col_prefix: String,
    pub collapse_block_tip: String,
    pub expand_block_tip: String,
    pub collapsed_label_tip: String,
    pub collapsed_pill_tip: String,
    pub drag_block_tip: String,
    pub drag_block_invalid_tip: String,
    pub insert_col_here_tip: String,
    pub inline_col_empty_err: String,
    pub inline_col_dup_err: String,
    pub inline_block_empty_err: String,
    pub group_collapse_tip: String,
    pub group_level_tip: String,
    pub group_hidden_marker_tip: String,
    pub undo_btn: String,
    pub toast_deleted_col: String,
    pub toast_deleted_cols: String,
    pub toast_deleted_block: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FilterStrings {
    pub title_named: String,
    pub title_default: String,
    pub sort_az: String,
    pub sort_za: String,
    pub clear_column_filter: String,
    pub condition_label: String,
    pub none_option: String,
    pub value_hint: String,
    pub operators_hint: String,
    pub search_hint: String,
    pub select_all: String,
    pub empty_search_keyword: String,
    pub empty_item: String,
    pub show_empty_parents: String,
    pub cancel: String,
    pub ok: String,
    pub op_eq: String,
    pub op_ne: String,
    pub op_gt: String,
    pub op_ge: String,
    pub op_lt: String,
    pub op_le: String,
    pub op_contains: String,
    pub op_is_empty: String,
    pub op_not_empty: String,
    pub sec_sort: String,
    pub sec_filter: String,
    pub condition_submenu: String,
    pub root_parent_disabled_tip: String,
    pub selected_summary: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AggregationStrings {
    pub title: String,
    pub include_hidden: String,
    pub close: String,
    pub count: String,
    pub sum: String,
    pub avg: String,
    pub min: String,
    pub max: String,
    pub distinct: String,
    pub short_count: String,
    pub short_sum: String,
    pub short_avg: String,
    pub short_min: String,
    pub short_max: String,
    pub short_distinct: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContextMenuStrings {
    pub cut: String,
    pub copy_tsv: String,
    pub paste: String,
    pub clear_content: String,
    pub clear_cell_format: String,
    pub ignore_data_bar_cell: String,
    pub restore_data_bar_cell: String,
    pub format_or_change_type: String,
    pub record_bar_title: String,
    pub fallback_record: String,
    pub insert_above: String,
    pub insert_below: String,
    pub insert_at_end: String,
    pub insert_child: String,
    pub select_record: String,
    pub copy_record: String,
    pub paste_in_record: String,
    pub row_height: String,
    pub fit_content: String,
    pub hide_row: String,
    pub unhide_rows: String,
    pub delete_with_children: String,
    pub delete_record: String,
    pub delete_shortcut_fmt: String,
    pub sorted_insert_hint: String,
    pub select_column: String,
    pub copy_column: String,
    pub paste_in_column: String,
    pub clear_column_format: String,
    pub interpret_column: String,
    pub rename_column: String,
    pub change_column_type: String,
    pub totals_ellipsis: String,
    pub remove_column_ellipsis: String,
    pub add_column: String,
    pub add_child_collection: String,
    pub default_first_col_name: String,
    pub rename_block: String,
    pub expand_block: String,
    pub collapse_block: String,
    pub remove_block: String,
    pub insert_new_root: String,
    pub group_columns: String,
    pub ungroup_columns: String,
    pub ungroup_all_block: String,
    pub group_summary_left: String,
    pub group_summary_right: String,
    pub collapse_others: String,
    pub move_block_left: String,
    pub move_block_right: String,
    pub col_config_popover: String,
    pub sec_clipboard: String,
    pub sec_structure: String,
    pub sec_view: String,
    pub sec_danger: String,
    pub sec_format: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ColorStrings {
    pub theme_names: [[String; 10]; 6],
    pub standard_names: [String; 10],
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DialogStrings {
    pub add_field_title: String,
    pub name_label: String,
    pub type_label: String,
    pub add_btn: String,
    pub cancel_btn: String,
    pub rename_field_title: String,
    pub save_btn: String,
    pub change_kind_title: String,
    pub current_type: String,
    pub change_kind_warning: String,
    pub convert_btn: String,
    pub add_collection_title: String,
    pub collection_name_label: String,
    pub first_column_label: String,
    pub create_btn: String,
    pub rename_block_title: String,
    pub delete_field_title: String,
    pub delete_field_confirm: String,
    pub delete_cols_confirm: String,
    pub remove_btn: String,
    pub json_preview_title: String,
    pub file_label: String,
    pub json_root_count: String,
    pub json_type_summary: String,
    pub json_type_conflicts: String,
    pub json_scalar_arrays: String,
    pub json_skip_scalar_arrays: String,
    pub import_btn: String,
    pub csv_preview_title: String,
    pub csv_rows_detected: String,
    pub delimiter_label: String,
    pub semicolon_label: String,
    pub comma_label: String,
    pub csv_columns_label: String,
    pub csv_export_title: String,
    pub csv_export_desc: String,
    pub semicolon_export_label: String,
    pub comma_export_label: String,
    pub export_only_visible: String,
    pub export_btn: String,
    pub paste_extra_title: String,
    pub paste_extra_prompt: String,
    pub paste_extra_yes: String,
    pub paste_extra_only_existing: String,
    pub recovery_title: String,
    pub recovery_prompt: String,
    pub restore_btn: String,
    pub discard_recovery_btn: String,
    pub stale_lock_title: String,
    pub stale_lock_prompt: String,
    pub take_lock_btn: String,
    pub row_height_title: String,
    pub height_px_label: String,
    pub apply_btn: String,
    pub default_height_btn: String,
    pub about_title: String,
    pub about_heading: String,
    pub about_desc: String,
    pub about_subtitle: String,
    pub about_license: String,
    pub about_repo: String,
    pub about_libs: String,
    pub close_btn: String,
    pub about_tab_about: String,
    pub about_tab_license: String,
    pub about_tab_repo: String,
    pub about_tab_libs: String,
    pub about_tab_system: String,
    pub about_copy_link: String,
    pub about_copy_info: String,
    pub about_third_party_btn: String,
    pub about_back_btn: String,
    pub about_system_version: String,
    pub about_system_commit: String,
    pub about_system_date: String,
    pub about_system_os: String,
    pub about_system_gpu: String,
    pub about_system_format: String,
    pub about_copied_msg: String,
    pub col_cfg_title: String,
    pub col_cfg_type: String,
    pub col_cfg_format: String,
    pub col_cfg_decimals: String,
    pub col_cfg_align: String,
    pub col_cfg_list_options: String,
    pub col_cfg_add_option_hint: String,
    pub col_cfg_add_option_btn: String,
    pub col_cfg_unique: String,
    pub col_cfg_unique_none: String,
    pub col_cfg_unique_warn: String,
    pub col_cfg_unique_enforce: String,
    pub col_cfg_unique_scope_block: String,
    pub col_cfg_unique_scope_parent: String,
    pub custom_fmt_title: String,
    pub custom_fmt_code_label: String,
    pub custom_fmt_preview_active: String,
    pub custom_fmt_examples: String,
    pub custom_fmt_save_name_label: String,
    pub custom_fmt_save_btn: String,
    pub custom_fmt_apply_btn: String,
    pub align_short_left: String,
    pub align_short_center: String,
    pub align_short_right: String,
    pub about_third_party_fallback: String,
    pub about_see_repo: String,
    pub about_see_cargo_toml: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StatusBarStrings {
    pub close: String,
    pub counts_filtered: String,
    pub counts_filtered_active: String,
    pub counts_total: String,
    pub fallback_records_plural: String,
    pub unhide_btn: String,
    pub unhide_tip: String,
    pub local_mode: String,
    pub unsaved: String,
    pub saved: String,
    pub undo_pos: String,
    pub quick_count_sum: String,
    pub quick_count: String,
    pub zoom_out_tip: String,
    pub zoom_in_tip: String,
    pub zoom_reset_tip: String,
    pub clear_merge_hl_btn: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MessageStrings {
    pub empty_doc_ready: String,
    pub new_doc_created: String,
    pub cols_short_count: String,
    pub gallery_title: String,
    pub undone: String,
    pub redone: String,
    pub opened_path: String,
    pub legacy_dashboards_discarded: String,
    pub saved_path: String,
    pub rebuilding_view: String,
    pub saved_as_path: String,
    pub saving_in_progress: String,
    pub opening_in_progress: String,
    pub invalid_cell_inline: String,
    pub invalid_cell_bar: String,
    pub op_edit_cell: String,
    pub op_edit_cell_bar: String,
    pub op_new_root: String,
    pub op_new_child: String,
    pub op_clear_cell: String,
    pub op_clear_cells: String,
    pub op_format_col: String,
    pub op_format_cell: String,
    pub op_format_sel: String,
    pub op_clear_col_fmt: String,
    pub op_clear_fmt: String,
    pub copied_tsv: String,
    pub copy_error: String,
    pub clipboard_read_error: String,
    pub op_paste_sel: String,
    pub op_paste_col: String,
    pub op_paste_rows: String,
    pub op_paste_tsv: String,
    pub paste_incompatible_shape: String,
    pub json_imported: String,
    pub json_exported: String,
    pub csv_imported: String,
    pub csv_exported: String,
    pub csv_omitted: String,
    pub op_insert_root_sorted: String,
    pub op_insert_root_after: String,
    pub op_insert_root_before: String,
    pub op_insert_child_sorted: String,
    pub op_insert_child_after: String,
    pub op_insert_child_before: String,
    pub row_height_adjusted: String,
    pub row_hidden: String,
    pub rows_unhidden: String,
    pub op_delete_record: String,
    pub op_delete_records: String,
    pub op_toggle_bool: String,
    pub op_rename_col: String,
    pub op_reorder_cols: String,
    pub op_add_col: String,
    pub op_change_col_type: String,
    pub op_auto_infer_col: String,
    pub op_interpret_col: String,
    pub interpret_col_empty: String,
    pub interpret_col_summary: String,
    pub interpret_col_summary_invalid: String,
    pub op_add_collection: String,
    pub op_rename_block: String,
    pub op_remove_col: String,
    pub op_remove_cols: String,
    pub op_remove_collection: String,
    pub group_invalid_sel: String,
    pub op_group_cols: String,
    pub op_ungroup_cols: String,
    pub op_move_block: String,
    pub op_custom_format: String,
    pub op_list_options: String,
    pub op_field_uniqueness: String,
    pub session_recovered: String,
    pub language_changed: String,
    pub sync_network: String,
    pub sync_folder: String,
    pub sync_remote: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ErrorStrings {
    pub store_locked: String,
    pub store_legacy_version: String,
    pub store_future_version: String,
    pub store_invalid_format: String,
    pub store_corrupted: String,
    pub store_io: String,
    pub store_sqlite: String,
    pub store_serde: String,
    pub ie_size_limit: String,
    pub ie_json: String,
    pub ie_unsupported: String,
    pub ie_csv: String,
    pub ie_type_not_found: String,
    pub ie_xls_unsupported: String,
    pub ie_password_protected: String,
    pub ie_cancelled: String,
    pub ie_excel: String,
    pub ie_io: String,
    pub op_record_not_found: String,
    pub op_schema: String,
    pub op_unique_violation: String,
    pub op_invalid: String,
    pub schema_type_not_found: String,
    pub schema_field_not_found: String,
    pub schema_global_field_not_found: String,
    pub schema_cannot_remove_root: String,
    pub schema_cycle_detected: String,
    pub schema_shared_type_not_allowed: String,
    pub schema_empty_name: String,
    pub schema_duplicate_field_name: String,
    pub schema_incompatible_field_kind: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SchemaDefaultStrings {
    pub root_type_name: String,
    pub fallback_record: String,
    pub fallback_collection: String,
    pub fallback_field: String,
    pub fallback_column_prefix: String,
    pub imported_title: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FormulaCategoryStrings {
    pub aggregation: String,
    pub conditional: String,
    pub logical: String,
    pub lookup: String,
    pub text: String,
    pub date_time: String,
    pub math: String,
    pub statistics: String,
    pub positional: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FormulaErrorEntry {
    pub code: String,
    pub description: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FormulaErrorStrings {
    pub div_zero: FormulaErrorEntry,
    #[serde(rename = "ref")]
    pub r#ref: FormulaErrorEntry,
    #[serde(rename = "type")]
    pub r#type: FormulaErrorEntry,
    pub name: FormulaErrorEntry,
    pub not_found: FormulaErrorEntry,
    pub cycle: FormulaErrorEntry,
    pub value: FormulaErrorEntry,
    pub num: FormulaErrorEntry,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FormulaKeywordsStrings {
    pub bool_true: String,
    pub bool_false: String,
    #[serde(default)]
    pub bool_true_aliases: Vec<String>,
    #[serde(default)]
    pub bool_false_aliases: Vec<String>,
    pub list_display: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FormulaSyntaxStrings {
    pub unclosed_quote: String,
    pub invalid_bracket: String,
    pub invalid_block_quote: String,
    pub invalid_number: String,
    pub unexpected_char: String,
    pub canonical_expected_lparen: String,
    pub canonical_unclosed_rparen: String,
    pub canonical_invalid_field_id: String,
    pub canonical_invalid_collection_id: String,
    pub canonical_expected_scoped: String,
    pub canonical_invalid_type_id: String,
    pub canonical_invalid_scoped_field_id: String,
    pub canonical_unknown_tag: String,
    pub unknown_error_literal: String,
    pub empty_formula: String,
    pub unexpected_trailing_token: String,
    pub unexpected_end: String,
    pub missing_closing_paren: String,
    pub expected_closing_paren: String,
    pub expected_column_after_block: String,
    pub expected_primary: String,
    pub incomplete_block_path: String,
    pub invalid_block_segment: String,
    pub expected_column: String,
    pub unclosed_func_call: String,
    pub wrong_arg_separator: String,
    pub expected_arg_sep_or_paren: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FormulaCompileStrings {
    pub circular_reference: String,
    pub invalid_column_ref: String,
    pub invalid_collection_ref: String,
    pub invalid_block_ref: String,
    pub unknown_column_in_this_block: String,
    pub unknown_name: String,
    pub unknown_function: String,
    pub func_min_args: String,
    pub func_max_args: String,
    pub invalid_scope_ref: String,
    pub unknown_column: String,
    pub scope_expects_block_col: String,
    pub block_not_found: String,
    pub column_not_found_in_block: String,
    pub unrelated_block_use_scope: String,
    pub unknown_block: String,
    pub ambiguous_block: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FormulaFuncStrings {
    pub name: String,
    #[serde(default)]
    pub aliases: Vec<String>,
    pub params: Vec<String>,
    pub description: String,
    pub example: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FormulaStrings {
    pub fx_tooltip: String,
    pub scope_cell_only: String,
    pub scope_whole_column: String,
    pub keep_data_as_overrides: String,
    pub create_missing_children: String,
    pub op_create_missing_children: String,
    pub confirm: String,
    pub cancel: String,
    pub remove_prompt: String,
    pub freeze_values: String,
    pub clear_values: String,
    pub browser_title: String,
    pub browser_search_hint: String,
    pub browser_all_categories: String,
    pub browser_insert: String,
    pub help_title: String,
    pub help_example_label: String,
    pub f1_hint: String,
    pub ctx_duplicate_column: String,
    pub ctx_edit_formula: String,
    pub ctx_remove_formula: String,
    pub ctx_edit_cell_formula: String,
    pub ctx_set_cell_literal: String,
    pub ctx_restore_column_formula: String,
    pub readonly_tooltip: String,
    pub override_literal_tooltip: String,
    pub override_formula_tooltip: String,
    pub header_formula_tooltip: String,
    pub op_set_formula: String,
    pub op_remove_formula: String,
    pub op_set_override: String,
    pub op_clear_override: String,
    pub op_duplicate_col: String,
    pub paste_skipped_readonly: String,
    pub warn_broken_refs: String,
    pub error_count_one: String,
    pub error_count_many: String,
    pub error_jump_tooltip: String,
    pub copy_suffix: String,
    pub categories: FormulaCategoryStrings,
    pub errors: FormulaErrorStrings,
    pub keywords: FormulaKeywordsStrings,
    pub syntax: FormulaSyntaxStrings,
    pub compile: FormulaCompileStrings,
    pub functions: std::collections::HashMap<String, FormulaFuncStrings>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExcelStrings {
    pub imp_title: String,
    pub exp_title: String,
    pub step_origin: String,
    pub step_columns: String,
    pub step_preview: String,
    pub step_done: String,
    pub back: String,
    pub next: String,
    pub finish_import: String,
    pub start_export: String,
    pub cancel: String,
    pub close: String,
    pub sheet_label: String,
    pub has_header: String,
    pub header_row_label: String,
    pub block_name_label: String,
    pub source_col: String,
    pub target_col: String,
    pub col_type: String,
    pub type_general: String,
    pub type_integer: String,
    pub type_decimal: String,
    pub type_currency: String,
    pub type_percent: String,
    pub type_date: String,
    pub type_boolean: String,
    pub preview_rows_info: String,
    pub unsaved_confirm: String,
    pub processing: String,
    pub imp_summary: String,
    pub exp_summary: String,
    pub open_folder: String,
    pub filter_name: String,
    pub exp_options_title: String,
    pub only_visible_rows: String,
    pub only_visible_cols: String,
    pub skip_calculated: String,
    pub step_destination: String,
    pub mode_new_file: String,
    pub mode_append: String,
    pub mode_merge_soon: String,
    pub target_block_label: String,
    pub under_selected_parent: String,
    pub missing_parent_warn: String,
    pub insert_pos_label: String,
    pub insert_at_end: String,
    pub insert_after_sel: String,
    pub import_check: String,
    pub select_all_cols: String,
    pub deselect_all_cols: String,
    pub action_col: String,
    pub action_create_new: String,
    pub action_ignore: String,
    pub formula_col_badge: String,
    pub mixed_col_badge: String,
    pub formula_keep: String,
    pub formula_replace: String,
    pub replace_all_formulas: String,
    pub dup_check_label: String,
    pub dup_check_none: String,
    pub dup_found_warn: String,
    pub switch_to_merge: String,
    pub append_summary: String,
    pub exp_what_label: String,
    pub exp_warn_overrides: String,
    pub exp_warn_orphans: String,
    pub op_excel_append: String,
    pub multi_source_title: String,
    pub source_kind_sheet: String,
    pub source_kind_table: String,
    pub role_label: String,
    pub role_root: String,
    pub role_child_of: String,
    pub parent_source_label: String,
    pub link_col_source: String,
    pub link_col_parent: String,
    pub link_match_stats: String,
    pub orphan_policy_label: String,
    pub orphan_create: String,
    pub orphan_ignore: String,
    pub orphan_error: String,
    pub single_root_hint: String,
    pub tree_preview_label: String,
    pub multi_summary: String,
    pub exp_parent_key_note: String,
    pub exp_parent_key_uid_fallback: String,
    pub exp_warn_empty_keys: String,
    pub mode_merge: String,
    pub op_excel_merge: String,
    pub dirty_opts_label: String,
    pub dirty_merged: String,
    pub dirty_double_header: String,
    pub dirty_totals: String,
    pub dirty_hidden: String,
    pub dirty_leading_zeros: String,
    pub match_keys_label: String,
    pub match_key_uid: String,
    pub allow_update_col: String,
    pub merge_existing_label: String,
    pub merge_ex_overwrite_all: String,
    pub merge_ex_overwrite_non_empty: String,
    pub merge_ex_fill_empty: String,
    pub merge_ex_keep: String,
    pub merge_new_label: String,
    pub merge_new_create: String,
    pub merge_new_ignore: String,
    pub merge_missing_label: String,
    pub merge_miss_keep: String,
    pub merge_miss_delete: String,
    pub merge_delete_confirm: String,
    pub merge_delete_half_warn: String,
    pub error_policy_label: String,
    pub err_pol_abort: String,
    pub err_pol_valid: String,
    pub auto_backup_check: String,
    pub highlight_changes_check: String,
    pub merge_summary_fmt: String,
    pub export_diffs_csv: String,
    pub export_errors_csv: String,
    pub undo_import_btn: String,
    pub profile_section: String,
    pub profile_save_btn: String,
    pub profile_load_label: String,
    pub profile_import_json: String,
    pub profile_export_json: String,
    pub save_reimport_profile: String,
    pub export_uid_all: String,
    pub export_low_mem: String,
    pub history_menu_item: String,
    pub history_title: String,
    pub open_backups_folder: String,
    pub imp_clipboard: String,
    pub imp_eda_blocks: String,
    pub quick_reimport_last: String,
    pub quick_reimport_no_profile: String,
    pub clipboard_empty: String,
    pub eda_blocks_imported: String,
    pub eda_blocks_none: String,
    pub card_name_prefix: String,
    pub card_block_prefix: String,
    pub card_role_prefix: String,
    pub root_hierarchy_caption: String,
    pub link_all_have_parent: String,
    pub link_orphan_hint: String,
    pub link_select_cols_hint: String,
    pub loading_sources: String,
    pub default_sheet_stem: String,
    pub reimport_profile_name: String,
    pub root_badge: String,
    pub truncate_excel_limits: String,
    pub key_uid_uuid: String,
    pub key_seq_id: String,
    pub export_log_heading: String,
    pub default_profile_name: String,
    pub profile_reconcile_summary: String,
    pub keys_count_badge: String,
    pub cols_count_badge: String,
    pub blocks_count_badge: String,
    pub merge_badge_new: String,
    pub merge_badge_updated: String,
    pub merge_badge_deleted: String,
    pub merge_badge_errors: String,
    pub merge_delete_blocked_warn: String,
    pub validation_errors_count: String,
    pub default_errors_csv_name: String,
    pub default_diffs_csv_name: String,
    pub default_profile_json_name: String,
    pub profile_name_for_file: String,
    pub profile_name_default: String,
    pub no_source_selected: String,
    pub dirty_merged_summary: String,
    pub dirty_totals_summary: String,
    pub dirty_hidden_summary: String,
    pub default_sheet_name: String,
    pub invalid_source: String,
    pub history_filter_hint: String,
    pub history_col_file: String,
    pub history_col_mode: String,
    pub history_col_blocks: String,
    pub history_col_new: String,
    pub history_col_updated: String,
    pub history_col_deleted: String,
    pub history_col_backup: String,
    pub history_mode_new: String,
    pub history_mode_append: String,
    pub history_mode_merge: String,
    pub history_mode_cli_append: String,
    pub history_mode_cli_merge: String,
    pub warn_excel_error_cells: String,
    pub warn_invalid_conversion_cells: String,
    pub err_select_parent_first: String,
    pub warn_many_columns_scroll: String,
    pub err_hierarchy_cycle: String,
    pub err_single_root_rule: String,
    pub err_orphan_row_key: String,
    pub err_orphan_row: String,
    pub warn_orphans_ignored: String,
    pub warn_empty_parents_created: String,
    pub err_missing_selected_parent: String,
    pub err_export_rows_limit: String,
    pub err_export_cols_limit: String,
    pub warn_export_long_cells: String,
    pub warn_export_empty_parent_keys: String,
    pub warn_export_rows_truncated: String,
    pub err_export_cols_exceeded: String,
    pub warn_export_xml_stripped: String,
    pub warn_export_pre1900_dates: String,
    pub warn_export_long_numbers: String,
    pub warn_export_cells_truncated: String,
    pub fallback_parent_col: String,
    pub csv_diff_header: String,
    pub csv_diff_new: String,
    pub csv_diff_updated: String,
    pub csv_diff_deleted: String,
    pub csv_diff_ignored: String,
    pub csv_diff_error: String,
    pub csv_val_header: String,
    pub csv_val_error: String,
    pub csv_val_warning: String,
    pub err_merge_needs_key: String,
    pub err_merge_key_formula: String,
    pub err_merge_parent_missing: String,
    pub err_merge_type_mismatch: String,
    pub err_merge_dup_key_sheet: String,
    pub err_merge_multi_match_doc: String,
    pub label_key_col: String,
    pub err_unique_enforce: String,
    pub warn_unique_dup: String,
    pub err_csv_empty: String,
    pub err_csv_no_cols: String,
    pub err_csv_unclosed_quote: String,
    pub err_json_root_empty: String,
    pub err_json_root_array_objects: String,
    pub err_json_root_must_be_obj: String,
    pub warn_json_scalar_array: String,
    pub warn_json_type_conflict: String,
    pub warn_json_struct_conflict: String,
    pub err_mandatory_backup_failed: String,
    pub warn_optional_backup_failed: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FormatStrings {
    pub yes_label: String,
    pub no_label: String,
    pub true_label: String,
    pub false_label: String,
    pub months_short: [String; 12],
    pub months_full: [String; 12],
    pub weekdays_short: [String; 7],
    pub weekdays_full: [String; 7],
    pub long_date_pattern: String,
    pub err_empty_code: String,
    pub err_unclosed_quote: String,
    pub err_unclosed_bracket: String,
    pub err_too_many_sections: String,
    pub err_invalid_bracket_token: String,
    pub err_missing_placeholder: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CliStrings {
    pub usage: String,
    pub error_prefix: String,
    pub missing_import_profile: String,
    pub missing_source: String,
    pub profile_requires_source: String,
    pub source_requires_profile: String,
    pub profile_requires_doc: String,
    pub profile_not_found: String,
    pub profile_no_source: String,
    pub no_readable_sheet: String,
    pub target_block_missing: String,
    pub preview_failed: String,
    pub merge_no_key: String,
    pub op_cli_merge: String,
    pub op_cli_append: String,
    pub merged_summary: String,
    pub appended_summary: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FontUiStrings {
    pub default_family: String,
    pub family_tip: String,
    pub size_tip: String,
    pub grow_tip: String,
    pub shrink_tip: String,
    pub underline_symbol: String,
    pub underline_tip: String,
    pub underline_none: String,
    pub underline_single: String,
    pub underline_double: String,
    pub strike_symbol: String,
    pub strike_tip: String,
    pub more_tip: String,
    pub title: String,
    pub family_label: String,
    pub style_label: String,
    pub size_label: String,
    pub underline_label: String,
    pub effects_label: String,
    pub normal_script: String,
    pub superscript: String,
    pub subscript: String,
    pub preview_label: String,
    pub preview_sample: String,
    pub search_placeholder: String,
    pub loading_fonts: String,
    pub reset_font: String,
    pub recent_section: String,
    pub all_fonts_section: String,
    pub not_installed_badge: String,
    pub size_input_hint: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConditionalStrings {
    pub ribbon_btn: String,
    pub ribbon_tip: String,
    pub menu_title: String,
    pub sec_highlight: String,
    pub sec_data_bars: String,
    pub sec_color_scales: String,
    pub sec_icon_sets: String,
    pub manage_rules: String,
    pub clear_col_rules: String,
    pub clear_all_rules: String,
    pub panel_title: String,
    pub show_all_cols: String,
    pub show_this_col: String,
    pub add_rule: String,
    pub delete_rule: String,
    pub move_up_tip: String,
    pub move_down_tip: String,
    pub stop_if_true: String,
    pub respect_filter: String,
    pub scope_label: String,
    pub scope_block: String,
    pub scope_parent: String,
    pub no_rules: String,
    pub kind_highlight: String,
    pub kind_color_scale: String,
    pub kind_data_bar: String,
    pub kind_icon_set: String,
    pub cond_gt: String,
    pub cond_gte: String,
    pub cond_lt: String,
    pub cond_lte: String,
    pub cond_eq: String,
    pub cond_neq: String,
    pub cond_between: String,
    pub cond_not_between: String,
    pub cond_contains: String,
    pub cond_not_contains: String,
    pub cond_starts: String,
    pub cond_ends: String,
    pub cond_date: String,
    pub cond_blank: String,
    pub cond_not_blank: String,
    pub cond_error: String,
    pub cond_above_avg: String,
    pub cond_below_avg: String,
    pub cond_top_n: String,
    pub cond_bottom_n: String,
    pub cond_top_pct: String,
    pub cond_bottom_pct: String,
    pub cond_duplicate: String,
    pub cond_unique: String,
    pub cond_formula: String,
    pub date_today: String,
    pub date_yesterday: String,
    pub date_tomorrow: String,
    pub date_last7: String,
    pub date_this_month: String,
    pub date_last_month: String,
    pub date_overdue: String,
    pub preset_red: String,
    pub preset_yellow: String,
    pub preset_green: String,
    pub preset_blue: String,
    pub style_section: String,
    pub fill_solid: String,
    pub fill_gradient: String,
    pub show_value: String,
    pub show_icon_only: String,
    pub reverse_order: String,
    pub color_2: String,
    pub color_3: String,
    pub min_label: String,
    pub mid_label: String,
    pub max_label: String,
    pub th_auto: String,
    pub th_number: String,
    pub th_percent: String,
    pub th_percentile: String,
    pub formula_hint: String,
    pub apply_formula: String,
    pub icon_traffic3: String,
    pub icon_traffic3_rim: String,
    pub icon_traffic4: String,
    pub icon_arrows3: String,
    pub icon_arrows4: String,
    pub icon_arrows5: String,
    pub icon_symbols3: String,
    pub icon_flags3: String,
    pub icon_stars3: String,
    pub icon_ratings4: String,
    pub icon_quarters5: String,
    pub op_update_rules: String,
    pub sec_column: String,
    pub sec_rules: String,
    pub sec_condition: String,
    pub sec_scope: String,
    pub sec_format: String,
    pub drag_reorder_tip: String,
    pub toggle_rule_tip: String,
    pub rule_type_label: String,
    pub condition_label: String,
    pub value_label: String,
    pub text_label: String,
    pub period_label: String,
    pub count_label: String,
    pub percent_label: String,
    pub formula_label: String,
    pub scale_points_label: String,
    pub bar_fill_label: String,
    pub icon_style_label: String,
    pub thresholds_label: String,
    pub scope_block_tip: String,
    pub scope_parent_tip: String,
    pub stop_if_true_tip: String,
    pub respect_filter_tip: String,
    pub preview_label: String,
    pub presets_label: String,
    pub style_bold_tip: String,
    pub style_italic_tip: String,
    pub style_underline_single_tip: String,
    pub style_underline_double_tip: String,
    pub style_strike_tip: String,
    pub text_color_label: String,
    pub bg_color_label: String,
    pub bar_color_label: String,
    pub neg_color_label: String,
    pub no_color: String,
    pub sum_top_one: String,
    pub sum_top_many: String,
    pub sum_bottom_one: String,
    pub sum_bottom_many: String,
    pub sum_top_pct: String,
    pub sum_bottom_pct: String,
    pub sum_between: String,
    pub sum_not_between: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChartStrings {
    pub ribbon_btn: String,
    pub ribbon_tip: String,
    pub menu_fill_bar: String,
    pub menu_gantt_block: String,
    pub menu_manage_charts: String,
    pub panel_title: String,
    pub add_gantt: String,
    pub no_charts_hint: String,
    pub block_label: String,
    pub title_label: String,
    pub task_col_label: String,
    pub start_col_label: String,
    pub end_col_label: String,
    pub progress_col_label: String,
    pub none_option: String,
    pub width_label: String,
    pub enabled_label: String,
    pub delete_chart: String,
    pub default_gantt_title: String,
    pub invalid_order_tip: String,
    pub scale_note: String,
    pub legend_done: String,
    pub legend_remaining: String,
    pub legend_zero: String,
    pub op_update_charts: String,
    pub ctx_configure_gantt: String,
    pub ctx_remove_chart: String,
    pub scale_scope_label: String,
    pub scope_within_parent: String,
    pub scope_whole_block: String,
    pub scale_note_whole_block: String,
    pub colors_section: String,
    pub reset_colors: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClipboardStrings {
    pub cut_btn: String,
    pub cut_tip: String,
    pub paste_special: String,
    pub paste_all: String,
    pub paste_values: String,
    pub paste_formulas: String,
    pub paste_format: String,
    pub cut_ready: String,
    pub copied_ready: String,
    pub paste_summary: String,
    pub err_format_only_internal: String,
    pub err_formulas_only_internal: String,
    pub err_incompatible_schema: String,
    pub err_mismatched_col_rows: String,
    pub err_cut_inside_source: String,
    pub err_no_editable_target: String,
    pub conflict_title: String,
    pub conflict_intro: String,
    pub conflict_paste_valid: String,
    pub op_cut_paste: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TabStrings {
    pub default_sheet_prefix: String,
    pub new_tab_tooltip: String,
    pub new_dashboard_tab_tooltip: String,
    pub rename_hint: String,
    pub rename_empty: String,
    pub rename_too_long: String,
    pub rename_invalid_char: String,
    pub rename_duplicate: String,
    pub op_create_sheet: String,
    pub op_rename_sheet: String,
    pub op_reorder_sheet: String,
    pub op_duplicate_sheet: String,
    pub op_sheet_appearance: String,
    pub op_import_new_sheet: String,
    pub status_created_sheet: String,
    pub status_renamed_sheet: String,
    pub status_deleted_sheet: String,
    pub status_duplicated_sheet: String,
    pub loading_sheet: String,
    pub undone_in_sheet: String,
    pub redone_in_sheet: String,
    pub ctx_insert: String,
    pub ctx_rename: String,
    pub ctx_duplicate: String,
    pub ctx_duplicate_full: String,
    pub ctx_duplicate_structure: String,
    pub ctx_color: String,
    pub ctx_color_default: String,
    pub ctx_icon: String,
    pub ctx_icon_none: String,
    pub ctx_move_left: String,
    pub ctx_move_right: String,
    pub ctx_delete: String,
    pub ctx_delete_last_tip: String,
    pub delete_confirm_title: String,
    pub delete_confirm_irreversible: String,
    pub delete_confirm_records: String,
    pub delete_confirm_zero_records: String,
    pub delete_confirm_btn: String,
    pub delete_affected_formulas: String,
    pub delete_affected_dashboard_widgets: String,
    pub delete_rebind_dashboard_label: String,
    pub delete_rebind_keep_unlinked: String,
    pub delete_rebind_to_sheet: String,
    pub list_tooltip: String,
    pub list_search_hint: String,
    pub scroll_left_tip: String,
    pub scroll_right_tip: String,
    pub scope_current_sheet: String,
    pub scope_all_sheets: String,
    pub dest_new_sheet: String,
    pub dest_sheet_label: String,
    pub source_sheet_label: String,
    pub icon_table: String,
    pub icon_finance: String,
    pub icon_calendar: String,
    pub icon_chart: String,
    pub icon_box: String,
    pub icon_people: String,
    pub icon_checklist: String,
    pub icon_gear: String,
    pub icon_star: String,
    pub icon_folder: String,
    pub icon_document: String,
    pub icon_tag: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DashboardStrings {
    pub ribbon_btn: String,
    pub ribbon_tip: String,
    pub more_browser_settings: String,
    pub browser_dialog_title: String,
    pub browser_dialog_desc: String,
    pub browser_opt_auto: String,
    pub browser_opt_auto_hint: String,
    pub browser_opt_system: String,
    pub browser_opt_detected_section: String,
    pub browser_opt_none_detected: String,
    pub browser_opt_custom: String,
    pub browser_custom_path_hint: String,
    pub browser_custom_browse: String,
    pub browser_custom_app_mode: String,
    pub fallback_title: String,
    pub fallback_timeout_desc: String,
    pub fallback_launch_desc: String,
    pub fallback_copy_btn: String,
    pub fallback_copied_msg: String,
    pub fallback_stop_btn: String,
    pub status_starting: String,
    pub status_connected: String,
    pub status_closed: String,
    pub status_ping_received: String,
    pub status_switched_sheet: String,
    pub err_non_data_sheet: String,
    pub err_server_start: String,
    pub delete_confirm_warning: String,
    pub export_cancelled: String,
    pub export_success: String,
    pub export_failed: String,
    pub canvas_open_btn: String,
    pub canvas_widgets_summary: String,
    pub canvas_sources_summary: String,
    pub canvas_empty_hint: String,
    pub canvas_issues_warning: String,
    pub web: DashboardWebStrings,
}

/// Textos traduzidos enviados à interface web do editor de dashboard e embutidos no HTML exportado.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DashboardWebStrings {
    // Viewer (compartilhado entre editor e HTML exportado)
    pub theme_toggle: String,
    pub filter_hint: String,
    pub filtered_by: String,
    pub clear_filter_level: String,
    pub clear_all_filters: String,
    pub empty_dashboard_editor: String,
    pub empty_dashboard_readonly: String,
    pub loading_data: String,
    pub waiting_block_data: String,
    pub select_category_field: String,
    pub configure_gantt_dates: String,
    pub no_records_in_filter: String,
    pub no_valid_dates: String,
    pub unknown_component: String,
    pub badge_missing_block: String,
    pub badge_missing_field: String,
    pub badge_incompatible_kind: String,
    pub issue_missing_block: String,
    pub issue_missing_field: String,
    pub issue_incompatible_kind: String,
    pub issue_generic: String,
    pub default_kpi: String,
    pub default_bar: String,
    pub default_table: String,
    pub default_gantt: String,
    pub records_short: String,
    pub total_with_count: String,
    pub expand: String,
    pub collapse: String,
    pub empty_value: String,
    pub others_label: String,
    pub task_fallback: String,
    pub gantt_inverted_dates: String,
    pub gantt_progress: String,
    pub err_no_decompression: String,
    pub err_load_exported: String,
    pub resize_hint: String,
    pub formula_errors_ignored: String,
    pub filter_criterion_default: String,
    pub filter_criterion_children: String,
    pub prop_filter_by_selected_children: String,
    pub prop_filter_by_selected_children_tip: String,
    pub multi_sheet_filter_notice: String,
    pub prop_source_sheet: String,
    pub source_sheet_prefix: String,
    pub badge_missing_sheet: String,
    pub issue_missing_sheet: String,
    pub export_modal_sheets_list: String,
    // Editor: status, aviso de desatualizado, barra de ferramentas, inspetor, modal e erros
    pub status_initializing: String,
    pub status_connecting: String,
    pub status_connected: String,
    pub status_disconnected: String,
    pub status_host_closed: String,
    pub status_sheet_deleted: String,
    pub status_session_error: String,
    pub stale_badge: String,
    pub btn_add_kpi: String,
    pub btn_add_bar: String,
    pub btn_add_table: String,
    pub btn_add_gantt: String,
    pub btn_undo: String,
    pub btn_redo: String,
    pub chk_respect_filter: String,
    pub chk_respect_filter_tip: String,
    pub btn_save: String,
    pub btn_export_html: String,
    pub btn_ping: String,
    pub inspector_title: String,
    pub inspector_empty: String,
    pub inspector_degraded_hint: String,
    pub prop_dashboard_title: String,
    pub prop_title: String,
    pub prop_title_placeholder: String,
    pub prop_block: String,
    pub prop_aggregation: String,
    pub prop_field: String,
    pub prop_all_records: String,
    pub prop_subtitle: String,
    pub prop_subtitle_placeholder: String,
    pub prop_accent_color: String,
    pub prop_category_axis: String,
    pub prop_value: String,
    pub prop_record_count: String,
    pub prop_orientation: String,
    pub prop_vertical: String,
    pub prop_horizontal: String,
    pub prop_sort: String,
    pub prop_sort_val_desc: String,
    pub prop_sort_val_asc: String,
    pub prop_sort_lbl_asc: String,
    pub prop_sort_lbl_desc: String,
    pub prop_max_bars: String,
    pub prop_group_others: String,
    pub prop_table_root_block: String,
    pub prop_show_totals: String,
    pub prop_gantt_task: String,
    pub prop_none: String,
    pub prop_gantt_start: String,
    pub prop_gantt_end: String,
    pub prop_gantt_progress: String,
    pub prop_col: String,
    pub prop_row: String,
    pub prop_width: String,
    pub prop_height: String,
    pub btn_delete_widget: String,
    pub agg_count: String,
    pub agg_sum: String,
    pub agg_avg: String,
    pub agg_min: String,
    pub agg_max: String,
    pub agg_distinct: String,
    pub export_modal_title: String,
    pub export_modal_summary: String,
    pub export_modal_summary_short: String,
    pub export_modal_hidden_filter_warn: String,
    pub export_modal_issues_warn: String,
    pub export_modal_large_warn: String,
    pub export_modal_cancel: String,
    pub export_modal_confirm: String,
    pub err_bootstrap_invalid: String,
    pub err_auth_response: String,
    pub err_no_session: String,
    pub err_sync_http: String,
    pub err_sync_comm: String,
    pub err_waiting_schema: String,
    pub err_bar_needs_field: String,
    pub err_gantt_needs_fields: String,
    pub err_sheet_deleted_banner: String,
    pub err_host_closed_banner: String,
    pub err_ws_disconnected_banner: String,
    pub action_done: String,
    pub action_failed: String,
    // Paletas de cores por função (Onda 5, D28A)
    pub btn_palettes: String,
    pub palette_modal_title: String,
    pub palette_new: String,
    pub palette_duplicate: String,
    pub palette_delete: String,
    pub palette_import_json: String,
    pub palette_export_json: String,
    pub palette_save_library: String,
    pub palette_apply: String,
    pub palette_builtin_badge: String,
    pub palette_active_badge: String,
    pub palette_name: String,
    pub palette_variant_light: String,
    pub palette_variant_dark: String,
    pub palette_preview_title: String,
    pub palette_contrast_warn: String,
    pub palette_contrast_ok: String,
    pub palette_role_background: String,
    pub palette_role_surface: String,
    pub palette_role_text: String,
    pub palette_role_accent: String,
    pub palette_role_positive: String,
    pub palette_role_negative: String,
    pub palette_role_neutral: String,
    pub palette_role_series: String,
    pub palette_role_scales_seq: String,
    pub palette_role_scales_div: String,
    pub palette_add_series: String,
    pub palette_remove_series: String,
    pub palette_import_ok: String,
    pub palette_import_err: String,
    pub palette_saved_ok: String,
    pub color_mode_role: String,
    pub color_mode_fixed: String,
    pub color_reset_to_role: String,
    pub prop_bar_color: String,
    pub prop_gantt_done_color: String,
    pub prop_gantt_remaining_color: String,
    pub prop_gantt_zero_color: String,
    /// Chaves extensíveis de catálogo/recursos das Ondas 6–11 (verificadas nos 5 idiomas).
    #[serde(default)]
    pub catalog: std::collections::BTreeMap<String, String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_locale_packages_parse_cleanly() {
        for &loc in Locale::all() {
            let t = loc.strings();
            assert_eq!(t.app.name, "nestor", "locale {}", loc.code());
            assert!(!t.app.description.is_empty(), "locale {}", loc.code());
            assert!(!t.ribbon.group_file.is_empty(), "locale {}", loc.code());
        }
    }

    #[test]
    fn partial_locale_falls_back_to_english() {
        let partial = r#"{
            "app": {
                "untitled": "Sin título"
            },
            "ribbon": {
                "save": "Guardar"
            }
        }"#;
        let merged = Translations::from_json_with_en_fallback(partial).unwrap();
        let en = Locale::En.strings();
        assert_eq!(merged.app.untitled, "Sin título");
        assert_eq!(merged.ribbon.save, "Guardar");
        assert_eq!(merged.app.name, en.app.name);
        assert_eq!(merged.ribbon.open, en.ribbon.open);
        assert_eq!(
            merged.formulas.functions["SUM"].name,
            en.formulas.functions["SUM"].name
        );
    }

    #[test]
    fn placeholders_match_across_all_locales() {
        let en_val: serde_json::Value = serde_json::from_str(EN_JSON).unwrap();

        fn check_node(loc: &str, path: &str, a: &serde_json::Value, b: &serde_json::Value) {
            match (a, b) {
                (serde_json::Value::Object(ma), serde_json::Value::Object(mb)) => {
                    assert_eq!(ma.len(), mb.len(), "key count mismatch at {loc}:{path}");
                    for (k, va) in ma {
                        let vb = mb
                            .get(k)
                            .unwrap_or_else(|| panic!("missing key {path}.{k} in {loc}"));
                        check_node(loc, &format!("{path}.{k}"), va, vb);
                    }
                }
                (serde_json::Value::Array(aa), serde_json::Value::Array(ab)) => {
                    let allow_var_len = path.ends_with(".aliases")
                        || path.ends_with(".bool_true_aliases")
                        || path.ends_with(".bool_false_aliases");
                    if !allow_var_len {
                        assert_eq!(aa.len(), ab.len(), "array len mismatch at {loc}:{path}");
                        for (idx, (va, vb)) in aa.iter().zip(ab.iter()).enumerate() {
                            check_node(loc, &format!("{path}[{idx}]"), va, vb);
                        }
                    } else {
                        for (idx, va) in aa.iter().enumerate() {
                            assert!(va.is_string(), "expected string at en:{path}[{idx}]");
                        }
                        for (idx, vb) in ab.iter().enumerate() {
                            assert!(vb.is_string(), "expected string at {loc}:{path}[{idx}]");
                        }
                    }
                }
                (serde_json::Value::String(sa), serde_json::Value::String(sb)) => {
                    for ph in ["{0}", "{1}", "{2}", "{3}"] {
                        assert_eq!(
                            sa.contains(ph),
                            sb.contains(ph),
                            "placeholder {ph} mismatch at {loc}:{path}: en='{sa}' vs {loc}='{sb}'"
                        );
                    }
                }
                _ => panic!("type mismatch at {loc}:{path}"),
            }
        }

        for (name, raw) in [
            ("pt-BR", PT_BR_JSON),
            ("es", ES_JSON),
            ("fr", FR_JSON),
            ("zh-CN", ZH_CN_JSON),
        ] {
            let val: serde_json::Value =
                serde_json::from_str(raw).unwrap_or_else(|e| panic!("invalid JSON in {name}: {e}"));
            check_node(name, "root", &en_val, &val);
        }
    }

    #[test]
    fn locale_tag_and_cli_detection() {
        assert_eq!(Locale::from_tag("pt_BR.UTF-8"), Some(Locale::PtBr));
        assert_eq!(Locale::from_tag("pt-BR"), Some(Locale::PtBr));
        assert_eq!(Locale::from_tag("pt"), Some(Locale::PtBr));
        assert_eq!(Locale::from_tag("en_US.UTF-8"), Some(Locale::En));
        assert_eq!(Locale::from_tag("en"), Some(Locale::En));
        assert_eq!(Locale::from_tag("es"), Some(Locale::Es));
        assert_eq!(Locale::from_tag("es_ES.UTF-8"), Some(Locale::Es));
        assert_eq!(Locale::from_tag("fr"), Some(Locale::Fr));
        assert_eq!(Locale::from_tag("fr_FR.UTF-8"), Some(Locale::Fr));
        assert_eq!(Locale::from_tag("zh-CN"), Some(Locale::ZhCn));
        assert_eq!(Locale::from_tag("zh_CN.UTF-8"), Some(Locale::ZhCn));
        assert_eq!(Locale::from_tag("zh-Hans"), Some(Locale::ZhCn));
        assert_eq!(Locale::from_tag("de"), None);

        let args_pt = vec!["nestor".into(), "--lang=pt-BR".into()];
        assert_eq!(Locale::detect(&args_pt), Locale::PtBr);

        let args_en = vec!["nestor".into(), "--lang".into(), "en".into()];
        assert_eq!(Locale::detect(&args_en), Locale::En);

        let args_es = vec!["nestor".into(), "--lang=es".into()];
        assert_eq!(Locale::detect(&args_es), Locale::Es);

        let args_fr = vec!["nestor".into(), "--lang=fr".into()];
        assert_eq!(Locale::detect(&args_fr), Locale::Fr);

        let args_zh = vec!["nestor".into(), "--lang=zh-CN".into()];
        assert_eq!(Locale::detect(&args_zh), Locale::ZhCn);
    }
}
