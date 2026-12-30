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

pub(super) fn draw_ribbon_popover(ctx: &egui::Context, app: &mut EditorApp, pal: &Palette) {
    let t = app.t();
    let Some(mut st) = app.ribbon_popover.take() else {
        return;
    };
    let mut keep_open = true;
    let (est_w, est_h) = match st.kind {
        RibbonPopoverKind::ImportExport => (240.0, 260.0),
        RibbonPopoverKind::PasteSpecial => (240.0, 175.0),
        RibbonPopoverKind::FontFamily => (264.0, 340.0),
        RibbonPopoverKind::FontSize => (148.0, 310.0),
        RibbonPopoverKind::Underline => (210.0, 120.0),
        RibbonPopoverKind::FontDetails => (345.0, 360.0),
        RibbonPopoverKind::TextColor | RibbonPopoverKind::FillColor => (244.0, 310.0),
        RibbonPopoverKind::NumberFormat => (320.0, 520.0),
        RibbonPopoverKind::ConditionalFormat => (300.0, 480.0),
        RibbonPopoverKind::Charts => (272.0, 150.0),
        RibbonPopoverKind::ExtraLevels => (220.0, 200.0),
        RibbonPopoverKind::Totals => (245.0, 280.0),
        RibbonPopoverKind::More => (275.0, 440.0),
        RibbonPopoverKind::Language => (210.0, 90.0),
    };
    let anchor = clamp_menu_pos(ctx, st.anchor_pos, est_w, est_h);

    let resp = egui::Area::new(egui::Id::new("ribbon_unified_popover"))
        .order(egui::Order::Foreground)
        .fixed_pos(anchor)
        .show(ctx, |ui| {
            menu_surface_frame(pal).show(ui, |ui| match st.kind {
                RibbonPopoverKind::PasteSpecial => {
                    ui.set_width(232.0);
                    menu_section_label(ui, &t.clipboard.paste_special, pal);
                    if menu_item(
                        ui,
                        MenuItem::new(&t.clipboard.paste_all)
                            .icon(Icon::Paste)
                            .shortcut("Ctrl+V"),
                        pal,
                    )
                    .1
                    {
                        app.paste_special(crate::clipboard::PasteSpecialMode::All);
                        keep_open = false;
                    }
                    if menu_item(
                        ui,
                        MenuItem::new(&t.clipboard.paste_values)
                            .icon(Icon::Paste)
                            .shortcut("Ctrl+Shift+V"),
                        pal,
                    )
                    .1
                    {
                        app.paste_special(crate::clipboard::PasteSpecialMode::ValuesOnly);
                        keep_open = false;
                    }
                    let has_internal = app.internal_clipboard.is_some();
                    if menu_item(
                        ui,
                        MenuItem::new(&t.clipboard.paste_formulas)
                            .icon(Icon::Fx)
                            .enabled(has_internal)
                            .disabled_tip(&t.clipboard.err_formulas_only_internal),
                        pal,
                    )
                    .1
                    {
                        app.paste_special(crate::clipboard::PasteSpecialMode::FormulasOnly);
                        keep_open = false;
                    }
                    if menu_item(
                        ui,
                        MenuItem::new(&t.clipboard.paste_format)
                            .icon(Icon::Palette)
                            .enabled(has_internal)
                            .disabled_tip(&t.clipboard.err_format_only_internal),
                        pal,
                    )
                    .1
                    {
                        app.paste_special(crate::clipboard::PasteSpecialMode::FormatOnly);
                        keep_open = false;
                    }
                }
                RibbonPopoverKind::FontFamily => {
                    draw_font_family_popover(ui, &mut st, app, pal, &mut keep_open);
                }
                RibbonPopoverKind::FontSize => {
                    draw_font_size_popover(ui, &mut st, app, pal, &mut keep_open);
                }
                RibbonPopoverKind::Underline => {
                    draw_underline_popover(ui, app, pal, &mut keep_open);
                }
                RibbonPopoverKind::FontDetails => {
                    draw_font_details_popover(ui, &mut st, app, pal, &mut keep_open);
                }
                RibbonPopoverKind::ConditionalFormat => {
                    draw_conditional_format_popover(ui, app, pal, &mut keep_open);
                }
                RibbonPopoverKind::Charts => {
                    crate::charts::draw_charts_ribbon_popover(ui, app, pal, &mut keep_open);
                }
                RibbonPopoverKind::ImportExport => {
                    ui.set_width(270.0);
                    menu_section_label(ui, &t.ribbon.sec_recent_files, pal);
                    let recents = app.session_state.recent_files.clone();
                    if recents.is_empty() {
                        ui.horizontal(|ui| {
                            ui.add_space(10.0);
                            ui.label(
                                egui::RichText::new(&t.ribbon.recent_empty)
                                    .size(pal.fonts.small)
                                    .color(pal.text_muted),
                            );
                        });
                    } else {
                        for p in recents {
                            let label = p
                                .file_name()
                                .and_then(|n| n.to_str())
                                .map(str::to_string)
                                .unwrap_or_else(|| p.display().to_string());
                            let (resp, clicked) =
                                menu_item(ui, MenuItem::new(&label).icon(Icon::Clock), pal);
                            resp.on_hover_text(p.display().to_string());
                            if clicked {
                                app.open_path(p);
                                keep_open = false;
                            }
                        }
                        if menu_item(
                            ui,
                            MenuItem::new(&t.ribbon.clear_recent_files).icon(Icon::Eraser),
                            pal,
                        )
                        .1
                        {
                            app.clear_recent_files();
                        }
                    }
                    menu_separator(ui, pal);
                    if menu_item(
                        ui,
                        MenuItem::new(&t.ribbon.imp_excel).icon(Icon::ImportSheet),
                        pal,
                    )
                    .1
                    {
                        app.start_excel_import();
                        keep_open = false;
                    }
                    if menu_item(
                        ui,
                        MenuItem::new(&t.ribbon.imp_json).icon(Icon::ImportSheet),
                        pal,
                    )
                    .1
                    {
                        app.start_json_import();
                        keep_open = false;
                    }
                    if menu_item(
                        ui,
                        MenuItem::new(&t.ribbon.imp_csv).icon(Icon::ImportSheet),
                        pal,
                    )
                    .1
                    {
                        app.start_csv_import();
                        keep_open = false;
                    }
                    if menu_item(
                        ui,
                        MenuItem::new(&t.excel.imp_clipboard).icon(Icon::Paste),
                        pal,
                    )
                    .1
                    {
                        app.start_clipboard_import();
                        keep_open = false;
                    }
                    if menu_item(
                        ui,
                        MenuItem::new(&t.excel.imp_eda_blocks).icon(Icon::BlocksPlus),
                        pal,
                    )
                    .1
                    {
                        app.start_eda_blocks_import();
                        keep_open = false;
                    }
                    if menu_item(
                        ui,
                        MenuItem::new(&t.excel.quick_reimport_last).icon(Icon::ImportSheet),
                        pal,
                    )
                    .1
                    {
                        app.quick_reimport_last_excel();
                        keep_open = false;
                    }
                    if menu_item(
                        ui,
                        MenuItem::new(&t.excel.history_menu_item).icon(Icon::Clock),
                        pal,
                    )
                    .1
                    {
                        app.show_import_history = true;
                        keep_open = false;
                    }
                    menu_separator(ui, pal);
                    if menu_item(
                        ui,
                        MenuItem::new(&t.ribbon.exp_excel).icon(Icon::ExportSheet),
                        pal,
                    )
                    .1
                    {
                        app.start_excel_export();
                        keep_open = false;
                    }
                    if menu_item(
                        ui,
                        MenuItem::new(&t.ribbon.exp_json_all).icon(Icon::ExportSheet),
                        pal,
                    )
                    .1
                    {
                        app.export_json_dialog(false, false);
                        keep_open = false;
                    }
                    if app.sheets.len() > 1 {
                        let all_lbl =
                            format!("{} ({})", t.ribbon.exp_json_all, t.tabs.scope_all_sheets);
                        if menu_item(ui, MenuItem::new(&all_lbl).icon(Icon::ExportSheet), pal).1 {
                            app.export_json_dialog(false, true);
                            keep_open = false;
                        }
                    }
                    if menu_item(
                        ui,
                        MenuItem::new(&t.ribbon.exp_json_visible).icon(Icon::ExportSheet),
                        pal,
                    )
                    .1
                    {
                        app.export_json_dialog(true, false);
                        keep_open = false;
                    }
                    if menu_item(
                        ui,
                        MenuItem::new(&t.ribbon.exp_csv_block).icon(Icon::ExportSheet),
                        pal,
                    )
                    .1
                    {
                        app.dialog = Some(ActiveDialog::CsvExportPick {
                            selected_type: app.document.schema.root_type,
                            delimiter: if app.locale.uses_decimal_comma() {
                                ';'
                            } else {
                                ','
                            },
                            only_visible: true,
                        });
                        keep_open = false;
                    }
                    menu_separator(ui, pal);
                    if menu_item(ui, MenuItem::new(&t.ribbon.save_as).icon(Icon::Save), pal).1 {
                        app.save_as();
                        keep_open = false;
                    }
                }
                RibbonPopoverKind::TextColor | RibbonPopoverKind::FillColor => {
                    let is_fill = st.kind == RibbonPopoverKind::FillColor;
                    let current_col = app.active_resolved_format().and_then(|r| {
                        if is_fill {
                            r.background
                        } else {
                            r.foreground
                        }
                    });
                    ui.set_width(224.0);
                    let reset_lbl = if is_fill {
                        &t.ribbon.color_no_fill
                    } else {
                        &t.ribbon.color_auto
                    };
                    if menu_item(ui, MenuItem::new(reset_lbl).icon(Icon::EraserBrush), pal).1 {
                        app.apply_format_to_selection(|f| {
                            if is_fill {
                                f.background = None;
                            } else {
                                f.foreground = None;
                            }
                        });
                        keep_open = false;
                    }
                    menu_separator(ui, pal);
                    menu_section_label(ui, &t.ribbon.color_theme, pal);
                    let mut picked: Option<ColorRgba> = None;
                    for (r_idx, row) in THEME_COLOR_RGBS.iter().enumerate() {
                        if r_idx == 1 {
                            ui.add_space(3.0);
                        }
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing = egui::vec2(3.0, 0.0);
                            for (c_idx, &rgb) in row.iter().enumerate() {
                                let rgba = ColorRgba::new(rgb[0], rgb[1], rgb[2], 255);
                                let name = &t.colors.theme_names[r_idx][c_idx];
                                if color_swatch_btn(ui, rgba, name, current_col == Some(rgba), pal)
                                {
                                    picked = Some(rgba);
                                }
                            }
                        });
                        ui.add_space(2.0);
                    }
                    menu_section_label(ui, &t.ribbon.color_standard, pal);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing = egui::vec2(3.0, 0.0);
                        for (c_idx, &rgb) in STANDARD_COLOR_RGBS.iter().enumerate() {
                            let rgba = ColorRgba::new(rgb[0], rgb[1], rgb[2], 255);
                            let name = &t.colors.standard_names[c_idx];
                            if color_swatch_btn(ui, rgba, name, current_col == Some(rgba), pal) {
                                picked = Some(rgba);
                            }
                        }
                    });
                    menu_separator(ui, pal);
                    if menu_item(
                        ui,
                        MenuItem::new(&t.ribbon.color_more_hex).icon(Icon::Palette),
                        pal,
                    )
                    .1
                    {
                        st.show_custom = !st.show_custom;
                        if st.show_custom && st.custom_hex.is_empty() {
                            let cur = if is_fill {
                                app.last_fill_color
                            } else {
                                app.last_text_color
                            };
                            st.custom_hex =
                                format!("#{:02X}{:02X}{:02X}", cur.0[0], cur.0[1], cur.0[2]);
                        }
                    }
                    if st.show_custom {
                        ui.horizontal(|ui| {
                            ui.add(
                                egui::TextEdit::singleline(&mut st.custom_hex)
                                    .desired_width(86.0)
                                    .hint_text("#RRGGBB"),
                            );
                            let parsed = parse_hex_color(&st.custom_hex);
                            if let Some(c) = parsed {
                                let (r, _) = ui.allocate_exact_size(
                                    egui::vec2(18.0, 18.0),
                                    egui::Sense::hover(),
                                );
                                ui.painter().rect(
                                    r,
                                    egui::CornerRadius::same(2),
                                    EditorApp::to_color32(c),
                                    egui::Stroke::new(1.0_f32, pal.ribbon_border),
                                    egui::StrokeKind::Inside,
                                );
                            }
                            if ui
                                .add_enabled(
                                    parsed.is_some(),
                                    egui::Button::new(&t.ribbon.color_apply),
                                )
                                .clicked()
                            {
                                picked = parsed;
                            }
                        });
                    }
                    if let Some(col) = picked {
                        if is_fill {
                            app.set_quick_fill_color(col);
                            app.apply_format_to_selection(|f| f.background = Some(col));
                        } else {
                            app.set_quick_text_color(col);
                            app.apply_format_to_selection(|f| f.foreground = Some(col));
                        }
                        keep_open = false;
                    }
                }
                RibbonPopoverKind::NumberFormat => {
                    draw_format_catalog_menu(ui, app, pal, &mut st, &mut keep_open);
                }
                RibbonPopoverKind::ExtraLevels => {
                    ui.set_width(210.0);
                    for lvl in 4..=6 {
                        let lbl = fmt1(&t.ribbon.level_up_to, lvl);
                        if menu_item(
                            ui,
                            MenuItem::new(&lbl).checked(app.active_level_filter == Some(lvl)),
                            pal,
                        )
                        .1
                        {
                            app.view.expand_to_level(&app.document.schema, lvl);
                            app.active_level_filter = Some(lvl);
                            app.rebuild_view_and_layout();
                            keep_open = false;
                        }
                    }
                    menu_separator(ui, pal);
                    if menu_item(
                        ui,
                        MenuItem::new(&t.ribbon.new_root_record).icon(Icon::Plus),
                        pal,
                    )
                    .1
                    {
                        app.insert_root_record();
                        keep_open = false;
                    }
                }
                RibbonPopoverKind::Totals => {
                    ui.set_width(232.0);
                    let active_fid = match &app.view.selection {
                        Some(Selection::Columns(cols)) => cols.first().map(|&(_, f)| f),
                        _ => match app.active_target {
                            Some(GridTarget::Cell(addr)) => Some(addr.field_id),
                            _ => None,
                        },
                    };
                    if let Some(fid) = active_fid {
                        let col_name = app
                            .document
                            .schema
                            .find_field(fid)
                            .map(|(_, f)| f.name.clone())
                            .unwrap_or_else(|| t.address_bar.fallback_column.clone());
                        menu_section_label(ui, &fmt1(&t.ribbon.totals_of, col_name), pal);
                        let active = app.view.aggregations.get(&fid).cloned().unwrap_or_default();
                        for &kind in AggKind::all() {
                            if menu_item(
                                ui,
                                MenuItem::new(app.agg_kind_label(kind))
                                    .checked(active.contains(&kind)),
                                pal,
                            )
                            .1
                            {
                                app.toggle_column_agg(fid, kind);
                            }
                        }
                    } else {
                        ui.label(&t.ribbon.totals_select_hint);
                    }
                    menu_separator(ui, pal);
                    if menu_item(
                        ui,
                        MenuItem::new(&t.ribbon.totals_include_hidden)
                            .checked(app.view.include_filtered_in_totals),
                        pal,
                    )
                    .1
                    {
                        app.view.include_filtered_in_totals = !app.view.include_filtered_in_totals;
                        app.rebuild_view_and_layout();
                    }
                }
                RibbonPopoverKind::More => {
                    ui.set_width(260.0);
                    if menu_item(
                        ui,
                        MenuItem::new(&t.ribbon.new_root_record).icon(Icon::Plus),
                        pal,
                    )
                    .1
                    {
                        app.insert_root_record();
                        keep_open = false;
                    }
                    if app.view.has_hidden_records() {
                        let n = app.view.hidden_records.len();
                        let lbl = fmt1(&t.ribbon.more_unhide_rows, n);
                        if menu_item(ui, MenuItem::new(&lbl).icon(Icon::Eye), pal).1 {
                            app.unhide_all_records();
                            keep_open = false;
                        }
                    }
                    if menu_item(
                        ui,
                        MenuItem::new(&t.ribbon.more_clear_all_filters)
                            .icon(Icon::FilterClear)
                            .enabled(app.view.has_active_filters())
                            .disabled_tip(&t.filter.none_option),
                        pal,
                    )
                    .1
                    {
                        app.view.clear_all_filters();
                        app.rebuild_view_and_layout_responsive(Some(ctx));
                        keep_open = false;
                    }
                    menu_separator(ui, pal);
                    if menu_item(
                        ui,
                        MenuItem::new(&t.ribbon.more_include_hidden_totals)
                            .checked(app.view.include_filtered_in_totals),
                        pal,
                    )
                    .1
                    {
                        app.view.include_filtered_in_totals = !app.view.include_filtered_in_totals;
                        app.rebuild_view_and_layout_responsive(Some(ctx));
                    }
                    if menu_item(
                        ui,
                        MenuItem::new(&t.ribbon.more_toggle_hints).checked(app.show_ribbon_hints),
                        pal,
                    )
                    .1
                    {
                        app.show_ribbon_hints = !app.show_ribbon_hints;
                        app.save_prefs();
                    }
                    if menu_item(
                        ui,
                        MenuItem::new(&t.ribbon.more_native_decorations)
                            .checked(app.native_decorations),
                        pal,
                    )
                    .1
                    {
                        app.set_native_decorations(ctx, !app.native_decorations);
                    }
                    if menu_item(
                        ui,
                        MenuItem::new(&t.ribbon.more_number_system)
                            .checked(app.number_locale_follow_system),
                        pal,
                    )
                    .1
                    {
                        app.number_locale_follow_system = !app.number_locale_follow_system;
                        app.update_quick_summary();
                        app.save_prefs();
                    }
                    menu_separator(ui, pal);
                    menu_section_label(ui, &t.ribbon.more_grid_font, pal);
                    let cur_pt = app.grid_font_size.unwrap_or(pal.fonts.body);
                    ui.horizontal(|ui| {
                        ui.add_space(24.0);
                        if ui
                            .add_enabled(
                                cur_pt > MIN_GRID_FONT_SIZE + 0.1,
                                egui::Button::new("−").min_size(egui::vec2(24.0, 20.0)),
                            )
                            .clicked()
                        {
                            app.set_grid_font_override(
                                ctx,
                                Some((cur_pt - 1.0).clamp(MIN_GRID_FONT_SIZE, MAX_GRID_FONT_SIZE)),
                                app.grid_monospace,
                            );
                        }
                        ui.label(format!("{cur_pt:.0} pt"));
                        if ui
                            .add_enabled(
                                cur_pt + 0.1 < MAX_GRID_FONT_SIZE,
                                egui::Button::new("+").min_size(egui::vec2(24.0, 20.0)),
                            )
                            .clicked()
                        {
                            app.set_grid_font_override(
                                ctx,
                                Some((cur_pt + 1.0).clamp(MIN_GRID_FONT_SIZE, MAX_GRID_FONT_SIZE)),
                                app.grid_monospace,
                            );
                        }
                        if ui
                            .add_enabled(
                                app.grid_font_size.is_some(),
                                egui::Button::new(&t.ribbon.more_grid_font_reset),
                            )
                            .clicked()
                        {
                            app.set_grid_font_override(ctx, None, app.grid_monospace);
                        }
                    });
                    if menu_item(
                        ui,
                        MenuItem::new(&t.ribbon.more_grid_mono).checked(app.grid_monospace),
                        pal,
                    )
                    .1
                    {
                        app.set_grid_font_override(ctx, app.grid_font_size, !app.grid_monospace);
                    }
                    menu_separator(ui, pal);
                    menu_section_label(ui, &t.ribbon.more_ui_font_source, pal);
                    if menu_item(
                        ui,
                        MenuItem::new(&t.ribbon.more_ui_font_system)
                            .checked(app.font_source == crate::prefs::FontSource::System),
                        pal,
                    )
                    .1
                    {
                        app.set_font_source(ctx, crate::prefs::FontSource::System);
                    }
                    if menu_item(
                        ui,
                        MenuItem::new(&t.ribbon.more_ui_font_embedded)
                            .checked(app.font_source == crate::prefs::FontSource::Embedded),
                        pal,
                    )
                    .1
                    {
                        app.set_font_source(ctx, crate::prefs::FontSource::Embedded);
                    }
                    menu_separator(ui, pal);
                    menu_section_label(ui, &t.ribbon.more_collapsed_width, pal);
                    let cw = app.collapsed_block_width;
                    ui.horizontal(|ui| {
                        ui.add_space(24.0);
                        if ui
                            .add_enabled(
                                cw > COLLAPSED_BLOCK_MIN_WIDTH + 0.1,
                                egui::Button::new("−").min_size(egui::vec2(24.0, 20.0)),
                            )
                            .clicked()
                        {
                            app.set_collapsed_block_width(cw - 2.0, true);
                        }
                        ui.label(format!("{cw:.0} px"));
                        if ui
                            .add_enabled(
                                cw + 0.1 < COLLAPSED_BLOCK_MAX_WIDTH,
                                egui::Button::new("+").min_size(egui::vec2(24.0, 20.0)),
                            )
                            .clicked()
                        {
                            app.set_collapsed_block_width(cw + 2.0, true);
                        }
                        if ui
                            .add_enabled(
                                (cw - COLLAPSED_BLOCK_WIDTH).abs() > 0.5,
                                egui::Button::new(&t.ribbon.more_grid_font_reset),
                            )
                            .clicked()
                        {
                            app.set_collapsed_block_width(COLLAPSED_BLOCK_WIDTH, true);
                        }
                    });
                    menu_separator(ui, pal);
                    if menu_item(
                        ui,
                        MenuItem::new(&t.dashboard.more_browser_settings).icon(Icon::Globe),
                        pal,
                    )
                    .1
                    {
                        app.open_dashboard_browser_settings();
                        keep_open = false;
                    }
                    menu_separator(ui, pal);
                    if menu_item(
                        ui,
                        MenuItem::new(&t.ribbon.more_about)
                            .icon(Icon::QuestionMark)
                            .shortcut("F1"),
                        pal,
                    )
                    .1
                    {
                        app.open_about();
                        keep_open = false;
                    }
                }
                RibbonPopoverKind::Language => {
                    ui.set_width(196.0);
                    for &loc in Locale::all() {
                        let lbl = format!("{} ({})", loc.native_name(), loc.short_badge());
                        if menu_item(ui, MenuItem::new(&lbl).checked(app.locale == loc), pal).1 {
                            app.set_locale(loc);
                            keep_open = false;
                        }
                    }
                }
            });
        });

    if st.just_opened {
        st.just_opened = false;
    } else {
        let clicked_outside = ctx.input(|i| i.pointer.any_pressed() || i.pointer.any_click())
            && !resp.response.rect.contains(ctx.input(|i| {
                i.pointer
                    .interact_pos()
                    .or_else(|| i.pointer.hover_pos())
                    .unwrap_or(egui::Pos2::ZERO)
            }));
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) || clicked_outside {
            keep_open = false;
        }
    }

    if !keep_open && ctx.input(|i| i.pointer.any_down() || i.pointer.any_click()) {
        app.suppress_grid_click_until_release = true;
    }

    if keep_open {
        app.ribbon_popover = Some(st);
    }
}

