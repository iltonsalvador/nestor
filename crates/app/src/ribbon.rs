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

//! Barra de título estilo Excel e faixa de comandos compacta com grupos visuais separados.

use crate::state::{EditorApp, RibbonPopoverKind};
use crate::theme::Palette;
use nestor_core::{Alignment, DateFormat, NumberFormat, ScalarKind};
use nestor_i18n::{fmt1, Locale};

pub fn draw_title_bar(ui: &mut egui::Ui, app: &mut EditorApp, pal: &Palette) {
    let t = app.t();
    let frame = egui::Frame::new()
        .fill(pal.title_bar_bg)
        .inner_margin(egui::Margin::symmetric(10, 4));

    frame.show(ui, |ui| {
        let row_h = (pal.fonts.body + 10.0).max(24.0);
        let btn_h = (pal.fonts.body + 8.0).max(22.0);
        let row_rect = ui.allocate_space(egui::vec2(ui.available_width(), row_h)).1;
        let mut left_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(row_rect)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        left_ui.spacing_mut().item_spacing = egui::vec2(4.0, 0.0);

        let btn_fill = egui::Color32::from_rgba_unmultiplied(255, 255, 255, 36);
        if left_ui
            .add(
                egui::Button::new(
                    egui::RichText::new("💾")
                        .size(pal.fonts.body)
                        .color(egui::Color32::WHITE),
                )
                .fill(btn_fill)
                .stroke(egui::Stroke::NONE)
                .min_size(egui::vec2(24.0, btn_h)),
            )
            .on_hover_text(&t.title_bar.save_tooltip)
            .clicked()
        {
            app.save();
        }
        if left_ui
            .add_enabled(
                app.history.can_undo(),
                egui::Button::new(
                    egui::RichText::new("↶")
                        .size(pal.fonts.body)
                        .color(egui::Color32::WHITE),
                )
                .fill(btn_fill)
                .stroke(egui::Stroke::NONE)
                .min_size(egui::vec2(24.0, btn_h)),
            )
            .on_hover_text(&t.title_bar.undo_tooltip)
            .clicked()
        {
            app.undo();
        }
        if left_ui
            .add_enabled(
                app.history.can_redo(),
                egui::Button::new(
                    egui::RichText::new("↷")
                        .size(pal.fonts.body)
                        .color(egui::Color32::WHITE),
                )
                .fill(btn_fill)
                .stroke(egui::Stroke::NONE)
                .min_size(egui::vec2(24.0, btn_h)),
            )
            .on_hover_text(&t.title_bar.redo_tooltip)
            .clicked()
        {
            app.redo();
        }

        // Título centralizado
        ui.painter().text(
            row_rect.center(),
            egui::Align2::CENTER_CENTER,
            app.window_title_display(),
            pal.fonts.body_font(),
            egui::Color32::WHITE,
        );

        let mut right_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(row_rect)
                .layout(egui::Layout::right_to_left(egui::Align::Center)),
        );
        right_ui.spacing_mut().item_spacing = egui::vec2(4.0, 0.0);
        if right_ui
            .add(
                egui::Button::new(
                    egui::RichText::new(&t.title_bar.theme_btn)
                        .size(pal.fonts.small)
                        .color(egui::Color32::WHITE),
                )
                .fill(btn_fill)
                .stroke(egui::Stroke::NONE)
                .min_size(egui::vec2(56.0, btn_h)),
            )
            .on_hover_text(fmt1(
                &t.title_bar.theme_tooltip,
                app.theme_mode.localized_label(t),
            ))
            .clicked()
        {
            app.theme_mode = app.theme_mode.next();
        }
        let is_lang_open = app
            .ribbon_popover
            .as_ref()
            .is_some_and(|p| p.kind == RibbonPopoverKind::Language);
        let lang_fill = if is_lang_open {
            egui::Color32::from_rgba_unmultiplied(255, 255, 255, 60)
        } else {
            btn_fill
        };
        let lang_resp = right_ui
            .add(
                egui::Button::new(
                    egui::RichText::new(format!("🌐 {}", app.locale.short_badge()))
                        .size(pal.fonts.small)
                        .color(egui::Color32::WHITE),
                )
                .fill(lang_fill)
                .stroke(egui::Stroke::NONE)
                .min_size(egui::vec2(58.0, btn_h)),
            )
            .on_hover_text(fmt1(&t.title_bar.lang_tooltip, app.locale.native_name()));
        if lang_resp.clicked() {
            app.open_ribbon_popover(RibbonPopoverKind::Language, lang_resp.rect.left_bottom());
        }
    });
}

