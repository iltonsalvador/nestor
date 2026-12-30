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

//! Barra de título própria estilo Excel e faixa de comandos com ícones vetoriais e cores por grupo.
//!
//! Suporta alternar entre decorações nativas do sistema e janela sem bordas (`title_bar_bg`)
//! mantendo botões de janela e ações rápidas consistentes (`docs/02-interface-e-interacao.md`).

use crate::icons::{draw_icon, Icon};
use crate::state::{EditorApp, RibbonPopoverKind};
use crate::theme::{GroupAccent, Palette};
use nestor_core::{Alignment, NumberFormat, ScalarKind};
use nestor_i18n::fmt1;

pub fn draw_title_bar(ui: &mut egui::Ui, app: &mut EditorApp, pal: &Palette) {
    let t = app.t();
    let frame = egui::Frame::new()
        .fill(pal.title_bar_bg)
        .inner_margin(egui::Margin::symmetric(10, 4));

    frame.show(ui, |ui| {
        let row_h = (pal.fonts.body + 12.0).max(26.0);
        let btn_h = (pal.fonts.body + 10.0).max(22.0);
        let row_rect = ui.allocate_space(egui::vec2(ui.available_width(), row_h)).1;

        let normal_fill = egui::Color32::from_rgba_unmultiplied(255, 255, 255, 36);
        let hover_fill = egui::Color32::from_rgba_unmultiplied(255, 255, 255, 64);

        let mut left_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(row_rect)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        left_ui.spacing_mut().item_spacing = egui::vec2(4.0, 0.0);

        if title_icon_btn(
            &mut left_ui,
            Icon::Save,
            egui::vec2(26.0, btn_h),
            &t.title_bar.save_tooltip,
            normal_fill,
            hover_fill,
            true,
        )
        .clicked()
        {
            app.save();
        }
        let undo_tip = match (app.history.next_undo_sheet(), app.history.next_undo_label()) {
            (Some(sid), Some(lbl)) if sid != app.active_sheet_id => {
                let sname = app.sheet_name(sid).unwrap_or("");
                format!("{} — [{}] {}", t.title_bar.undo_tooltip, sname, lbl)
            }
            (_, Some(lbl)) => format!("{} — {}", t.title_bar.undo_tooltip, lbl),
            _ => t.title_bar.undo_tooltip.clone(),
        };
        if title_icon_btn(
            &mut left_ui,
            Icon::Undo,
            egui::vec2(26.0, btn_h),
            &undo_tip,
            normal_fill,
            hover_fill,
            app.history.can_undo(),
        )
        .clicked()
        {
            app.undo();
        }
        let redo_tip = match (app.history.next_redo_sheet(), app.history.next_redo_label()) {
            (Some(sid), Some(lbl)) if sid != app.active_sheet_id => {
                let sname = app.sheet_name(sid).unwrap_or("");
                format!("{} — [{}] {}", t.title_bar.redo_tooltip, sname, lbl)
            }
            (_, Some(lbl)) => format!("{} — {}", t.title_bar.redo_tooltip, lbl),
            _ => t.title_bar.redo_tooltip.clone(),
        };
        if title_icon_btn(
            &mut left_ui,
            Icon::Redo,
            egui::vec2(26.0, btn_h),
            &redo_tip,
            normal_fill,
            hover_fill,
            app.history.can_redo(),
        )
        .clicked()
        {
            app.redo();
        }
        let left_end = left_ui.min_rect().right();

        let mut right_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(row_rect)
                .layout(egui::Layout::right_to_left(egui::Align::Center)),
        );
        right_ui.spacing_mut().item_spacing = egui::vec2(4.0, 0.0);

        if !app.native_decorations {
            let is_maximized = right_ui.input(|i| i.viewport().maximized.unwrap_or(false));
            if title_icon_btn(
                &mut right_ui,
                Icon::Close,
                egui::vec2(30.0, btn_h),
                &t.title_bar.close_tooltip,
                egui::Color32::TRANSPARENT,
                pal.close_hover_bg,
                true,
            )
            .clicked()
            {
                right_ui
                    .ctx()
                    .send_viewport_cmd(egui::ViewportCommand::Close);
            }
            let max_icon = if is_maximized {
                Icon::Restore
            } else {
                Icon::Maximize
            };
            let max_tip = if is_maximized {
                &t.title_bar.restore_tooltip
            } else {
                &t.title_bar.max_tooltip
            };
            if title_icon_btn(
                &mut right_ui,
                max_icon,
                egui::vec2(28.0, btn_h),
                max_tip,
                egui::Color32::TRANSPARENT,
                hover_fill,
                true,
            )
            .clicked()
            {
                right_ui
                    .ctx()
                    .send_viewport_cmd(egui::ViewportCommand::Maximized(!is_maximized));
            }
            if title_icon_btn(
                &mut right_ui,
                Icon::Minimize,
                egui::vec2(28.0, btn_h),
                &t.title_bar.min_tooltip,
                egui::Color32::TRANSPARENT,
                hover_fill,
                true,
            )
            .clicked()
            {
                right_ui
                    .ctx()
                    .send_viewport_cmd(egui::ViewportCommand::Minimized(true));
            }
            right_ui.add_space(4.0);
        }

        if title_pill_btn(
            &mut right_ui,
            Icon::Theme,
            &t.title_bar.theme_btn,
            btn_h,
            pal,
            &fmt1(
                &t.title_bar.theme_tooltip,
                app.theme_mode.localized_label(t),
            ),
            FillPair {
                normal: normal_fill,
                hover: hover_fill,
            },
        )
        .clicked()
        {
            app.theme_mode = app.theme_mode.next();
            app.save_prefs();
        }

        let is_lang_open = app
            .ribbon_popover
            .as_ref()
            .is_some_and(|p| p.kind == RibbonPopoverKind::Language);
        let lang_normal = if is_lang_open {
            hover_fill
        } else {
            normal_fill
        };
        let lang_resp = title_pill_btn(
            &mut right_ui,
            Icon::Globe,
            app.locale.short_badge(),
            btn_h,
            pal,
            &fmt1(&t.title_bar.lang_tooltip, app.locale.native_name()),
            FillPair {
                normal: lang_normal,
                hover: hover_fill,
            },
        );
        if lang_resp.clicked() {
            app.open_ribbon_popover(RibbonPopoverKind::Language, lang_resp.rect.left_bottom());
        }
        let about_normal = if app.show_about {
            hover_fill
        } else {
            normal_fill
        };
        if title_icon_btn(
            &mut right_ui,
            Icon::QuestionMark,
            egui::vec2(btn_h, btn_h),
            &t.title_bar.about_tooltip,
            about_normal,
            hover_fill,
            true,
        )
        .clicked()
        {
            app.toggle_about();
        }
        let right_start = right_ui.min_rect().left();

        // Área livre central: arrastar move a janela; duplo clique maximiza/restaura
        let drag_rect = egui::Rect::from_min_max(
            egui::pos2(left_end + 6.0, row_rect.top()),
            egui::pos2((right_start - 6.0).max(left_end + 6.0), row_rect.bottom()),
        );
        if drag_rect.width() > 16.0 {
            let drag_resp = ui.interact(
                drag_rect,
                ui.id().with("title_drag"),
                egui::Sense::click_and_drag(),
            );
            if drag_resp.drag_started_by(egui::PointerButton::Primary) {
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
            }
            if drag_resp.double_clicked() {
                let is_max = ui.input(|i| i.viewport().maximized.unwrap_or(false));
                ui.ctx()
                    .send_viewport_cmd(egui::ViewportCommand::Maximized(!is_max));
            }
        }

        // Título centralizado
        let title_clip = ui.painter().with_clip_rect(drag_rect);
        title_clip.text(
            row_rect.center(),
            egui::Align2::CENTER_CENTER,
            app.window_title_display(),
            pal.fonts.body_font(),
            egui::Color32::WHITE,
        );
    });
}

