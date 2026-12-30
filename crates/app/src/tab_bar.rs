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

//! Barra inferior dedicada de abas (`L2`, Ondas 1 e 2: `T08`–`T18`).
//!
//! Posicionada abaixo da barra de rolagem horizontal da grade e acima da barra de status.
//! Suporta alternância por clique, criação (`+`), renomeação inline (duplo clique),
//! reordenação por arrastar com linha de inserção (`T11`), duplicação com/sem dados (`T12`),
//! exclusão irreversível com popover não modal ancorado (`T13`, `T17`), cor + 12 ícones
//! vetoriais (`T14`), menu de contexto unificado (`T15`), e rolagem horizontal (`◂ ▸`,
//! roda do mouse) + lista pesquisável `☰` (`T16`).

use crate::icons::{draw_icon, tab_icon_from_key, tab_icon_label, Icon, TAB_ICON_KEYS};
use crate::menu::{
    clamp_menu_pos, menu_item, menu_item_nav, menu_section_label, menu_separator,
    menu_surface_frame, secondary_button, MenuItem, MenuNavState,
};
use crate::popovers::{color_swatch_btn, parse_hex_color, STANDARD_COLOR_RGBS, THEME_COLOR_RGBS};
use crate::state::{
    EditorApp, TabContextMenuState, TabContextSubmenu, TabDragState, TabListPopoverState,
};
use crate::theme::Palette;
use nestor_core::{ColorRgba, SheetId, SheetKind};
use nestor_i18n::fmt1;

pub const TAB_BAR_HEIGHT: f32 = 28.0;
const TAB_DRAG_THRESHOLD: f32 = 5.0;
const TAB_GAP: f32 = 3.0;

struct TabVisualItem {
    id: SheetId,
    name: String,
    kind: SheetKind,
    color: Option<ColorRgba>,
    icon: Option<String>,
    width: f32,
}

fn default_icon_for_kind(kind: &SheetKind) -> Option<Icon> {
    match kind {
        SheetKind::Data => None,
        SheetKind::Dashboard => Some(Icon::TabChart),
        SheetKind::Custom(_) => Some(Icon::TabTag),
    }
}

fn tint_color(base: egui::Color32, tint: egui::Color32, alpha: f32) -> egui::Color32 {
    let inv = 1.0 - alpha;
    egui::Color32::from_rgb(
        (f32::from(base.r()) * inv + f32::from(tint.r()) * alpha).round() as u8,
        (f32::from(base.g()) * inv + f32::from(tint.g()) * alpha).round() as u8,
        (f32::from(base.b()) * inv + f32::from(tint.b()) * alpha).round() as u8,
    )
}

fn draw_nav_button(
    ui: &mut egui::Ui,
    label: &str,
    enabled: bool,
    tooltip: &str,
    pal: &Palette,
) -> (egui::Rect, bool) {
    let sense = if enabled {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(22.0, TAB_BAR_HEIGHT - 6.0), sense);
    let fill = if enabled && resp.hovered() {
        pal.btn_hover
    } else {
        egui::Color32::TRANSPARENT
    };
    ui.painter()
        .rect_filled(rect, egui::CornerRadius::same(4), fill);
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        label,
        pal.fonts.small_font(),
        if enabled {
            pal.text_primary
        } else {
            pal.btn_disabled_fg
        },
    );
    let clicked = enabled && resp.clicked();
    if !tooltip.is_empty() {
        resp.on_hover_text(tooltip);
    }
    (rect, clicked)
}

