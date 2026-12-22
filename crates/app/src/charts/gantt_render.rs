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

//! Pintura virtualizada das barras de Gantt e cabeçalho da pista de gráfico (`LeafKind::SiblingChart`).
//!
//! As funções de pintura recebem apenas dados já preparados (`PreparedGanttBar` + retângulo),
//! sem acessar o banco ou recalcular escalas no laço de desenho.

use crate::icons::{draw_icon, Icon};
use crate::state::{ContextMenuState, ContextTarget, EditorApp};
use crate::theme::Palette;
use nestor_core::{ChartId, ChartKind, ColorRgba, TypeId};
use nestor_layout::ViewportPlan;
use nestor_view::{evaluate_gantt_row, GanttBarState, PreparedGanttBar};

const MIN_VISIBLE_BAR_PX: f32 = 6.0;

#[derive(Copy, Clone, Debug)]
pub struct GanttColors {
    pub done: egui::Color32,
    pub remaining: egui::Color32,
    pub zero: egui::Color32,
    pub invalid: egui::Color32,
}

impl GanttColors {
    #[must_use]
    pub fn from_config(
        done: ColorRgba,
        remaining: ColorRgba,
        zero: ColorRgba,
        pal: &Palette,
    ) -> Self {
        Self {
            done: EditorApp::to_color32(done),
            remaining: EditorApp::to_color32(remaining),
            zero: EditorApp::to_color32(zero),
            invalid: pal.invalid_fg,
        }
    }
}

/// Pinta uma única barra de Gantt já preparada dentro do retângulo da linha (sem acesso a `Document`).
pub fn paint_gantt_bar(
    painter: &egui::Painter,
    cell_rect: egui::Rect,
    bar: &PreparedGanttBar,
    colors: GanttColors,
) {
    let inner = cell_rect.shrink2(egui::vec2(6.0, 4.0));
    if inner.width() <= 4.0 || inner.height() <= 3.0 {
        return;
    }
    let bar_h = (inner.height()).clamp(6.0, 14.0);
    let y0 = inner.center().y - bar_h * 0.5;
    let y1 = y0 + bar_h;

    match bar.state {
        GanttBarState::Missing => {}
        GanttBarState::InvalidOrder {
            start_ratio,
            end_ratio,
        } => {
            let (x0, x1) = clamped_span_x(inner, start_ratio, end_ratio);
            let rect = egui::Rect::from_min_max(egui::pos2(x0, y0), egui::pos2(x1, y1));
            let fill = egui::Color32::from_rgba_unmultiplied(
                colors.invalid.r(),
                colors.invalid.g(),
                colors.invalid.b(),
                48,
            );
            painter.rect(
                rect,
                egui::CornerRadius::same(2),
                fill,
                egui::Stroke::new(1.2_f32, colors.invalid),
                egui::StrokeKind::Inside,
            );
        }
        GanttBarState::Normal {
            start_ratio,
            end_ratio,
            progress_ratio,
            is_zero,
        } => {
            let (x0, x1) = clamped_span_x(inner, start_ratio, end_ratio);
            let full_rect = egui::Rect::from_min_max(egui::pos2(x0, y0), egui::pos2(x1, y1));
            if is_zero {
                painter.rect_filled(full_rect, egui::CornerRadius::same(3), colors.zero);
                return;
            }
            let total_w = (x1 - x0).max(1.0);
            let split_x = (x0 + total_w * progress_ratio.clamp(0.0, 1.0)).clamp(x0, x1);

            if progress_ratio >= 0.999 {
                painter.rect_filled(full_rect, egui::CornerRadius::same(3), colors.done);
            } else {
                // Parte restante (laranja) como fundo completo + parte realizada (azul) sobreposta à esquerda
                painter.rect_filled(full_rect, egui::CornerRadius::same(3), colors.remaining);
                if split_x - x0 >= 1.0 {
                    let done_rect =
                        egui::Rect::from_min_max(egui::pos2(x0, y0), egui::pos2(split_x, y1));
                    painter.rect_filled(done_rect, egui::CornerRadius::same(2), colors.done);
                }
            }
        }
    }
}

fn clamped_span_x(inner: egui::Rect, start_ratio: f32, end_ratio: f32) -> (f32, f32) {
    let raw_x0 = inner.left() + inner.width() * start_ratio.clamp(0.0, 1.0);
    let raw_x1 = inner.left() + inner.width() * end_ratio.clamp(0.0, 1.0);
    let mut x0 = raw_x0.min(raw_x1);
    let mut x1 = raw_x0.max(raw_x1);
    if x1 - x0 < MIN_VISIBLE_BAR_PX {
        x1 = (x0 + MIN_VISIBLE_BAR_PX).min(inner.right());
        x0 = (x1 - MIN_VISIBLE_BAR_PX).max(inner.left());
    }
    (x0, x1)
}

fn format_gantt_tooltip(bar: &PreparedGanttBar, invalid_tip: &str) -> Option<String> {
    if matches!(bar.state, GanttBarState::Missing) {
        return None;
    }
    let mut lines = Vec::with_capacity(4);
    if !bar.task_label.is_empty() {
        lines.push(bar.task_label.clone());
    }
    if !bar.start_text.is_empty() || !bar.end_text.is_empty() {
        lines.push(format!("{} → {}", bar.start_text, bar.end_text));
    }
    if let Some(pct) = bar.progress_pct {
        lines.push(format!("{:.0}%", pct.clamp(0.0, 100.0)));
    }
    if matches!(bar.state, GanttBarState::InvalidOrder { .. }) {
        lines.push(invalid_tip.to_owned());
    }
    if lines.is_empty() {
        None
    } else {
        Some(lines.join("\n"))
    }
}