#[derive(Copy, Clone)]
struct FillPair {
    normal: egui::Color32,
    hover: egui::Color32,
}

#[derive(Copy, Clone)]
struct TallBtnStyle {
    has_dropdown: bool,
    accent: GroupAccent,
    active: bool,
    enabled: bool,
}

#[derive(Copy, Clone)]
struct SmallBtnStyle {
    icon: Option<Icon>,
    has_dropdown: bool,
    accent: Option<GroupAccent>,
    active: bool,
    min_width: f32,
}

#[derive(Copy, Clone)]
struct TextToggleStyle {
    bold: bool,
    italic: bool,
    underline: bool,
    strikethrough: bool,
    active: bool,
}

fn title_icon_btn(
    ui: &mut egui::Ui,
    icon: Icon,
    size: egui::Vec2,
    tip: &str,
    normal_fill: egui::Color32,
    hover_fill: egui::Color32,
    enabled: bool,
) -> egui::Response {
    let sense = if enabled {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(size, sense);
    let fill = if !enabled {
        egui::Color32::from_rgba_unmultiplied(255, 255, 255, 14)
    } else if resp.hovered() || resp.is_pointer_button_down_on() {
        hover_fill
    } else {
        normal_fill
    };
    if fill != egui::Color32::TRANSPARENT {
        ui.painter()
            .rect_filled(rect, egui::CornerRadius::same(3), fill);
    }
    let fg = if enabled {
        egui::Color32::WHITE
    } else {
        egui::Color32::from_rgba_unmultiplied(255, 255, 255, 110)
    };
    let icon_size = (rect.height() * 0.56).clamp(11.0, 14.5);
    let icon_rect = egui::Rect::from_center_size(rect.center(), egui::vec2(icon_size, icon_size));
    draw_icon(ui.painter(), icon_rect, icon, fg);
    resp.on_hover_text(tip)
}

fn title_pill_btn(
    ui: &mut egui::Ui,
    icon: Icon,
    label: &str,
    height: f32,
    pal: &Palette,
    tip: &str,
    fills: FillPair,
) -> egui::Response {
    let FillPair {
        normal: normal_fill,
        hover: hover_fill,
    } = fills;
    let galley = ui.fonts(|f| {
        f.layout_no_wrap(
            label.to_string(),
            pal.fonts.small_font(),
            egui::Color32::WHITE,
        )
    });
    let icon_sz = 13.0_f32;
    let width = (8.0 + icon_sz + 5.0 + galley.size().x + 8.0).max(56.0);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::click());
    let fill = if resp.hovered() || resp.is_pointer_button_down_on() {
        hover_fill
    } else {
        normal_fill
    };
    ui.painter()
        .rect_filled(rect, egui::CornerRadius::same(3), fill);
    let icon_rect = egui::Rect::from_center_size(
        egui::pos2(rect.left() + 8.0 + icon_sz * 0.5, rect.center().y),
        egui::vec2(icon_sz, icon_sz),
    );
    draw_icon(ui.painter(), icon_rect, icon, egui::Color32::WHITE);
    ui.painter().galley(
        egui::pos2(
            icon_rect.right() + 5.0,
            rect.center().y - galley.size().y * 0.5,
        ),
        galley,
        egui::Color32::WHITE,
    );
    resp.on_hover_text(tip)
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

            // 1. Grupo Arquivo (Verde)
            group_box(ui, &t.ribbon.group_file, pal, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(3.0, 0.0);
                    if ribbon_tall_btn(
                        ui,
                        Icon::FileNew,
                        &t.ribbon.new,
                        &t.ribbon.new_tip,
                        pal,
                        TallBtnStyle {
                            has_dropdown: false,
                            accent: pal.group_file,
                            active: false,
                            enabled: true,
                        },
                    )
                    .clicked()
                    {
                        app.new_document();
                    }
                    if ribbon_tall_btn(
                        ui,
                        Icon::FolderOpen,
                        &t.ribbon.open,
                        &t.ribbon.open_tip,
                        pal,
                        TallBtnStyle {
                            has_dropdown: false,
                            accent: pal.group_file,
                            active: false,
                            enabled: true,
                        },
                    )
                    .clicked()
                    {
                        app.open_dialog();
                    }
                    let save_lbl = if app.has_unsaved_changes() {
                        &t.ribbon.save_dirty
                    } else {
                        &t.ribbon.save
                    };
                    if ribbon_tall_btn(
                        ui,
                        Icon::Save,
                        save_lbl,
                        &t.ribbon.save_tip,
                        pal,
                        TallBtnStyle {
                            has_dropdown: false,
                            accent: pal.group_file,
                            active: true,
                            enabled: true,
                        },
                    )
                    .clicked()
                    {
                        app.save();
                    }
                    let imp_open = app
                        .ribbon_popover
                        .as_ref()
                        .is_some_and(|p| p.kind == RibbonPopoverKind::ImportExport);
                    let imp_resp = ribbon_tall_btn(
                        ui,
                        Icon::ImportExport,
                        &t.ribbon.imp_exp,
                        &t.ribbon.imp_exp_tip,
                        pal,
                        TallBtnStyle {
                            has_dropdown: true,
                            accent: pal.group_file,
                            active: imp_open,
                            enabled: true,
                        },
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

            // 2. Grupo Transferência (Azul)
            group_box(ui, &t.ribbon.group_clipboard, pal, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(3.0, 0.0);
                    let is_cut_active = app
                        .internal_clipboard
                        .as_ref()
                        .is_some_and(|c| c.op == crate::clipboard::ClipboardOpKind::Cut);
                    if ribbon_tall_btn(
                        ui,
                        Icon::Scissors,
                        &t.clipboard.cut_btn,
                        &t.clipboard.cut_tip,
                        pal,
                        TallBtnStyle {
                            has_dropdown: false,
                            accent: pal.group_clipboard,
                            active: is_cut_active,
                            enabled: true,
                        },
                    )
                    .clicked()
                    {
                        app.cut_selection();
                    }
                    if ribbon_tall_btn(
                        ui,
                        Icon::Copy,
                        &t.ribbon.copy,
                        &t.ribbon.copy_tip,
                        pal,
                        TallBtnStyle {
                            has_dropdown: false,
                            accent: pal.group_clipboard,
                            active: false,
                            enabled: true,
                        },
                    )
                    .clicked()
                    {
                        app.copy_selection();
                    }
                    let paste_open = app
                        .ribbon_popover
                        .as_ref()
                        .is_some_and(|p| p.kind == RibbonPopoverKind::PasteSpecial);
                    let paste_resp = ribbon_tall_btn(
                        ui,
                        Icon::Paste,
                        &t.ribbon.paste,
                        &t.ribbon.paste_tip,
                        pal,
                        TallBtnStyle {
                            has_dropdown: true,
                            accent: pal.group_clipboard,
                            active: paste_open,
                            enabled: true,
                        },
                    );
                    if paste_resp.clicked() {
                        app.open_ribbon_popover(
                            RibbonPopoverKind::PasteSpecial,
                            paste_resp.rect.left_bottom(),
                        );
                    }
                });
            });

            group_sep(ui, pal);

            // 3. Grupo Fonte (estilo guia Fonte do Excel em 2 linhas)
            if avail_w > 720.0 {
                let resolved = app.active_resolved_format();
                group_box(ui, &t.ribbon.group_font, pal, |ui| {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing = egui::vec2(2.0, 3.0);

                        // Linha 1: Família de fonte + Tamanho + Aumentar/Diminuir fonte
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing = egui::vec2(2.0, 0.0);
                            let active_family_label = resolved
                                .as_ref()
                                .and_then(|r| {
                                    if let Some(ref fam) = r.font_family {
                                        Some(fam.clone())
                                    } else if r.monospace {
                                        Some("Liberation Mono".to_owned())
                                    } else {
                                        None
                                    }
                                })
                                .unwrap_or_else(|| t.font_ui.default_family.clone());
                            let short_fam = if active_family_label.chars().count() > 13 {
                                let s: String = active_family_label.chars().take(12).collect();
                                format!("{s}…")
                            } else {
                                active_family_label
                            };
                            let fam_open = app
                                .ribbon_popover
                                .as_ref()
                                .is_some_and(|p| p.kind == RibbonPopoverKind::FontFamily);
                            let fam_btn = ribbon_small_btn(
                                ui,
                                &short_fam,
                                &t.font_ui.family_tip,
                                pal,
                                SmallBtnStyle {
                                    icon: None,
                                    has_dropdown: true,
                                    accent: Some(pal.group_file),
                                    active: fam_open,
                                    min_width: 96.0,
                                },
                            );
                            if fam_btn.clicked() {
                                app.cell_fonts.ensure_family_list(ui.ctx());
                                app.open_ribbon_popover(
                                    RibbonPopoverKind::FontFamily,
                                    fam_btn.rect.left_bottom(),
                                );
                            }

                            let cur_pt = resolved
                                .as_ref()
                                .and_then(nestor_format::ResolvedFormat::font_size_pt)
                                .unwrap_or(pal.fonts.body);
                            let size_label = if (cur_pt.fract()).abs() < 0.05 {
                                format!("{}", cur_pt.round() as i32)
                            } else {
                                format!("{cur_pt:.1}")
                            };
                            let size_open = app
                                .ribbon_popover
                                .as_ref()
                                .is_some_and(|p| p.kind == RibbonPopoverKind::FontSize);
                            let size_btn = ribbon_small_btn(
                                ui,
                                &size_label,
                                &t.font_ui.size_tip,
                                pal,
                                SmallBtnStyle {
                                    icon: None,
                                    has_dropdown: true,
                                    accent: Some(pal.group_file),
                                    active: size_open,
                                    min_width: 40.0,
                                },
                            );
                            if size_btn.clicked() {
                                app.open_ribbon_popover(
                                    RibbonPopoverKind::FontSize,
                                    size_btn.rect.left_bottom(),
                                );
                            }

                            if ribbon_icon_btn(
                                ui,
                                Icon::FontGrow,
                                &t.font_ui.grow_tip,
                                pal.group_file,
                                pal,
                                false,
                                true,
                            )
                            .clicked()
                            {
                                app.bump_selection_font_size(true);
                            }
                            if ribbon_icon_btn(
                                ui,
                                Icon::FontShrink,
                                &t.font_ui.shrink_tip,
                                pal.group_file,
                                pal,
                                false,
                                true,
                            )
                            .clicked()
                            {
                                app.bump_selection_font_size(false);
                            }
                            if ribbon_icon_btn(
                                ui,
                                Icon::ClearFormat,
                                &t.ribbon.clear_format_tip,
                                pal.group_file,
                                pal,
                                false,
                                true,
                            )
                            .clicked()
                            {
                                app.clear_selection_formats();
                            }
                        });

                        // Linha 2: N, I, S̲▾, T̶, Cor texto, Preenchimento, Mais opções de fonte
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing = egui::vec2(2.0, 0.0);
                            let is_bold = resolved.as_ref().is_some_and(|r| r.bold);
                            let is_italic = resolved.as_ref().is_some_and(|r| r.italic);
                            let cur_ul = resolved
                                .as_ref()
                                .map(|r| r.underline)
                                .unwrap_or(nestor_core::UnderlineStyle::None);
                            let is_ul = cur_ul != nestor_core::UnderlineStyle::None;
                            let is_strike = resolved.as_ref().is_some_and(|r| r.strikethrough);

                            if ribbon_text_toggle_btn(
                                ui,
                                &t.ribbon.bold_symbol,
                                &t.ribbon.bold_tip,
                                pal.group_file,
                                pal,
                                TextToggleStyle {
                                    bold: true,
                                    italic: false,
                                    underline: false,
                                    strikethrough: false,
                                    active: is_bold,
                                },
                            )
                            .clicked()
                            {
                                app.apply_format_to_selection(|f| f.bold = Some(!is_bold));
                            }
                            if ribbon_text_toggle_btn(
                                ui,
                                &t.ribbon.italic_symbol,
                                &t.ribbon.italic_tip,
                                pal.group_file,
                                pal,
                                TextToggleStyle {
                                    bold: false,
                                    italic: true,
                                    underline: false,
                                    strikethrough: false,
                                    active: is_italic,
                                },
                            )
                            .clicked()
                            {
                                app.apply_format_to_selection(|f| f.italic = Some(!is_italic));
                            }

                            // Sublinhado dividido [S̲][▾] (Simples / Duplo)
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
                                let ul_btn = ribbon_text_toggle_btn(
                                    ui,
                                    &t.font_ui.underline_symbol,
                                    &t.font_ui.underline_tip,
                                    pal.group_file,
                                    pal,
                                    TextToggleStyle {
                                        bold: false,
                                        italic: false,
                                        underline: true,
                                        strikethrough: false,
                                        active: is_ul,
                                    },
                                );
                                if ul_btn.clicked() {
                                    let next_ul = if is_ul {
                                        nestor_core::UnderlineStyle::None
                                    } else {
                                        nestor_core::UnderlineStyle::Single
                                    };
                                    app.apply_format_to_selection(|f| f.underline = Some(next_ul));
                                }
                                let ul_drop = paint_split_drop_btn(
                                    ui,
                                    egui::vec2(13.0, (pal.fonts.small + 11.0).max(22.0)),
                                    pal,
                                    &t.font_ui.underline_tip,
                                );
                                if ul_drop.clicked() {
                                    app.open_ribbon_popover(
                                        RibbonPopoverKind::Underline,
                                        ul_btn.rect.left_bottom(),
                                    );
                                }
                            });

                            if ribbon_text_toggle_btn(
                                ui,
                                &t.font_ui.strike_symbol,
                                &t.font_ui.strike_tip,
                                pal.group_file,
                                pal,
                                TextToggleStyle {
                                    bold: false,
                                    italic: false,
                                    underline: false,
                                    strikethrough: true,
                                    active: is_strike,
                                },
                            )
                            .clicked()
                            {
                                app.apply_format_to_selection(|f| {
                                    f.strikethrough = Some(!is_strike);
                                });
                            }

                            // Botão dividido Cor do texto [A̲][▾]
                            let active_fg = resolved
                                .as_ref()
                                .and_then(|r| r.foreground)
                                .unwrap_or(app.last_text_color);
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
                                let text_btn = paint_split_main_btn(
                                    ui,
                                    egui::vec2(22.0, 22.0),
                                    pal,
                                    &t.ribbon.text_color_apply_tip,
                                );
                                let tr = text_btn.rect;
                                ui.painter().text(
                                    egui::pos2(tr.center().x, tr.top() + 9.0),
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
                                    EditorApp::to_color32(active_fg),
                                );
                                if text_btn.clicked() {
                                    let col = app.last_text_color;
                                    app.apply_format_to_selection(|f| f.foreground = Some(col));
                                }

                                let drop_btn = paint_split_drop_btn(
                                    ui,
                                    egui::vec2(13.0, 22.0),
                                    pal,
                                    &t.ribbon.text_color_pick_tip,
                                );
                                if drop_btn.clicked() {
                                    app.open_ribbon_popover(
                                        RibbonPopoverKind::TextColor,
                                        tr.left_bottom(),
                                    );
                                }
                            });

                            // Botão dividido Cor de preenchimento [■][▾]
                            let active_bg = resolved
                                .as_ref()
                                .and_then(|r| r.background)
                                .unwrap_or(app.last_fill_color);
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
                                let fill_btn = paint_split_main_btn(
                                    ui,
                                    egui::vec2(22.0, 22.0),
                                    pal,
                                    &t.ribbon.fill_color_apply_tip,
                                );
                                let fr = fill_btn.rect;
                                let swatch = egui::Rect::from_center_size(
                                    fr.center(),
                                    egui::vec2(13.0, 13.0),
                                );
                                ui.painter().rect(
                                    swatch,
                                    egui::CornerRadius::same(2),
                                    EditorApp::to_color32(active_bg),
                                    egui::Stroke::new(1.0_f32, pal.ribbon_border),
                                    egui::StrokeKind::Inside,
                                );
                                if fill_btn.clicked() {
                                    let col = app.last_fill_color;
                                    app.apply_format_to_selection(|f| f.background = Some(col));
                                }

                                let drop_btn = paint_split_drop_btn(
                                    ui,
                                    egui::vec2(13.0, 22.0),
                                    pal,
                                    &t.ribbon.fill_color_pick_tip,
                                );
                                if drop_btn.clicked() {
                                    app.open_ribbon_popover(
                                        RibbonPopoverKind::FillColor,
                                        fr.left_bottom(),
                                    );
                                }
                            });

                            let more_font_open = app
                                .ribbon_popover
                                .as_ref()
                                .is_some_and(|p| p.kind == RibbonPopoverKind::FontDetails);
                            let more_font_btn = ribbon_icon_btn(
                                ui,
                                Icon::MoreDots,
                                &t.font_ui.more_tip,
                                pal.group_file,
                                pal,
                                more_font_open,
                                true,
                            );
                            if more_font_btn.clicked() {
                                app.cell_fonts.ensure_family_list(ui.ctx());
                                app.open_ribbon_popover(
                                    RibbonPopoverKind::FontDetails,
                                    more_font_btn.rect.left_bottom(),
                                );
                            }
                        });
                    });
                });
                group_sep(ui, pal);
            }

            // 4. Grupo Alinhamento (Azul-petróleo)
            if avail_w > 820.0 {
                let resolved = app.active_resolved_format();
                group_box(ui, &t.ribbon.group_alignment, pal, |ui| {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing = egui::vec2(2.0, 3.0);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing = egui::vec2(3.0, 0.0);
                            let align = resolved.as_ref().map(|r| r.alignment);
                            if ribbon_icon_btn(
                                ui,
                                Icon::AlignLeft,
                                &t.ribbon.align_left_tip,
                                pal.group_format,
                                pal,
                                align == Some(Alignment::Left),
                                true,
                            )
                            .clicked()
                            {
                                app.set_active_alignment(Alignment::Left);
                            }
                            if ribbon_icon_btn(
                                ui,
                                Icon::AlignCenter,
                                &t.ribbon.align_center_tip,
                                pal.group_format,
                                pal,
                                align == Some(Alignment::Center),
                                true,
                            )
                            .clicked()
                            {
                                app.set_active_alignment(Alignment::Center);
                            }
                            if ribbon_icon_btn(
                                ui,
                                Icon::AlignRight,
                                &t.ribbon.align_right_tip,
                                pal.group_format,
                                pal,
                                align == Some(Alignment::Right),
                                true,
                            )
                            .clicked()
                            {
                                app.set_active_alignment(Alignment::Right);
                            }
                        });
                        let wrap = resolved.as_ref().is_some_and(|r| r.wrap);
                        if ribbon_small_btn(
                            ui,
                            &t.ribbon.wrap_text,
                            &t.ribbon.wrap_text_tip,
                            pal,
                            SmallBtnStyle {
                                icon: Some(Icon::WrapText),
                                has_dropdown: false,
                                accent: Some(pal.group_format),
                                active: wrap,
                                min_width: 84.0,
                            },
                        )
                        .clicked()
                        {
                            app.apply_format_to_selection(|f| f.wrap = Some(!wrap));
                        }
                    });
                });
                group_sep(ui, pal);
            }

            // 5. Grupo Número (Azul-petróleo)
            if avail_w > 940.0 {
                let active_res = app.active_resolved_format();
                let is_date = app.active_scalar_kind() == Some(ScalarKind::Date);
                let fmt_label = if is_date {
                    t.ribbon.fmt_date.clone()
                } else if let Some(ref res) = active_res {
                    if res.custom_format.is_some() {
                        t.ribbon.num_custom.clone()
                    } else if res.force_text {
                        t.ribbon.num_text.clone()
                    } else {
                        match &res.number_format {
                            NumberFormat::Currency { .. } => t.ribbon.fmt_currency.clone(),
                            NumberFormat::Accounting { .. } => t.ribbon.num_accounting.clone(),
                            NumberFormat::Thousands { .. } => t.ribbon.thousands_btn.clone(),
                            NumberFormat::Percent { .. } => t.ribbon.pct_btn.clone(),
                            NumberFormat::Scientific { .. } => t.ribbon.num_scientific.clone(),
                            NumberFormat::Fraction => t.ribbon.num_fraction.clone(),
                            NumberFormat::Custom { .. } => t.ribbon.num_custom.clone(),
                            NumberFormat::Decimal(_) => t.ribbon.fmt_decimal.clone(),
                            NumberFormat::Integer => t.ribbon.fmt_integer.clone(),
                            NumberFormat::General => t.ribbon.fmt_general.clone(),
                        }
                    }
                } else {
                    t.ribbon.fmt_currency.clone()
                };
                let is_currency = active_res.as_ref().is_some_and(|r| {
                    matches!(
                        r.number_format,
                        NumberFormat::Currency { .. } | NumberFormat::Accounting { .. }
                    )
                });
                let is_percent = active_res
                    .as_ref()
                    .is_some_and(|r| matches!(r.number_format, NumberFormat::Percent { .. }));
                let is_thousands = active_res
                    .as_ref()
                    .is_some_and(|r| matches!(r.number_format, NumberFormat::Thousands { .. }));
                group_box(ui, &t.ribbon.group_number, pal, |ui| {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing = egui::vec2(2.0, 3.0);
                        let num_open = app
                            .ribbon_popover
                            .as_ref()
                            .is_some_and(|p| p.kind == RibbonPopoverKind::NumberFormat);
                        let fmt_btn = ribbon_small_btn(
                            ui,
                            &fmt_label,
                            &t.ribbon.fmt_tip,
                            pal,
                            SmallBtnStyle {
                                icon: None,
                                has_dropdown: true,
                                accent: Some(pal.group_format),
                                active: num_open,
                                min_width: 138.0,
                            },
                        );
                        if fmt_btn.clicked() {
                            app.open_ribbon_popover(
                                RibbonPopoverKind::NumberFormat,
                                fmt_btn.rect.left_bottom(),
                            );
                        }
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing = egui::vec2(2.0, 0.0);
                            if ribbon_small_btn(
                                ui,
                                &t.ribbon.currency_symbol,
                                &t.ribbon.num_currency,
                                pal,
                                SmallBtnStyle {
                                    icon: None,
                                    has_dropdown: false,
                                    accent: Some(pal.group_format),
                                    active: is_currency,
                                    min_width: 28.0,
                                },
                            )
                            .clicked()
                            {
                                app.apply_number_format_to_selection(NumberFormat::currency(
                                    t.ribbon.currency_symbol.clone(),
                                    2,
                                ));
                            }
                            if ribbon_icon_btn(
                                ui,
                                Icon::Percent,
                                &t.ribbon.pct_tip,
                                pal.group_format,
                                pal,
                                is_percent,
                                true,
                            )
                            .clicked()
                            {
                                app.apply_number_format_to_selection(NumberFormat::Percent {
                                    decimals: 2,
                                });
                            }
                            if ribbon_small_btn(
                                ui,
                                &t.ribbon.thousands_btn,
                                &t.ribbon.thousands_tip,
                                pal,
                                SmallBtnStyle {
                                    icon: None,
                                    has_dropdown: false,
                                    accent: Some(pal.group_format),
                                    active: is_thousands,
                                    min_width: 32.0,
                                },
                            )
                            .clicked()
                            {
                                app.apply_number_format_to_selection(NumberFormat::Thousands {
                                    decimals: 2,
                                    negative: nestor_core::NegativeStyle::Minus,
                                });
                            }
                            if ribbon_icon_btn(
                                ui,
                                Icon::DecimalInc,
                                &t.ribbon.dec_inc_tip,
                                pal.group_format,
                                pal,
                                false,
                                true,
                            )
                            .clicked()
                            {
                                app.adjust_decimals(1);
                            }
                            if ribbon_icon_btn(
                                ui,
                                Icon::DecimalDec,
                                &t.ribbon.dec_dec_tip,
                                pal.group_format,
                                pal,
                                false,
                                true,
                            )
                            .clicked()
                            {
                                app.adjust_decimals(-1);
                            }
                        });
                    });
                });
                group_sep(ui, pal);
            }

            // 5b. Formatação condicional e Gráficos (estilo Excel)
            if avail_w > 980.0 {
                let cf_open = app
                    .ribbon_popover
                    .as_ref()
                    .is_some_and(|p| p.kind == RibbonPopoverKind::ConditionalFormat)
                    || app.show_cf_panel;
                let has_rules = !app.document.schema.conditional_formats.is_empty();
                let charts_open = app
                    .ribbon_popover
                    .as_ref()
                    .is_some_and(|p| p.kind == RibbonPopoverKind::Charts)
                    || app.show_charts_panel;
                let has_charts = app.document.schema.charts.iter().any(|c| c.enabled);
                group_box(ui, &t.conditional.ribbon_btn, pal, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing = egui::vec2(3.0, 0.0);
                        let cf_btn = ribbon_tall_btn(
                            ui,
                            Icon::ConditionalFormat,
                            &t.conditional.ribbon_btn,
                            &t.conditional.ribbon_tip,
                            pal,
                            TallBtnStyle {
                                has_dropdown: true,
                                accent: pal.group_format,
                                active: cf_open || has_rules,
                                enabled: true,
                            },
                        );
                        if cf_btn.clicked() {
                            app.open_ribbon_popover(
                                RibbonPopoverKind::ConditionalFormat,
                                cf_btn.rect.left_bottom(),
                            );
                        }
                        let ch_btn = ribbon_tall_btn(
                            ui,
                            Icon::ChartGantt,
                            &t.charts.ribbon_btn,
                            &t.charts.ribbon_tip,
                            pal,
                            TallBtnStyle {
                                has_dropdown: true,
                                accent: pal.group_format,
                                active: charts_open || has_charts,
                                enabled: true,
                            },
                        );
                        if ch_btn.clicked() {
                            app.open_ribbon_popover(
                                RibbonPopoverKind::Charts,
                                ch_btn.rect.left_bottom(),
                            );
                        }
                    });
                });
                group_sep(ui, pal);
            }

            // 6. Grupo Estrutura Aninhada (Roxo)
            group_box(ui, &t.ribbon.group_nested, pal, |ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(3.0, 3.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing = egui::vec2(3.0, 0.0);
                        if ribbon_small_btn(
                            ui,
                            &t.ribbon.collapse_all,
                            &t.ribbon.collapse_all_tip,
                            pal,
                            SmallBtnStyle {
                                icon: Some(Icon::CollapseAll),
                                has_dropdown: false,
                                accent: Some(pal.group_structure),
                                active: false,
                                min_width: 90.0,
                            },
                        )
                        .clicked()
                        {
                            app.view.collapse_all(&app.document.schema);
                            app.active_level_filter = Some(1);
                            app.rebuild_view_and_layout();
                        }
                        if ribbon_small_btn(
                            ui,
                            &t.ribbon.expand_all,
                            &t.ribbon.expand_all_tip,
                            pal,
                            SmallBtnStyle {
                                icon: Some(Icon::ExpandAll),
                                has_dropdown: false,
                                accent: Some(pal.group_structure),
                                active: false,
                                min_width: 90.0,
                            },
                        )
                        .clicked()
                        {
                            app.view.expand_all();
                            app.active_level_filter = None;
                            app.rebuild_view_and_layout();
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing = egui::vec2(3.0, 0.0);
                        ui.label(
                            egui::RichText::new(&t.ribbon.to_level)
                                .size(pal.fonts.small)
                                .color(pal.text_muted),
                        );
                        for lvl in 1..=3 {
                            let active = app.active_level_filter == Some(lvl);
                            if ribbon_small_btn(
                                ui,
                                &format!("{lvl}"),
                                &fmt1(&t.ribbon.level_up_to, lvl),
                                pal,
                                SmallBtnStyle {
                                    icon: None,
                                    has_dropdown: false,
                                    accent: Some(pal.group_structure),
                                    active,
                                    min_width: 24.0,
                                },
                            )
                            .clicked()
                            {
                                app.view.expand_to_level(&app.document.schema, lvl);
                                app.active_level_filter = Some(lvl);
                                app.rebuild_view_and_layout();
                            }
                        }
                        let extra_open = app
                            .ribbon_popover
                            .as_ref()
                            .is_some_and(|p| p.kind == RibbonPopoverKind::ExtraLevels);
                        let extra_btn = ribbon_icon_btn(
                            ui,
                            Icon::MoreDots,
                            &t.ribbon.more_levels_tip,
                            pal.group_structure,
                            pal,
                            extra_open,
                            true,
                        );
                        if extra_btn.clicked() {
                            app.open_ribbon_popover(
                                RibbonPopoverKind::ExtraLevels,
                                extra_btn.rect.left_bottom(),
                            );
                        }
                        if ribbon_icon_btn(
                            ui,
                            Icon::GroupCols,
                            &t.ribbon.group_cols_tip,
                            pal.group_structure,
                            pal,
                            false,
                            true,
                        )
                        .clicked()
                        {
                            app.group_selected_columns();
                        }
                        if ribbon_icon_btn(
                            ui,
                            Icon::UngroupCols,
                            &t.ribbon.ungroup_cols_tip,
                            pal.group_structure,
                            pal,
                            false,
                            true,
                        )
                        .clicked()
                        {
                            app.ungroup_selected_columns();
                        }
                    });
                });
            });

            group_sep(ui, pal);

            // 7. Grupo Dados e Totais (Âmbar / Laranja)
            group_box(ui, &t.ribbon.group_data_totals, pal, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(3.0, 0.0);
                    let any_agg = !app.view.aggregations.is_empty();
                    let totals_resp = ribbon_tall_btn(
                        ui,
                        Icon::Sigma,
                        &t.ribbon.totals,
                        &t.ribbon.totals_tip,
                        pal,
                        TallBtnStyle {
                            has_dropdown: true,
                            accent: pal.group_data,
                            active: any_agg,
                            enabled: true,
                        },
                    );
                    if totals_resp.clicked() {
                        app.open_ribbon_popover(
                            RibbonPopoverKind::Totals,
                            totals_resp.rect.left_bottom(),
                        );
                    }

                    let has_filters = app.view.has_active_filters();
                    if ribbon_tall_btn(
                        ui,
                        Icon::FilterClear,
                        &t.ribbon.clear_filters,
                        &t.ribbon.clear_filters_tip,
                        pal,
                        TallBtnStyle {
                            has_dropdown: false,
                            accent: pal.group_data,
                            active: has_filters,
                            enabled: has_filters,
                        },
                    )
                    .clicked()
                    {
                        app.view.clear_all_filters();
                        app.rebuild_view_and_layout_responsive(Some(ui.ctx()));
                    }

                    let dash_open = app.is_dashboard_open();
                    let dash_enabled = app.active_sheet_kind().is_data();
                    if ribbon_tall_btn(
                        ui,
                        Icon::TabChart,
                        &t.dashboard.ribbon_btn,
                        &t.dashboard.ribbon_tip,
                        pal,
                        TallBtnStyle {
                            has_dropdown: false,
                            accent: pal.group_data,
                            active: dash_open,
                            enabled: dash_enabled,
                        },
                    )
                    .clicked()
                    {
                        app.open_dashboard_for_active_sheet(ui.ctx());
                    }

                    let more_open = app
                        .ribbon_popover
                        .as_ref()
                        .is_some_and(|p| p.kind == RibbonPopoverKind::More);
                    let more_resp = ribbon_tall_btn(
                        ui,
                        Icon::MoreDots,
                        "",
                        &t.ribbon.more_options_tip,
                        pal,
                        TallBtnStyle {
                            has_dropdown: false,
                            accent: pal.group_data,
                            active: more_open,
                            enabled: true,
                        },
                    );
                    if more_resp.clicked() {
                        app.open_ribbon_popover(
                            RibbonPopoverKind::More,
                            more_resp.rect.left_bottom(),
                        );
                    }
                });
            });

            // 8. Dicas discretas à direita da faixa (ocultável)
            if avail_w > 1180.0 {
                if app.show_ribbon_hints {
                    group_sep(ui, pal);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing = egui::vec2(0.0, 2.0);
                        ui.horizontal(|ui| {
                            hint_line(
                                ui,
                                &t.ribbon.hint_edit_prefix,
                                &t.ribbon.hint_edit_bold1,
                                &t.ribbon.hint_edit_mid,
                                &t.ribbon.hint_edit_bold2,
                                &t.ribbon.hint_edit_suffix,
                                pal,
                            );
                            if hint_toggle_btn(ui, Icon::EyeOff, &t.ribbon.more_hide_hints_tip, pal)
                                .clicked()
                            {
                                app.show_ribbon_hints = false;
                                app.save_prefs();
                            }
                        });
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
                } else {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::TOP), |ui| {
                        if hint_toggle_btn(ui, Icon::Eye, &t.ribbon.more_hide_hints_tip, pal)
                            .clicked()
                        {
                            app.show_ribbon_hints = true;
                            app.save_prefs();
                        }
                    });
                }
            }
        });
    });
}

