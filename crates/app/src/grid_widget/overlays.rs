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

pub(super) fn draw_grand_total_footer(
    painter: &egui::Painter,
    app: &EditorApp,
    pal: &Palette,
    footer_rect: egui::Rect,
    body_rect: egui::Rect,
    plan: &nestor_layout::ViewportPlan,
) {
    let t = app.t();
    painter.rect_filled(footer_rect, egui::CornerRadius::ZERO, pal.grand_total_bg);
    painter.line_segment(
        [footer_rect.left_top(), footer_rect.right_top()],
        egui::Stroke::new(2.0_f32, pal.accent),
    );
    let grand_lbl = if app.view.include_filtered_in_totals {
        &t.grid.grand_total_with_hidden
    } else {
        &t.grid.grand_total_visible
    };
    draw_icon(
        painter,
        egui::Rect::from_center_size(
            egui::pos2(
                footer_rect.left() + ROW_MARGIN_W + 13.0,
                footer_rect.center().y,
            ),
            egui::vec2(11.0, 11.0),
        ),
        Icon::Sigma,
        pal.text_accent,
    );
    painter.text(
        egui::pos2(
            footer_rect.left() + ROW_MARGIN_W + 22.0,
            footer_rect.center().y,
        ),
        egui::Align2::LEFT_CENTER,
        grand_lbl,
        pal.fonts.small_font(),
        pal.text_accent,
    );

    let clip = painter.with_clip_rect(egui::Rect::from_min_max(
        egui::pos2(body_rect.left(), footer_rect.top()),
        footer_rect.max,
    ));
    for col in visible_leaves_slice(app, plan) {
        if let LeafKind::Scalar {
            field_id,
            scalar_kind,
            ..
        } = col.kind
        {
            if let Some(aggs) = app.view_cache.grand_totals.get(&field_id) {
                if !aggs.is_empty() {
                    let cx = body_rect.left() + col.x - app.scroll_x;
                    let col_fmt = app
                        .document
                        .schema
                        .find_field(field_id)
                        .map(|(_, f)| &f.format);
                    let fmt = resolve_format(None, col_fmt, scalar_kind);
                    let txt: Vec<String> = aggs
                        .iter()
                        .map(|a| {
                            let mut eff = fmt.clone();
                            if matches!(a.kind, AggKind::Count | AggKind::Distinct) {
                                eff.number_format = NumberFormat::Integer;
                                eff.custom_format = None;
                            }
                            format!(
                                "{} {}",
                                app.agg_kind_short_label(a.kind),
                                format_value_with_locale(&a.value, &eff, app.number_locale())
                            )
                        })
                        .collect();
                    clip.text(
                        egui::pos2(cx + col.width - 6.0, footer_rect.center().y),
                        egui::Align2::RIGHT_CENTER,
                        txt.join(" | "),
                        pal.fonts.small_font(),
                        pal.text_accent,
                    );
                }
            }
        }
    }
}

pub(super) fn draw_scrollbars(
    ui: &mut egui::Ui,
    app: &mut EditorApp,
    pal: &Palette,
    layout: ScrollbarLayout,
) {
    let ScrollbarLayout {
        total_rect,
        body_rect,
        footer_h,
        max_x,
        max_y,
    } = layout;
    let painter = ui.painter();
    let v_track = egui::Rect::from_min_size(
        egui::pos2(total_rect.right() - SCROLLBAR_W, body_rect.top()),
        egui::vec2(SCROLLBAR_W, body_rect.height()),
    );
    painter.rect_filled(v_track, egui::CornerRadius::ZERO, pal.ribbon_bg);
    if max_y > 0.0 {
        let total_h = app.layout.total_height() as f64;
        let thumb_h = ((f64::from(body_rect.height()) / total_h) * f64::from(v_track.height()))
            .clamp(28.0, f64::from(v_track.height())) as f32;
        let frac = (app.scroll_y / max_y) as f32;
        let thumb_y = v_track.top() + frac * (v_track.height() - thumb_h);
        let thumb = egui::Rect::from_min_size(
            egui::pos2(v_track.left() + 2.0, thumb_y),
            egui::vec2(SCROLLBAR_W - 4.0, thumb_h),
        );
        painter.rect_filled(thumb, egui::CornerRadius::same(4), pal.block_sep);

        let v_resp = ui.interact(v_track, egui::Id::new("v_scroll"), egui::Sense::drag());
        if v_resp.drag_started() || v_resp.dragged() {
            app.dragging_block = None;
            app.dragging_col = None;
            app.drag_select_anchor = None;
            app.drag_select_record_anchor = None;
        }
        if v_resp.dragged() {
            let delta = v_resp.drag_delta().y;
            let travel = (v_track.height() - thumb_h).max(1.0);
            app.scroll_y =
                (app.scroll_y + (f64::from(delta) / f64::from(travel)) * max_y).clamp(0.0, max_y);
        }
    }

    let bl_corner = egui::Rect::from_min_size(
        egui::pos2(total_rect.left(), body_rect.bottom() + footer_h),
        egui::vec2(ROW_MARGIN_W, SCROLLBAR_W),
    );
    painter.rect_filled(bl_corner, egui::CornerRadius::ZERO, pal.margin_bg);
    painter.line_segment(
        [bl_corner.left_top(), bl_corner.right_top()],
        egui::Stroke::new(1.0_f32, pal.grid_line),
    );
    painter.line_segment(
        [bl_corner.right_top(), bl_corner.right_bottom()],
        egui::Stroke::new(1.0_f32, pal.grid_line),
    );

    let h_track = egui::Rect::from_min_size(
        egui::pos2(body_rect.left(), body_rect.bottom() + footer_h),
        egui::vec2(body_rect.width(), SCROLLBAR_W),
    );
    painter.rect_filled(h_track, egui::CornerRadius::ZERO, pal.ribbon_bg);
    if max_x > 0.0 {
        let total_w = app.layout.total_width();
        let thumb_w =
            ((body_rect.width() / total_w) * h_track.width()).clamp(28.0, h_track.width());
        let frac = app.scroll_x / max_x;
        let thumb_x = h_track.left() + frac * (h_track.width() - thumb_w);
        let thumb = egui::Rect::from_min_size(
            egui::pos2(thumb_x, h_track.top() + 2.0),
            egui::vec2(thumb_w, SCROLLBAR_W - 4.0),
        );
        painter.rect_filled(thumb, egui::CornerRadius::same(4), pal.block_sep);

        let h_resp = ui.interact(h_track, egui::Id::new("h_scroll"), egui::Sense::drag());
        if h_resp.drag_started() || h_resp.dragged() {
            app.dragging_block = None;
            app.dragging_col = None;
            app.drag_select_anchor = None;
            app.drag_select_record_anchor = None;
        }
        if h_resp.dragged() {
            let delta = h_resp.drag_delta().x;
            let travel = (h_track.width() - thumb_w).max(1.0);
            app.scroll_x = (app.scroll_x + (delta / travel) * max_x).clamp(0.0, max_x);
        }
    }
}

