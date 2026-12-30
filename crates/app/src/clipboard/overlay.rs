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

//! Borda tracejada visual sobre a origem copiada/recortada até colar ou pressionar `Esc`.

use super::model::ClipboardOpKind;
use crate::state::EditorApp;
use crate::theme::Palette;
use eframe::egui;
use nestor_core::{Document, RecordId};
use nestor_layout::{CellBounds, ViewportPlan, VisibleCell};
use nestor_view::{CellRange, Selection};
use std::collections::HashSet;

/// Desenha a borda tracejada ao redor da seleção de origem copiada/recortada.
pub fn draw_clipboard_origin_dashed_border(
    painter: &egui::Painter,
    app: &EditorApp,
    pal: &Palette,
    plan: &ViewportPlan,
    body_rect: egui::Rect,
) {
    let Some(cb) = &app.internal_clipboard else {
        return;
    };
    if cb.source_sheet_id != app.active_sheet_id {
        return;
    }
    let origin_boxes = compute_origin_screen_rects(app, &cb.origin_selection, plan, body_rect);
    let color = match cb.op {
        ClipboardOpKind::Copy => pal.accent,
        ClipboardOpKind::Cut => pal.group_data.fg,
    };
    let stroke = egui::Stroke::new(1.8_f32, color);
    for rect in origin_boxes {
        paint_dashed_rect(painter, rect.shrink(1.0), stroke, 6.0, 4.0);
    }
}

fn cell_screen_rect(app: &EditorApp, cell: &VisibleCell, body_rect: egui::Rect) -> egui::Rect {
    let x = body_rect.left() + cell.x - app.scroll_x;
    let y = body_rect.top() + (cell.y_top as f64 - app.scroll_y) as f32;
    egui::Rect::from_min_size(egui::pos2(x, y), egui::vec2(cell.width, cell.height as f32))
}

fn union_matching_cells<F>(
    app: &EditorApp,
    plan: &ViewportPlan,
    body_rect: egui::Rect,
    mut pred: F,
) -> Option<egui::Rect>
where
    F: FnMut(&VisibleCell) -> bool,
{
    let mut union_rect: Option<egui::Rect> = None;
    for cell in &plan.cells {
        if pred(cell) {
            let r = cell_screen_rect(app, cell, body_rect);
            union_rect = Some(match union_rect {
                Some(u) => u.union(r),
                None => r,
            });
        }
    }
    union_rect
}

fn range_origin_rect(
    app: &EditorApp,
    range: CellRange,
    plan: &ViewportPlan,
    body_rect: egui::Rect,
) -> Option<egui::Rect> {
    let a = app
        .layout
        .cell_bounds(&app.document, &app.view, &app.view_cache, range.anchor)?;
    let f = app
        .layout
        .cell_bounds(&app.document, &app.view, &app.view_cache, range.focus)?;
    let rect = a.range_rect(f);
    union_matching_cells(app, plan, body_rect, |c| {
        CellBounds::rect_intersects(rect, c.x, c.width, c.y_top, c.height)
    })
}

fn has_ancestor_in(doc: &Document, record_id: RecordId, targets: &HashSet<RecordId>) -> bool {
    let mut cur = Some(record_id);
    let mut guard = 0usize;
    while let Some(rid) = cur {
        if targets.contains(&rid) {
            return true;
        }
        cur = doc.record(rid).and_then(|r| r.parent.map(|(pid, _)| pid));
        guard += 1;
        if guard > 64 {
            break;
        }
    }
    false
}

fn compute_origin_screen_rects(
    app: &EditorApp,
    origin: &Selection,
    plan: &ViewportPlan,
    body_rect: egui::Rect,
) -> Vec<egui::Rect> {
    match origin {
        Selection::Cell(addr) => union_matching_cells(app, plan, body_rect, |c| c.address == *addr)
            .into_iter()
            .collect(),
        Selection::VisualRange { anchor, focus } => {
            range_origin_rect(app, CellRange::new(*anchor, *focus), plan, body_rect)
                .into_iter()
                .collect()
        }
        Selection::MultiRanges(ranges) => ranges
            .iter()
            .filter_map(|&r| range_origin_rect(app, r, plan, body_rect))
            .collect(),
        Selection::Records(ids) => {
            let set: HashSet<RecordId> = ids.iter().copied().collect();
            union_matching_cells(app, plan, body_rect, |c| {
                has_ancestor_in(&app.document, c.address.record_id, &set)
            })
            .into_iter()
            .collect()
        }
        Selection::AllVisible => union_matching_cells(app, plan, body_rect, |_| true)
            .into_iter()
            .collect(),
        Selection::Columns(cols) => union_matching_cells(app, plan, body_rect, |c| {
            app.document
                .schema
                .find_field(c.address.field_id)
                .is_some_and(|(tid, _)| cols.contains(&(tid, c.address.field_id)))
        })
        .into_iter()
        .collect(),
    }
}

fn paint_dashed_rect(
    painter: &egui::Painter,
    rect: egui::Rect,
    stroke: egui::Stroke,
    dash: f32,
    gap: f32,
) {
    let step = (dash + gap).max(2.0);
    let mut x = rect.left();
    while x < rect.right() {
        let x2 = (x + dash).min(rect.right());
        painter.line_segment(
            [egui::pos2(x, rect.top()), egui::pos2(x2, rect.top())],
            stroke,
        );
        painter.line_segment(
            [egui::pos2(x, rect.bottom()), egui::pos2(x2, rect.bottom())],
            stroke,
        );
        x += step;
    }
    let mut y = rect.top();
    while y < rect.bottom() {
        let y2 = (y + dash).min(rect.bottom());
        painter.line_segment(
            [egui::pos2(rect.left(), y), egui::pos2(rect.left(), y2)],
            stroke,
        );
        painter.line_segment(
            [egui::pos2(rect.right(), y), egui::pos2(rect.right(), y2)],
            stroke,
        );
        y += step;
    }
}
