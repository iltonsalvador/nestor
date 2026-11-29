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

//! Grade mestre-detalhe customizada com virtualização em dois eixos e interação padrão Excel.

use crate::state::{
    ActiveDialog, ContextMenuState, ContextTarget, EditMode, EditorApp, HeaderRenameSession,
    RowResizeState,
};
use crate::theme::Palette;
use nestor_core::{
    Alignment, CellAddress, DataOp, FieldId, Operation, RecordId, RecordSubtree, ScalarKind,
    SchemaOp, TypeId, Value,
};
use nestor_format::{format_value_with_locale, resolve_format};
use nestor_i18n::{fmt1, fmt2};
use nestor_layout::{
    hit_test, hit_test_record_bar, GridTarget, LeafColumn, LeafKind, MoveDirection, ViewportPlan,
    MAX_ROW_HEIGHT, MIN_ROW_HEIGHT, RECORD_BAR_WIDTH, ROW_HEIGHT,
};
use nestor_view::{Selection, SortDirection};

const HEADER_LINE_H: f32 = 26.0;
const ROW_MARGIN_W: f32 = 36.0;
const SCROLLBAR_W: f32 = 14.0;
const FOOTER_H: f32 = 28.0;

pub fn draw_grid(ui: &mut egui::Ui, app: &mut EditorApp, pal: &Palette) {
    let total_rect = ui.available_rect_before_wrap();
    if total_rect.width() < 100.0 || total_rect.height() < 120.0 {
        return;
    }

    let header_line_h = (pal.fonts.body + 14.0).max(HEADER_LINE_H);
    let header_total_h = header_line_h * 2.0;
    let footer_h_val = (pal.fonts.body + 16.0).max(FOOTER_H);

    let has_grand_totals = !app.view_cache.grand_totals.is_empty();
    let footer_h = if has_grand_totals { footer_h_val } else { 0.0 };

    let body_w = (total_rect.width() - ROW_MARGIN_W - SCROLLBAR_W).max(40.0);
    let body_h = (total_rect.height() - header_total_h - footer_h - SCROLLBAR_W).max(40.0);
    app.last_viewport_w = body_w;
    app.last_viewport_h = body_h;

    let max_scroll_x = (app.layout.total_width() - body_w).max(0.0);
    let max_scroll_y = ((app.layout.total_height() as f32) - body_h).max(0.0);
    app.scroll_x = app.scroll_x.clamp(0.0, max_scroll_x);
    app.scroll_y = app.scroll_y.clamp(0.0, max_scroll_y);

    // Captura rolagem do mouse e teclado antes de desenhar.
    handle_grid_scroll_and_keys(ui, app, total_rect, max_scroll_x, max_scroll_y);

    let plan = app.layout.viewport(
        &app.document,
        &app.view,
        &app.view_cache,
        app.scroll_x,
        app.scroll_y,
        body_w,
        body_h,
    );

    let header_rect = egui::Rect::from_min_size(
        total_rect.min,
        egui::vec2(total_rect.width() - SCROLLBAR_W, header_total_h),
    );
    let body_rect = egui::Rect::from_min_size(
        egui::pos2(
            total_rect.left() + ROW_MARGIN_W,
            total_rect.top() + header_total_h,
        ),
        egui::vec2(body_w, body_h),
    );
    let margin_rect = egui::Rect::from_min_size(
        egui::pos2(total_rect.left(), total_rect.top() + header_total_h),
        egui::vec2(ROW_MARGIN_W, body_h),
    );

    // Aloca a área inteira para o grid receber eventos sem quebrar layout.
    let grid_resp = ui.allocate_rect(total_rect, egui::Sense::click_and_drag());
    let painter = ui.painter();

    // Fundos base da área da grade (cantos, margem esquerda e corpo)
    painter.rect_filled(total_rect, egui::CornerRadius::ZERO, pal.ribbon_bg);
    painter.rect_filled(margin_rect, egui::CornerRadius::ZERO, pal.margin_bg);
    painter.line_segment(
        [margin_rect.right_top(), margin_rect.right_bottom()],
        egui::Stroke::new(1.0_f32, pal.grid_line),
    );
    painter.rect_filled(body_rect, egui::CornerRadius::ZERO, pal.band_even);

    // 1. Desenhar faixas visíveis e células (com clip no body_rect)
    let body_painter = painter.with_clip_rect(body_rect);
    let margin_painter = painter.with_clip_rect(margin_rect);
    let mut hover_row_record: Option<(RecordId, TypeId, egui::Rect)> = None;
    let pointer_pos = ui.input(|i| i.pointer.hover_pos());

    // Seleção retangular visual e registros selecionados pré-calculados
    let selected_set: std::collections::HashSet<_> =
        app.selected_cell_addresses().into_iter().collect();
    let mut selected_records: std::collections::HashSet<RecordId> =
        std::collections::HashSet::new();
    if let Some(Selection::Records(rids)) = &app.view.selection {
        selected_records.extend(rids.iter().copied());
    }
    for addr in &selected_set {
        selected_records.insert(addr.record_id);
    }
    let active_rec = app.active_record_id();

    for band in &plan.bands {
        let y_top_screen = body_rect.top() + (band.y_top as f32 - app.scroll_y);
        let band_rect = egui::Rect::from_min_size(
            egui::pos2(body_rect.left(), y_top_screen),
            egui::vec2(body_rect.width(), band.height as f32),
        );
        let bg = if band.band_index % 2 == 0 {
            pal.band_even
        } else {
            pal.band_odd
        };
        body_painter.rect_filled(band_rect, egui::CornerRadius::ZERO, bg);

        // Margem esquerda com índice do registro raiz
        let m_rect = egui::Rect::from_min_size(
            egui::pos2(margin_rect.left(), y_top_screen),
            egui::vec2(ROW_MARGIN_W, band.height as f32),
        );
        let root_highlighted = app.is_record_in_active_ancestry(band.root_id)
            || selected_records.contains(&band.root_id);
        margin_painter.rect(
            m_rect,
            egui::CornerRadius::ZERO,
            if root_highlighted {
                pal.record_bar_selected_bg
            } else {
                pal.margin_bg
            },
            egui::Stroke::new(
                1.0_f32,
                if root_highlighted {
                    pal.record_bar_selected_border
                } else {
                    pal.grid_line
                },
            ),
            egui::StrokeKind::Inside,
        );
        let sticky_m_y = (y_top_screen + 4.0)
            .max(margin_rect.top() + 4.0)
            .min((band_rect.bottom() - ROW_HEIGHT as f32 + 4.0).max(y_top_screen + 4.0));
        margin_painter.text(
            egui::pos2(m_rect.center().x, sticky_m_y),
            egui::Align2::CENTER_TOP,
            format!("{}", band.band_index + 1),
            pal.fonts.small_font(),
            if root_highlighted {
                pal.text_accent
            } else {
                pal.text_muted
            },
        );

        if let Some(sub_y) = band.subtotal_y {
            let sy_screen = body_rect.top() + (sub_y as f32 - app.scroll_y);
            let sub_rect = egui::Rect::from_min_size(
                egui::pos2(body_rect.left(), sy_screen),
                egui::vec2(body_rect.width(), ROW_HEIGHT as f32),
            );
            body_painter.rect_filled(sub_rect, egui::CornerRadius::ZERO, pal.subtotal_bg);
            body_painter.line_segment(
                [sub_rect.left_top(), sub_rect.right_top()],
                egui::Stroke::new(1.0_f32, pal.grid_line),
            );
            let sub_label = format_root_subtotal_label(app, band.root_id, band.band_index);
            body_painter.text(
                egui::pos2(body_rect.left() + 8.0, sy_screen + 5.0),
                egui::Align2::LEFT_TOP,
                sub_label,
                pal.fonts.small_font(),
                pal.text_accent,
            );
            for col in visible_leaves_slice(app, &plan) {
                if let LeafKind::Scalar {
                    field_id,
                    scalar_kind,
                    ..
                } = col.kind
                {
                    if let Some(aggs) = app.view_cache.subtotals.get(&(band.root_id, field_id)) {
                        if !aggs.is_empty() {
                            let col_fmt = app
                                .document
                                .schema
                                .find_field(field_id)
                                .map(|(_, f)| &f.format);
                            let fmt = resolve_format(None, col_fmt, scalar_kind);
                            let txt: Vec<String> = aggs
                                .iter()
                                .map(|a| {
                                    format!(
                                        "{} {}",
                                        app.agg_kind_short_label(a.kind),
                                        format_value_with_locale(
                                            &a.value,
                                            &fmt,
                                            app.number_locale()
                                        )
                                    )
                                })
                                .collect();
                            let cx = body_rect.left() + col.x - app.scroll_x;
                            body_painter.text(
                                egui::pos2(cx + col.width - 6.0, sy_screen + 5.0),
                                egui::Align2::RIGHT_TOP,
                                txt.join(" | "),
                                pal.fonts.small_font(),
                                pal.text_accent,
                            );
                        }
                    }
                }
            }
        }
    }

    let is_multi_range = matches!(
        app.view.selection,
        Some(Selection::VisualRange { .. } | Selection::Columns { .. } | Selection::Records(_))
    );
    let mut range_bounds: Option<egui::Rect> = None;

    // Células visíveis
    for cell in &plan.cells {
        let sx = body_rect.left() + cell.x - app.scroll_x;
        let sy = body_rect.top() + (cell.y_top as f32 - app.scroll_y);
        let cell_rect = egui::Rect::from_min_size(
            egui::pos2(sx, sy),
            egui::vec2(cell.width, cell.height as f32),
        );

        let val = app.document.cell_value(cell.address);
        let col_fmt = app
            .document
            .schema
            .find_field(cell.address.field_id)
            .map(|(_, f)| &f.format);
        let resolved = resolve_format(
            app.document.cell_formats.get(&cell.address),
            col_fmt,
            cell.scalar_kind,
        );

        if let Some(bg) = resolved.background {
            body_painter.rect_filled(
                cell_rect,
                egui::CornerRadius::ZERO,
                EditorApp::to_color32(bg),
            );
        }
        if val.is_invalid() {
            body_painter.rect_filled(cell_rect, egui::CornerRadius::ZERO, pal.invalid_bg);
        }
        if selected_set.contains(&cell.address) {
            body_painter.rect_filled(cell_rect, egui::CornerRadius::ZERO, pal.selection_fill);
            if is_multi_range {
                range_bounds = Some(match range_bounds {
                    Some(b) => b.union(cell_rect),
                    None => cell_rect,
                });
            }
        }

        body_painter.rect_stroke(
            cell_rect,
            egui::CornerRadius::ZERO,
            egui::Stroke::new(1.0_f32, pal.grid_line),
            egui::StrokeKind::Inside,
        );

        // Detectar hover para ações contextuais na linha
        if let Some(pp) = pointer_pos {
            if cell_rect.contains(pp) && body_rect.contains(pp) {
                if let Some(rec) = app.document.record(cell.address.record_id) {
                    hover_row_record = Some((rec.id, rec.type_id, cell_rect));
                }
            }
        }

        // Não desenhar texto estático se esta célula está em edição inline
        let is_editing_this = app
            .edit_session
            .as_ref()
            .is_some_and(|e| e.address == cell.address);
        if !is_editing_this {
            let text = format_value_with_locale(val, &resolved, app.number_locale());
            if !text.is_empty() {
                let text_color = if val.is_invalid() {
                    pal.invalid_fg
                } else if let Some(fg) = resolved.foreground {
                    EditorApp::to_color32(fg)
                } else {
                    pal.text_primary
                };
                let font = if resolved.monospace {
                    pal.fonts.mono_font()
                } else {
                    pal.fonts.body_font()
                };
                let text_top_pad = ((ROW_HEIGHT as f32 - pal.fonts.body) * 0.4).max(2.0);
                let sticky_screen_y =
                    body_rect.top() + (cell.sticky_text_y as f32 - app.scroll_y) + text_top_pad;
                let (pos, align) = match resolved.alignment {
                    Alignment::Left => (
                        egui::pos2(cell_rect.left() + 6.0, sticky_screen_y),
                        egui::Align2::LEFT_TOP,
                    ),
                    Alignment::Center => (
                        egui::pos2(cell_rect.center().x, sticky_screen_y),
                        egui::Align2::CENTER_TOP,
                    ),
                    Alignment::Right => (
                        egui::pos2(cell_rect.right() - 6.0, sticky_screen_y),
                        egui::Align2::RIGHT_TOP,
                    ),
                };
                let cell_clip =
                    body_painter.with_clip_rect(cell_rect.shrink(2.0).intersect(body_rect));
                if resolved.italic || resolved.wrap {
                    let mut job = egui::text::LayoutJob::default();
                    let fmt = egui::TextFormat {
                        font_id: font.clone(),
                        color: text_color,
                        italics: resolved.italic,
                        ..Default::default()
                    };
                    job.append(&text, 0.0, fmt);
                    if resolved.wrap {
                        job.wrap.max_width = (cell_rect.width() - 12.0).max(16.0);
                    }
                    let galley = ui.fonts(|f| f.layout_job(job));
                    let draw_pos = match resolved.alignment {
                        Alignment::Left => egui::pos2(cell_rect.left() + 6.0, sticky_screen_y),
                        Alignment::Center => egui::pos2(
                            cell_rect.center().x - galley.size().x * 0.5,
                            sticky_screen_y,
                        ),
                        Alignment::Right => {
                            egui::pos2(cell_rect.right() - 6.0 - galley.size().x, sticky_screen_y)
                        }
                    };
                    cell_clip.galley(draw_pos, galley.clone(), text_color);
                    if resolved.bold {
                        cell_clip.galley(draw_pos + egui::vec2(0.55, 0.0), galley, text_color);
                    }
                } else {
                    cell_clip.text(pos, align, &text, font.clone(), text_color);
                    if resolved.bold {
                        cell_clip.text(pos + egui::vec2(0.55, 0.0), align, &text, font, text_color);
                    }
                }
            }
        }

        // Borda da célula ativa estilo Excel
        if app.active_target == Some(GridTarget::Cell(cell.address)) {
            body_painter.rect_stroke(
                cell_rect,
                egui::CornerRadius::ZERO,
                egui::Stroke::new(2.0_f32, pal.accent),
                egui::StrokeKind::Inside,
            );
            let handle = egui::Rect::from_min_size(
                egui::pos2(cell_rect.right() - 5.0, cell_rect.bottom() - 5.0),
                egui::vec2(5.0, 5.0),
            );
            body_painter.rect_filled(handle, egui::CornerRadius::ZERO, pal.accent);
        }
    }

    if let Some(rb) = range_bounds {
        body_painter.rect_stroke(
            rb,
            egui::CornerRadius::ZERO,
            egui::Stroke::new(1.6_f32, pal.accent),
            egui::StrokeKind::Inside,
        );
    }

    // Espaços "+ Adicionar filho" em coleções vazias
    for slot in &plan.add_slots {
        let sx = body_rect.left() + slot.x - app.scroll_x;
        let sy = body_rect.top() + (slot.y_top as f32 - app.scroll_y);
        let full_slot_rect = egui::Rect::from_min_size(
            egui::pos2(sx, sy),
            egui::vec2(slot.width, slot.height as f32),
        );
        body_painter.rect(
            full_slot_rect,
            egui::CornerRadius::ZERO,
            pal.header_bg,
            egui::Stroke::new(1.0_f32, pal.grid_line),
            egui::StrokeKind::Inside,
        );
        let pill_w = (slot.width - 12.0).clamp(80.0, 230.0);
        let slot_rect = egui::Rect::from_min_size(
            egui::pos2(sx + 6.0, sy + 2.0),
            egui::vec2(pill_w, (slot.height as f32 - 4.0).max(16.0)),
        );
        let is_focused = matches!(
            &app.active_target,
            Some(GridTarget::AddChildSlot {
                parent_id,
                collection_field,
                ..
            }) if *parent_id == slot.parent_id && *collection_field == slot.collection_field
        );
        let t = app.t();
        let col_name = app
            .document
            .schema
            .find_field(slot.collection_field)
            .map(|(_, f)| f.name.as_str())
            .unwrap_or(&t.grid.fallback_item);
        body_painter.rect(
            slot_rect,
            egui::CornerRadius::same(3),
            if is_focused {
                pal.accent_soft
            } else {
                pal.band_even
            },
            egui::Stroke::new(
                if is_focused { 1.5_f32 } else { 1.0_f32 },
                if is_focused {
                    pal.accent
                } else {
                    pal.ribbon_border
                },
            ),
            egui::StrokeKind::Inside,
        );
        body_painter.text(
            egui::pos2(slot_rect.left() + 8.0, slot_rect.center().y),
            egui::Align2::LEFT_CENTER,
            fmt1(&t.grid.add_child_slot, col_name),
            pal.fonts.small_font(),
            if is_focused {
                pal.text_accent
            } else {
                pal.text_muted
            },
        );
    }

    // Badges de blocos recolhidos
    for badge in &plan.collapsed_badges {
        let sx = body_rect.left() + badge.x - app.scroll_x;
        let sy = body_rect.top() + (badge.y_top as f32 - app.scroll_y);
        let cell_rect = egui::Rect::from_min_size(
            egui::pos2(sx, sy),
            egui::vec2(badge.width, badge.height as f32),
        );
        body_painter.rect(
            cell_rect,
            egui::CornerRadius::ZERO,
            pal.collapsed_bg,
            egui::Stroke::new(1.0_f32, pal.grid_line),
            egui::StrokeKind::Inside,
        );
        let pill = egui::Rect::from_center_size(
            egui::pos2(cell_rect.center().x, sy + 12.0),
            egui::vec2(30.0, 16.0),
        );
        body_painter.rect_filled(pill, egui::CornerRadius::same(8), pal.ribbon_border);
        body_painter.text(
            pill.center(),
            egui::Align2::CENTER_CENTER,
            format!("{}", badge.count),
            pal.fonts.small_font(),
            pal.text_primary,
        );
    }

    // Barras do registro (alça lateral de cada bloco filho expandido; sem números)
    for bar in &plan.record_bars {
        let bx = body_rect.left() + bar.x - app.scroll_x;
        let by = body_rect.top() + (bar.y_top as f32 - app.scroll_y);
        let bar_rect =
            egui::Rect::from_min_size(egui::pos2(bx, by), egui::vec2(bar.width, bar.height as f32));
        let is_active = active_rec == Some(bar.record_id);
        let is_selected = selected_records.contains(&bar.record_id);
        if is_active {
            body_painter.rect(
                bar_rect,
                egui::CornerRadius::ZERO,
                pal.record_bar_active_bg,
                egui::Stroke::new(1.4_f32, pal.accent),
                egui::StrokeKind::Inside,
            );
            let vis = bar_rect.intersect(body_rect);
            if vis.height() >= 14.0 {
                let cy = vis.center().y;
                let cx = bar_rect.center().x;
                for dy in [-5.0_f32, 0.0, 5.0] {
                    body_painter.circle_filled(egui::pos2(cx, cy + dy), 1.1, pal.accent);
                }
            }
        } else if is_selected {
            body_painter.rect(
                bar_rect,
                egui::CornerRadius::ZERO,
                pal.record_bar_selected_bg,
                egui::Stroke::new(1.0_f32, pal.record_bar_selected_border),
                egui::StrokeKind::Inside,
            );
        } else {
            body_painter.rect(
                bar_rect,
                egui::CornerRadius::ZERO,
                pal.record_bar_bg,
                egui::Stroke::new(1.0_f32, pal.grid_line),
                egui::StrokeKind::Inside,
            );
        }
    }

    // Separadores verticais de blocos
    for block in &app.layout.columns.blocks {
        let bx = body_rect.left() + block.x - app.scroll_x;
        if bx >= body_rect.left() && bx <= body_rect.right() {
            body_painter.line_segment(
                [
                    egui::pos2(bx, body_rect.top()),
                    egui::pos2(bx, body_rect.bottom()),
                ],
                egui::Stroke::new(1.5_f32, pal.block_sep),
            );
        }
    }

    // Guia visual de redimensionamento de altura da linha
    if let Some(rs) = &app.resizing_row {
        let guide_y_opt = if rs.is_root {
            plan.bands
                .iter()
                .find(|b| b.root_id == rs.record_id)
                .map(|b| body_rect.top() + (b.y_top + b.body_height) as f32 - app.scroll_y)
        } else {
            plan.record_bars
                .iter()
                .find(|b| b.record_id == rs.record_id)
                .map(|b| body_rect.top() + (b.y_top + b.height) as f32 - app.scroll_y)
        };
        if let Some(gy) = guide_y_opt {
            draw_dashed_hline(
                painter,
                rs.guide_x_start.max(margin_rect.left()),
                rs.guide_x_end.min(body_rect.right()),
                gy,
                pal.accent,
            );
            let badge_x = (rs.guide_x_start + 18.0).min(body_rect.right() - 108.0);
            let badge_y = (gy - 9.0).clamp(body_rect.top() + 2.0, body_rect.bottom() - 20.0);
            let badge_rect =
                egui::Rect::from_min_size(egui::pos2(badge_x, badge_y), egui::vec2(100.0, 18.0));
            painter.rect_filled(badge_rect, egui::CornerRadius::same(3), pal.tooltip_dark_bg);
            painter.text(
                badge_rect.center(),
                egui::Align2::CENTER_CENTER,
                fmt1(&app.t().grid.height_badge, rs.current_height),
                pal.fonts.small_font(),
                egui::Color32::WHITE,
            );
        }
    }

    // Callout se documento ainda não tem colunas ou está sem registros raiz
    if app.layout.columns.leaves.is_empty()
        || matches!(
            app.layout.columns.leaves.first().map(|c| &c.kind),
            Some(LeafKind::EmptyTypePlaceholder { .. })
        )
    {
        body_painter.text(
            egui::pos2(body_rect.left() + 14.0, body_rect.top() + 18.0),
            egui::Align2::LEFT_TOP,
            &app.t().grid.empty_schema_hint,
            pal.fonts.body_font(),
            pal.text_muted,
        );
    } else if app.document.root_records.is_empty()
        && app.dialog.is_none()
        && app.context_menu.is_none()
    {
        let t = app.t();
        egui::Area::new(egui::Id::new("empty_root_callout"))
            .order(egui::Order::Middle)
            .fixed_pos(egui::pos2(body_rect.left() + 14.0, body_rect.top() + 14.0))
            .show(ui.ctx(), |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new(&t.grid.no_records_yet)
                            .size(pal.fonts.body)
                            .color(pal.text_muted),
                    );
                    if ui.button(&t.grid.add_first_record).clicked() {
                        app.insert_root_record();
                    }
                });
            });
    }

    if app.suppress_grid_click_until_release
        && !ui.input(|i| i.pointer.any_down() || i.pointer.any_click())
    {
        app.suppress_grid_click_until_release = false;
    }

    let overlay_open = app.has_open_overlay()
        || app.suppress_grid_click_until_release
        || ui.ctx().memory(|m| m.any_popup_open());
    let grid_layer_id = ui.layer_id();

    // Botões flutuantes discretos de ação da linha em hover (+Filho / ×)
    if let Some((hover_rid, hover_tid, hover_rect)) = hover_row_record {
        if app.edit_session.is_none() && !overlay_open && app.resizing_row.is_none() {
            let btn_pos = if hover_rect.height() >= 42.0 {
                egui::pos2(
                    (hover_rect.left() + 4.0).max(body_rect.left() + 4.0),
                    (hover_rect.bottom() - 21.0).max(body_rect.top() + 2.0),
                )
            } else {
                egui::pos2(
                    (hover_rect.right() - 48.0).max(body_rect.left() + 4.0),
                    (hover_rect.top() + 2.0).max(body_rect.top() + 2.0),
                )
            };
            egui::Area::new(egui::Id::new("row_hover_actions"))
                .order(egui::Order::Middle)
                .fixed_pos(btn_pos)
                .show(ui.ctx(), |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing = egui::vec2(2.0, 0.0);
                        let lists: Vec<(FieldId, String, TypeId)> = app
                            .document
                            .schema
                            .type_def(hover_tid)
                            .map(|td| {
                                td.list_fields()
                                    .filter_map(|f| {
                                        f.list_item_type().map(|ct| (f.id, f.name.clone(), ct))
                                    })
                                    .collect()
                            })
                            .unwrap_or_default();
                        if !lists.is_empty() {
                            let plus_lbl = if lists.len() == 1 {
                                format!("+{}", lists[0].1)
                            } else {
                                "+".to_string()
                            };
                            if ui
                                .add(
                                    egui::Button::new(
                                        egui::RichText::new(plus_lbl)
                                            .size(pal.fonts.small)
                                            .color(pal.text_accent),
                                    )
                                    .fill(pal.accent_soft)
                                    .min_size(egui::vec2(18.0, 16.0)),
                                )
                                .on_hover_text(&app.t().grid.hover_insert_child_tip)
                                .clicked()
                            {
                                if lists.len() == 1 {
                                    app.insert_child_record(hover_rid, lists[0].0, lists[0].2);
                                } else {
                                    app.context_menu = Some(ContextMenuState {
                                        target: ContextTarget::RecordBar {
                                            record_id: hover_rid,
                                            type_id: hover_tid,
                                        },
                                        pos: btn_pos,
                                        just_opened: true,
                                    });
                                }
                            }
                        }
                        if ui
                            .add(
                                egui::Button::new(
                                    egui::RichText::new("×")
                                        .size(pal.fonts.small)
                                        .color(pal.invalid_fg),
                                )
                                .fill(pal.invalid_bg)
                                .min_size(egui::vec2(16.0, 16.0)),
                            )
                            .on_hover_text(&app.t().grid.hover_delete_record_tip)
                            .clicked()
                        {
                            let del_lbl = app.t().messages.op_delete_record.clone();
                            app.apply_op(
                                Operation::Data(DataOp::DeleteRecord {
                                    record_id: hover_rid,
                                }),
                                &del_lbl,
                            );
                        }
                    });
                });
        }
    }

    // Editor inline ativo sobre a célula
    draw_inline_cell_editor(ui, app, &plan, body_rect, pal);

    // 2. Cabeçalho fixo em 2 linhas
    let pending_toggle_collapse = draw_header(
        ui,
        app,
        pal,
        header_rect,
        body_rect,
        header_line_h,
        &plan,
        overlay_open,
        grid_layer_id,
    );

    // 3. Rodapé fixo de Total Geral
    if has_grand_totals {
        let footer_rect = egui::Rect::from_min_size(
            egui::pos2(total_rect.left(), body_rect.bottom()),
            egui::vec2(total_rect.width() - SCROLLBAR_W, footer_h_val),
        );
        draw_grand_total_footer(ui.painter(), app, pal, footer_rect, body_rect, &plan);
    }

    // 4. Barras de rolagem
    draw_scrollbars(
        ui,
        app,
        total_rect,
        body_rect,
        footer_h,
        max_scroll_x,
        max_scroll_y,
        pal,
    );

    // 5. Atualização global de redimensionamento de altura de linha (se ativo)
    if let Some(mut rs) = app.resizing_row.take() {
        if ui.input(|i| i.pointer.primary_down()) {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
            if let Some(pos) = ui.input(|i| i.pointer.hover_pos()) {
                let new_h = (rs.start_height + (pos.y - rs.start_mouse_y).round() as i64)
                    .clamp(MIN_ROW_HEIGHT, MAX_ROW_HEIGHT);
                if new_h != rs.current_height {
                    rs.current_height = new_h;
                    app.set_row_height(rs.record_id, new_h);
                }
            }
            app.resizing_row = Some(rs);
        }
    } else if !overlay_open {
        // 6. Cliques, duplo-clique, arraste e botão direito na margem # e no corpo da grade
        handle_margin_pointer(
            ui,
            app,
            &grid_resp,
            &plan,
            margin_rect,
            body_rect,
            grid_layer_id,
        );
        handle_body_pointer(ui, app, &grid_resp, &plan, body_rect, grid_layer_id);
    } else if ui.input(|i| i.pointer.primary_released()) {
        app.drag_select_anchor = None;
        app.drag_select_record_anchor = None;
    }

    // 6. Aplicar recolhimento/expansão após concluir todo o desenho com `plan` atual
    if let Some((cfid, collapse)) = pending_toggle_collapse {
        if collapse {
            app.view.collapsed_blocks.insert(cfid);
        } else {
            app.view.collapsed_blocks.remove(&cfid);
        }
        app.rebuild_view_and_layout();
        ui.ctx().request_repaint();
    }
}