pub(super) fn draw_cell_list_dropdown(ctx: &egui::Context, app: &mut EditorApp, pal: &Palette) {
    let Some((addr, cell_rect)) = app.cell_list_dropdown else {
        return;
    };
    let Some((_, fdef)) = app.document.schema.find_field(addr.field_id) else {
        app.cell_list_dropdown = None;
        return;
    };
    let options = fdef.list_options.clone();
    if options.is_empty() {
        app.cell_list_dropdown = None;
        return;
    }
    let pos = crate::menu::clamp_menu_pos(
        ctx,
        egui::pos2(cell_rect.left(), cell_rect.bottom() + 2.0),
        180.0,
        (options.len() as f32) * 30.0 + 16.0,
    );
    let mut picked: Option<String> = None;
    let mut clear_val = false;
    let area = egui::Area::new(egui::Id::new("cell_list_dropdown_area"))
        .order(egui::Order::Foreground)
        .fixed_pos(pos)
        .show(ctx, |ui| {
            crate::menu::menu_surface_frame(pal).show(ui, |ui| {
                ui.set_width(172.0);
                for opt in &options {
                    let (_, clicked) = crate::menu::menu_item(
                        ui,
                        crate::menu::MenuItem::new(&opt.value)
                            .checked(app.document.cell_value(addr).to_raw_string() == opt.value),
                        pal,
                    );
                    if clicked {
                        picked = Some(opt.value.clone());
                    }
                }
                crate::menu::menu_separator(ui, pal);
                let (_, clr) = crate::menu::menu_item(
                    ui,
                    crate::menu::MenuItem::new(&app.t().context_menu.clear_content)
                        .icon(Icon::Eraser),
                    pal,
                );
                if clr {
                    clear_val = true;
                }
            });
        });
    if let Some(val) = picked {
        let parsed = app.parse_for_field(
            addr.field_id,
            &val,
            nestor_core::NaiveDate::current_system_year(),
        );
        let lbl = app.t().messages.op_edit_cell.clone();
        app.apply_op(
            Operation::Data(DataOp::SetCellValue {
                address: addr,
                value: parsed,
            }),
            &lbl,
        );
        app.cell_list_dropdown = None;
    } else if clear_val {
        let lbl = app.t().messages.op_clear_cell.clone();
        app.apply_op(
            Operation::Data(DataOp::ClearCellValue { address: addr }),
            &lbl,
        );
        app.cell_list_dropdown = None;
    } else if area.response.clicked_elsewhere() || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        app.cell_list_dropdown = None;
    }
}

pub(super) fn draw_undo_toast(
    ctx: &egui::Context,
    app: &mut EditorApp,
    pal: &Palette,
    body_rect: egui::Rect,
) {
    let Some(toast) = app.undo_toast.clone() else {
        return;
    };
    let elapsed = toast.created_at.elapsed().as_secs_f32();
    if elapsed > 6.5 {
        app.undo_toast = None;
        return;
    }
    ctx.request_repaint_after(std::time::Duration::from_secs_f32(
        (6.5 - elapsed).max(0.01),
    ));
    let anchor = egui::pos2(
        body_rect.center().x - 170.0,
        (body_rect.bottom() - 48.0).max(body_rect.top() + 8.0),
    );
    let mut do_undo = false;
    let mut do_close = false;
    egui::Area::new(egui::Id::new("nestor_undo_toast"))
        .order(egui::Order::Foreground)
        .fixed_pos(anchor)
        .show(ctx, |ui| {
            crate::menu::menu_surface_frame(pal).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(&toast.message).size(pal.fonts.body));
                    if crate::menu::primary_green_button(ui, &app.t().grid.undo_btn, pal).clicked()
                    {
                        do_undo = true;
                    }
                    if ui.small_button("×").clicked() {
                        do_close = true;
                    }
                });
            });
        });
    if do_undo {
        app.undo();
        app.undo_toast = None;
    } else if do_close {
        app.undo_toast = None;
    }
}