fn hint_toggle_btn(ui: &mut egui::Ui, icon: Icon, tip: &str, pal: &Palette) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(18.0, 16.0), egui::Sense::click());
    if resp.hovered() {
        ui.painter()
            .rect_filled(rect, egui::CornerRadius::same(3), pal.btn_hover);
    }
    let icon_rect = egui::Rect::from_center_size(rect.center(), egui::vec2(12.0, 12.0));
    draw_icon(ui.painter(), icon_rect, icon, pal.text_muted);
    resp.on_hover_text(tip)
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
    let hint_pt = (pal.fonts.small - 0.5).max(10.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
        ui.label(
            egui::RichText::new(prefix)
                .size(hint_pt)
                .color(pal.text_muted),
        );
        ui.label(
            egui::RichText::new(bold1)
                .size(hint_pt)
                .color(pal.text_primary)
                .strong(),
        );
        if !mid.is_empty() {
            ui.label(egui::RichText::new(mid).size(hint_pt).color(pal.text_muted));
        }
        if !bold2.is_empty() {
            ui.label(
                egui::RichText::new(bold2)
                    .size(hint_pt)
                    .color(pal.text_primary)
                    .strong(),
            );
        }
        if !suffix.is_empty() {
            ui.label(
                egui::RichText::new(suffix)
                    .size(hint_pt)
                    .color(pal.text_muted),
            );
        }
    });
}

