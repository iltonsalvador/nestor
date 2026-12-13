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

//! Popovers e menus unificados (Filtro Excel, Totais Σ, Catálogo de Formatos, Personalizado, Menu de Contexto).
//!
//! Todos os popovers são desenhados em `egui::Area` com `Order::Foreground` e IDs
//! explícitos para isolar foco de teclado e fechamento por `Esc`/clique externo sem
//! interferir nos cliques da grade (`docs/02-interface-e-interacao.md`).

use crate::excel_ui::draw_excel_wizards;
use crate::formula_ui::{draw_formula_help_popover, draw_fx_browser_popover, FormulaTarget};
use crate::icons::{draw_icon, Icon};
use crate::menu::{
    clamp_menu_pos, menu_footer_ok_cancel, menu_item, menu_item_nav, menu_section_label,
    menu_separator, menu_surface_frame, primary_green_button, secondary_button, MenuItem,
};
use crate::prefs::{MAX_GRID_FONT_SIZE, MIN_GRID_FONT_SIZE};
use crate::state::{ActiveDialog, ContextTarget, EditMode, EditorApp, RibbonPopoverKind};
use crate::theme::Palette;
use nestor_core::{
    Alignment, BoolFormat, ColorRgba, CurrencyPosition, DataOp, DateFormat, Decimal, FieldKind,
    ListOption, NaiveDate, NegativeStyle, NumberFormat, Operation, RecordSubtree, ScalarKind,
    SchemaOp, SpecialFormat, Value,
};
use nestor_format::{
    apply_custom_format, format_value_with_locale, localized_to_canonical, parse_user_input,
    resolve_format, validate_custom_format,
};
use nestor_i18n::{fmt1, fmt2, fmt3, Locale};
use nestor_import_export::{build_paste_batch, MAX_IMPORT_BYTES};
use nestor_layout::{
    GridTarget, LayoutMetrics, COLLAPSED_BLOCK_MAX_WIDTH, COLLAPSED_BLOCK_MIN_WIDTH,
    COLLAPSED_BLOCK_WIDTH, MAX_ROW_HEIGHT, MIN_ROW_HEIGHT, ROW_HEIGHT,
};
use nestor_store::Store;
use nestor_view::{
    AggKind, BlockSort, ColumnFilter, FilterCondition, FilterOp, Selection, SortDirection,
};

mod context_menu;
mod dialogs;
mod filter_agg;
mod ribbon_popover;

use context_menu::*;
use dialogs::*;
use filter_agg::*;
use ribbon_popover::*;

pub fn draw_popovers_and_dialogs(ctx: &egui::Context, app: &mut EditorApp, pal: &Palette) {
    draw_ribbon_popover(ctx, app, pal);
    draw_filter_popover(ctx, app, pal);
    draw_agg_popover(ctx, app, pal);
    draw_context_menu(ctx, app, pal);
    draw_column_config_popover(ctx, app, pal);
    draw_custom_format_popover(ctx, app, pal);
    draw_fx_browser_popover(ctx, app, pal);
    draw_formula_help_popover(ctx, app, pal);
    draw_active_dialog(ctx, app, pal);
    draw_import_history_window(ctx, app, pal);
    draw_excel_wizards(ctx, app, pal);
}

fn tri_state_checkbox(ui: &mut egui::Ui, state: Option<bool>, label: &str, pal: &Palette) -> bool {
    let w = 135.0;
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 20.0), egui::Sense::click());
    let box_r = egui::Rect::from_min_size(
        egui::pos2(rect.left() + 2.0, rect.center().y - 7.0),
        egui::vec2(14.0, 14.0),
    );
    let filled = state.is_some();
    ui.painter().rect(
        box_r,
        egui::CornerRadius::same(3),
        if filled { pal.accent } else { pal.band_odd },
        egui::Stroke::new(
            1.0_f32,
            if filled {
                pal.accent
            } else {
                pal.ribbon_border
            },
        ),
        egui::StrokeKind::Inside,
    );
    if state == Some(true) {
        draw_icon(
            ui.painter(),
            box_r.shrink(2.0),
            Icon::Check,
            egui::Color32::WHITE,
        );
    } else if state == Some(false) {
        draw_icon(
            ui.painter(),
            box_r.shrink(2.0),
            Icon::CheckIndeterminate,
            egui::Color32::WHITE,
        );
    }
    ui.painter().text(
        egui::pos2(box_r.right() + 6.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        label,
        pal.fonts.body_font(),
        pal.text_primary,
    );
    resp.clicked()
}