pub fn draw_tab_bar(ui: &mut egui::Ui, app: &mut EditorApp, pal: &Palette) {
    let bar_rect = ui.max_rect();
    ui.painter().line_segment(
        [
            egui::pos2(bar_rect.left(), bar_rect.top()),
            egui::pos2(bar_rect.right(), bar_rect.top()),
        ],
        egui::Stroke::new(1.0_f32, pal.ribbon_border),
    );

    let mut switch_to: Option<SheetId> = None;
    let mut start_rename: Option<SheetId> = None;
    let mut create_new = false;
    let mut create_new_dashboard = false;
    let mut commit_rename = false;
    let mut cancel_rename = false;
    let mut open_context: Option<(SheetId, egui::Pos2, egui::Rect)> = None;
    let mut toggle_list_anchor: Option<egui::Pos2> = None;
    let mut rename_error_anchor: Option<(egui::Rect, String)> = None;
    let mut commit_reorder: Option<(SheetId, usize)> = None;

    let active_id = app.active_sheet_id;
    let renaming_id = app.tab_rename.as_ref().map(|r| r.sheet_id);
    let rename_hint = app.t().tabs.rename_hint.clone();
    let new_tab_tip = app.t().tabs.new_tab_tooltip.clone();
    let new_dash_tab_tip = app.t().tabs.new_dashboard_tab_tooltip.clone();
    let scroll_left_tip = app.t().tabs.scroll_left_tip.clone();
    let scroll_right_tip = app.t().tabs.scroll_right_tip.clone();
    let list_tip = app.t().tabs.list_tooltip.clone();

    // Mede todas as abas primeiro para calcular overflow, rolagem e arraste (`T11`, `T16`).
    let mut items: Vec<TabVisualItem> = Vec::with_capacity(app.sheets.len());
    for slot in &app.sheets {
        let width = if renaming_id == Some(slot.meta.id) {
            let chars = app
                .tab_rename
                .as_ref()
                .map(|r| r.buffer.chars().count())
                .unwrap_or(slot.meta.name.chars().count());
            (chars as f32 * 7.5 + 34.0).clamp(90.0, 226.0)
        } else {
            let galley = ui.painter().layout_no_wrap(
                slot.meta.name.clone(),
                pal.fonts.small_font(),
                pal.text_primary,
            );
            let has_icon = slot
                .meta
                .icon
                .as_deref()
                .and_then(tab_icon_from_key)
                .or_else(|| default_icon_for_kind(&slot.meta.kind))
                .is_some();
            let icon_extra = if has_icon { 18.0 } else { 0.0 };
            (galley.size().x + 22.0 + icon_extra).clamp(64.0, 230.0)
        };
        items.push(TabVisualItem {
            id: slot.meta.id,
            name: slot.meta.name.clone(),
            kind: slot.meta.kind.clone(),
            color: slot.meta.color,
            icon: slot.meta.icon.clone(),
            width,
        });
    }

    let total_tabs_w: f32 = items.iter().map(|i| i.width).sum::<f32>()
        + (items.len().saturating_sub(1) as f32) * TAB_GAP;

    // Reserva espaço para controles à esquerda (`◂ ▸ ☰`) e botões `+` e `+ Dashboard` à direita.
    let left_controls_w = 22.0 * 3.0 + 4.0 * 2.0 + 10.0;
    let right_controls_w = 64.0;
    let strip_avail_w = (bar_rect.width() - left_controls_w - right_controls_w).max(60.0);
    let max_scroll = (total_tabs_w - strip_avail_w).max(0.0);

    // Garante a aba ativa visível quando solicitada (troca, criação, Ctrl+PageUp/PageDown).
    if app.scroll_active_tab_into_view {
        let mut x = 0.0_f32;
        for item in &items {
            if item.id == active_id {
                if x < app.tab_bar_scroll_x {
                    app.tab_bar_scroll_x = x;
                } else if x + item.width > app.tab_bar_scroll_x + strip_avail_w {
                    app.tab_bar_scroll_x = (x + item.width - strip_avail_w).max(0.0);
                }
                break;
            }
            x += item.width + TAB_GAP;
        }
        app.scroll_active_tab_into_view = false;
    }
    app.tab_bar_scroll_x = app.tab_bar_scroll_x.clamp(0.0, max_scroll);

    // Roda do mouse sobre a barra de abas rola horizontalmente (`T16`).
    if max_scroll > 0.0 {
        let hover_bar = ui
            .ctx()
            .input(|i| i.pointer.hover_pos().is_some_and(|p| bar_rect.contains(p)));
        if hover_bar {
            let (dx, dy) = ui
                .ctx()
                .input(|i| (i.smooth_scroll_delta.x, i.smooth_scroll_delta.y));
            let delta = if dx.abs() > 0.5 { -dx } else { -dy };
            if delta.abs() > 0.5 {
                app.tab_bar_scroll_x = (app.tab_bar_scroll_x + delta).clamp(0.0, max_scroll);
            }
        }
    }

    let can_scroll_left = app.tab_bar_scroll_x > 0.5;
    let can_scroll_right = app.tab_bar_scroll_x + 0.5 < max_scroll;
    let tab_h = TAB_BAR_HEIGHT - 5.0;

    let mut tab_rects: Vec<(SheetId, egui::Rect)> = Vec::with_capacity(items.len());
    let mut strip_rect_out = egui::Rect::NOTHING;

    ui.horizontal_centered(|ui| {
        ui.add_space(4.0);
        ui.spacing_mut().item_spacing.x = 2.0;

        if draw_nav_button(ui, "◂", can_scroll_left, &scroll_left_tip, pal).1 {
            app.tab_bar_scroll_x = (app.tab_bar_scroll_x - 140.0).clamp(0.0, max_scroll);
        }
        if draw_nav_button(ui, "▸", can_scroll_right, &scroll_right_tip, pal).1 {
            app.tab_bar_scroll_x = (app.tab_bar_scroll_x + 140.0).clamp(0.0, max_scroll);
        }
        let (list_rect, list_clicked) = draw_nav_button(ui, "☰", true, &list_tip, pal);
        if list_clicked {
            toggle_list_anchor = Some(egui::pos2(list_rect.left(), list_rect.top()));
        }

        ui.add_space(4.0);

        // Área recortada onde as abas rolam horizontalmente.
        let (strip_rect, _) = ui.allocate_exact_size(
            egui::vec2(strip_avail_w, TAB_BAR_HEIGHT - 2.0),
            egui::Sense::hover(),
        );
        strip_rect_out = strip_rect;

        let mut cursor_x = strip_rect.left() - app.tab_bar_scroll_x;
        let tab_top = strip_rect.center().y - tab_h * 0.5;

        for (idx, item) in items.iter().enumerate() {
            let tab_rect = egui::Rect::from_min_size(
                egui::pos2(cursor_x, tab_top),
                egui::vec2(item.width, tab_h),
            );
            cursor_x += item.width + TAB_GAP;
            tab_rects.push((item.id, tab_rect));

            // Pular pintura fora da área visível da faixa de abas.
            if tab_rect.right() < strip_rect.left() || tab_rect.left() > strip_rect.right() {
                continue;
            }
            let visible_rect = tab_rect.intersect(strip_rect);
            let is_active = item.id == active_id;
            let is_renaming = renaming_id == Some(item.id);

            if is_renaming {
                let mut err_now = None;
                let mut edit_rect = tab_rect;
                let mut child_ui = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(tab_rect)
                        .layout(egui::Layout::left_to_right(egui::Align::Center)),
                );
                child_ui.set_clip_rect(strip_rect);
                if let Some(session) = app.tab_rename.as_mut() {
                    let stroke_col = if session.error_msg.is_some() {
                        pal.invalid_fg
                    } else {
                        pal.accent
                    };
                    let frame_resp = egui::Frame::new()
                        .fill(pal.band_even)
                        .stroke(egui::Stroke::new(1.5_f32, stroke_col))
                        .corner_radius(egui::CornerRadius::same(4))
                        .inner_margin(egui::Margin::symmetric(5, 2))
                        .show(&mut child_ui, |ui| {
                            let te = egui::TextEdit::singleline(&mut session.buffer)
                                .desired_width((item.width - 14.0).max(60.0))
                                .frame(false)
                                .font(pal.fonts.small_font());
                            let resp = ui.add(te);
                            if session.request_focus {
                                resp.request_focus();
                                if session.select_all {
                                    if let Some(mut state) =
                                        egui::TextEdit::load_state(ui.ctx(), resp.id)
                                    {
                                        state.cursor.set_char_range(Some(
                                            egui::text::CCursorRange::two(
                                                egui::text::CCursor::new(0),
                                                egui::text::CCursor::new(
                                                    session.buffer.chars().count(),
                                                ),
                                            ),
                                        ));
                                        state.store(ui.ctx(), resp.id);
                                    }
                                    session.select_all = false;
                                }
                                session.request_focus = false;
                            }
                            if resp.changed() {
                                session.error_msg = None;
                            }
                            let enter =
                                resp.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                            let esc = ui.input(|i| i.key_pressed(egui::Key::Escape));
                            if esc {
                                cancel_rename = true;
                            } else if enter || resp.lost_focus() {
                                commit_rename = true;
                            }
                        });
                    edit_rect = frame_resp.response.rect;
                    err_now = session.error_msg.clone();
                }
                if let Some(err) = err_now {
                    rename_error_anchor = Some((edit_rect, err));
                }
                continue;
            }

            let id = ui.make_persistent_id(("sheet_tab", item.id));
            let resp = ui.interact(visible_rect, id, egui::Sense::click_and_drag());

            let custom_c32 = item.color.map(EditorApp::to_color32);
            let base_fill = if is_active {
                pal.band_even
            } else if resp.hovered() {
                pal.btn_hover
            } else {
                pal.ribbon_bg
            };
            let fill = if let Some(cc) = custom_c32 {
                let alpha = if is_active {
                    if pal.dark_mode {
                        0.24
                    } else {
                        0.14
                    }
                } else if resp.hovered() {
                    if pal.dark_mode {
                        0.20
                    } else {
                        0.12
                    }
                } else {
                    if pal.dark_mode {
                        0.14
                    } else {
                        0.08
                    }
                };
                tint_color(base_fill, cc, alpha)
            } else {
                base_fill
            };
            let border_col = if is_active {
                pal.ribbon_border
            } else {
                pal.grid_line
            };

            let clipped = ui.painter().with_clip_rect(strip_rect);
            clipped.rect(
                tab_rect,
                egui::CornerRadius {
                    nw: 0,
                    ne: 0,
                    sw: 4,
                    se: 4,
                },
                fill,
                egui::Stroke::new(1.0_f32, border_col),
                egui::StrokeKind::Inside,
            );

            // Faixa de destaque inferior (cor da aba ou acento quando ativa)
            let stripe_col = custom_c32.or_else(|| is_active.then_some(pal.accent));
            if let Some(sc) = stripe_col {
                let h = if is_active { 3.0 } else { 2.0 };
                let stripe = egui::Rect::from_min_max(
                    egui::pos2(tab_rect.left() + 2.0, tab_rect.bottom() - h),
                    egui::pos2(tab_rect.right() - 2.0, tab_rect.bottom()),
                );
                clipped.rect_filled(stripe, egui::CornerRadius::same(1), sc);
            }

            let text_col = if is_active {
                pal.text_primary
            } else {
                pal.text_muted
            };
            let icon_opt = item
                .icon
                .as_deref()
                .and_then(tab_icon_from_key)
                .or_else(|| default_icon_for_kind(&item.kind));
            let galley =
                ui.painter()
                    .layout_no_wrap(item.name.clone(), pal.fonts.small_font(), text_col);
            let icon_w = if icon_opt.is_some() { 13.0 } else { 0.0 };
            let icon_gap = if icon_opt.is_some() { 4.0 } else { 0.0 };
            let content_w = icon_w + icon_gap + galley.size().x;
            let content_left = (tab_rect.center().x - content_w * 0.5).max(tab_rect.left() + 6.0);

            let inner_clip = ui
                .painter()
                .with_clip_rect(visible_rect.shrink2(egui::vec2(5.0, 1.0)));
            if let Some(ic) = icon_opt {
                let ic_rect = egui::Rect::from_center_size(
                    egui::pos2(content_left + icon_w * 0.5, tab_rect.center().y - 0.5),
                    egui::vec2(icon_w, icon_w),
                );
                let ic_color = custom_c32.unwrap_or(text_col);
                draw_icon(&inner_clip, ic_rect, ic, ic_color);
            }
            let text_pos = egui::pos2(
                content_left + icon_w + icon_gap,
                tab_rect.center().y - galley.size().y * 0.5 - 0.5,
            );
            inner_clip.galley(text_pos, galley, text_col);

            // Início e acompanhamento de arraste para reordenação (`T11`)
            if resp.drag_started_by(egui::PointerButton::Primary) {
                if let Some(pos) = resp.interact_pointer_pos() {
                    app.tab_drag = Some(TabDragState {
                        sheet_id: item.id,
                        origin_index: idx,
                        start_x: pos.x,
                        current_x: pos.x,
                        active: false,
                    });
                }
            }
            if resp.double_clicked() {
                start_rename = Some(item.id);
                app.tab_drag = None;
            } else if resp.secondary_clicked() {
                let pos = resp
                    .interact_pointer_pos()
                    .unwrap_or_else(|| egui::pos2(tab_rect.left(), tab_rect.top()));
                open_context = Some((item.id, pos, tab_rect));
            } else if resp.clicked() && !is_active {
                switch_to = Some(item.id);
            }
            resp.on_hover_text(&rename_hint);
        }

        // Botão `+` para criar nova aba (`T09`)
        ui.add_space(4.0);
        let (plus_rect, plus_resp) =
            ui.allocate_exact_size(egui::vec2(24.0, TAB_BAR_HEIGHT - 6.0), egui::Sense::click());
        let plus_fill = if plus_resp.hovered() {
            pal.btn_hover
        } else {
            egui::Color32::TRANSPARENT
        };
        ui.painter()
            .rect_filled(plus_rect, egui::CornerRadius::same(4), plus_fill);
        ui.painter().text(
            plus_rect.center(),
            egui::Align2::CENTER_CENTER,
            "+",
            pal.fonts.body_font(),
            pal.text_primary,
        );
        if plus_resp.clicked() {
            create_new = true;
        }
        plus_resp.on_hover_text(&new_tab_tip);

        let (dash_rect, dash_resp) =
            ui.allocate_exact_size(egui::vec2(26.0, 22.0), egui::Sense::click());
        let dash_bg = if dash_resp.hovered() {
            pal.btn_hover
        } else {
            egui::Color32::TRANSPARENT
        };
        ui.painter()
            .rect_filled(dash_rect, egui::CornerRadius::same(4), dash_bg);
        let dash_ic = egui::Rect::from_center_size(dash_rect.center(), egui::vec2(14.0, 14.0));
        draw_icon(ui.painter(), dash_ic, Icon::TabChart, pal.accent);
        if dash_resp.clicked() {
            create_new_dashboard = true;
        }
        dash_resp.on_hover_text(&new_dash_tab_tip);
    });

    // Atualiza arraste de reordenação e desenha linha indicadora de inserção (`T11`).
    if let Some(mut drag) = app.tab_drag.take() {
        let (pointer_pos, primary_down) = ui
            .ctx()
            .input(|i| (i.pointer.interact_pos(), i.pointer.primary_down()));
        if let Some(pos) = pointer_pos {
            drag.current_x = pos.x;
            if (drag.current_x - drag.start_x).abs() >= TAB_DRAG_THRESHOLD {
                drag.active = true;
            }
        }
        if drag.active && !tab_rects.is_empty() {
            // Calcula slot de inserção (0..=len) com base no centro de cada aba.
            let mut insert_slot = tab_rects.len();
            let mut line_x = tab_rects
                .last()
                .map(|(_, r)| r.right())
                .unwrap_or(strip_rect_out.left());
            for (i, (_, r)) in tab_rects.iter().enumerate() {
                if drag.current_x < r.center().x {
                    insert_slot = i;
                    line_x = r.left() - TAB_GAP * 0.5;
                    break;
                }
            }
            line_x = line_x.clamp(strip_rect_out.left(), strip_rect_out.right());
            ui.painter().line_segment(
                [
                    egui::pos2(line_x, strip_rect_out.top() + 2.0),
                    egui::pos2(line_x, strip_rect_out.bottom() - 2.0),
                ],
                egui::Stroke::new(2.5_f32, pal.accent),
            );
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);

            if !primary_down {
                let target_idx = if insert_slot > drag.origin_index {
                    insert_slot.saturating_sub(1)
                } else {
                    insert_slot
                };
                if target_idx != drag.origin_index {
                    commit_reorder = Some((drag.sheet_id, target_idx));
                }
            } else {
                app.tab_drag = Some(drag);
            }
        } else if primary_down {
            app.tab_drag = Some(drag);
        }
    }

    // Dica inline não modal de erro de renomeação ancorada acima da aba (`T10`, `T17`)
    if let Some((anchor, err_msg)) = rename_error_anchor {
        let pos = egui::pos2(anchor.left(), (anchor.top() - 28.0).max(4.0));
        egui::Area::new(egui::Id::new("tab_rename_error_tip"))
            .order(egui::Order::Tooltip)
            .fixed_pos(pos)
            .interactable(false)
            .show(ui.ctx(), |ui| {
                egui::Frame::new()
                    .fill(pal.invalid_bg)
                    .stroke(egui::Stroke::new(1.0_f32, pal.invalid_fg))
                    .corner_radius(egui::CornerRadius::same(4))
                    .inner_margin(egui::Margin::symmetric(8, 4))
                    .show(ui, |ui| {
                        ui.label(
                            egui::RichText::new(err_msg)
                                .font(pal.fonts.small_font())
                                .color(pal.invalid_fg),
                        );
                    });
            });
    }

    if cancel_rename {
        app.cancel_tab_rename();
    } else if commit_rename {
        app.commit_tab_rename();
    }
    if let Some((sid, new_idx)) = commit_reorder {
        app.reorder_sheet(sid, new_idx);
    }
    if let Some(sid) = switch_to {
        if app.formula_edit.is_some() {
            app.switch_sheet_for_formula_pick(sid);
        } else {
            app.switch_to_sheet(sid);
        }
    }
    if let Some(sid) = start_rename {
        app.start_tab_rename(sid);
    }
    if create_new {
        app.create_new_sheet();
    }
    if create_new_dashboard {
        app.create_dashboard_sheet();
    }
    if let Some((sid, pos, tab_rect)) = open_context {
        app.close_all_popovers();
        let initial_hex = app
            .sheets
            .iter()
            .find(|s| s.meta.id == sid)
            .and_then(|s| s.meta.color)
            .map(|c| format!("#{:02X}{:02X}{:02X}", c.0[0], c.0[1], c.0[2]))
            .unwrap_or_else(|| "#217346".to_string());
        app.tab_context_menu = Some(TabContextMenuState {
            sheet_id: sid,
            pos,
            tab_rect,
            just_opened: true,
            nav: MenuNavState::default(),
            active_submenu: None,
            custom_hex: initial_hex,
            show_custom_hex: false,
        });
    }
    if let Some(anchor) = toggle_list_anchor {
        if app.tab_list_popover.is_some() {
            app.tab_list_popover = None;
        } else {
            app.close_all_popovers();
            app.tab_list_popover = Some(TabListPopoverState {
                anchor_pos: anchor,
                search_text: String::new(),
                just_opened: true,
                request_focus: true,
            });
        }
    }
}