#[derive(Copy, Clone)]
struct ChartCellPaintCtx {
    body_rect: egui::Rect,
    is_en: bool,
    hover_pos: Option<egui::Pos2>,
}

fn draw_single_chart_cell(
    ui: &egui::Ui,
    body_painter: &egui::Painter,
    app: &EditorApp,
    pal: &Palette,
    cell: &nestor_layout::VisibleChartCell,
    pctx: ChartCellPaintCtx,
) {
    let ChartCellPaintCtx {
        body_rect,
        is_en,
        hover_pos,
    } = pctx;
    let Some(chart) = app
        .document
        .schema
        .charts
        .iter()
        .find(|c| c.id == cell.chart_id)
    else {
        return;
    };
    let x = body_rect.left() + cell.x - app.scroll_x;
    let y = body_rect.top() + (cell.y_top as f64 - app.scroll_y) as f32;
    let cell_rect =
        egui::Rect::from_min_size(egui::pos2(x, y), egui::vec2(cell.width, cell.height as f32));
    if !cell_rect.intersects(body_rect) {
        return;
    }

    body_painter.rect_stroke(
        cell_rect,
        egui::CornerRadius::ZERO,
        egui::Stroke::new(0.5_f32, pal.grid_line),
        egui::StrokeKind::Inside,
    );

    let prepared = evaluate_gantt_row(
        &app.document,
        &app.view_cache,
        chart,
        cell.record_id,
        cell.parent,
        is_en,
    );
    let ChartKind::Gantt(cfg) = &chart.kind;
    let colors = GanttColors::from_config(
        cfg.resolved_done_color(),
        cfg.resolved_remaining_color(),
        cfg.resolved_zero_color(),
        pal,
    );
    paint_gantt_bar(body_painter, cell_rect, &prepared, colors);

    let hovered = hover_pos.is_some_and(|hp| cell_rect.contains(hp) && body_rect.contains(hp));
    if !hovered {
        return;
    }
    if let Some(tip) = format_gantt_tooltip(&prepared, &app.t().charts.invalid_order_tip) {
        ui.interact(
            cell_rect.intersect(body_rect),
            ui.id()
                .with(("gantt_cell_tip", cell.chart_id, cell.record_id)),
            egui::Sense::hover(),
        )
        .on_hover_text(tip);
    }
}

/// Desenha somente as células visíveis de gráficos de irmãos (`plan.chart_cells`).
pub fn draw_visible_chart_cells(
    ui: &egui::Ui,
    body_painter: &egui::Painter,
    app: &EditorApp,
    pal: &Palette,
    plan: &ViewportPlan,
    body_rect: egui::Rect,
) {
    if plan.chart_cells.is_empty() || app.document.schema.charts.is_empty() {
        return;
    }
    let pctx = ChartCellPaintCtx {
        body_rect,
        is_en: app.locale == nestor_i18n::Locale::En,
        hover_pos: ui.input(|i| i.pointer.hover_pos()),
    };
    for cell in &plan.chart_cells {
        draw_single_chart_cell(ui, body_painter, app, pal, cell, pctx);
    }
}

/// Pinta o cabeçalho da coluna de gráfico de irmãos (`LeafKind::SiblingChart`) e trata cliques.
#[allow(clippy::too_many_arguments)]
pub fn draw_chart_column_header(
    ui: &mut egui::Ui,
    cols_header_clip: &egui::Painter,
    app: &mut EditorApp,
    pal: &Palette,
    c_rect: egui::Rect,
    chart_id: ChartId,
    type_id: TypeId,
    title: &str,
    overlay_open: bool,
    hit_grid: bool,
) {
    cols_header_clip.rect(
        c_rect,
        egui::CornerRadius::ZERO,
        pal.header_bg,
        egui::Stroke::new(1.0_f32, pal.grid_line),
        egui::StrokeKind::Inside,
    );

    let icon_rect = egui::Rect::from_center_size(
        egui::pos2(c_rect.left() + 14.0, c_rect.center().y),
        egui::vec2(14.0, 14.0),
    );
    draw_icon(cols_header_clip, icon_rect, Icon::ChartGantt, pal.accent);

    let text_clip = cols_header_clip.with_clip_rect(egui::Rect::from_min_max(
        egui::pos2(c_rect.left() + 24.0, c_rect.top()),
        egui::pos2(
            (c_rect.right() - 6.0).max(c_rect.left() + 24.0),
            c_rect.bottom(),
        ),
    ));
    text_clip.text(
        egui::pos2(c_rect.left() + 25.0, c_rect.center().y),
        egui::Align2::LEFT_CENTER,
        title,
        pal.fonts.small_font(),
        pal.text_primary,
    );

    if overlay_open || !hit_grid {
        return;
    }
    if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
        if !c_rect.contains(pos) {
            return;
        }
        if ui.input(|i| i.pointer.primary_clicked()) {
            app.open_charts_panel(Some(type_id), Some(chart_id));
        } else if ui.input(|i| i.pointer.secondary_clicked()) {
            app.context_menu = Some(ContextMenuState {
                pos,
                target: ContextTarget::HeaderBlock {
                    type_id,
                    collection_field: app
                        .document
                        .schema
                        .parent_of_type(type_id)
                        .map(|(_, fid)| fid),
                },
                just_opened: true,
                missing_children_count: None,
                nav: Default::default(),
            });
        }
    }
}