/// Menu reorganizado do catálogo de formatos (Seção 16: R98–R114) com prévia ao vivo e rodapé de escopo.
pub(super) fn draw_format_catalog_menu(
    ui: &mut egui::Ui,
    app: &mut EditorApp,
    pal: &Palette,
    st: &mut crate::state::RibbonPopoverState,
    keep_open: &mut bool,
) {
    let t = app.t();
    let loc = app.number_locale();
    let active_res = app.active_resolved_format();
    let sample_num = match app.active_target {
        Some(GridTarget::Cell(addr)) => {
            match app.view_cache.eval_cell_as_value(&app.document, addr) {
                v @ Value::Number(_) => v,
                _ => Value::Number(Decimal::parse_canonical("1234.56").unwrap()),
            }
        }
        _ => Value::Number(Decimal::parse_canonical("1234.56").unwrap()),
    };
    let sample_date = match app.active_target {
        Some(GridTarget::Cell(addr)) => {
            match app.view_cache.eval_cell_as_value(&app.document, addr) {
                v @ Value::Date(_) => v,
                _ => Value::Date(NaiveDate::from_ymd(2026, 11, 10).unwrap()),
            }
        }
        _ => Value::Date(NaiveDate::from_ymd(2026, 11, 10).unwrap()),
    };

    let preview_num = |nf: &NumberFormat| -> String {
        let mut r = resolve_format(None, None, ScalarKind::Number);
        r.number_format = nf.clone();
        format_value_with_locale(&sample_num, &r, loc)
    };
    let preview_date = |df: &DateFormat, val: &Value| -> String {
        let mut r = resolve_format(None, None, ScalarKind::Date);
        r.date_format = df.clone();
        format_value_with_locale(val, &r, loc)
    };

    ui.set_width(305.0);
    egui::ScrollArea::vertical()
        .max_height(430.0)
        .show(ui, |ui| {
            // 1. Geral
            menu_section_label(ui, &t.ribbon.sec_general, pal);
            let p_gen = preview_num(&NumberFormat::General);
            if menu_item(
                ui,
                MenuItem::new(&t.ribbon.num_general)
                    .shortcut(&p_gen)
                    .checked(active_res.as_ref().is_some_and(|r| {
                        !r.force_text
                            && r.custom_format.is_none()
                            && matches!(r.number_format, NumberFormat::General)
                    })),
                pal,
            )
            .1
            {
                app.apply_number_format_to_selection(NumberFormat::General);
                *keep_open = false;
            }

            // 2. Número
            menu_separator(ui, pal);
            menu_section_label(ui, &t.ribbon.sec_number, pal);
            let num_items = [
                (t.ribbon.num_integer.as_str(), NumberFormat::Integer),
                (t.ribbon.num_decimal_2.as_str(), NumberFormat::Decimal(2)),
                (
                    t.ribbon.num_thousands.as_str(),
                    NumberFormat::Thousands {
                        decimals: 2,
                        negative: NegativeStyle::Minus,
                    },
                ),
                (
                    t.ribbon.num_percent.as_str(),
                    NumberFormat::Percent { decimals: 2 },
                ),
                (
                    t.ribbon.num_scientific.as_str(),
                    NumberFormat::Scientific { decimals: 2 },
                ),
                (t.ribbon.num_fraction.as_str(), NumberFormat::Fraction),
            ];
            for (lbl, nf) in num_items {
                let pv = preview_num(&nf);
                let checked = active_res.as_ref().is_some_and(|r| r.number_format == nf);
                if menu_item(ui, MenuItem::new(lbl).shortcut(&pv).checked(checked), pal).1 {
                    app.apply_number_format_to_selection(nf);
                    *keep_open = false;
                }
            }

            // 3. Moeda
            menu_separator(ui, pal);
            menu_section_label(ui, &t.ribbon.sec_currency, pal);
            let cur_nf = NumberFormat::currency(t.ribbon.currency_symbol.clone(), 2);
            let p_cur = preview_num(&cur_nf);
            if menu_item(
                ui,
                MenuItem::new(&t.ribbon.num_currency)
                    .shortcut(&p_cur)
                    .checked(
                        active_res
                            .as_ref()
                            .is_some_and(|r| r.number_format == cur_nf),
                    ),
                pal,
            )
            .1
            {
                app.apply_number_format_to_selection(cur_nf);
                *keep_open = false;
            }
            let acc_nf = NumberFormat::Accounting {
                symbol: t.ribbon.currency_symbol.clone(),
                decimals: 2,
            };
            let p_acc = preview_num(&acc_nf);
            if menu_item(
                ui,
                MenuItem::new(&t.ribbon.num_accounting)
                    .shortcut(&p_acc)
                    .checked(
                        active_res
                            .as_ref()
                            .is_some_and(|r| r.number_format == acc_nf),
                    ),
                pal,
            )
            .1
            {
                app.apply_number_format_to_selection(acc_nf);
                *keep_open = false;
            }
            if menu_item(
                ui,
                MenuItem::new(&t.ribbon.num_other_currencies)
                    .submenu(true)
                    .checked(st.active_submenu == Some(1)),
                pal,
            )
            .1
            {
                st.active_submenu = if st.active_submenu == Some(1) {
                    None
                } else {
                    Some(1)
                };
            }
            if st.active_submenu == Some(1) {
                for (sym, lbl) in [
                    ("R$", t.ribbon.currency_brl.as_str()),
                    ("US$", t.ribbon.currency_usd.as_str()),
                    ("€", t.ribbon.currency_eur.as_str()),
                    ("£", t.ribbon.currency_gbp.as_str()),
                ] {
                    let nf = NumberFormat::Currency {
                        symbol: sym.into(),
                        decimals: 2,
                        position: CurrencyPosition::Prefix,
                        negative: NegativeStyle::RedParens,
                    };
                    let pv = preview_num(&nf);
                    if menu_item(ui, MenuItem::new(lbl).shortcut(&pv), pal).1 {
                        app.apply_number_format_to_selection(nf);
                        *keep_open = false;
                    }
                }
            }

            // 4. Data e hora
            menu_separator(ui, pal);
            menu_section_label(ui, &t.ribbon.sec_date_time, pal);
            let date_items = [
                (
                    t.ribbon.date_pt_br.as_str(),
                    DateFormat::PtBr,
                    sample_date.clone(),
                ),
                (
                    t.ribbon.date_short_year.as_str(),
                    DateFormat::PtBrShortYear,
                    sample_date.clone(),
                ),
                (
                    t.ribbon.date_day_month_name.as_str(),
                    DateFormat::DayMonthNameYear,
                    sample_date.clone(),
                ),
                (
                    t.ribbon.date_long.as_str(),
                    DateFormat::LongPtBr,
                    sample_date.clone(),
                ),
                (
                    t.ribbon.date_weekday.as_str(),
                    DateFormat::WeekdayDayMonth,
                    sample_date.clone(),
                ),
                (
                    t.ribbon.date_month_short_year.as_str(),
                    DateFormat::MonthShortYear,
                    sample_date.clone(),
                ),
                (
                    t.ribbon.date_iso.as_str(),
                    DateFormat::Iso,
                    sample_date.clone(),
                ),
                (
                    t.ribbon.date_time_hm.as_str(),
                    DateFormat::TimeHm,
                    Value::Time(14 * 3600 + 30 * 60),
                ),
                (
                    t.ribbon.date_time_hms.as_str(),
                    DateFormat::TimeHms,
                    Value::Time(14 * 3600 + 30 * 60 + 5),
                ),
                (
                    t.ribbon.date_datetime.as_str(),
                    DateFormat::DateTimePtBr,
                    Value::DateTime {
                        date: NaiveDate::from_ymd(2026, 11, 10).unwrap(),
                        seconds: 14 * 3600 + 30 * 60,
                    },
                ),
                (
                    t.ribbon.date_duration.as_str(),
                    DateFormat::DurationHms,
                    Value::Duration(32 * 3600 + 15 * 60),
                ),
            ];
            for (lbl, df, ex_val) in date_items {
                let pv = preview_date(&df, &ex_val);
                let checked = active_res.as_ref().is_some_and(|r| r.date_format == df);
                if menu_item(
                    ui,
                    MenuItem::new(lbl)
                        .icon(Icon::Clock)
                        .shortcut(&pv)
                        .checked(checked),
                    pal,
                )
                .1
                {
                    app.apply_date_format_to_selection(df);
                    *keep_open = false;
                }
            }

            // 5. Texto e lógicos
            menu_separator(ui, pal);
            menu_section_label(ui, &t.ribbon.sec_text_bool, pal);
            if menu_item(
                ui,
                MenuItem::new(&t.ribbon.num_text)
                    .checked(active_res.as_ref().is_some_and(|r| r.force_text)),
                pal,
            )
            .1
            {
                app.apply_force_text_to_selection();
                *keep_open = false;
            }
            for (lbl, bf) in [
                (t.ribbon.num_bool_yesno.as_str(), BoolFormat::YesNo),
                (t.ribbon.num_bool_truefalse.as_str(), BoolFormat::TrueFalse),
                (t.ribbon.num_bool_checkbox.as_str(), BoolFormat::Checkbox),
            ] {
                if menu_item(
                    ui,
                    MenuItem::new(lbl).checked(
                        active_res
                            .as_ref()
                            .is_some_and(|r| r.bool_format == Some(bf)),
                    ),
                    pal,
                )
                .1
                {
                    app.apply_bool_format_to_selection(bf);
                    *keep_open = false;
                }
            }

            // 6. Especiais
            menu_separator(ui, pal);
            if menu_item(
                ui,
                MenuItem::new(&t.ribbon.num_specials)
                    .submenu(true)
                    .checked(st.active_submenu == Some(2)),
                pal,
            )
            .1
            {
                st.active_submenu = if st.active_submenu == Some(2) {
                    None
                } else {
                    Some(2)
                };
            }
            if st.active_submenu == Some(2) {
                for (lbl, sf, ic) in [
                    (
                        t.ribbon.num_cpf.as_str(),
                        SpecialFormat::Cpf,
                        Icon::DashedRect,
                    ),
                    (
                        t.ribbon.num_cnpj.as_str(),
                        SpecialFormat::Cnpj,
                        Icon::DashedRect,
                    ),
                    (
                        t.ribbon.num_cep.as_str(),
                        SpecialFormat::Cep,
                        Icon::DashedRect,
                    ),
                    (
                        t.ribbon.num_phone.as_str(),
                        SpecialFormat::PhoneBr,
                        Icon::DashedRect,
                    ),
                    (
                        t.ribbon.num_url.as_str(),
                        SpecialFormat::Url,
                        Icon::LinkChain,
                    ),
                ] {
                    if menu_item(
                        ui,
                        MenuItem::new(lbl).icon(ic).checked(
                            active_res
                                .as_ref()
                                .is_some_and(|r| r.special_format == Some(sf)),
                        ),
                        pal,
                    )
                    .1
                    {
                        app.apply_special_format_to_selection(sf);
                        *keep_open = false;
                    }
                }
            }

            // 7. Meus formatos (R110) + Personalizado… (R107, arquivo-level T02)
            if !app.workbook_custom_formats.is_empty() {
                menu_separator(ui, pal);
                menu_section_label(ui, &t.ribbon.sec_my_formats, pal);
                let saved = app.workbook_custom_formats.clone();
                for cf in saved {
                    let pv = apply_custom_format(&sample_num, &cf.canonical, loc).text;
                    if menu_item(
                        ui,
                        MenuItem::new(&cf.name).shortcut(&pv).checked(
                            active_res.as_ref().and_then(|r| r.custom_format.as_ref())
                                == Some(&cf.canonical),
                        ),
                        pal,
                    )
                    .1
                    {
                        app.apply_custom_format_to_selection(cf.canonical);
                        *keep_open = false;
                    }
                }
            }

            menu_separator(ui, pal);
            if menu_item(
                ui,
                MenuItem::new(&t.context_menu.interpret_column).icon(Icon::Check),
                pal,
            )
            .1
            {
                app.interpret_active_column_type_and_format();
                *keep_open = false;
            }
            if menu_item(
                ui,
                MenuItem::new(&t.ribbon.num_custom).icon(Icon::ColumnGear),
                pal,
            )
            .1
            {
                app.open_custom_format_popover(st.anchor_pos);
                *keep_open = false;
            }
        });

    // Rodapé explícito de escopo (R114)
    menu_separator(ui, pal);
    let scope_txt = match &app.view.selection {
        Some(Selection::Columns(cols)) if !cols.is_empty() => {
            let cname = app
                .document
                .schema
                .find_field(cols[0].1)
                .map(|(_, f)| f.name.as_str())
                .unwrap_or(&t.address_bar.fallback_column);
            fmt1(&t.ribbon.num_scope_col, cname)
        }
        _ => fmt1(
            &t.ribbon.num_scope_cells,
            app.selected_cell_addresses().len().max(1),
        ),
    };
    ui.label(
        egui::RichText::new(scope_txt)
            .size(pal.fonts.small)
            .color(pal.text_muted),
    );
}