/// Desenha todos os popovers não modais relacionados às abas (`T13`, `T14`, `T15`, `T16`, `T17`).
pub fn draw_tab_popovers(ctx: &egui::Context, app: &mut EditorApp, pal: &Palette) {
    draw_tab_context_menu(ctx, app, pal);
    draw_tab_delete_confirm_popover(ctx, app, pal);
    draw_tab_list_popover(ctx, app, pal);
}

fn draw_tab_context_menu(ctx: &egui::Context, app: &mut EditorApp, pal: &Palette) {
    let Some(mut st) = app.tab_context_menu.take() else {
        return;
    };
    let Some(idx) = app.sheets.iter().position(|s| s.meta.id == st.sheet_id) else {
        return;
    };
    let total_sheets = app.sheets.len();
    let is_data_sheet = app.sheets[idx].meta.kind.is_data();
    let current_color = app.sheets[idx].meta.color;
    let current_icon = app.sheets[idx].meta.icon.clone();
    let t = app.t();

    let mut keep_open = true;
    let mut sub_rect = egui::Rect::NOTHING;
    let mut open_delete_after: Option<(SheetId, egui::Rect)> = None;

    let menu_w = 220.0;
    let est_h = 270.0;
    let pos = clamp_menu_pos(ctx, egui::pos2(st.pos.x, st.pos.y - est_h), menu_w, est_h);

    let area_resp = egui::Area::new(egui::Id::new("tab_context_menu_popover"))
        .order(egui::Order::Foreground)
        .fixed_pos(pos)
        .show(ctx, |ui| {
            menu_surface_frame(pal).show(ui, |ui| {
                ui.set_width(menu_w);
                st.nav.begin_frame(ctx);

                if menu_item_nav(
                    ui,
                    MenuItem::new(&t.tabs.ctx_insert).icon(Icon::Plus),
                    pal,
                    Some(&mut st.nav),
                )
                .1
                {
                    app.create_new_sheet();
                    keep_open = false;
                }
                if menu_item_nav(
                    ui,
                    MenuItem::new(&t.tabs.ctx_rename).icon(Icon::Pencil),
                    pal,
                    Some(&mut st.nav),
                )
                .1
                {
                    app.start_tab_rename(st.sheet_id);
                    keep_open = false;
                }

                let (dup_r, dup_click) = menu_item_nav(
                    ui,
                    MenuItem::new(&t.tabs.ctx_duplicate)
                        .icon(Icon::Copy)
                        .submenu(true),
                    pal,
                    Some(&mut st.nav),
                );
                if dup_r.hovered() || dup_click {
                    st.active_submenu = Some(TabContextSubmenu::Duplicate);
                }

                menu_separator(ui, pal);

                let (col_r, col_click) = menu_item_nav(
                    ui,
                    MenuItem::new(&t.tabs.ctx_color)
                        .icon(Icon::Palette)
                        .submenu(true),
                    pal,
                    Some(&mut st.nav),
                );
                if col_r.hovered() || col_click {
                    st.active_submenu = Some(TabContextSubmenu::Color);
                }

                let (ic_r, ic_click) = menu_item_nav(
                    ui,
                    MenuItem::new(&t.tabs.ctx_icon)
                        .icon(Icon::TabTag)
                        .submenu(true),
                    pal,
                    Some(&mut st.nav),
                );
                if ic_r.hovered() || ic_click {
                    st.active_submenu = Some(TabContextSubmenu::Icon);
                }

                menu_separator(ui, pal);

                if menu_item_nav(
                    ui,
                    MenuItem::new(&t.tabs.ctx_move_left)
                        .icon(Icon::ArrowUp)
                        .enabled(idx > 0),
                    pal,
                    Some(&mut st.nav),
                )
                .1
                {
                    app.move_sheet_left(st.sheet_id);
                    keep_open = false;
                }
                if menu_item_nav(
                    ui,
                    MenuItem::new(&t.tabs.ctx_move_right)
                        .icon(Icon::ArrowDown)
                        .enabled(idx + 1 < total_sheets),
                    pal,
                    Some(&mut st.nav),
                )
                .1
                {
                    app.move_sheet_right(st.sheet_id);
                    keep_open = false;
                }

                menu_separator(ui, pal);

                let can_delete = total_sheets > 1;
                if menu_item_nav(
                    ui,
                    MenuItem::new(&t.tabs.ctx_delete)
                        .icon(Icon::Trash)
                        .destructive(true)
                        .enabled(can_delete)
                        .disabled_tip(&t.tabs.ctx_delete_last_tip),
                    pal,
                    Some(&mut st.nav),
                )
                .1
                {
                    open_delete_after = Some((st.sheet_id, st.tab_rect));
                    keep_open = false;
                }
            });
        });
    let main_rect = area_resp.response.rect;

    // Submenu lateral ancorado ao menu principal
    if keep_open {
        if let Some(sub) = st.active_submenu {
            let screen = ctx.screen_rect();
            let (sub_w, sub_h) = match sub {
                TabContextSubmenu::Duplicate => (230.0, 74.0),
                TabContextSubmenu::Color => (240.0, 290.0),
                TabContextSubmenu::Icon => (210.0, 310.0),
            };
            let pref_x = if main_rect.right() + sub_w + 6.0 <= screen.right() {
                main_rect.right() + 2.0
            } else {
                (main_rect.left() - sub_w - 2.0).max(4.0)
            };
            let sub_pos = clamp_menu_pos(ctx, egui::pos2(pref_x, main_rect.top()), sub_w, sub_h);
            let sr = egui::Area::new(egui::Id::new("tab_context_submenu_popover"))
                .order(egui::Order::Foreground)
                .fixed_pos(sub_pos)
                .show(ctx, |ui| {
                    menu_surface_frame(pal).show(ui, |ui| match sub {
                        TabContextSubmenu::Duplicate => {
                            ui.set_width(sub_w);
                            if menu_item(
                                ui,
                                MenuItem::new(&t.tabs.ctx_duplicate_full).icon(Icon::Copy),
                                pal,
                            )
                            .1
                            {
                                app.duplicate_sheet(st.sheet_id, true);
                                keep_open = false;
                            }
                            if is_data_sheet
                                && menu_item(
                                    ui,
                                    MenuItem::new(&t.tabs.ctx_duplicate_structure)
                                        .icon(Icon::BlocksPlus),
                                    pal,
                                )
                                .1
                            {
                                app.duplicate_sheet(st.sheet_id, false);
                                keep_open = false;
                            }
                        }
                        TabContextSubmenu::Color => {
                            ui.set_width(224.0);
                            if menu_item(
                                ui,
                                MenuItem::new(&t.tabs.ctx_color_default).icon(Icon::EraserBrush),
                                pal,
                            )
                            .1
                            {
                                app.set_sheet_appearance(st.sheet_id, None, current_icon.clone());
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
                                        if color_swatch_btn(
                                            ui,
                                            rgba,
                                            name,
                                            current_color == Some(rgba),
                                            pal,
                                        ) {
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
                                    if color_swatch_btn(
                                        ui,
                                        rgba,
                                        name,
                                        current_color == Some(rgba),
                                        pal,
                                    ) {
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
                                st.show_custom_hex = !st.show_custom_hex;
                            }
                            if st.show_custom_hex {
                                ui.horizontal(|ui| {
                                    ui.add(
                                        egui::TextEdit::singleline(&mut st.custom_hex)
                                            .desired_width(86.0)
                                            .hint_text("#RRGGBB"),
                                    );
                                    if let Some(c) = parse_hex_color(&st.custom_hex) {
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
                                        if ui.button(&t.ribbon.color_apply).clicked() {
                                            picked = Some(c);
                                        }
                                    }
                                });
                            }
                            if let Some(col) = picked {
                                app.set_sheet_appearance(
                                    st.sheet_id,
                                    Some(col),
                                    current_icon.clone(),
                                );
                                keep_open = false;
                            }
                        }
                        TabContextSubmenu::Icon => {
                            ui.set_width(198.0);
                            if menu_item(
                                ui,
                                MenuItem::new(&t.tabs.ctx_icon_none)
                                    .icon(Icon::EraserBrush)
                                    .checked(current_icon.is_none()),
                                pal,
                            )
                            .1
                            {
                                app.set_sheet_appearance(st.sheet_id, current_color, None);
                                keep_open = false;
                            }
                            menu_separator(ui, pal);
                            egui::ScrollArea::vertical()
                                .max_height(250.0)
                                .show(ui, |ui| {
                                    for key in TAB_ICON_KEYS {
                                        let Some(ic) = tab_icon_from_key(key) else {
                                            continue;
                                        };
                                        let lbl = tab_icon_label(key, &t.tabs);
                                        let is_sel = current_icon.as_deref() == Some(key);
                                        if menu_item(
                                            ui,
                                            MenuItem::new(lbl).icon(ic).checked(is_sel),
                                            pal,
                                        )
                                        .1
                                        {
                                            app.set_sheet_appearance(
                                                st.sheet_id,
                                                current_color,
                                                Some(key.to_string()),
                                            );
                                            keep_open = false;
                                        }
                                    }
                                });
                        }
                    });
                });
            sub_rect = sr.response.rect;
        }
    }

    let esc = ctx.input(|i| i.key_pressed(egui::Key::Escape));
    let clicked_outside = !st.just_opened
        && ctx.input(|i| {
            (i.pointer.primary_clicked() || i.pointer.secondary_clicked())
                && i.pointer.interact_pos().is_some_and(|p| {
                    !main_rect.contains(p)
                        && (sub_rect == egui::Rect::NOTHING || !sub_rect.contains(p))
                })
        });
    st.just_opened = false;

    if let Some((sid, anchor)) = open_delete_after {
        app.open_tab_delete_confirm(sid, anchor);
    } else if keep_open && !esc && !clicked_outside {
        app.tab_context_menu = Some(st);
    }
}

fn draw_tab_delete_confirm_popover(ctx: &egui::Context, app: &mut EditorApp, pal: &Palette) {
    let Some(mut st) = app.tab_delete_confirm.take() else {
        return;
    };
    let t = app.t();
    let mut confirm = false;
    let mut cancel = false;

    let pop_w = 340.0;
    let extra_h = (if st.affected_formulas.is_empty() {
        0.0
    } else {
        (st.affected_formulas.len().min(6) as f32) * 18.0 + 36.0
    }) + (if st.affected_dashboard_widgets.is_empty() {
        0.0
    } else {
        (st.affected_dashboard_widgets.len().min(5) as f32) * 18.0 + 78.0
    }) + if st.has_dashboard { 42.0 } else { 0.0 };
    let est_h = 160.0 + extra_h;
    let pref = egui::pos2(st.anchor_rect.left(), st.anchor_rect.top() - est_h - 6.0);
    let pos = clamp_menu_pos(ctx, pref, pop_w, est_h);

    let area_resp = egui::Area::new(egui::Id::new("tab_delete_confirm_popover"))
        .order(egui::Order::Foreground)
        .fixed_pos(pos)
        .show(ctx, |ui| {
            menu_surface_frame(pal)
                .inner_margin(egui::Margin::same(12))
                .show(ui, |ui| {
                    ui.set_width(pop_w - 24.0);
                    ui.horizontal(|ui| {
                        let (r, _) =
                            ui.allocate_exact_size(egui::vec2(18.0, 18.0), egui::Sense::hover());
                        draw_icon(ui.painter(), r, Icon::Warning, pal.invalid_fg);
                        ui.label(
                            egui::RichText::new(fmt1(&t.tabs.delete_confirm_title, &st.sheet_name))
                                .font(pal.fonts.body_font())
                                .strong()
                                .color(pal.text_primary),
                        );
                    });
                    ui.add_space(6.0);
                    ui.label(
                        egui::RichText::new(&t.tabs.delete_confirm_irreversible)
                            .font(pal.fonts.small_font())
                            .color(pal.text_primary),
                    );
                    ui.add_space(4.0);
                    let rec_msg = if st.record_count == 0 {
                        t.tabs.delete_confirm_zero_records.clone()
                    } else {
                        fmt1(&t.tabs.delete_confirm_records, st.record_count)
                    };
                    ui.label(
                        egui::RichText::new(rec_msg)
                            .font(pal.fonts.small_font())
                            .color(pal.text_muted),
                    );

                    if st.has_dashboard {
                        ui.add_space(6.0);
                        egui::Frame::new()
                            .fill(pal.invalid_bg)
                            .stroke(egui::Stroke::new(1.0_f32, pal.invalid_fg))
                            .corner_radius(egui::CornerRadius::same(4))
                            .inner_margin(egui::Margin::same(6))
                            .show(ui, |ui| {
                                ui.label(
                                    egui::RichText::new(&t.dashboard.delete_confirm_warning)
                                        .font(pal.fonts.small_font())
                                        .strong()
                                        .color(pal.invalid_fg),
                                );
                            });
                    }

                    if !st.affected_formulas.is_empty() {
                        ui.add_space(6.0);
                        egui::Frame::new()
                            .fill(pal.invalid_bg)
                            .stroke(egui::Stroke::new(1.0_f32, pal.invalid_fg))
                            .corner_radius(egui::CornerRadius::same(4))
                            .inner_margin(egui::Margin::same(6))
                            .show(ui, |ui| {
                                ui.label(
                                    egui::RichText::new(&t.tabs.delete_affected_formulas)
                                        .font(pal.fonts.small_font())
                                        .strong()
                                        .color(pal.invalid_fg),
                                );
                                egui::ScrollArea::vertical()
                                    .max_height(100.0)
                                    .show(ui, |ui| {
                                        for item in &st.affected_formulas {
                                            ui.label(
                                                egui::RichText::new(format!("• {item}"))
                                                    .font(pal.fonts.small_font())
                                                    .color(pal.text_primary),
                                            );
                                        }
                                    });
                            });
                    }

                    if !st.affected_dashboard_widgets.is_empty() {
                        ui.add_space(6.0);
                        egui::Frame::new()
                            .fill(pal.invalid_bg)
                            .stroke(egui::Stroke::new(1.0_f32, pal.invalid_fg))
                            .corner_radius(egui::CornerRadius::same(4))
                            .inner_margin(egui::Margin::same(6))
                            .show(ui, |ui| {
                                ui.label(
                                    egui::RichText::new(&t.tabs.delete_affected_dashboard_widgets)
                                        .font(pal.fonts.small_font())
                                        .strong()
                                        .color(pal.invalid_fg),
                                );
                                egui::ScrollArea::vertical()
                                    .id_salt("tab_del_dash_widgets")
                                    .max_height(88.0)
                                    .show(ui, |ui| {
                                        for item in &st.affected_dashboard_widgets {
                                            ui.label(
                                                egui::RichText::new(format!(
                                                    "• {} › {}",
                                                    item.dashboard_sheet_name, item.widget_label
                                                ))
                                                .font(pal.fonts.small_font())
                                                .color(pal.text_primary),
                                            );
                                        }
                                    });
                                if !st.rebind_candidates.is_empty() {
                                    ui.add_space(4.0);
                                    ui.label(
                                        egui::RichText::new(&t.tabs.delete_rebind_dashboard_label)
                                            .font(pal.fonts.small_font())
                                            .color(pal.text_primary),
                                    );
                                    let selected_lbl = match st.rebind_target_sheet {
                                        None => t.tabs.delete_rebind_keep_unlinked.clone(),
                                        Some(tid) => st
                                            .rebind_candidates
                                            .iter()
                                            .find(|(id, _)| *id == tid)
                                            .map(|(_, name)| {
                                                fmt1(&t.tabs.delete_rebind_to_sheet, name)
                                            })
                                            .unwrap_or_else(|| {
                                                t.tabs.delete_rebind_keep_unlinked.clone()
                                            }),
                                    };
                                    egui::ComboBox::from_id_salt("tab_del_rebind_combo")
                                        .width((pop_w - 44.0).max(160.0))
                                        .selected_text(selected_lbl)
                                        .show_ui(ui, |ui| {
                                            ui.selectable_value(
                                                &mut st.rebind_target_sheet,
                                                None,
                                                &t.tabs.delete_rebind_keep_unlinked,
                                            );
                                            for (cand_id, cand_name) in &st.rebind_candidates {
                                                ui.selectable_value(
                                                    &mut st.rebind_target_sheet,
                                                    Some(*cand_id),
                                                    fmt1(&t.tabs.delete_rebind_to_sheet, cand_name),
                                                );
                                            }
                                        });
                                }
                            });
                    }

                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if secondary_button(ui, &t.filter.cancel, pal).clicked() {
                            cancel = true;
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let btn = egui::Button::new(
                                egui::RichText::new(&t.tabs.delete_confirm_btn)
                                    .font(pal.fonts.small_font())
                                    .strong()
                                    .color(egui::Color32::WHITE),
                            )
                            .fill(pal.invalid_fg)
                            .corner_radius(egui::CornerRadius::same(4));
                            if ui.add(btn).clicked() {
                                confirm = true;
                            }
                        });
                    });
                });
        });

    let esc = ctx.input(|i| i.key_pressed(egui::Key::Escape));
    let clicked_outside = !st.just_opened
        && ctx.input(|i| {
            i.pointer.primary_clicked()
                && i.pointer
                    .interact_pos()
                    .is_some_and(|p| !area_resp.response.rect.contains(p))
        });
    st.just_opened = false;

    if confirm {
        app.delete_sheet_irreversible_with_rebind(st.sheet_id, st.rebind_target_sheet);
    } else if !cancel && !esc && !clicked_outside {
        app.tab_delete_confirm = Some(st);
    }
}