fn group_box(ui: &mut egui::Ui, title: &str, pal: &Palette, content: impl FnOnce(&mut egui::Ui)) {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(2.0, 3.0);
        let resp = ui.horizontal(content).response;
        let lbl_galley = ui.fonts(|f| {
            f.layout_no_wrap(
                title.to_string(),
                egui::FontId::proportional((pal.fonts.small - 0.5).max(10.0)),
                pal.text_muted,
            )
        });
        let w = resp.rect.width().max(lbl_galley.size().x + 4.0);
        let (lbl_rect, _) =
            ui.allocate_exact_size(egui::vec2(w, lbl_galley.size().y), egui::Sense::hover());
        ui.painter().galley(
            egui::pos2(
                lbl_rect.center().x - lbl_galley.size().x * 0.5,
                lbl_rect.top(),
            ),
            lbl_galley,
            pal.text_muted,
        );
    });
}

fn group_sep(ui: &mut egui::Ui, pal: &Palette) {
    let sep_h = (pal.fonts.small * 5.2).max(58.0);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(6.0, sep_h), egui::Sense::hover());
    ui.painter().line_segment(
        [
            egui::pos2(rect.center().x, rect.top() + 2.0),
            egui::pos2(rect.center().x, rect.bottom() - 2.0),
        ],
        egui::Stroke::new(1.0_f32, pal.ribbon_border),
    );
}