pub fn draw_ribbon(ui: &mut egui::Ui, app: &mut EditorApp, pal: &Palette) {
    let t = app.t();
    let avail_w = ui.available_width();
    let frame = egui::Frame::new()
        .fill(pal.ribbon_bg)
        .inner_margin(egui::Margin::symmetric(8, 5))
        .stroke(egui::Stroke::new(1.0_f32, pal.ribbon_border));

    frame.show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(5.0, 2.0);

            // 1. Grupo Arquivo
            group_box(ui, &t.ribbon.group_file, pal, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(3.0, 0.0);
                    if ribbon_tall_btn(ui, "📄", &t.ribbon.new, &t.ribbon.new_tip, pal, false)
                        .clicked()
                    {
                        app.new_document();
                    }
                    if ribbon_tall_btn(ui, "📂", &t.ribbon.open, &t.ribbon.open_tip, pal, false)
                        .clicked()
                    {
                        app.open_dialog();
                    }
                    let save_lbl = if app.history.is_dirty() {
                        &t.ribbon.save_dirty
                    } else {
                        &t.ribbon.save
                    };
                    if ribbon_tall_btn(ui, "💾", save_lbl, &t.ribbon.save_tip, pal, true).clicked()
                    {
                        app.save();
                    }
                    let imp_resp = ribbon_tall_btn(
                        ui,
                        "⇄",
                        &t.ribbon.imp_exp,
                        &t.ribbon.imp_exp_tip,
                        pal,
                        app.ribbon_popover
                            .as_ref()
                            .is_some_and(|p| p.kind == RibbonPopoverKind::ImportExport),
                    );
                    if imp_resp.clicked() {
                        app.open_ribbon_popover(
                            RibbonPopoverKind::ImportExport,
                            imp_resp.rect.left_bottom(),
                        );
                    }
                });
            });

            group_sep(ui, pal);

            // 2. Grupo Transferência
            group_box(ui, &t.ribbon.group_clipboard, pal, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(3.0, 0.0);
                    if ribbon_tall_btn(ui, "❐", &t.ribbon.copy, &t.ribbon.copy_tip, pal, false)
                        .clicked()
                    {
                        app.copy_selection();
                    }
                    if ribbon_tall_btn(ui, "📋", &t.ribbon.paste, &t.ribbon.paste_tip, pal, false)
                        .clicked()
                    {
                        app.paste_from_clipboard();
                    }
                });
            });

            group_sep(ui, pal);

            // 3. Grupo Fonte
            if avail_w > 720.0 {
                let resolved = app.active_resolved_format();
                group_box(ui, &t.ribbon.group_font, pal, |ui| {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing = egui::vec2(2.0, 2.0);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing = egui::vec2(2.0, 0.0);
                            let is_bold = resolved.as_ref().is_some_and(|r| r.bold);
                            let is_italic = resolved.as_ref().is_some_and(|r| r.italic);
                            if ui
                                .selectable_label(
                                    is_bold,
                                    egui::RichText::new(&t.ribbon.bold_symbol).strong(),
                                )
                                .on_hover_text(&t.ribbon.bold_tip)
                                .clicked()
                            {
                                app.apply_format_to_selection(|f| f.bold = Some(!is_bold));
                            }
                            if ui
                                .selectable_label(
                                    is_italic,
                                    egui::RichText::new(&t.ribbon.italic_symbol).italics(),
                                )
                                .on_hover_text(&t.ribbon.italic_tip)
                                .clicked()
                            {
                                app.apply_format_to_selection(|f| f.italic = Some(!is_italic));
                            }
                            // Botão dividido Cor do texto [A̲][▾]
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
                                let text_btn = ui
                                    .add(egui::Button::new("").min_size(egui::vec2(22.0, 20.0)))
                                    .on_hover_text(&t.ribbon.text_color_apply_tip);
                                let tr = text_btn.rect;
                                ui.painter().text(
                                    egui::pos2(tr.center().x, tr.top() + 8.0),
                                    egui::Align2::CENTER_CENTER,
                                    "A",
                                    pal.fonts.body_font(),
                                    pal.text_primary,
                                );
                                ui.painter().rect_filled(
                                    egui::Rect::from_min_size(
                                        egui::pos2(tr.left() + 4.0, tr.bottom() - 5.0),
                                        egui::vec2(tr.width() - 8.0, 3.0),
                                    ),
                                    egui::CornerRadius::ZERO,
                                    EditorApp::to_color32(app.last_text_color),
                                );
                                if text_btn.clicked() {
                                    let col = app.last_text_color;
                                    app.apply_format_to_selection(|f| f.foreground = Some(col));
                                }

                                let drop_btn = ui
                                    .add(
                                        egui::Button::new(
                                            egui::RichText::new("▾").size(pal.fonts.small),
                                        )
                                        .min_size(egui::vec2(14.0, 20.0)),
                                    )
                                    .on_hover_text(&t.ribbon.text_color_pick_tip);
                                if drop_btn.clicked() {
                                    app.open_ribbon_popover(
                                        RibbonPopoverKind::TextColor,
                                        tr.left_bottom(),
                                    );
                                }
                            });

                            // Botão dividido Cor de preenchimento [■][▾]
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
                                let fill_btn = ui
                                    .add(egui::Button::new("").min_size(egui::vec2(22.0, 20.0)))
                                    .on_hover_text(&t.ribbon.fill_color_apply_tip);
                                let fr = fill_btn.rect;
                                let swatch = egui::Rect::from_center_size(
                                    fr.center(),
                                    egui::vec2(12.0, 12.0),
                                );
                                ui.painter().rect(
                                    swatch,
                                    egui::CornerRadius::same(1),
                                    EditorApp::to_color32(app.last_fill_color),
                                    egui::Stroke::new(1.0_f32, pal.ribbon_border),
                                    egui::StrokeKind::Inside,
                                );
                                if fill_btn.clicked() {
                                    let col = app.last_fill_color;
                                    app.apply_format_to_selection(|f| f.background = Some(col));
                                }

                                let drop_btn = ui
                                    .add(
                                        egui::Button::new(
                                            egui::RichText::new("▾").size(pal.fonts.small),
                                        )
                                        .min_size(egui::vec2(14.0, 20.0)),
                                    )
                                    .on_hover_text(&t.ribbon.fill_color_pick_tip);
                                if drop_btn.clicked() {
                                    app.open_ribbon_popover(
                                        RibbonPopoverKind::FillColor,
                                        fr.left_bottom(),
                                    );
                                }
                            });
                        });
                        if ui
                            .add(
                                egui::Button::new(
                                    egui::RichText::new(&t.ribbon.clear_format)
                                        .size(pal.fonts.small),
                                )
                                .min_size(egui::vec2(118.0, 18.0)),
                            )
                            .on_hover_text(&t.ribbon.clear_format_tip)
                            .clicked()
                        {
                            app.clear_selection_formats();
                        }
                    });
                });
                group_sep(ui, pal);
            }

            // 4. Grupo Alinhamento
            if avail_w > 820.0 {
                let resolved = app.active_resolved_format();
                group_box(ui, &t.ribbon.group_alignment, pal, |ui| {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing = egui::vec2(2.0, 2.0);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing = egui::vec2(2.0, 0.0);
                            let align = resolved.as_ref().map(|r| r.alignment);
                            if ui
                                .selectable_label(align == Some(Alignment::Left), " ⫷ ")
                                .on_hover_text(&t.ribbon.align_left_tip)
                                .clicked()
                            {
                                app.set_active_alignment(Alignment::Left);
                            }
                            if ui
                                .selectable_label(align == Some(Alignment::Center), " ☰ ")
                                .on_hover_text(&t.ribbon.align_center_tip)
                                .clicked()
                            {
                                app.set_active_alignment(Alignment::Center);
                            }
                            if ui
                                .selectable_label(align == Some(Alignment::Right), " ⫸ ")
                                .on_hover_text(&t.ribbon.align_right_tip)
                                .clicked()
                            {
                                app.set_active_alignment(Alignment::Right);
                            }
                        });
                        let wrap = resolved.as_ref().is_some_and(|r| r.wrap);
                        if ui
                            .selectable_label(
                                wrap,
                                egui::RichText::new(&t.ribbon.wrap_text).size(pal.fonts.small),
                            )
                            .on_hover_text(&t.ribbon.wrap_text_tip)
                            .clicked()
                        {
                            app.apply_format_to_selection(|f| f.wrap = Some(!wrap));
                        }
                    });
                });
                group_sep(ui, pal);
            }

            // 5. Grupo Número
            if avail_w > 940.0 {
                let fmt_label = match (app.active_scalar_kind(), app.active_resolved_format()) {
                    (Some(ScalarKind::Date), _) => &t.ribbon.fmt_date,
                    (_, Some(r)) => match r.number_format {
                        NumberFormat::Currency { .. } => &t.ribbon.fmt_currency,
                        NumberFormat::Decimal(_) => &t.ribbon.fmt_decimal,
                        NumberFormat::Integer => &t.ribbon.fmt_integer,
                        NumberFormat::General => &t.ribbon.fmt_general,
                    },
                    _ => &t.ribbon.fmt_currency,
                };
                group_box(ui, &t.ribbon.group_number, pal, |ui| {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing = egui::vec2(2.0, 2.0);
                        let fmt_btn = ui
                            .add(
                                egui::Button::new(
                                    egui::RichText::new(fmt_label).size(pal.fonts.small),
                                )
                                .min_size(egui::vec2(91.0, 20.0)),
                            )
                            .on_hover_text(&t.ribbon.fmt_tip);
                        if fmt_btn.clicked() {
                            app.open_ribbon_popover(
                                RibbonPopoverKind::NumberFormat,
                                fmt_btn.rect.left_bottom(),
                            );
                        }
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing = egui::vec2(3.0, 0.0);
                            if ui
                                .add(
                                    egui::Button::new(
                                        egui::RichText::new(&t.ribbon.decimal_btn)
                                            .size(pal.fonts.small),
                                    )
                                    .min_size(egui::vec2(44.0, 18.0)),
                                )
                                .on_hover_text(&t.ribbon.decimal_tip)
                                .clicked()
                            {
                                app.apply_number_format_to_selection(NumberFormat::Decimal(2));
                            }
                            if ui
                                .add(
                                    egui::Button::new(
                                        egui::RichText::new(&t.ribbon.date_btn)
                                            .size(pal.fonts.small),
                                    )
                                    .min_size(egui::vec2(44.0, 18.0)),
                                )
                                .on_hover_text(&t.ribbon.date_tip)
                                .clicked()
                            {
                                let df = match app.locale {
                                    Locale::PtBr => DateFormat::PtBr,
                                    Locale::En => DateFormat::Iso,
                                };
                                app.apply_date_format_to_selection(df);
                            }
                        });
                    });
                });
                group_sep(ui, pal);
            }

            // 6. Grupo Estrutura Aninhada
            group_box(ui, &t.ribbon.group_nested, pal, |ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(3.0, 2.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing = egui::vec2(3.0, 0.0);
                        if ui
                            .add(
                                egui::Button::new(
                                    egui::RichText::new(&t.ribbon.collapse_all)
                                        .size(pal.fonts.small),
                                )
                                .min_size(egui::vec2(82.0, 20.0)),
                            )
                            .on_hover_text(&t.ribbon.collapse_all_tip)
                            .clicked()
                        {
                            app.view.collapse_all(&app.document.schema);
                            app.active_level_filter = Some(1);
                            app.rebuild_view_and_layout();
                        }
                        if ui
                            .add(
                                egui::Button::new(
                                    egui::RichText::new(&t.ribbon.expand_all).size(pal.fonts.small),
                                )
                                .min_size(egui::vec2(84.0, 20.0)),
                            )
                            .on_hover_text(&t.ribbon.expand_all_tip)
                            .clicked()
                        {
                            app.view.expand_all();
                            app.active_level_filter = None;
                            app.rebuild_view_and_layout();
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing = egui::vec2(2.0, 0.0);
                        ui.label(
                            egui::RichText::new(&t.ribbon.to_level)
                                .size(pal.fonts.small)
                                .color(pal.text_muted),
                        );
                        for lvl in 1..=3 {
                            let active = app.active_level_filter == Some(lvl);
                            let btn = if active {
                                egui::Button::new(
                                    egui::RichText::new(format!("{lvl}"))
                                        .size(pal.fonts.small)
                                        .color(egui::Color32::WHITE)
                                        .strong(),
                                )
                                .fill(pal.accent)
                                .min_size(egui::vec2(22.0, 18.0))
                            } else {
                                egui::Button::new(
                                    egui::RichText::new(format!("{lvl}")).size(pal.fonts.small),
                                )
                                .min_size(egui::vec2(22.0, 18.0))
                            };
                            if ui.add(btn).clicked() {
                                app.view.expand_to_level(&app.document.schema, lvl);
                                app.active_level_filter = Some(lvl);
                                app.rebuild_view_and_layout();
                            }
                        }
                        let extra_btn = ui
                            .add(
                                egui::Button::new(egui::RichText::new("…").size(pal.fonts.small))
                                    .min_size(egui::vec2(22.0, 18.0)),
                            )
                            .on_hover_text(&t.ribbon.more_levels_tip);
                        if extra_btn.clicked() {
                            app.open_ribbon_popover(
                                RibbonPopoverKind::ExtraLevels,
                                extra_btn.rect.left_bottom(),
                            );
                        }
                    });
                });
            });

            group_sep(ui, pal);

            // 7. Grupo Dados e Totais
            group_box(ui, &t.ribbon.group_data_totals, pal, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(3.0, 0.0);
                    let any_agg = !app.view.aggregations.is_empty();
                    let totals_resp = ribbon_tall_btn(
                        ui,
                        "Σ",
                        &t.ribbon.totals,
                        &t.ribbon.totals_tip,
                        pal,
                        any_agg,
                    );
                    if totals_resp.clicked() {
                        app.open_ribbon_popover(
                            RibbonPopoverKind::Totals,
                            totals_resp.rect.left_bottom(),
                        );
                    }

                    let has_filters = app.view.has_active_filters();
                    if ui
                        .add_enabled(
                            has_filters,
                            tall_button("⧗", &t.ribbon.clear_filters, pal, has_filters),
                        )
                        .on_hover_text(&t.ribbon.clear_filters_tip)
                        .clicked()
                    {
                        app.view.clear_all_filters();
                        app.rebuild_view_and_layout();
                    }

                    let more_resp = ui
                        .add(
                            egui::Button::new(
                                egui::RichText::new("⋯").size(pal.fonts.icon_large).strong(),
                            )
                            .min_size(egui::vec2(34.0, 40.0)),
                        )
                        .on_hover_text(&t.ribbon.more_options_tip);
                    if more_resp.clicked() {
                        app.open_ribbon_popover(
                            RibbonPopoverKind::More,
                            more_resp.rect.left_bottom(),
                        );
                    }
                });
            });

            // 8. Dicas discretas à direita da faixa (quando houver largura)
            if avail_w > 1180.0 {
                group_sep(ui, pal);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(0.0, 1.0);
                    hint_line(
                        ui,
                        &t.ribbon.hint_edit_prefix,
                        &t.ribbon.hint_edit_bold1,
                        &t.ribbon.hint_edit_mid,
                        &t.ribbon.hint_edit_bold2,
                        &t.ribbon.hint_edit_suffix,
                        pal,
                    );
                    hint_line(
                        ui,
                        &t.ribbon.hint_nav_prefix,
                        &t.ribbon.hint_nav_bold1,
                        &t.ribbon.hint_nav_mid,
                        "",
                        "",
                        pal,
                    );
                    hint_line(
                        ui,
                        &t.ribbon.hint_ctx_prefix,
                        &t.ribbon.hint_ctx_bold1,
                        &t.ribbon.hint_ctx_mid,
                        "",
                        "",
                        pal,
                    );
                });
            }
        });
    });
}