fn draw_tab_list_popover(ctx: &egui::Context, app: &mut EditorApp, pal: &Palette) {
    let Some(mut st) = app.tab_list_popover.take() else {
        return;
    };
    let t = app.t();
    let mut switch_to: Option<SheetId> = None;
    let pop_w = 260.0;
    let est_h = 310.0;
    let pref = egui::pos2(st.anchor_pos.x, st.anchor_pos.y - est_h - 4.0);
    let pos = clamp_menu_pos(ctx, pref, pop_w, est_h);

    let tabs_snap: Vec<(SheetId, String, Option<ColorRgba>, Option<String>)> = app
        .sheets
        .iter()
        .map(|s| {
            (
                s.meta.id,
                s.meta.name.clone(),
                s.meta.color,
                s.meta.icon.clone(),
            )
        })
        .collect();
    let active_id = app.active_sheet_id;

    let area_resp = egui::Area::new(egui::Id::new("tab_list_popover"))
        .order(egui::Order::Foreground)
        .fixed_pos(pos)
        .show(ctx, |ui| {
            menu_surface_frame(pal)
                .inner_margin(egui::Margin::same(8))
                .show(ui, |ui| {
                    ui.set_width(pop_w - 16.0);
                    let te = egui::TextEdit::singleline(&mut st.search_text)
                        .desired_width(pop_w - 20.0)
                        .hint_text(&t.tabs.list_search_hint)
                        .font(pal.fonts.small_font());
                    let resp = ui.add(te);
                    if st.request_focus {
                        resp.request_focus();
                        st.request_focus = false;
                    }
                    ui.add_space(6.0);
                    let needle = st.search_text.trim().to_lowercase();
                    egui::ScrollArea::vertical()
                        .max_height(240.0)
                        .show(ui, |ui| {
                            for (sid, name, color_opt, icon_opt) in &tabs_snap {
                                if !needle.is_empty() && !name.to_lowercase().contains(&needle) {
                                    continue;
                                }
                                let is_active = *sid == active_id;
                                let (row_r, row_resp) = ui.allocate_exact_size(
                                    egui::vec2(pop_w - 24.0, 24.0),
                                    egui::Sense::click(),
                                );
                                let bg = if row_resp.hovered() {
                                    pal.btn_hover
                                } else if is_active {
                                    pal.accent_soft
                                } else {
                                    egui::Color32::TRANSPARENT
                                };
                                ui.painter()
                                    .rect_filled(row_r, egui::CornerRadius::same(4), bg);
                                let swatch_r = egui::Rect::from_center_size(
                                    egui::pos2(row_r.left() + 8.0, row_r.center().y),
                                    egui::vec2(6.0, 14.0),
                                );
                                let sw_col =
                                    color_opt.map(EditorApp::to_color32).unwrap_or_else(|| {
                                        if is_active {
                                            pal.accent
                                        } else {
                                            pal.grid_line
                                        }
                                    });
                                ui.painter().rect_filled(
                                    swatch_r,
                                    egui::CornerRadius::same(2),
                                    sw_col,
                                );
                                let mut x = swatch_r.right() + 7.0;
                                if let Some(ic) = icon_opt.as_deref().and_then(tab_icon_from_key) {
                                    let ic_r = egui::Rect::from_center_size(
                                        egui::pos2(x + 6.0, row_r.center().y),
                                        egui::vec2(12.0, 12.0),
                                    );
                                    draw_icon(
                                        ui.painter(),
                                        ic_r,
                                        ic,
                                        color_opt
                                            .map(EditorApp::to_color32)
                                            .unwrap_or(pal.text_primary),
                                    );
                                    x += 17.0;
                                }
                                ui.painter().text(
                                    egui::pos2(x, row_r.center().y),
                                    egui::Align2::LEFT_CENTER,
                                    name,
                                    pal.fonts.small_font(),
                                    pal.text_primary,
                                );
                                if row_resp.clicked() {
                                    switch_to = Some(*sid);
                                }
                            }
                        });
                });
        });

    let esc = ctx.input(|i| i.key_pressed(egui::Key::Escape));
    let clicked_outside = !st.just_opened
        && ctx.input(|i| {
            i.pointer.primary_clicked()
                && i.pointer
                    .interact_pos()
                    .is_some_and(|p| !area_resp.response.rect.contains(p))
        });
    st.just_opened = false;

    if let Some(sid) = switch_to {
        if app.formula_edit.is_some() {
            app.switch_sheet_for_formula_pick(sid);
        } else {
            app.switch_to_sheet(sid);
        }
    } else if !esc && !clicked_outside {
        app.tab_list_popover = Some(st);
    }
}