fn ribbon_tall_btn(
    ui: &mut egui::Ui,
    icon: Icon,
    label: &str,
    tip: &str,
    pal: &Palette,
    style: TallBtnStyle,
) -> egui::Response {
    let TallBtnStyle {
        has_dropdown,
        accent,
        active,
        enabled,
    } = style;
    let has_label = !label.is_empty();
    let label_font = pal.fonts.small_font();
    let galley = if has_label {
        Some(ui.fonts(|f| f.layout_no_wrap(label.to_string(), label_font, pal.text_primary)))
    } else {
        None
    };
    let drop_w = if has_dropdown { 10.0 } else { 0.0 };
    let text_w = galley.as_ref().map_or(0.0, |g| g.size().x + drop_w);
    let min_w = if has_label { 46.0 } else { 36.0 };
    let width = (text_w + 14.0).max(min_w);
    let height = (pal.fonts.small + 39.0).max(52.0);

    let sense = if enabled {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, height), sense);

    let (fill, border, icon_col, text_col) =
        resolve_btn_colors(&resp, accent, pal, active, enabled);
    ui.painter().rect(
        rect,
        egui::CornerRadius::same(4),
        fill,
        egui::Stroke::new(1.0_f32, border),
        egui::StrokeKind::Inside,
    );

    if let Some(galley) = galley {
        let icon_sz = 23.0_f32;
        let top_area_h = rect.height() - galley.size().y - 8.0;
        let icon_center_y = rect.top() + 3.0 + top_area_h * 0.5;
        let icon_rect = egui::Rect::from_center_size(
            egui::pos2(rect.center().x, icon_center_y),
            egui::vec2(icon_sz, icon_sz),
        );
        draw_icon(ui.painter(), icon_rect, icon, icon_col);

        let total_txt_w = galley.size().x + if has_dropdown { 10.0 } else { 0.0 };
        let txt_x = rect.center().x - total_txt_w * 0.5;
        let txt_y = rect.bottom() - galley.size().y - 5.0;
        let text_w_val = galley.size().x;
        let text_h_val = galley.size().y;
        ui.painter()
            .galley(egui::pos2(txt_x, txt_y), galley, text_col);
        if has_dropdown {
            let chev_rect = egui::Rect::from_center_size(
                egui::pos2(txt_x + text_w_val + 6.0, txt_y + text_h_val * 0.55),
                egui::vec2(8.0, 8.0),
            );
            draw_icon(ui.painter(), chev_rect, Icon::ChevronDown, text_col);
        }
    } else {
        let icon_rect = egui::Rect::from_center_size(rect.center(), egui::vec2(22.0, 22.0));
        draw_icon(ui.painter(), icon_rect, icon, icon_col);
    }

    resp.on_hover_text(tip)
}