fn hint_line(
    ui: &mut egui::Ui,
    prefix: &str,
    bold1: &str,
    mid: &str,
    bold2: &str,
    suffix: &str,
    pal: &Palette,
) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
        ui.label(
            egui::RichText::new(prefix)
                .size(pal.fonts.small)
                .color(pal.text_muted),
        );
        ui.label(
            egui::RichText::new(bold1)
                .size(pal.fonts.small)
                .color(pal.text_primary)
                .strong(),
        );
        if !mid.is_empty() {
            ui.label(
                egui::RichText::new(mid)
                    .size(pal.fonts.small)
                    .color(pal.text_muted),
            );
        }
        if !bold2.is_empty() {
            ui.label(
                egui::RichText::new(bold2)
                    .size(pal.fonts.small)
                    .color(pal.text_primary)
                    .strong(),
            );
        }
        if !suffix.is_empty() {
            ui.label(
                egui::RichText::new(suffix)
                    .size(pal.fonts.small)
                    .color(pal.text_muted),
            );
        }
    });
}

fn group_box(ui: &mut egui::Ui, title: &str, pal: &Palette, content: impl FnOnce(&mut egui::Ui)) {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(2.0, 2.0);
        ui.horizontal(content);
        ui.label(
            egui::RichText::new(title)
                .size(pal.fonts.small)
                .color(pal.text_muted),
        );
    });
}