/// Área central extensível para abas não tabulares (`SheetKind::Dashboard`, `SheetKind::Custom`).
///
/// Mantém a renderização desacoplada da grade de dados (`grid_widget::draw_grid`) para que
/// futuras visões (painéis, gráficos compostos, relatórios) possam ser conectadas aqui por tipo.
pub fn draw_non_data_sheet_canvas(ui: &mut egui::Ui, app: &mut EditorApp, pal: &Palette) {
    let rect = ui.max_rect();
    let Some(meta) = app.active_sheet_meta().cloned() else {
        return;
    };
    let is_dashboard = matches!(meta.kind, SheetKind::Dashboard);
    let kind_badge = match &meta.kind {
        SheetKind::Data => "Data".to_string(),
        SheetKind::Dashboard => "Dashboard".to_string(),
        SheetKind::Custom(tag) => tag.clone(),
    };
    let icon = meta
        .icon
        .as_deref()
        .and_then(tab_icon_from_key)
        .or_else(|| default_icon_for_kind(&meta.kind))
        .unwrap_or(Icon::TabChart);
    let accent = meta.color.map(EditorApp::to_color32).unwrap_or(pal.accent);

    let card_h = if is_dashboard { 232.0 } else { 148.0 };
    let card_size = egui::vec2(440.0_f32.min(rect.width() - 32.0).max(240.0), card_h);
    let card_rect = egui::Rect::from_center_size(rect.center(), card_size);
    let painter = ui.painter();
    painter.rect(
        card_rect,
        egui::CornerRadius::same(10),
        pal.ribbon_bg,
        egui::Stroke::new(1.0_f32, pal.ribbon_border),
        egui::StrokeKind::Inside,
    );
    let ic_rect = egui::Rect::from_center_size(
        egui::pos2(card_rect.center().x, card_rect.top() + 34.0),
        egui::vec2(26.0, 26.0),
    );
    draw_icon(painter, ic_rect, icon, accent);
    painter.text(
        egui::pos2(card_rect.center().x, card_rect.top() + 66.0),
        egui::Align2::CENTER_CENTER,
        &meta.name,
        egui::FontId::proportional(pal.fonts.heading),
        pal.text_primary,
    );
    painter.text(
        egui::pos2(card_rect.center().x, card_rect.top() + 90.0),
        egui::Align2::CENTER_CENTER,
        &kind_badge,
        pal.fonts.small_font(),
        accent,
    );

    if is_dashboard {
        let t = app.t();
        let dash_opt = app.sheet_dashboard(meta.id).cloned();
        let widget_count = dash_opt.as_ref().map_or(0, |d| d.widgets.len());
        let source_names: Vec<String> = dash_opt
            .as_ref()
            .map(|d| {
                d.explicit_referenced_sheets()
                    .into_iter()
                    .filter_map(|sid| app.sheet_name(sid).map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        let issue_count = dash_opt
            .as_ref()
            .map(|d| {
                let mut schemas_map = std::collections::HashMap::new();
                for s in &app.sheets {
                    if s.meta.kind.is_data() {
                        if let Some(sch) = app.sheet_schema(s.meta.id) {
                            schemas_map.insert(s.meta.id, sch);
                        }
                    }
                }
                d.validate_against_schemas(meta.id, &schemas_map).len()
            })
            .unwrap_or(0);

        let content_rect = egui::Rect::from_min_max(
            egui::pos2(card_rect.left() + 20.0, card_rect.top() + 106.0),
            egui::pos2(card_rect.right() - 20.0, card_rect.bottom() - 16.0),
        );
        let mut open_clicked = false;
        let mut export_clicked = false;
        let mut child_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(content_rect)
                .layout(egui::Layout::top_down(egui::Align::Center)),
        );
        if widget_count == 0 {
            child_ui.label(
                egui::RichText::new(&t.dashboard.canvas_empty_hint)
                    .font(pal.fonts.small_font())
                    .color(pal.text_muted),
            );
        } else {
            child_ui.label(
                egui::RichText::new(fmt1(&t.dashboard.canvas_widgets_summary, widget_count))
                    .font(pal.fonts.small_font())
                    .color(pal.text_primary),
            );
            if !source_names.is_empty() {
                child_ui.label(
                    egui::RichText::new(fmt1(
                        &t.dashboard.canvas_sources_summary,
                        source_names.join(", "),
                    ))
                    .font(pal.fonts.small_font())
                    .color(pal.text_muted),
                );
            }
            if issue_count > 0 {
                child_ui.label(
                    egui::RichText::new(fmt1(&t.dashboard.canvas_issues_warning, issue_count))
                        .font(pal.fonts.small_font())
                        .color(pal.invalid_fg),
                );
            }
        }
        child_ui.add_space(12.0);
        let btn = egui::Button::new(
            egui::RichText::new(&t.dashboard.canvas_open_btn)
                .font(pal.fonts.body_font())
                .strong()
                .color(egui::Color32::WHITE),
        )
        .fill(accent)
        .corner_radius(egui::CornerRadius::same(6))
        .min_size(egui::vec2(210.0, 32.0));
        if child_ui.add(btn).clicked() {
            open_clicked = true;
        }
        child_ui.add_space(6.0);
        let exp_btn = egui::Button::new(
            egui::RichText::new(&t.dashboard.web.btn_export_html)
                .font(pal.fonts.small_font())
                .color(pal.text_primary),
        )
        .corner_radius(egui::CornerRadius::same(6))
        .min_size(egui::vec2(160.0, 26.0));
        if child_ui.add(exp_btn).clicked() {
            export_clicked = true;
        }
        if open_clicked {
            app.open_dashboard_for_active_sheet(ui.ctx());
        } else if export_clicked {
            let dark = ui.visuals().dark_mode;
            app.handle_export_html_request(meta.id, dark);
        }
    } else if let Some(cfg) = &meta.kind_config_json {
        if !cfg.trim().is_empty() {
            let preview: String = cfg.chars().take(48).collect();
            painter.text(
                egui::pos2(card_rect.center().x, card_rect.top() + 120.0),
                egui::Align2::CENTER_CENTER,
                preview,
                pal.fonts.small_font(),
                pal.text_muted,
            );
        }
    }
}