fn ribbon_small_btn(
    ui: &mut egui::Ui,
    label: &str,
    tip: &str,
    pal: &Palette,
    style: SmallBtnStyle,
) -> egui::Response {
    let SmallBtnStyle {
        icon: icon_opt,
        has_dropdown,
        accent: accent_opt,
        active,
        min_width,
    } = style;
    let enabled = true;
    let accent = accent_opt.unwrap_or(pal.group_file);
    let galley =
        ui.fonts(|f| f.layout_no_wrap(label.to_string(), pal.fonts.small_font(), pal.text_primary));
    let icon_sz = 15.0_f32;
    let icon_gap = if icon_opt.is_some() {
        icon_sz + 4.0
    } else {
        0.0
    };
    let drop_w = if has_dropdown { 12.0 } else { 0.0 };
    let width = (12.0 + icon_gap + galley.size().x + drop_w).max(min_width);
    let height = (pal.fonts.small + 11.0).max(23.0);

    let sense = if enabled {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, height), sense);
    let (fill, border, icon_col, text_col) = if accent_opt.is_some() {
        resolve_btn_colors(&resp, accent, pal, active, enabled)
    } else {
        let fill = if !enabled {
            pal.ribbon_bg
        } else if resp.is_pointer_button_down_on() {
            pal.btn_pressed
        } else if resp.hovered() {
            pal.btn_hover
        } else {
            pal.btn_bg
        };
        let fg = if enabled {
            pal.text_primary
        } else {
            pal.btn_disabled_fg
        };
        (fill, pal.ribbon_border, pal.text_muted, fg)
    };

    ui.painter().rect(
        rect,
        egui::CornerRadius::same(3),
        fill,
        egui::Stroke::new(1.0_f32, border),
        egui::StrokeKind::Inside,
    );

    let content_w = icon_gap + galley.size().x + if has_dropdown { 10.0 } else { 0.0 };
    let mut cursor_x = rect.center().x - content_w * 0.5;
    if let Some(icon) = icon_opt {
        let icon_rect = egui::Rect::from_center_size(
            egui::pos2(cursor_x + icon_sz * 0.5, rect.center().y),
            egui::vec2(icon_sz, icon_sz),
        );
        draw_icon(ui.painter(), icon_rect, icon, icon_col);
        cursor_x += icon_sz + 4.0;
    }
    let gw = galley.size().x;
    let gh = galley.size().y;
    ui.painter().galley(
        egui::pos2(cursor_x, rect.center().y - gh * 0.5),
        galley,
        text_col,
    );
    if has_dropdown {
        let chev_rect = egui::Rect::from_center_size(
            egui::pos2(cursor_x + gw + 6.0, rect.center().y + 0.5),
            egui::vec2(8.0, 8.0),
        );
        draw_icon(ui.painter(), chev_rect, Icon::ChevronDown, text_col);
    }

    resp.on_hover_text(tip)
}