fn custom_checkbox(ui: &mut egui::Ui, checked: bool, label: &str, pal: &Palette) -> bool {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(215.0, 20.0), egui::Sense::click());
    let box_r = egui::Rect::from_min_size(
        egui::pos2(rect.left() + 2.0, rect.center().y - 6.5),
        egui::vec2(13.0, 13.0),
    );
    ui.painter().rect(
        box_r,
        egui::CornerRadius::same(3),
        if checked { pal.accent } else { pal.band_odd },
        egui::Stroke::new(
            1.0_f32,
            if checked {
                pal.accent
            } else {
                pal.ribbon_border
            },
        ),
        egui::StrokeKind::Inside,
    );
    if checked {
        draw_icon(
            ui.painter(),
            box_r.shrink(1.8),
            Icon::Check,
            egui::Color32::WHITE,
        );
    }
    let clip = ui.painter().with_clip_rect(rect);
    clip.text(
        egui::pos2(box_r.right() + 6.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        label,
        pal.fonts.body_font(),
        pal.text_primary,
    );
    resp.clicked()
}

fn color_swatch_btn(
    ui: &mut egui::Ui,
    col: ColorRgba,
    name: &str,
    selected: bool,
    pal: &Palette,
) -> bool {
    let size = egui::vec2(18.0, 18.0);
    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
    let stroke = if selected {
        egui::Stroke::new(2.0_f32, pal.accent)
    } else if resp.hovered() {
        egui::Stroke::new(1.5_f32, pal.text_primary)
    } else {
        egui::Stroke::new(1.0_f32, pal.ribbon_border)
    };
    ui.painter().rect(
        rect,
        egui::CornerRadius::same(2),
        EditorApp::to_color32(col),
        stroke,
        egui::StrokeKind::Inside,
    );
    let hex = format!("#{:02X}{:02X}{:02X}", col.0[0], col.0[1], col.0[2]);
    resp.on_hover_text(format!("{name} ({hex})")).clicked()
}

fn parse_hex_color(raw: &str) -> Option<ColorRgba> {
    let hex = raw.trim().strip_prefix('#').unwrap_or(raw.trim());
    if hex.len() != 6 || !hex.is_ascii() {
        return None;
    }
    let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
    let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
    let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
    Some(ColorRgba::new(r, g, b, 255))
}

pub(crate) fn localized_import_history_mode<'a>(
    mode: &'a str,
    ex: &'a nestor_i18n::ExcelStrings,
) -> &'a str {
    match mode {
        "novo" | "new" => &ex.history_mode_new,
        "incrementar" | "append" => &ex.history_mode_append,
        "mesclar" | "merge" => &ex.history_mode_merge,
        "cli-incrementar" | "cli-append" => &ex.history_mode_cli_append,
        "cli-mesclar" | "cli-merge" => &ex.history_mode_cli_merge,
        _ => mode,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_hex_color_rejects_multibyte_utf8_without_panic() {
        assert_eq!(parse_hex_color("€€"), None);
        assert_eq!(parse_hex_color("中文"), None);
        assert_eq!(parse_hex_color("#€€"), None);
        assert_eq!(
            parse_hex_color("#112233"),
            Some(ColorRgba::new(0x11, 0x22, 0x33, 255))
        );
    }

    #[test]
    fn import_history_window_renders_without_active_dialog() {
        let mut app = EditorApp::new_with_prefs(
            nestor_i18n::Locale::PtBr,
            crate::prefs::UserSettings::default(),
            crate::prefs::AppSessionState::default(),
            None,
        );
        let pal = Palette::from_dark_with_fonts(false, app.fonts);
        app.dialog = None;
        app.show_import_history = true;

        let ctx = egui::Context::default();
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            draw_popovers_and_dialogs(ctx, &mut app, &pal);
        });
        assert!(
            ctx.memory(|m| m
                .area_rect(egui::Id::new("import_history_viewer_win"))
                .is_some()),
            "import history window must render even when app.dialog is None"
        );
    }
}