fn group_sep(ui: &mut egui::Ui, pal: &Palette) {
    let sep_h = (pal.fonts.small * 4.5).max(48.0);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(6.0, sep_h), egui::Sense::hover());
    ui.painter().line_segment(
        [
            egui::pos2(rect.center().x, rect.top() + 2.0),
            egui::pos2(rect.center().x, rect.bottom() - 2.0),
        ],
        egui::Stroke::new(1.0_f32, pal.ribbon_border),
    );
}

fn tall_button<'a>(icon: &str, label: &str, pal: &Palette, highlighted: bool) -> egui::Button<'a> {
    let text = format!("{icon}\n{label}");
    if highlighted {
        egui::Button::new(
            egui::RichText::new(text)
                .size(pal.fonts.small)
                .color(pal.text_accent)
                .strong(),
        )
        .fill(pal.accent_soft)
        .stroke(egui::Stroke::new(1.0_f32, pal.accent))
        .min_size(egui::vec2(40.0, 40.0))
    } else {
        egui::Button::new(egui::RichText::new(text).size(pal.fonts.small))
            .min_size(egui::vec2(40.0, 40.0))
    }
}

fn ribbon_tall_btn(
    ui: &mut egui::Ui,
    icon: &str,
    label: &str,
    tip: &str,
    pal: &Palette,
    highlighted: bool,
) -> egui::Response {
    ui.add(tall_button(icon, label, pal, highlighted))
        .on_hover_text(tip)
}