fn visible_leaves_slice<'a>(app: &'a EditorApp, plan: &ViewportPlan) -> &'a [LeafColumn] {
    let leaves = &app.layout.columns.leaves;
    let len = leaves.len();
    let start = plan.visible_col_start.min(len);
    let end = plan.visible_col_end.clamp(start, len);
    &leaves[start..end]
}

#[allow(clippy::too_many_arguments)]
fn draw_header(
    ui: &mut egui::Ui,
    app: &mut EditorApp,
    pal: &Palette,
    header_rect: egui::Rect,
    body_rect: egui::Rect,
    header_line_h: f32,
    plan: &ViewportPlan,
    overlay_open: bool,
    grid_layer_id: egui::LayerId,
) -> Option<(FieldId, bool)> {
    let header_total_h = header_line_h * 2.0;
    let mut pending_toggle_collapse: Option<(FieldId, bool)> = None;
    let painter = ui.painter();
    painter.rect_filled(header_rect, egui::CornerRadius::ZERO, pal.header_bg);
    painter.line_segment(
        [header_rect.left_bottom(), header_rect.right_bottom()],
        egui::Stroke::new(1.0_f32, pal.grid_line),
    );
    let corner_rect =
        egui::Rect::from_min_size(header_rect.min, egui::vec2(ROW_MARGIN_W, header_total_h));
    painter.rect(
        corner_rect,
        egui::CornerRadius::ZERO,
        pal.margin_bg,
        egui::Stroke::new(1.0_f32, pal.ribbon_border),
        egui::StrokeKind::Inside,
    );
    painter.text(
        corner_rect.center(),
        egui::Align2::CENTER_CENTER,
        "#",
        pal.fonts.small_font(),
        pal.text_muted,
    );
    if !overlay_open && ui.input(|i| i.pointer.primary_clicked()) {
        if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
            if corner_rect.contains(pos) && pointer_hits_grid_layer(ui.ctx(), grid_layer_id, pos) {
                app.select_all_visible_in_block(app.document.schema.root_type);
            }
        }
    }

    let cols_header_clip = painter.with_clip_rect(egui::Rect::from_min_max(
        egui::pos2(body_rect.left(), header_rect.top()),
        egui::pos2(header_rect.right(), header_rect.bottom()),
    ));

    // Linha 1: Blocos
    let blocks = app.layout.columns.blocks.clone();
    for block in &blocks {
        let bx = body_rect.left() + block.x - app.scroll_x;
        let h = if block.collapsed {
            header_total_h
        } else {
            header_line_h
        };
        let b_rect = egui::Rect::from_min_size(
            egui::pos2(bx, header_rect.top()),
            egui::vec2(block.width, h),
        );
        if b_rect.right() < body_rect.left() || b_rect.left() > header_rect.right() {
            continue;
        }
        let (bg, fg) = if block.collapsed {
            (pal.collapsed_bg, pal.text_muted)
        } else {
            pal.block_header_colors(block.depth)
        };
        cols_header_clip.rect(
            b_rect,
            egui::CornerRadius::ZERO,
            bg,
            egui::Stroke::new(1.0_f32, pal.block_sep),
            egui::StrokeKind::Inside,
        );
        let arrow = if block.collapsed { "▸ " } else { "▾ " };
        let title_clip = cols_header_clip.with_clip_rect(b_rect.shrink2(egui::vec2(4.0, 2.0)));
        if block.collapsed {
            title_clip.text(
                egui::pos2(b_rect.center().x, b_rect.center().y - 8.0),
                egui::Align2::CENTER_CENTER,
                format!("{arrow}{}", block.title),
                pal.fonts.small_font(),
                fg,
            );
            title_clip.text(
                egui::pos2(b_rect.center().x, b_rect.center().y + 7.0),
                egui::Align2::CENTER_CENTER,
                &app.t().grid.block_collapsed_badge,
                pal.fonts.small_font(),
                pal.text_muted,
            );
        } else {
            title_clip.text(
                egui::pos2(b_rect.left() + 6.0, b_rect.center().y),
                egui::Align2::LEFT_CENTER,
                format!("{arrow}{}", block.title),
                pal.fonts.body_font(),
                fg,
            );
        }

        // Canto superior da barra do registro na linha 2 do cabeçalho (seleciona tudo no bloco)
        if block.has_record_bar {
            let corner_bar_rect = egui::Rect::from_min_size(
                egui::pos2(bx, header_rect.top() + header_line_h),
                egui::vec2(RECORD_BAR_WIDTH, header_line_h),
            );
            if corner_bar_rect.right() >= body_rect.left()
                && corner_bar_rect.left() <= header_rect.right()
            {
                cols_header_clip.rect(
                    corner_bar_rect,
                    egui::CornerRadius::ZERO,
                    pal.record_bar_corner_bg,
                    egui::Stroke::new(1.0_f32, pal.grid_line),
                    egui::StrokeKind::Inside,
                );
                let tri = vec![
                    egui::pos2(
                        corner_bar_rect.right() - 2.0,
                        corner_bar_rect.bottom() - 10.0,
                    ),
                    egui::pos2(
                        corner_bar_rect.right() - 2.0,
                        corner_bar_rect.bottom() - 2.0,
                    ),
                    egui::pos2(
                        corner_bar_rect.right() - 10.0,
                        corner_bar_rect.bottom() - 2.0,
                    ),
                ];
                cols_header_clip.add(egui::Shape::convex_polygon(
                    tri,
                    pal.record_bar_corner_tri,
                    egui::Stroke::NONE,
                ));
                if !overlay_open && ui.input(|i| i.pointer.primary_clicked()) {
                    if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
                        if corner_bar_rect.contains(pos)
                            && pointer_hits_grid_layer(ui.ctx(), grid_layer_id, pos)
                        {
                            app.select_all_visible_in_block(block.type_id);
                        }
                    }
                }
            }
        }

        let mut plus_rect_opt = None;
        let mut menu_rect_opt = None;
        if !block.collapsed && block.width > 92.0 {
            let plus_rect = egui::Rect::from_min_size(
                egui::pos2(b_rect.right() - 40.0, b_rect.top() + 4.0),
                egui::vec2(17.0, 18.0),
            );
            let menu_rect = egui::Rect::from_min_size(
                egui::pos2(b_rect.right() - 20.0, b_rect.top() + 4.0),
                egui::vec2(17.0, 18.0),
            );
            plus_rect_opt = Some(plus_rect);
            menu_rect_opt = Some(menu_rect);
            cols_header_clip.rect(
                plus_rect,
                egui::CornerRadius::same(3),
                pal.band_even,
                egui::Stroke::new(1.0_f32, pal.ribbon_border),
                egui::StrokeKind::Inside,
            );
            cols_header_clip.text(
                plus_rect.center(),
                egui::Align2::CENTER_CENTER,
                "+",
                pal.fonts.body_font(),
                fg,
            );
            cols_header_clip.rect(
                menu_rect,
                egui::CornerRadius::same(3),
                pal.band_even,
                egui::Stroke::new(1.0_f32, pal.ribbon_border),
                egui::StrokeKind::Inside,
            );
            cols_header_clip.text(
                menu_rect.center(),
                egui::Align2::CENTER_CENTER,
                "⋯",
                pal.fonts.small_font(),
                fg,
            );
        }

        if !overlay_open && ui.input(|i| i.pointer.primary_clicked()) {
            if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
                if pointer_hits_grid_layer(ui.ctx(), grid_layer_id, pos) {
                    if plus_rect_opt.is_some_and(|r| r.contains(pos)) {
                        app.dialog = Some(ActiveDialog::AddField {
                            type_id: block.type_id,
                            name: String::new(),
                            kind: ScalarKind::Text,
                        });
                    } else if let Some(menu_rect) = menu_rect_opt.filter(|r| r.contains(pos)) {
                        app.context_menu = Some(ContextMenuState {
                            target: ContextTarget::HeaderBlock {
                                type_id: block.type_id,
                                collection_field: block.collection_field,
                            },
                            pos: egui::pos2(menu_rect.left(), menu_rect.bottom()),
                            just_opened: true,
                        });
                    } else if b_rect.contains(pos) {
                        if let Some(cfid) = block.collection_field {
                            pending_toggle_collapse = Some((cfid, !block.collapsed));
                        }
                    }
                }
            }
        }
        if !overlay_open && ui.input(|i| i.pointer.secondary_clicked()) {
            if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
                if b_rect.contains(pos) && pointer_hits_grid_layer(ui.ctx(), grid_layer_id, pos) {
                    app.context_menu = Some(ContextMenuState {
                        target: ContextTarget::HeaderBlock {
                            type_id: block.type_id,
                            collection_field: block.collection_field,
                        },
                        pos,
                        just_opened: true,
                    });
                }
            }
        }
    }

    // Linha 2: Colunas folha visíveis
    let leaves = visible_leaves_slice(app, plan).to_vec();
    for col in &leaves {
        let cx = body_rect.left() + col.x - app.scroll_x;
        let c_rect = egui::Rect::from_min_size(
            egui::pos2(cx, header_rect.top() + header_line_h),
            egui::vec2(col.width, header_line_h),
        );

        match &col.kind {
            LeafKind::CollapsedBlock { .. } => {}
            LeafKind::EmptyTypePlaceholder { type_id } => {
                cols_header_clip.rect(
                    c_rect,
                    egui::CornerRadius::ZERO,
                    pal.header_bg,
                    egui::Stroke::new(1.0_f32, pal.grid_line),
                    egui::StrokeKind::Inside,
                );
                cols_header_clip.text(
                    egui::pos2(c_rect.left() + 8.0, c_rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    &app.t().grid.add_column_placeholder,
                    pal.fonts.small_font(),
                    pal.text_muted,
                );
                if !overlay_open && ui.input(|i| i.pointer.primary_clicked()) {
                    if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
                        if c_rect.contains(pos)
                            && pointer_hits_grid_layer(ui.ctx(), grid_layer_id, pos)
                        {
                            app.dialog = Some(ActiveDialog::AddField {
                                type_id: *type_id,
                                name: String::new(),
                                kind: ScalarKind::Text,
                            });
                        }
                    }
                }
            }
            LeafKind::Scalar {
                field_id,
                field_name,
                ..
            } => {
                let has_filter = app.view.filters.get(field_id).is_some_and(|f| !f.is_noop());
                let sort_dir = app
                    .view
                    .sorts
                    .get(&col.owner_type)
                    .filter(|s| s.field_id == *field_id)
                    .map(|s| s.direction);
                let has_agg = app
                    .view
                    .aggregations
                    .get(field_id)
                    .is_some_and(|a| !a.is_empty());

                let is_col_selected = matches!(
                    &app.view.selection,
                    Some(Selection::Columns { type_id, fields })
                        if *type_id == col.owner_type && fields.contains(field_id)
                );

                cols_header_clip.rect(
                    c_rect,
                    egui::CornerRadius::ZERO,
                    if is_col_selected {
                        pal.record_bar_selected_bg
                    } else if has_filter || sort_dir.is_some() {
                        pal.accent_soft
                    } else {
                        pal.header_bg
                    },
                    egui::Stroke::new(1.0_f32, pal.grid_line),
                    egui::StrokeKind::Inside,
                );
                if is_col_selected {
                    cols_header_clip.line_segment(
                        [
                            egui::pos2(c_rect.left(), c_rect.bottom() - 1.0),
                            egui::pos2(c_rect.right(), c_rect.bottom() - 1.0),
                        ],
                        egui::Stroke::new(2.0_f32, pal.accent),
                    );
                }

                // Rename inline no cabeçalho se ativo
                let renaming_this = app
                    .header_rename
                    .as_ref()
                    .is_some_and(|r| r.field_id == *field_id);
                if renaming_this {
                    if let Some(mut hr) = app.header_rename.take() {
                        let mut commit = false;
                        let mut cancel = false;
                        egui::Area::new(egui::Id::new("header_rename_area"))
                            .order(egui::Order::Foreground)
                            .fixed_pos(c_rect.min)
                            .show(ui.ctx(), |ui| {
                                let resp = ui.add(
                                    egui::TextEdit::singleline(&mut hr.buffer)
                                        .desired_width(c_rect.width() - 4.0),
                                );
                                if hr.request_focus {
                                    resp.request_focus();
                                    hr.request_focus = false;
                                }
                                if resp.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))
                                {
                                    commit = true;
                                } else if resp.has_focus()
                                    && ui.input(|i| i.key_pressed(egui::Key::Escape))
                                {
                                    cancel = true;
                                } else if resp.lost_focus() {
                                    commit = true;
                                }
                            });
                        if commit && !hr.buffer.trim().is_empty() {
                            let lbl = app.t().messages.op_rename_col.clone();
                            app.apply_op(
                                Operation::Schema(SchemaOp::RenameField {
                                    type_id: hr.type_id,
                                    field_id: hr.field_id,
                                    new_name: hr.buffer.trim().to_string(),
                                }),
                                &lbl,
                            );
                        } else if !commit && !cancel {
                            app.header_rename = Some(hr);
                        }
                    }
                } else {
                    let text_clip = cols_header_clip.with_clip_rect(egui::Rect::from_min_max(
                        c_rect.min,
                        egui::pos2(c_rect.right() - 34.0, c_rect.bottom()),
                    ));
                    text_clip.text(
                        egui::pos2(c_rect.left() + 6.0, c_rect.center().y),
                        egui::Align2::LEFT_CENTER,
                        field_name,
                        pal.fonts.body_font(),
                        if has_filter || sort_dir.is_some() {
                            pal.text_accent
                        } else {
                            pal.text_primary
                        },
                    );
                }

                // Botão Σ e botão ▾ estilo Excel
                let sig_rect = egui::Rect::from_min_size(
                    egui::pos2(c_rect.right() - 33.0, c_rect.top() + 5.0),
                    egui::vec2(14.0, 16.0),
                );
                let flt_rect = egui::Rect::from_min_size(
                    egui::pos2(c_rect.right() - 18.0, c_rect.top() + 5.0),
                    egui::vec2(15.0, 16.0),
                );
                let resize_rect = egui::Rect::from_min_size(
                    egui::pos2(c_rect.right() - 4.0, c_rect.top()),
                    egui::vec2(8.0, header_line_h),
                );

                cols_header_clip.text(
                    sig_rect.center(),
                    egui::Align2::CENTER_CENTER,
                    "Σ",
                    pal.fonts.small_font(),
                    if has_agg { pal.accent } else { pal.text_muted },
                );

                let flt_bg = if has_filter || sort_dir.is_some() {
                    pal.accent
                } else {
                    pal.band_even
                };
                let flt_fg = if has_filter || sort_dir.is_some() {
                    egui::Color32::WHITE
                } else {
                    pal.text_primary
                };
                let flt_symbol = match sort_dir {
                    Some(SortDirection::Asc) => "↑▾",
                    Some(SortDirection::Desc) => "↓▾",
                    None => "▾",
                };
                cols_header_clip.rect(
                    flt_rect,
                    egui::CornerRadius::same(2),
                    flt_bg,
                    egui::Stroke::new(1.0_f32, pal.ribbon_border),
                    egui::StrokeKind::Inside,
                );
                cols_header_clip.text(
                    flt_rect.center(),
                    egui::Align2::CENTER_CENTER,
                    flt_symbol,
                    pal.fonts.small_font(),
                    flt_fg,
                );

                // Interações no cabeçalho da coluna
                if !overlay_open {
                    if let Some(pos) = ui.input(|i| i.pointer.hover_pos()) {
                        if resize_rect.contains(pos) {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                        }
                    }
                    if ui.input(|i| i.pointer.primary_clicked()) {
                        if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
                            if pointer_hits_grid_layer(ui.ctx(), grid_layer_id, pos) {
                                if flt_rect.contains(pos) {
                                    app.open_filter_popover(
                                        *field_id,
                                        egui::pos2(
                                            flt_rect.left().min(header_rect.right() - 456.0),
                                            c_rect.bottom() + 2.0,
                                        ),
                                    );
                                } else if sig_rect.contains(pos) {
                                    app.agg_popover = Some(crate::state::AggPopoverState {
                                        field_id: *field_id,
                                        anchor_pos: egui::pos2(
                                            sig_rect.left(),
                                            c_rect.bottom() + 2.0,
                                        ),
                                        just_opened: true,
                                    });
                                }
                            }
                        }
                    }
                    if ui.input(|i| {
                        i.pointer
                            .button_double_clicked(egui::PointerButton::Primary)
                    }) {
                        if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
                            if pointer_hits_grid_layer(ui.ctx(), grid_layer_id, pos) {
                                if resize_rect.contains(pos) {
                                    auto_fit_column(app, col.owner_type, *field_id);
                                } else if c_rect.contains(pos) {
                                    app.header_rename = Some(HeaderRenameSession {
                                        type_id: col.owner_type,
                                        field_id: *field_id,
                                        buffer: field_name.clone(),
                                        request_focus: true,
                                    });
                                }
                            }
                        }
                    }
                    if ui.input(|i| i.pointer.secondary_clicked()) {
                        if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
                            if c_rect.contains(pos)
                                && pointer_hits_grid_layer(ui.ctx(), grid_layer_id, pos)
                            {
                                app.context_menu = Some(ContextMenuState {
                                    target: ContextTarget::HeaderColumn {
                                        type_id: col.owner_type,
                                        field_id: *field_id,
                                    },
                                    pos,
                                    just_opened: true,
                                });
                            }
                        }
                    }

                    // Redimensionamento, seleção de coluna e drag-and-drop para reordenar
                    if ui.input(|i| i.pointer.primary_pressed()) {
                        if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
                            if pointer_hits_grid_layer(ui.ctx(), grid_layer_id, pos) {
                                if resize_rect.contains(pos) {
                                    app.resizing_col = Some((*field_id, pos.x, col.width));
                                } else if c_rect.contains(pos)
                                    && !flt_rect.contains(pos)
                                    && !sig_rect.contains(pos)
                                {
                                    app.dragging_col = Some((col.owner_type, *field_id, pos.x));
                                }
                            }
                        }
                    }
                    if let Some((drag_tid, drag_fid, start_x)) = app.dragging_col {
                        if ui.input(|i| i.pointer.primary_down()) {
                            if let Some(hpos) = ui.input(|i| i.pointer.hover_pos()) {
                                if (hpos.x - start_x).abs() >= 6.0
                                    && drag_tid == col.owner_type
                                    && drag_fid != *field_id
                                    && c_rect.contains(hpos)
                                {
                                    let drop_x = if hpos.x < c_rect.center().x {
                                        c_rect.left()
                                    } else {
                                        c_rect.right()
                                    };
                                    cols_header_clip.line_segment(
                                        [
                                            egui::pos2(drop_x, c_rect.top()),
                                            egui::pos2(drop_x, c_rect.bottom()),
                                        ],
                                        egui::Stroke::new(2.0_f32, pal.accent),
                                    );
                                }
                            }
                        }
                        if ui.input(|i| i.pointer.primary_released()) {
                            if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
                                if c_rect.contains(pos) && drag_tid == col.owner_type {
                                    if (pos.x - start_x).abs() >= 6.0 && drag_fid != *field_id {
                                        reorder_column(app, drag_tid, drag_fid, *field_id);
                                    } else if (pos.x - start_x).abs() < 6.0
                                        && drag_fid == *field_id
                                        && !flt_rect.contains(pos)
                                        && !sig_rect.contains(pos)
                                        && !resize_rect.contains(pos)
                                    {
                                        let shift = ui.input(|i| i.modifiers.shift);
                                        let ctrl =
                                            ui.input(|i| i.modifiers.command || i.modifiers.ctrl);
                                        app.select_column(col.owner_type, *field_id, shift, ctrl);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    // Atualizar resize ativo
    if let Some((rfid, start_x, start_w)) = app.resizing_col {
        if ui.input(|i| i.pointer.primary_down()) {
            if let Some(pos) = ui.input(|i| i.pointer.hover_pos()) {
                let new_w = (start_w + (pos.x - start_x)).clamp(52.0, 600.0);
                app.view.column_widths.insert(rfid, new_w);
                app.layout.rebuild_columns_only(&app.document, &app.view);
            }
        } else {
            app.resizing_col = None;
        }
    }
    if ui.input(|i| i.pointer.primary_released()) {
        app.dragging_col = None;
    }
    pending_toggle_collapse
}

fn auto_fit_column(app: &mut EditorApp, type_id: TypeId, field_id: FieldId) {
    let Some((_, fdef)) = app.document.schema.find_field(field_id) else {
        return;
    };
    let mut max_chars = fdef.name.chars().count() + 5;
    let sk = fdef.scalar_kind().unwrap_or(ScalarKind::Text);
    for rec in app.document.iter_records().take(500) {
        if rec.type_id == type_id {
            let resolved = resolve_format(None, Some(&fdef.format), sk);
            let txt =
                format_value_with_locale(rec.get_scalar(field_id), &resolved, app.number_locale());
            max_chars = max_chars.max(txt.chars().count());
        }
    }
    let w = (max_chars as f32 * 7.8 + 26.0).clamp(64.0, 420.0);
    app.view.column_widths.insert(field_id, w);
    app.layout.rebuild_columns_only(&app.document, &app.view);
}

fn reorder_column(app: &mut EditorApp, type_id: TypeId, moved_fid: FieldId, target_fid: FieldId) {
    let Some(td) = app.document.schema.type_def(type_id) else {
        return;
    };
    let mut order: Vec<FieldId> = td.fields.iter().map(|f| f.id).collect();
    if let (Some(from_i), Some(to_i)) = (
        order.iter().position(|id| *id == moved_fid),
        order.iter().position(|id| *id == target_fid),
    ) {
        let item = order.remove(from_i);
        order.insert(to_i, item);
        let lbl = app.t().messages.op_reorder_cols.clone();
        app.apply_op(
            Operation::Schema(SchemaOp::ReorderFields {
                type_id,
                new_order: order,
            }),
            &lbl,
        );
    }
}

fn draw_grand_total_footer(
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
    painter.text(
        egui::pos2(
            footer_rect.left() + ROW_MARGIN_W + 8.0,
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
                            format!(
                                "{} {}",
                                app.agg_kind_short_label(a.kind),
                                format_value_with_locale(&a.value, &fmt, app.number_locale())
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

#[allow(clippy::too_many_arguments)]
fn draw_scrollbars(
    ui: &mut egui::Ui,
    app: &mut EditorApp,
    total_rect: egui::Rect,
    body_rect: egui::Rect,
    footer_h: f32,
    max_x: f32,
    max_y: f32,
    pal: &Palette,
) {
    let painter = ui.painter();
    let v_track = egui::Rect::from_min_size(
        egui::pos2(total_rect.right() - SCROLLBAR_W, body_rect.top()),
        egui::vec2(SCROLLBAR_W, body_rect.height()),
    );
    painter.rect_filled(v_track, egui::CornerRadius::ZERO, pal.ribbon_bg);
    if max_y > 0.0 {
        let total_h = app.layout.total_height() as f32;
        let thumb_h =
            ((body_rect.height() / total_h) * v_track.height()).clamp(28.0, v_track.height());
        let frac = app.scroll_y / max_y;
        let thumb_y = v_track.top() + frac * (v_track.height() - thumb_h);
        let thumb = egui::Rect::from_min_size(
            egui::pos2(v_track.left() + 2.0, thumb_y),
            egui::vec2(SCROLLBAR_W - 4.0, thumb_h),
        );
        painter.rect_filled(thumb, egui::CornerRadius::same(4), pal.block_sep);

        let v_resp = ui.interact(v_track, egui::Id::new("v_scroll"), egui::Sense::drag());
        if v_resp.dragged() {
            let delta = v_resp.drag_delta().y;
            let travel = (v_track.height() - thumb_h).max(1.0);
            app.scroll_y = (app.scroll_y + (delta / travel) * max_y).clamp(0.0, max_y);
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
        if h_resp.dragged() {
            let delta = h_resp.drag_delta().x;
            let travel = (h_track.width() - thumb_w).max(1.0);
            app.scroll_x = (app.scroll_x + (delta / travel) * max_x).clamp(0.0, max_x);
        }
    }
}

fn draw_inline_cell_editor(
    ui: &mut egui::Ui,
    app: &mut EditorApp,
    plan: &nestor_layout::ViewportPlan,
    body_rect: egui::Rect,
    pal: &Palette,
) {
    let Some(mut session) = app.edit_session.take() else {
        return;
    };
    let Some(cell) = plan.cells.iter().find(|c| c.address == session.address) else {
        app.edit_session = Some(session);
        return;
    };

    let sx = body_rect.left() + cell.x - app.scroll_x;
    let sy = body_rect.top() + (cell.sticky_text_y as f32 - app.scroll_y);
    let editor_rect = egui::Rect::from_min_size(
        egui::pos2(sx + 1.0, sy + 1.0),
        egui::vec2(
            (cell.width - 2.0).max(40.0),
            (ROW_HEIGHT as f32 - 2.0).max(20.0),
        ),
    );

    let mut action_commit_move: Option<MoveDirection> = None;
    let mut action_cancel = false;
    let mut toggle_mode = false;
    let mut committed_in_lost_focus = false;

    egui::Area::new(egui::Id::new("inline_cell_editor"))
        .order(egui::Order::Foreground)
        .fixed_pos(editor_rect.min)
        .show(ui.ctx(), |ui| {
            ui.set_max_size(editor_rect.size());
            let resp = ui.add(
                egui::TextEdit::singleline(&mut session.buffer)
                    .id(egui::Id::new("inline_cell_text_edit"))
                    .desired_width(editor_rect.width()),
            );

            if session.request_initial_focus {
                resp.request_focus();
                session.request_initial_focus = false;
                let char_len = session.buffer.chars().count();
                if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), resp.id) {
                    state
                        .cursor
                        .set_char_range(Some(egui::text::CCursorRange::one(
                            egui::text::CCursor::new(char_len),
                        )));
                    state.store(ui.ctx(), resp.id);
                }
            }

            if let Some(err) = &session.error_message {
                egui::show_tooltip_at(
                    ui.ctx(),
                    ui.layer_id(),
                    egui::Id::new("cell_error_tip"),
                    egui::pos2(editor_rect.left(), editor_rect.bottom() + 2.0),
                    |ui| {
                        ui.label(egui::RichText::new(err).color(pal.invalid_fg));
                    },
                );
            }

            ui.ctx().input(|i| {
                if i.key_pressed(egui::Key::Escape) {
                    action_cancel = true;
                } else if i.key_pressed(egui::Key::F2) {
                    toggle_mode = true;
                } else if i.key_pressed(egui::Key::Enter) {
                    action_commit_move = Some(if i.modifiers.shift {
                        MoveDirection::Up
                    } else {
                        MoveDirection::Down
                    });
                } else if i.key_pressed(egui::Key::Tab) {
                    action_commit_move = Some(if i.modifiers.shift {
                        MoveDirection::BackTab
                    } else {
                        MoveDirection::Tab
                    });
                } else if session.mode == EditMode::Typing {
                    if i.key_pressed(egui::Key::ArrowUp) {
                        action_commit_move = Some(MoveDirection::Up);
                    } else if i.key_pressed(egui::Key::ArrowDown) {
                        action_commit_move = Some(MoveDirection::Down);
                    } else if i.key_pressed(egui::Key::ArrowLeft) {
                        action_commit_move = Some(MoveDirection::Left);
                    } else if i.key_pressed(egui::Key::ArrowRight) {
                        action_commit_move = Some(MoveDirection::Right);
                    }
                } else if i.key_pressed(egui::Key::ArrowUp) {
                    action_commit_move = Some(MoveDirection::Up);
                } else if i.key_pressed(egui::Key::ArrowDown) {
                    action_commit_move = Some(MoveDirection::Down);
                }
            });

            if resp.lost_focus()
                && !action_cancel
                && action_commit_move.is_none()
                && ui.ctx().input(|i| i.pointer.any_click())
            {
                committed_in_lost_focus = true;
            }
        });

    if committed_in_lost_focus {
        app.edit_session = Some(session);
        let _ = app.commit_cell_edit();
        return;
    }

    if action_cancel {
        app.edit_session = Some(session);
        app.cancel_cell_edit();
        return;
    }

    if toggle_mode {
        session.mode = match session.mode {
            EditMode::Typing => EditMode::Editing,
            EditMode::Editing => EditMode::Typing,
        };
        app.edit_session = Some(session);
        return;
    }

    if let Some(dir) = action_commit_move {
        app.edit_session = Some(session);
        if app.commit_cell_edit() {
            app.navigate(dir, false);
        }
        return;
    }

    app.edit_session = Some(session);
}

fn handle_margin_pointer(
    ui: &mut egui::Ui,
    app: &mut EditorApp,
    grid_resp: &egui::Response,
    plan: &nestor_layout::ViewportPlan,
    margin_rect: egui::Rect,
    body_rect: egui::Rect,
    grid_layer_id: egui::LayerId,
) {
    let hover_pos = ui.input(|i| i.pointer.hover_pos());
    if let Some(pos) = hover_pos {
        if margin_rect.contains(pos) {
            for band in &plan.bands {
                let y_edge =
                    body_rect.top() + (band.y_top + band.body_height) as f32 - app.scroll_y;
                if (pos.y - y_edge).abs() <= 3.5 {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
                    break;
                }
            }
        }
    }

    let Some(pos) = ui.input(|i| i.pointer.interact_pos()) else {
        return;
    };
    if !margin_rect.contains(pos) || !pointer_hits_grid_layer(ui.ctx(), grid_layer_id, pos) {
        return;
    }

    let local_y = pos.y - body_rect.top() + app.scroll_y;
    let edge_band = plan.bands.iter().find(|b| {
        let y_edge = body_rect.top() + (b.y_top + b.body_height) as f32 - app.scroll_y;
        (pos.y - y_edge).abs() <= 3.5
    });
    let body_band = plan.bands.iter().find(|b| {
        let ly = local_y as i64;
        ly >= b.y_top && ly < b.y_top + b.height
    });

    if grid_resp.secondary_clicked() {
        if let Some(band) = body_band {
            app.context_menu = Some(ContextMenuState {
                target: ContextTarget::RecordBar {
                    record_id: band.root_id,
                    type_id: app.document.schema.root_type,
                },
                pos,
                just_opened: true,
            });
        }
        return;
    }

    if grid_resp.double_clicked() {
        if let Some(band) = edge_band {
            app.auto_fit_row_height(band.root_id);
        }
        return;
    }

    if ui.input(|i| i.pointer.primary_pressed()) {
        if app.edit_session.is_some() {
            let _ = app.commit_cell_edit();
        }
        if let Some(band) = edge_band {
            app.resizing_row = Some(RowResizeState {
                record_id: band.root_id,
                start_mouse_y: pos.y,
                start_height: band.body_height,
                current_height: band.body_height,
                guide_x_start: margin_rect.left(),
                guide_x_end: body_rect.right(),
                is_root: true,
            });
            return;
        }
        if let Some(band) = body_band {
            let shift = ui.input(|i| i.modifiers.shift);
            let ctrl = ui.input(|i| i.modifiers.command || i.modifiers.ctrl);
            app.select_record(band.root_id, shift, ctrl);
            app.drag_select_record_anchor =
                Some((None, app.document.schema.root_type, band.root_id));
        }
    } else if grid_resp.dragged_by(egui::PointerButton::Primary) {
        if let Some((None, root_tid, _)) = app.drag_select_record_anchor {
            if root_tid == app.document.schema.root_type {
                if let Some(band) = body_band {
                    app.select_record(band.root_id, true, false);
                }
            }
        }
    }
}

fn handle_body_pointer(
    ui: &mut egui::Ui,
    app: &mut EditorApp,
    grid_resp: &egui::Response,
    plan: &nestor_layout::ViewportPlan,
    body_rect: egui::Rect,
    grid_layer_id: egui::LayerId,
) {
    if let Some(hpos) = ui.input(|i| i.pointer.hover_pos()) {
        if body_rect.contains(hpos) {
            let lx = hpos.x - body_rect.left() + app.scroll_x;
            let ly = hpos.y - body_rect.top() + app.scroll_y;
            if let Some((_, true)) = hit_test_record_bar(plan, lx, ly) {
                ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
            }
        }
    }

    let Some(pos) = ui.input(|i| i.pointer.interact_pos()) else {
        if ui.input(|i| i.pointer.primary_released()) {
            app.drag_select_anchor = None;
            app.drag_select_record_anchor = None;
        }
        return;
    };
    if !body_rect.contains(pos) || !pointer_hits_grid_layer(ui.ctx(), grid_layer_id, pos) {
        if ui.input(|i| i.pointer.primary_released()) {
            app.drag_select_anchor = None;
            app.drag_select_record_anchor = None;
        }
        return;
    }

    let local_x = pos.x - body_rect.left() + app.scroll_x;
    let local_y = pos.y - body_rect.top() + app.scroll_y;

    if grid_resp.secondary_clicked() {
        if let Some((bar, _)) = hit_test_record_bar(plan, local_x, local_y) {
            app.context_menu = Some(ContextMenuState {
                target: ContextTarget::RecordBar {
                    record_id: bar.record_id,
                    type_id: bar.type_id,
                },
                pos,
                just_opened: true,
            });
            return;
        }
        if let Some(GridTarget::Cell(addr)) = hit_test(plan, local_x, local_y) {
            if !app.selected_cell_addresses().contains(&addr) {
                app.set_active_cell(addr);
            }
            app.context_menu = Some(ContextMenuState {
                target: ContextTarget::Cell { address: addr },
                pos,
                just_opened: true,
            });
        }
        return;
    }

    if grid_resp.double_clicked() {
        if let Some((bar, true)) = hit_test_record_bar(plan, local_x, local_y) {
            app.auto_fit_row_height(bar.record_id);
            return;
        }
        if let Some(GridTarget::Cell(addr)) = hit_test(plan, local_x, local_y) {
            app.set_active_cell(addr);
            app.start_cell_edit(addr, EditMode::Editing, None);
        }
        return;
    }

    if ui.input(|i| i.pointer.primary_pressed()) {
        if app.edit_session.is_some() {
            let _ = app.commit_cell_edit();
        }
        if let Some((bar, is_edge)) = hit_test_record_bar(plan, local_x, local_y) {
            if is_edge {
                let block_w = app
                    .layout
                    .columns
                    .block_by_type
                    .get(&bar.type_id)
                    .map(|&idx| app.layout.columns.blocks[idx].width)
                    .unwrap_or(200.0);
                let gx_start = body_rect.left() + bar.x - app.scroll_x;
                app.resizing_row = Some(RowResizeState {
                    record_id: bar.record_id,
                    start_mouse_y: pos.y,
                    start_height: bar.height,
                    current_height: bar.height,
                    guide_x_start: gx_start,
                    guide_x_end: gx_start + block_w,
                    is_root: false,
                });
                return;
            }
            let shift = ui.input(|i| i.modifiers.shift);
            let ctrl = ui.input(|i| i.modifiers.command || i.modifiers.ctrl);
            app.select_record(bar.record_id, shift, ctrl);
            app.drag_select_record_anchor = Some((bar.parent, bar.type_id, bar.record_id));
            return;
        }
        if let Some(target) = hit_test(plan, local_x, local_y) {
            match target {
                GridTarget::Cell(addr) => {
                    let shift = ui.input(|i| i.modifiers.shift);
                    if shift {
                        if let Some(Selection::Cell(anchor))
                        | Some(Selection::VisualRange { anchor, .. }) = app.view.selection
                        {
                            app.active_target = Some(GridTarget::Cell(addr));
                            app.view.selection = Some(Selection::VisualRange {
                                anchor,
                                focus: addr,
                            });
                            app.sync_address_bar_from_cell(addr);
                            app.update_quick_summary();
                        } else {
                            app.set_active_cell(addr);
                        }
                    } else {
                        app.set_active_cell(addr);
                        app.drag_select_anchor = Some(addr);
                        app.anchor_memory.anchor_y = None;
                        app.anchor_memory.anchor_x = None;
                    }
                    // Clique em booleano alterna se for duplo ou Espaço; clique simples apenas seleciona.
                }
                GridTarget::AddChildSlot {
                    parent_id,
                    collection_field,
                    child_type,
                } => {
                    app.insert_child_record(parent_id, collection_field, child_type);
                }
                GridTarget::CollapsedBadge {
                    collection_field, ..
                } => {
                    app.view.collapsed_blocks.remove(&collection_field);
                    app.rebuild_view_and_layout();
                }
            }
        }
    } else if grid_resp.dragged_by(egui::PointerButton::Primary) {
        if let Some((anc_parent, anc_tid, _)) = app.drag_select_record_anchor {
            if let Some((bar, _)) = hit_test_record_bar(plan, local_x, local_y) {
                if bar.parent == anc_parent && bar.type_id == anc_tid {
                    app.select_record(bar.record_id, true, false);
                }
            }
        } else if let Some(anchor) = app.drag_select_anchor {
            if let Some(GridTarget::Cell(focus)) = hit_test(plan, local_x, local_y) {
                app.active_target = Some(GridTarget::Cell(focus));
                app.view.selection = Some(Selection::VisualRange { anchor, focus });
                app.update_quick_summary();
            }
        }
    } else if ui.input(|i| i.pointer.primary_released()) {
        app.drag_select_anchor = None;
        app.drag_select_record_anchor = None;
    }
}

fn handle_grid_scroll_and_keys(
    ui: &mut egui::Ui,
    app: &mut EditorApp,
    total_rect: egui::Rect,
    max_x: f32,
    max_y: f32,
) {
    // Scroll com roda do mouse quando o ponteiro está sobre a grade.
    if let Some(pos) = ui.input(|i| i.pointer.hover_pos()) {
        if total_rect.contains(pos)
            && app.filter_popover.is_none()
            && app.context_menu.is_none()
            && app.dialog.is_none()
        {
            let delta = ui.input(|i| i.smooth_scroll_delta);
            if delta != egui::Vec2::ZERO {
                app.scroll_x = (app.scroll_x - delta.x).clamp(0.0, max_x);
                app.scroll_y = (app.scroll_y - delta.y).clamp(0.0, max_y);
            }
        }
    }

    // Não interceptar teclas quando algum diálogo/popover/barra de endereço está com foco.
    if app.edit_session.is_some()
        || app.header_rename.is_some()
        || app.filter_popover.is_some()
        || app.agg_popover.is_some()
        || app.context_menu.is_some()
        || app.ribbon_popover.is_some()
        || app.dialog.is_some()
        || ui.ctx().memory(|m| m.focused().is_some())
    {
        return;
    }

    // Eventos de teclado e texto (incluindo acentos / teclas mortas / IME)
    let events = ui.input(|i| i.events.clone());
    let modifiers = ui.input(|i| i.modifiers);

    if modifiers.shift
        && !modifiers.ctrl
        && !modifiers.alt
        && ui.input(|i| i.key_pressed(egui::Key::Space))
    {
        if let Some(rid) = app.active_record_id() {
            app.select_record(rid, false, false);
        }
        return;
    }

    for ev in &events {
        match ev {
            egui::Event::Text(txt) if !modifiers.ctrl && !modifiers.alt && !modifiers.command => {
                if txt == " " {
                    if modifiers.shift {
                        continue;
                    }
                    if let Some(GridTarget::Cell(addr)) = app.active_target {
                        let is_bool = app
                            .document
                            .schema
                            .find_field(addr.field_id)
                            .and_then(|(_, f)| f.scalar_kind())
                            == Some(ScalarKind::Boolean);
                        if is_bool {
                            let next =
                                !matches!(app.document.cell_value(addr), Value::Boolean(true));
                            let lbl = app.t().messages.op_toggle_bool.clone();
                            app.apply_op(
                                Operation::Data(DataOp::SetCellValue {
                                    address: addr,
                                    value: Value::Boolean(next),
                                }),
                                &lbl,
                            );
                            return;
                        }
                    }
                }
                if !txt.chars().all(|c| c.is_control()) {
                    if let Some(GridTarget::Cell(addr)) = app.active_target {
                        app.start_cell_edit(addr, EditMode::Typing, Some(txt.clone()));
                        return;
                    }
                }
            }
            egui::Event::Ime(egui::ImeEvent::Commit(txt)) => {
                if !txt.is_empty() {
                    if let Some(GridTarget::Cell(addr)) = app.active_target {
                        app.start_cell_edit(addr, EditMode::Typing, Some(txt.clone()));
                        return;
                    }
                }
            }
            egui::Event::Ime(egui::ImeEvent::Preedit(txt)) if !txt.is_empty() => {
                if let Some(GridTarget::Cell(addr)) = app.active_target {
                    app.start_cell_edit(addr, EditMode::Typing, Some(String::new()));
                    return;
                }
            }
            _ => {}
        }
    }

    // Atalhos globais de planilha
    ui.input(|i| {
        let cmd = i.modifiers.command || i.modifiers.ctrl;
        if cmd && i.key_pressed(egui::Key::S) {
            app.save();
            return;
        }
        if cmd && i.key_pressed(egui::Key::Z) {
            if i.modifiers.shift {
                app.redo();
            } else {
                app.undo();
            }
            return;
        }
        if cmd && i.key_pressed(egui::Key::Y) {
            app.redo();
            return;
        }
        if cmd && i.key_pressed(egui::Key::C) {
            app.copy_selection();
            return;
        }
        if cmd && i.key_pressed(egui::Key::X) {
            app.copy_selection();
            app.clear_selected_cells();
            return;
        }
        if cmd && i.key_pressed(egui::Key::V) {
            app.paste_from_clipboard();
            return;
        }
        if cmd && (i.key_pressed(egui::Key::Plus) || i.key_pressed(egui::Key::Equals)) {
            if let Some(rid) = app.active_record_id() {
                app.insert_sibling_record(rid, false);
            }
            return;
        }
        if cmd && i.key_pressed(egui::Key::Minus) {
            app.delete_record_or_selected(app.active_record_id());
            return;
        }
        if cmd && i.key_pressed(egui::Key::Space) {
            if let Some(GridTarget::Cell(addr)) = app.active_target {
                if let Some((tid, _)) = app.document.schema.find_field(addr.field_id) {
                    app.select_column(tid, addr.field_id, false, false);
                }
            }
            return;
        }
        if i.modifiers.alt && i.key_pressed(egui::Key::ArrowDown) {
            if let Some(GridTarget::Cell(addr)) = app.active_target {
                app.open_filter_popover(addr.field_id, egui::pos2(200.0, 180.0));
            }
            return;
        }
        if i.key_pressed(egui::Key::F2) {
            if let Some(GridTarget::Cell(addr)) = app.active_target {
                app.start_cell_edit(addr, EditMode::Editing, None);
            }
            return;
        }
        if i.key_pressed(egui::Key::Delete) {
            app.clear_selected_cells();
            return;
        }
        if i.key_pressed(egui::Key::Enter) {
            if let Some(GridTarget::AddChildSlot {
                parent_id,
                collection_field,
                child_type,
            }) = app.active_target.clone()
            {
                app.insert_child_record(parent_id, collection_field, child_type);
            } else {
                app.navigate(
                    if i.modifiers.shift {
                        MoveDirection::Up
                    } else {
                        MoveDirection::Down
                    },
                    false,
                );
            }
            return;
        }
        if i.key_pressed(egui::Key::Tab) {
            app.navigate(
                if i.modifiers.shift {
                    MoveDirection::BackTab
                } else {
                    MoveDirection::Tab
                },
                false,
            );
            return;
        }

        let shift = i.modifiers.shift;
        if cmd && i.key_pressed(egui::Key::Home) {
            app.navigate(MoveDirection::DocHome, shift);
        } else if cmd && i.key_pressed(egui::Key::End) {
            app.navigate(MoveDirection::DocEnd, shift);
        } else if i.key_pressed(egui::Key::Home) {
            app.navigate(MoveDirection::Home, shift);
        } else if i.key_pressed(egui::Key::End) {
            app.navigate(MoveDirection::End, shift);
        } else if i.key_pressed(egui::Key::PageUp) {
            app.navigate(MoveDirection::PageUp, shift);
        } else if i.key_pressed(egui::Key::PageDown) {
            app.navigate(MoveDirection::PageDown, shift);
        } else if i.key_pressed(egui::Key::ArrowLeft) {
            app.navigate(MoveDirection::Left, shift);
        } else if i.key_pressed(egui::Key::ArrowRight) {
            app.navigate(MoveDirection::Right, shift);
        } else if i.key_pressed(egui::Key::ArrowUp) {
            app.navigate(MoveDirection::Up, shift);
        } else if i.key_pressed(egui::Key::ArrowDown) {
            app.navigate(MoveDirection::Down, shift);
        } else if cmd && i.key_pressed(egui::Key::A) {
            if let Some(GridTarget::Cell(addr)) = app.active_target {
                let first_col = app.document.root_records.first().copied();
                let last_col = app.document.root_records.last().copied();
                if let (Some(r1), Some(r2)) = (first_col, last_col) {
                    app.view.selection = Some(Selection::VisualRange {
                        anchor: CellAddress::new(r1, addr.field_id),
                        focus: CellAddress::new(r2, addr.field_id),
                    });
                    app.update_quick_summary();
                }
            }
        }
    });

    let _ = RecordSubtree::new_empty;
}

fn pointer_hits_grid_layer(
    ctx: &egui::Context,
    grid_layer_id: egui::LayerId,
    pos: egui::Pos2,
) -> bool {
    ctx.layer_id_at(pos) == Some(grid_layer_id)
}

fn draw_dashed_hline(painter: &egui::Painter, x0: f32, x1: f32, y: f32, color: egui::Color32) {
    let mut x = x0;
    let dash = 5.0_f32;
    let gap = 3.0_f32;
    while x < x1 {
        let seg_end = (x + dash).min(x1);
        painter.line_segment(
            [egui::pos2(x, y), egui::pos2(seg_end, y)],
            egui::Stroke::new(1.3_f32, color),
        );
        x += dash + gap;
    }
}

fn format_root_subtotal_label(app: &EditorApp, root_id: RecordId, band_index: usize) -> String {
    let t = app.t();
    let Some(rec) = app.document.record(root_id) else {
        return fmt1(&t.grid.subtotal_default, band_index + 1);
    };
    let Some(td) = app.document.schema.type_def(rec.type_id) else {
        return fmt1(&t.grid.subtotal_default, band_index + 1);
    };
    let first_val = td
        .scalar_fields()
        .next()
        .map(|f| rec.get_scalar(f.id).to_raw_string())
        .filter(|s| !s.is_empty());
    match first_val {
        Some(v) => fmt2(&t.grid.subtotal_named, &td.name, v),
        None => fmt2(&t.grid.subtotal_numbered, &td.name, band_index + 1),
    }
}