fn ribbon_icon_btn(
    ui: &mut egui::Ui,
    icon: Icon,
    tip: &str,
    accent: GroupAccent,
    pal: &Palette,
    active: bool,
    enabled: bool,
) -> egui::Response {
    let size = egui::vec2(26.0, (pal.fonts.small + 11.0).max(23.0));
    let sense = if enabled {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(size, sense);
    let (fill, border, icon_col, _) = resolve_btn_colors(&resp, accent, pal, active, enabled);
    ui.painter().rect(
        rect,
        egui::CornerRadius::same(3),
        fill,
        egui::Stroke::new(1.0_f32, border),
        egui::StrokeKind::Inside,
    );
    let icon_rect = egui::Rect::from_center_size(rect.center(), egui::vec2(15.0, 15.0));
    draw_icon(ui.painter(), icon_rect, icon, icon_col);
    resp.on_hover_text(tip)
}

fn ribbon_text_toggle_btn(
    ui: &mut egui::Ui,
    symbol: &str,
    tip: &str,
    accent: GroupAccent,
    pal: &Palette,
    style: TextToggleStyle,
) -> egui::Response {
    let TextToggleStyle {
        bold,
        italic,
        underline,
        strikethrough,
        active,
    } = style;
    let size = egui::vec2(23.0, (pal.fonts.small + 11.0).max(22.0));
    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
    let (fill, border, _, text_col) = resolve_btn_colors(&resp, accent, pal, active, true);
    ui.painter().rect(
        rect,
        egui::CornerRadius::same(3),
        fill,
        egui::Stroke::new(1.0_f32, border),
        egui::StrokeKind::Inside,
    );
    let mut job = egui::text::LayoutJob::default();
    job.append(
        symbol,
        0.0,
        egui::TextFormat {
            font_id: pal.fonts.body_font(),
            color: text_col,
            italics: italic,
            underline: if underline {
                egui::Stroke::new(1.0_f32, text_col)
            } else {
                egui::Stroke::NONE
            },
            strikethrough: if strikethrough {
                egui::Stroke::new(1.0_f32, text_col)
            } else {
                egui::Stroke::NONE
            },
            ..Default::default()
        },
    );
    let galley = ui.fonts(|f| f.layout_job(job));
    let pos = egui::pos2(
        rect.center().x - galley.size().x * 0.5,
        rect.center().y - galley.size().y * 0.5,
    );
    ui.painter().galley(pos, galley.clone(), text_col);
    if bold {
        ui.painter()
            .galley(pos + egui::vec2(0.65, 0.0), galley, text_col);
    }
    resp.on_hover_text(tip)
}

fn paint_split_main_btn(
    ui: &mut egui::Ui,
    size: egui::Vec2,
    pal: &Palette,
    tip: &str,
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
    let fill = if resp.is_pointer_button_down_on() {
        pal.btn_pressed
    } else if resp.hovered() {
        pal.btn_hover
    } else {
        pal.btn_bg
    };
    ui.painter().rect(
        rect,
        egui::CornerRadius {
            nw: 3,
            sw: 3,
            ne: 0,
            se: 0,
        },
        fill,
        egui::Stroke::new(1.0_f32, pal.ribbon_border),
        egui::StrokeKind::Inside,
    );
    resp.on_hover_text(tip)
}

fn paint_split_drop_btn(
    ui: &mut egui::Ui,
    size: egui::Vec2,
    pal: &Palette,
    tip: &str,
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
    let fill = if resp.is_pointer_button_down_on() {
        pal.btn_pressed
    } else if resp.hovered() {
        pal.btn_hover
    } else {
        pal.btn_bg
    };
    ui.painter().rect(
        rect,
        egui::CornerRadius {
            nw: 0,
            sw: 0,
            ne: 3,
            se: 3,
        },
        fill,
        egui::Stroke::new(1.0_f32, pal.ribbon_border),
        egui::StrokeKind::Inside,
    );
    let chev_rect = egui::Rect::from_center_size(rect.center(), egui::vec2(8.0, 8.0));
    draw_icon(ui.painter(), chev_rect, Icon::ChevronDown, pal.text_muted);
    resp.on_hover_text(tip)
}

fn resolve_btn_colors(
    resp: &egui::Response,
    accent: GroupAccent,
    pal: &Palette,
    active: bool,
    enabled: bool,
) -> (egui::Color32, egui::Color32, egui::Color32, egui::Color32) {
    if !enabled {
        return (
            pal.ribbon_bg,
            pal.ribbon_border,
            pal.btn_disabled_fg,
            pal.btn_disabled_fg,
        );
    }
    if active {
        let fill = if resp.hovered() || resp.is_pointer_button_down_on() {
            accent.bg_active
        } else {
            accent.bg_soft
        };
        return (fill, accent.border, accent.fg, accent.fg);
    }
    if resp.is_pointer_button_down_on() {
        return (pal.btn_pressed, accent.border, accent.fg, pal.text_primary);
    }
    if resp.hovered() {
        return (accent.bg_hover, accent.border, accent.fg, pal.text_primary);
    }
    (pal.btn_bg, pal.ribbon_border, accent.fg, pal.text_primary)
}
