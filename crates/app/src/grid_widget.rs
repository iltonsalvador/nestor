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
//!
//! Desenha cabeçalhos fixos, faixas, células e barras diretamente via `egui::Painter`
//! sobre o `ViewportPlan` em vez de instanciar milhares de widgets `egui`, garantindo
//! 60 fps com 100k+ registros e controle exato de clipping e foco (`docs/04-grade-layout-e-desempenho.md`).

use crate::formula_ui::FormulaTarget;
use crate::icons::{draw_icon, Icon};
use crate::state::{
    BlockDragState, BlockResizeState, ContextMenuState, ContextTarget, EditMode, EditorApp,
    FocusedHeaderTarget, InlineHeaderKind, RowResizeState,
};
use crate::theme::Palette;
use nestor_core::{
    Alignment, CellAddress, CellOverride, DataOp, FieldId, NumberFormat, Operation, RecordId,
    RecordSubtree, ScalarKind, SchemaOp, TypeId, Value,
};
use nestor_format::{format_value_styled, format_value_with_locale, resolve_format};
use nestor_formulas::canonical_to_display;
use nestor_i18n::{fmt1, fmt2, Locale};
use nestor_layout::{
    collapsed_block_lane_widths, hit_test, hit_test_record_bar, CellBounds, GridTarget, LeafColumn,
    LeafKind, MoveDirection, ViewportPlan, COLLAPSED_BLOCK_MAX_WIDTH, COLLAPSED_BLOCK_MIN_WIDTH,
    MAX_ROW_HEIGHT, MIN_ROW_HEIGHT, RECORD_BAR_WIDTH, ROW_HEIGHT,
};
use nestor_view::{AggKind, CellRange, Selection, SortDirection};

const HEADER_LINE_H: f32 = 26.0;
const GROUP_BAND_ROW_H: f32 = 18.0;
const ROW_MARGIN_W: f32 = 36.0;
const SCROLLBAR_W: f32 = 14.0;
const FOOTER_H: f32 = 28.0;

fn record_has_ancestor_in(
    doc: &nestor_core::Document,
    record_id: RecordId,
    set: &std::collections::HashSet<RecordId>,
) -> bool {
    let mut cur = Some(record_id);
    let mut guard = 0usize;
    while let Some(rid) = cur {
        if set.contains(&rid) {
            return true;
        }
        cur = doc.record(rid).and_then(|r| r.parent.map(|(p, _)| p));
        guard += 1;
        if guard > 64 {
            break;
        }
    }
    false
}

/// Seleção restrita aos elementos visíveis no `ViewportPlan` corrente (`[D01]`).
pub(crate) struct VisibleSelection {
    pub selected_cells: std::collections::HashSet<CellAddress>,
    pub selected_records: std::collections::HashSet<RecordId>,
    pub range_boxes: Vec<(f32, f32, i64, i64)>,
    pub root_col_selected: bool,
}

impl VisibleSelection {
    pub(crate) fn compute(app: &EditorApp, plan: &ViewportPlan) -> Self {
        let mut selected_cells = std::collections::HashSet::new();
        let mut selected_records = std::collections::HashSet::new();
        let mut range_boxes = Vec::new();
        let mut root_col_selected = false;

        match &app.view.selection {
            None => {}
            Some(Selection::Cell(addr)) => {
                selected_cells.insert(*addr);
                selected_records.insert(addr.record_id);
            }
            Some(Selection::Columns(cols)) => {
                root_col_selected = cols
                    .iter()
                    .any(|&(tid, _)| tid == app.document.schema.root_type);
                let vis_col_fields: std::collections::HashSet<FieldId> =
                    visible_leaves_slice(app, plan)
                        .iter()
                        .filter_map(|c| match c.kind {
                            LeafKind::Scalar { field_id, .. }
                                if cols.contains(&(c.owner_type, field_id)) =>
                            {
                                Some(field_id)
                            }
                            _ => None,
                        })
                        .collect();
                for cell in &plan.cells {
                    if vis_col_fields.contains(&cell.address.field_id) {
                        selected_cells.insert(cell.address);
                        selected_records.insert(cell.address.record_id);
                    }
                }
            }
            Some(Selection::Records(rids)) => {
                let sel_roots: std::collections::HashSet<RecordId> = rids.iter().copied().collect();
                selected_records.extend(sel_roots.iter().copied());
                for bar in &plan.record_bars {
                    if record_has_ancestor_in(&app.document, bar.record_id, &sel_roots) {
                        selected_records.insert(bar.record_id);
                    }
                }
                for cell in &plan.cells {
                    if record_has_ancestor_in(&app.document, cell.address.record_id, &sel_roots) {
                        selected_cells.insert(cell.address);
                        selected_records.insert(cell.address.record_id);
                    }
                }
            }
            Some(sel @ (Selection::VisualRange { .. } | Selection::MultiRanges(_))) => {
                for r in sel.all_ranges() {
                    let ab = plan
                        .cells
                        .iter()
                        .find(|c| c.address == r.anchor)
                        .map(|c| CellBounds {
                            x: c.x,
                            width: c.width,
                            y_top: c.y_top,
                            height: c.height,
                        })
                        .or_else(|| {
                            app.layout.cell_bounds(
                                &app.document,
                                &app.view,
                                &app.view_cache,
                                r.anchor,
                            )
                        });
                    let fb = plan
                        .cells
                        .iter()
                        .find(|c| c.address == r.focus)
                        .map(|c| CellBounds {
                            x: c.x,
                            width: c.width,
                            y_top: c.y_top,
                            height: c.height,
                        })
                        .or_else(|| {
                            app.layout.cell_bounds(
                                &app.document,
                                &app.view,
                                &app.view_cache,
                                r.focus,
                            )
                        });
                    if let (Some(a), Some(f)) = (ab, fb) {
                        range_boxes.push(a.range_rect(f));
                    }
                }
                for cell in &plan.cells {
                    if range_boxes.iter().any(|&rect| {
                        CellBounds::rect_intersects(
                            rect,
                            cell.x,
                            cell.width,
                            cell.y_top,
                            cell.height,
                        )
                    }) {
                        selected_cells.insert(cell.address);
                        selected_records.insert(cell.address.record_id);
                    }
                }
            }
        }

        Self {
            selected_cells,
            selected_records,
            range_boxes,
            root_col_selected,
        }
    }
}

pub fn draw_grid(ui: &mut egui::Ui, app: &mut EditorApp, pal: &Palette) {
    let total_rect = ui.available_rect_before_wrap();
    if total_rect.width() < 100.0 || total_rect.height() < 120.0 {
        return;
    }

    let header_line_h = (pal.fonts.body + 14.0).max(HEADER_LINE_H);
    let group_band_h = (app.layout.columns.max_group_depth as f32) * GROUP_BAND_ROW_H;
    let header_total_h = group_band_h + header_line_h * 2.0;
    let footer_h_val = (pal.fonts.body + 16.0).max(FOOTER_H);

    let has_grand_totals = !app.view_cache.grand_totals.is_empty();
    let footer_h = if has_grand_totals { footer_h_val } else { 0.0 };

    let body_w = (total_rect.width() - ROW_MARGIN_W - SCROLLBAR_W).max(40.0);
    let body_h = (total_rect.height() - header_total_h - footer_h - SCROLLBAR_W).max(40.0);
    app.last_viewport_w = body_w;
    app.last_viewport_h = body_h;

    let max_scroll_x = (app.layout.total_width() - body_w).max(0.0);
    let max_scroll_y = ((app.layout.total_height() as f64) - f64::from(body_h)).max(0.0);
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

    // Seleção restrita aos elementos visíveis no `plan` corrente (`[D01]`).
    let vis_sel = VisibleSelection::compute(app, &plan);
    let selected_set = &vis_sel.selected_cells;
    let selected_records = &vis_sel.selected_records;
    let active_rec = app.active_record_id();
    let related_hl = app.related_highlight(selected_set);

    for band in &plan.bands {
        let y_top_screen = body_rect.top() + (band.y_top as f64 - app.scroll_y) as f32;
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
        let root_highlighted = vis_sel.root_col_selected
            || app.is_record_in_active_ancestry(band.root_id)
            || selected_records.contains(&band.root_id)
            || related_hl.contains(&app.document, band.root_id);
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
            let sy_screen = body_rect.top() + (sub_y as f64 - app.scroll_y) as f32;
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
                                    let mut eff = fmt.clone();
                                    if matches!(a.kind, AggKind::Count | AggKind::Distinct) {
                                        eff.number_format = NumberFormat::Integer;
                                        eff.custom_format = None;
                                    }
                                    format!(
                                        "{} {}",
                                        app.agg_kind_short_label(a.kind),
                                        format_value_with_locale(
                                            &a.value,
                                            &eff,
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

    let range_boxes = &vis_sel.range_boxes;
    let mut per_range_rects: Vec<Option<egui::Rect>> = vec![None; range_boxes.len()];
    let is_col_or_rec_sel = matches!(
        app.view.selection,
        Some(Selection::Columns(_) | Selection::Records(_))
    );
    let mut col_rec_bounds: Option<egui::Rect> = None;

    // Células visíveis
    for cell in &plan.cells {
        let sx = body_rect.left() + cell.x - app.scroll_x;
        let sy = body_rect.top() + (cell.y_top as f64 - app.scroll_y) as f32;
        let cell_rect = egui::Rect::from_min_size(
            egui::pos2(sx, sy),
            egui::vec2(cell.width, cell.height as f32),
        );

        let is_en = app.locale == Locale::En;
        let eval_res = app
            .view_cache
            .eval_cell_locale(&app.document, cell.address, is_en);
        let eval_err = eval_res.as_error();
        let eval_val = eval_res.to_core_value_locale(is_en);
        let val = &eval_val;
        let is_calc_col = app
            .document
            .schema
            .find_field(cell.address.field_id)
            .is_some_and(|(_, f)| f.is_calculated());
        let cell_override = app.document.cell_overrides.get(&cell.address);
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
        } else if related_hl.contains(&app.document, cell.address.record_id) {
            let rel_bg = if cell.band_index % 2 == 0 {
                pal.related_row_even
            } else {
                pal.related_row_odd
            };
            body_painter.rect_filled(cell_rect, egui::CornerRadius::ZERO, rel_bg);
        } else if is_calc_col && cell_override.is_none() {
            body_painter.rect_filled(cell_rect, egui::CornerRadius::ZERO, pal.calculated_cell_bg);
        }
        if let Some(active_ref) = app.formula_edit.as_ref().and_then(|s| {
            s.active_refs
                .iter()
                .find(|r| r.field_id == Some(cell.address.field_id))
        }) {
            let col = pal.formula_ref_colors[active_ref.color_index % pal.formula_ref_colors.len()];
            body_painter.rect_filled(
                cell_rect,
                egui::CornerRadius::ZERO,
                col.linear_multiply(0.07),
            );
        }
        if val.is_invalid() || eval_err.is_some() {
            body_painter.rect_filled(cell_rect, egui::CornerRadius::ZERO, pal.invalid_bg);
        } else if app.merge_highlight_cells.contains(&cell.address)
            || app
                .merge_highlight_records
                .contains(&cell.address.record_id)
        {
            body_painter.rect_filled(
                cell_rect,
                egui::CornerRadius::ZERO,
                pal.accent.linear_multiply(0.14),
            );
        }
        if selected_set.contains(&cell.address) {
            body_painter.rect_filled(cell_rect, egui::CornerRadius::ZERO, pal.selection_fill);
            for (idx, &rect) in range_boxes.iter().enumerate() {
                if CellBounds::rect_intersects(rect, cell.x, cell.width, cell.y_top, cell.height) {
                    per_range_rects[idx] = Some(match per_range_rects[idx] {
                        Some(b) => b.union(cell_rect),
                        None => cell_rect,
                    });
                }
            }
            if is_col_or_rec_sel {
                col_rec_bounds = Some(match col_rec_bounds {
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

        // Indicador discreto de erro de fórmula/valor, exceção em célula ou formato
        if eval_err.is_some() || val.is_invalid() {
            let tri = vec![
                cell_rect.left_top(),
                egui::pos2(cell_rect.left() + 6.0, cell_rect.top()),
                egui::pos2(cell_rect.left(), cell_rect.top() + 6.0),
            ];
            body_painter.add(egui::Shape::convex_polygon(
                tri,
                pal.invalid_fg,
                egui::Stroke::NONE,
            ));
        } else if cell_override.is_some() {
            let tri = vec![
                cell_rect.left_top(),
                egui::pos2(cell_rect.left() + 6.0, cell_rect.top()),
                egui::pos2(cell_rect.left(), cell_rect.top() + 6.0),
            ];
            body_painter.add(egui::Shape::convex_polygon(
                tri,
                pal.override_marker,
                egui::Stroke::NONE,
            ));
        }
        if app.document.cell_formats.contains_key(&cell.address) {
            let tri = vec![
                egui::pos2(cell_rect.right() - 5.0, cell_rect.top()),
                cell_rect.right_top(),
                egui::pos2(cell_rect.right(), cell_rect.top() + 5.0),
            ];
            body_painter.add(egui::Shape::convex_polygon(
                tri,
                pal.accent,
                egui::Stroke::NONE,
            ));
        }
        if eval_err.is_some() || cell_override.is_some() {
            if let Some(hpos) = ui.input(|i| i.pointer.hover_pos()) {
                if cell_rect.contains(hpos) && body_rect.contains(hpos) {
                    let tip = if let Some(err) = eval_err {
                        err.description(is_en).to_string()
                    } else {
                        match cell_override {
                            Some(CellOverride::Literal(_)) => {
                                app.t().formulas.override_literal_tooltip.clone()
                            }
                            Some(CellOverride::Formula(_)) => {
                                app.t().formulas.override_formula_tooltip.clone()
                            }
                            None => String::new(),
                        }
                    };
                    if !tip.is_empty() {
                        ui.interact(
                            cell_rect.intersect(body_rect),
                            ui.id().with(("cell_formula_tip", cell.address)),
                            egui::Sense::hover(),
                        )
                        .on_hover_text(tip);
                    }
                }
            }
        }

        // Não desenhar texto estático se esta célula está em edição inline
        let is_editing_this = app
            .edit_session
            .as_ref()
            .is_some_and(|e| e.address == cell.address);
        if !is_editing_this {
            let mut styled = format_value_styled(val, &resolved, app.number_locale());
            if eval_err.is_some() {
                styled.color_override = None;
                styled.is_checkbox = None;
                styled.is_link = false;
            }
            let has_list_opts = app
                .document
                .schema
                .find_field(cell.address.field_id)
                .is_some_and(|(_, f)| !f.list_options.is_empty());
            let list_chip_color = if has_list_opts {
                app.document
                    .schema
                    .find_field(cell.address.field_id)
                    .and_then(|(_, f)| {
                        f.list_options
                            .iter()
                            .find(|opt| opt.value == styled.text)
                            .and_then(|opt| opt.color)
                    })
            } else {
                None
            };
            if let Some(chip_rgba) = list_chip_color {
                let chip_r = cell_rect.shrink2(egui::vec2(4.0, 3.0)).intersect(body_rect);
                if chip_r.height() > 6.0 {
                    body_painter.rect_filled(
                        chip_r,
                        egui::CornerRadius::same(4),
                        EditorApp::to_color32(chip_rgba).linear_multiply(0.35),
                    );
                }
            }
            if let Some(checked) = styled.is_checkbox {
                let box_r = egui::Rect::from_center_size(
                    egui::pos2(
                        cell_rect.center().x,
                        (body_rect.top()
                            + (cell.sticky_text_y as f64 - app.scroll_y) as f32
                            + 12.0)
                            .clamp(cell_rect.top() + 9.0, cell_rect.bottom() - 9.0),
                    ),
                    egui::vec2(15.0, 15.0),
                );
                let ic = if checked {
                    Icon::CheckboxChecked
                } else {
                    Icon::CheckboxUnchecked
                };
                draw_icon(&body_painter, box_r, ic, pal.text_accent);
            } else if !styled.text.is_empty() || styled.accounting_prefix.is_some() {
                let text = styled.text;
                let text_color = if eval_err.is_some() || val.is_invalid() {
                    pal.invalid_fg
                } else if styled.is_link {
                    pal.text_accent
                } else if let Some(ov) = styled.color_override {
                    EditorApp::to_color32(ov)
                } else if let Some(fg) = resolved.foreground {
                    EditorApp::to_color32(fg)
                } else {
                    pal.text_primary
                };
                let font = if resolved.monospace || app.grid_monospace {
                    pal.fonts.mono_font()
                } else {
                    pal.fonts.body_font()
                };
                let text_top_pad = ((ROW_HEIGHT as f32 - pal.fonts.body) * 0.4).max(2.0);
                let sticky_screen_y = body_rect.top()
                    + (cell.sticky_text_y as f64 - app.scroll_y) as f32
                    + text_top_pad;
                let cell_clip =
                    body_painter.with_clip_rect(cell_rect.shrink(2.0).intersect(body_rect));
                if let Some(sym) = styled.accounting_prefix {
                    cell_clip.text(
                        egui::pos2(cell_rect.left() + 6.0, sticky_screen_y),
                        egui::Align2::LEFT_TOP,
                        &sym,
                        font.clone(),
                        text_color,
                    );
                    cell_clip.text(
                        egui::pos2(cell_rect.right() - 6.0, sticky_screen_y),
                        egui::Align2::RIGHT_TOP,
                        &text,
                        font,
                        text_color,
                    );
                } else {
                    let right_pad = if has_list_opts
                        && app.active_target == Some(GridTarget::Cell(cell.address))
                    {
                        18.0
                    } else {
                        6.0
                    };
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
                            egui::pos2(cell_rect.right() - right_pad, sticky_screen_y),
                            egui::Align2::RIGHT_TOP,
                        ),
                    };
                    if resolved.italic || resolved.wrap {
                        let mut job = egui::text::LayoutJob::default();
                        let fmt = egui::TextFormat {
                            font_id: font.clone(),
                            color: text_color,
                            italics: resolved.italic,
                            underline: if styled.is_link {
                                egui::Stroke::new(1.0_f32, text_color)
                            } else {
                                egui::Stroke::NONE
                            },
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
                            Alignment::Right => egui::pos2(
                                cell_rect.right() - right_pad - galley.size().x,
                                sticky_screen_y,
                            ),
                        };
                        cell_clip.galley(draw_pos, galley.clone(), text_color);
                        if resolved.bold {
                            cell_clip.galley(draw_pos + egui::vec2(0.55, 0.0), galley, text_color);
                        }
                    } else {
                        cell_clip.text(pos, align, &text, font.clone(), text_color);
                        if resolved.bold {
                            cell_clip.text(
                                pos + egui::vec2(0.55, 0.0),
                                align,
                                &text,
                                font,
                                text_color,
                            );
                        }
                        if styled.is_link {
                            let y_ul = sticky_screen_y + pal.fonts.body + 1.0;
                            cell_clip.line_segment(
                                [
                                    egui::pos2(cell_rect.left() + 6.0, y_ul),
                                    egui::pos2(cell_rect.right() - right_pad, y_ul),
                                ],
                                egui::Stroke::new(1.0_f32, text_color),
                            );
                        }
                    }
                }
            }
            if has_list_opts && app.active_target == Some(GridTarget::Cell(cell.address)) {
                let drop_r = egui::Rect::from_min_size(
                    egui::pos2(cell_rect.right() - 16.0, cell_rect.center().y - 6.0),
                    egui::vec2(12.0, 12.0),
                );
                draw_icon(&body_painter, drop_r, Icon::ChevronDown, pal.text_muted);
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

    for rb in per_range_rects.into_iter().flatten() {
        body_painter.rect_stroke(
            rb,
            egui::CornerRadius::ZERO,
            egui::Stroke::new(1.6_f32, pal.accent),
            egui::StrokeKind::Inside,
        );
    }
    if let Some(rb) = col_rec_bounds {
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
        let sy = body_rect.top() + (slot.y_top as f64 - app.scroll_y) as f32;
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

    if app.suppress_grid_click_until_release
        && !ui.input(|i| i.pointer.any_down() || i.pointer.any_click())
    {
        app.suppress_grid_click_until_release = false;
    }

    let overlay_open = app.has_open_overlay()
        || app.suppress_grid_click_until_release
        || ui.ctx().memory(|m| m.any_popup_open());
    let grid_layer_id = ui.layer_id();

    // Pista da direita: pílulas de contagem dos blocos recolhidos (rola com as linhas)
    let is_en = app.locale == Locale::En;
    let hpos_opt = ui.input(|i| i.pointer.hover_pos());
    for badge in &plan.collapsed_badges {
        let (label_w, pill_w) = collapsed_block_lane_widths(badge.width);
        let sx = body_rect.left() + badge.x - app.scroll_x;
        let sy = body_rect.top() + (badge.y_top as f64 - app.scroll_y) as f32;
        let pill_cell_rect = egui::Rect::from_min_size(
            egui::pos2(sx + label_w, sy),
            egui::vec2(pill_w, badge.height as f32),
        );
        let is_badge_focused = matches!(
            &app.active_target,
            Some(GridTarget::CollapsedBadge {
                parent_id,
                collection_field,
                ..
            }) if *parent_id == badge.parent_id && *collection_field == badge.collection_field
        );
        body_painter.rect(
            pill_cell_rect,
            egui::CornerRadius::ZERO,
            pal.collapsed_bg,
            egui::Stroke::new(
                if is_badge_focused { 2.0_f32 } else { 1.0_f32 },
                if is_badge_focused {
                    pal.accent
                } else {
                    pal.grid_line
                },
            ),
            egui::StrokeKind::Inside,
        );

        let ideal_cy = sy + (ROW_HEIGHT as f32) * 0.5;
        let pill_cy = ideal_cy
            .max(body_rect.top() + 12.0)
            .min((pill_cell_rect.bottom() - 12.0).max(ideal_cy));
        let pill_text = format_collapsed_pill_count(badge.count, is_en);
        let pill_font = if pill_text.chars().count() >= 4 && pill_w <= 26.0 {
            egui::FontId::proportional((pal.fonts.small - 1.5).max(8.5))
        } else {
            pal.fonts.small_font()
        };
        let pill_draw_w = (pill_w - 4.0).clamp(16.0, 32.0);
        let pill = egui::Rect::from_center_size(
            egui::pos2(pill_cell_rect.center().x, pill_cy),
            egui::vec2(pill_draw_w, 16.0),
        );
        body_painter.rect_filled(
            pill,
            egui::CornerRadius::same(8),
            if is_badge_focused {
                pal.accent_soft
            } else {
                pal.ribbon_border
            },
        );
        body_painter.text(
            pill.center(),
            egui::Align2::CENTER_CENTER,
            &pill_text,
            pill_font,
            pal.text_primary,
        );

        let vis_pill_rect = pill_cell_rect.intersect(body_rect);
        if !overlay_open
            && vis_pill_rect.height() > 2.0
            && hpos_opt.is_some_and(|p| vis_pill_rect.contains(p))
            && hpos_opt.is_some_and(|p| pointer_hits_grid_layer(ui.ctx(), grid_layer_id, p))
        {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            let block_name = app
                .document
                .schema
                .find_field(badge.collection_field)
                .map(|(_, f)| f.name.as_str())
                .unwrap_or(&app.t().grid.fallback_item);
            let tip = fmt2(&app.t().grid.collapsed_pill_tip, block_name, badge.count);
            ui.interact(
                vis_pill_rect,
                ui.id().with((
                    "collapsed_pill_tip",
                    badge.parent_id,
                    badge.collection_field,
                )),
                egui::Sense::hover(),
            )
            .on_hover_text(tip);
        }
    }

    // Pista da esquerda: rótulo vertical fixo na vertical (lido de baixo para cima, acompanha apenas scroll horizontal)
    let collapsed_cols: Vec<(f32, f32, TypeId, String)> = visible_leaves_slice(app, &plan)
        .iter()
        .filter_map(|col| match &col.kind {
            LeafKind::CollapsedBlock {
                child_type, title, ..
            } => Some((col.x, col.width, *child_type, title.clone())),
            _ => None,
        })
        .collect();
    // A pista esquerda é fixa na vertical (`body_rect.top()..bottom()`) para manter o
    // nome do bloco recolhido legível ao rolar centenas de linhas, acompanhando apenas `scroll_x`.
    for (col_x, col_w, child_type, title) in collapsed_cols {
        let (label_w, _) = collapsed_block_lane_widths(col_w);
        let sx = body_rect.left() + col_x - app.scroll_x;
        let label_rect = egui::Rect::from_min_max(
            egui::pos2(sx, body_rect.top()),
            egui::pos2(sx + label_w, body_rect.bottom()),
        );
        let vis_label_rect = label_rect.intersect(body_rect);
        if vis_label_rect.width() <= 0.5 || vis_label_rect.height() <= 0.5 {
            continue;
        }
        // Verifica `pointer_hits_grid_layer` para que tooltips da grade pintada manualmente
        // não disparem através de popovers ou menus abertos em camadas superiores do egui.
        let is_hovered = !overlay_open
            && hpos_opt.is_some_and(|p| vis_label_rect.contains(p))
            && hpos_opt.is_some_and(|p| pointer_hits_grid_layer(ui.ctx(), grid_layer_id, p));
        if is_hovered {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            let breadcrumb = app.document.schema.block_path(child_type).join(" › ");
            let tip = fmt1(&app.t().grid.collapsed_label_tip, breadcrumb);
            ui.interact(
                vis_label_rect,
                ui.id().with(("collapsed_label_tip", child_type)),
                egui::Sense::hover(),
            )
            .on_hover_text(tip);
        }
        body_painter.rect_filled(
            vis_label_rect,
            egui::CornerRadius::ZERO,
            if is_hovered {
                pal.accent_soft
            } else {
                pal.collapsed_bg
            },
        );
        body_painter.line_segment(
            [vis_label_rect.left_top(), vis_label_rect.left_bottom()],
            egui::Stroke::new(1.0_f32, pal.block_sep),
        );
        body_painter.line_segment(
            [vis_label_rect.right_top(), vis_label_rect.right_bottom()],
            egui::Stroke::new(1.0_f32, pal.grid_line),
        );

        let pad_y = 8.0_f32;
        let max_len = (vis_label_rect.height() - pad_y * 2.0).max(0.0);
        if max_len >= 12.0 {
            let text_color = if is_hovered {
                pal.text_accent
            } else {
                pal.text_primary
            };
            let v_font = egui::FontId::proportional(pal.fonts.small.min((label_w - 4.0).max(8.0)));
            let galley = truncate_text_to_width(ui, &title, &v_font, text_color, max_len);
            let gw = galley.size().x;
            let gh = galley.size().y;
            let pos = egui::pos2(
                label_rect.center().x - gh * 0.5,
                vis_label_rect.top() + pad_y + gw,
            );
            let mut shape = egui::epaint::TextShape::new(pos, galley, text_color);
            shape.angle = -std::f32::consts::FRAC_PI_2;
            body_painter
                .with_clip_rect(vis_label_rect)
                .add(egui::Shape::Text(shape));
        }
    }

    // Barras do registro (alça lateral de cada bloco filho expandido; sem números)
    for bar in &plan.record_bars {
        let bx = body_rect.left() + bar.x - app.scroll_x;
        let by = body_rect.top() + (bar.y_top as f64 - app.scroll_y) as f32;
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
        } else if related_hl.contains(&app.document, bar.record_id) {
            body_painter.rect(
                bar_rect,
                egui::CornerRadius::ZERO,
                pal.record_bar_related_bg,
                egui::Stroke::new(1.0_f32, pal.grid_line),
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
                .map(|b| body_rect.top() + ((b.y_top + b.body_height) as f64 - app.scroll_y) as f32)
        } else {
            plan.record_bars
                .iter()
                .find(|b| b.record_id == rs.record_id)
                .map(|b| body_rect.top() + ((b.y_top + b.height) as f64 - app.scroll_y) as f32)
        };
        if let Some(gy) = guide_y_opt {
            draw_dashed_hline(
                painter,
                rs.guide_x_start.max(margin_rect.left()),
                rs.guide_x_end.min(body_rect.right()),
                gy,
                pal.accent,
            );
            let badge_x = (rs.guide_x_start + 18.0).min(body_rect.right() - 122.0);
            let badge_y = (gy - 9.0).clamp(body_rect.top() + 2.0, body_rect.bottom() - 20.0);
            let badge_rect =
                egui::Rect::from_min_size(egui::pos2(badge_x, badge_y), egui::vec2(114.0, 18.0));
            painter.rect_filled(badge_rect, egui::CornerRadius::same(3), pal.tooltip_dark_bg);
            draw_icon(
                painter,
                egui::Rect::from_center_size(
                    egui::pos2(badge_rect.left() + 10.0, badge_rect.center().y),
                    egui::vec2(11.0, 11.0),
                ),
                Icon::ResizeVertical,
                egui::Color32::WHITE,
            );
            painter.text(
                egui::pos2(badge_rect.left() + 19.0, badge_rect.center().y),
                egui::Align2::LEFT_CENTER,
                fmt1(&app.t().grid.height_badge, rs.current_height),
                pal.fonts.small_font(),
                egui::Color32::WHITE,
            );
        }
    }

    // Guia visual de redimensionamento de coluna ou bloco
    if let Some((rfid, _, _)) = app.resizing_col {
        if let Some(leaf) = app
            .layout
            .columns
            .leaves
            .iter()
            .find(|c| c.field_id() == Some(rfid))
        {
            let gx = (body_rect.left() + leaf.x + leaf.width - app.scroll_x)
                .clamp(body_rect.left(), body_rect.right());
            draw_dashed_vline(
                painter,
                gx,
                header_rect.top(),
                body_rect.bottom(),
                pal.accent,
            );
            let badge_x = (gx + 6.0).min(body_rect.right() - 126.0);
            let badge_y = header_rect.bottom() + 6.0;
            let badge_rect =
                egui::Rect::from_min_size(egui::pos2(badge_x, badge_y), egui::vec2(118.0, 18.0));
            painter.rect_filled(badge_rect, egui::CornerRadius::same(3), pal.tooltip_dark_bg);
            draw_icon(
                painter,
                egui::Rect::from_center_size(
                    egui::pos2(badge_rect.left() + 10.0, badge_rect.center().y),
                    egui::vec2(11.0, 11.0),
                ),
                Icon::ResizeHorizontal,
                egui::Color32::WHITE,
            );
            painter.text(
                egui::pos2(badge_rect.left() + 19.0, badge_rect.center().y),
                egui::Align2::LEFT_CENTER,
                fmt1(&app.t().grid.width_badge, leaf.width.round() as i64),
                pal.fonts.small_font(),
                egui::Color32::WHITE,
            );
        }
    } else if let Some(br) = &app.resizing_block {
        if let Some(&bidx) = app.layout.columns.block_by_type.get(&br.type_id) {
            let block = &app.layout.columns.blocks[bidx];
            let gx = (body_rect.left() + block.x + block.width - app.scroll_x)
                .clamp(body_rect.left(), body_rect.right());
            draw_dashed_vline(
                painter,
                gx,
                header_rect.top(),
                body_rect.bottom(),
                pal.accent,
            );
            let badge_x = (gx + 6.0).min(body_rect.right() - 126.0);
            let badge_y = header_rect.bottom() + 6.0;
            let badge_rect =
                egui::Rect::from_min_size(egui::pos2(badge_x, badge_y), egui::vec2(118.0, 18.0));
            painter.rect_filled(badge_rect, egui::CornerRadius::same(3), pal.tooltip_dark_bg);
            draw_icon(
                painter,
                egui::Rect::from_center_size(
                    egui::pos2(badge_rect.left() + 10.0, badge_rect.center().y),
                    egui::vec2(11.0, 11.0),
                ),
                Icon::ResizeHorizontal,
                egui::Color32::WHITE,
            );
            painter.text(
                egui::pos2(badge_rect.left() + 19.0, badge_rect.center().y),
                egui::Align2::LEFT_CENTER,
                fmt1(&app.t().grid.width_badge, block.width.round() as i64),
                pal.fonts.small_font(),
                egui::Color32::WHITE,
            );
        }
    } else if let Some((_, _, guide_x)) = app.resizing_collapsed_width {
        let gx = guide_x.clamp(body_rect.left(), body_rect.right());
        draw_dashed_vline(
            painter,
            gx,
            header_rect.top(),
            body_rect.bottom(),
            pal.accent,
        );
        let badge_x = (gx + 6.0).min(body_rect.right() - 126.0);
        let badge_y = header_rect.bottom() + 6.0;
        let badge_rect =
            egui::Rect::from_min_size(egui::pos2(badge_x, badge_y), egui::vec2(118.0, 18.0));
        painter.rect_filled(badge_rect, egui::CornerRadius::same(3), pal.tooltip_dark_bg);
        draw_icon(
            painter,
            egui::Rect::from_center_size(
                egui::pos2(badge_rect.left() + 10.0, badge_rect.center().y),
                egui::vec2(11.0, 11.0),
            ),
            Icon::ResizeHorizontal,
            egui::Color32::WHITE,
        );
        painter.text(
            egui::pos2(badge_rect.left() + 19.0, badge_rect.center().y),
            egui::Align2::LEFT_CENTER,
            fmt1(
                &app.t().grid.width_badge,
                app.collapsed_block_width.round() as i64,
            ),
            pal.fonts.small_font(),
            egui::Color32::WHITE,
        );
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
        &vis_sel,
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

    draw_cell_list_dropdown(ui.ctx(), app, pal);
    draw_undo_toast(ui.ctx(), app, pal, body_rect);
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
    vis_sel: &VisibleSelection,
    overlay_open: bool,
    grid_layer_id: egui::LayerId,
) -> Option<(FieldId, bool)> {
    app.col_header_rects.clear();
    let header_total_h = header_rect.height();
    let group_band_h = (header_total_h - header_line_h * 2.0).max(0.0);
    let block_y = header_rect.top() + group_band_h;
    let col_y = block_y + header_line_h;
    let mut pending_toggle_collapse: Option<(FieldId, bool)> = None;
    let painter = ui.painter().clone();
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

    let cols_header_rect = egui::Rect::from_min_max(
        egui::pos2(body_rect.left(), header_rect.top()),
        header_rect.max,
    );
    let cols_header_clip = painter.with_clip_rect(cols_header_rect);
    let scrollbar_dragged = ui.ctx().is_being_dragged(egui::Id::new("h_scroll"))
        || ui.ctx().is_being_dragged(egui::Id::new("v_scroll"));
    if scrollbar_dragged {
        app.dragging_block = None;
        app.dragging_col = None;
    }

    // Faixa 0 (opcional): Colchetes e níveis de agrupamento de colunas (R64–R67)
    if group_band_h > 1.0 {
        let band_rect = egui::Rect::from_min_max(
            egui::pos2(body_rect.left(), header_rect.top()),
            egui::pos2(header_rect.right(), block_y),
        );
        draw_column_group_band(
            ui,
            app,
            pal,
            band_rect,
            body_rect,
            overlay_open,
            grid_layer_id,
        );
    }

    // Linha 1: Blocos
    let blocks = app.layout.columns.blocks.clone();
    let mut pending_inline_block_edit_rect: Option<egui::Rect> = None;
    let mut pending_col_insert: Option<(TypeId, usize)> = None;
    let mut block_drop_target: Option<(TypeId, FieldId, FieldId, bool, f32)> = None;

    for block in &blocks {
        let bx = body_rect.left() + block.x - app.scroll_x;
        let h = if block.collapsed {
            header_line_h * 2.0
        } else {
            header_line_h
        };
        let b_rect = egui::Rect::from_min_size(egui::pos2(bx, block_y), egui::vec2(block.width, h));
        if b_rect.right() < body_rect.left() || b_rect.left() > header_rect.right() {
            continue;
        }
        let is_block_focused =
            app.focused_header == Some(FocusedHeaderTarget::Block(block.type_id));
        let (bg, fg) = if block.collapsed {
            (pal.collapsed_bg, pal.text_muted)
        } else {
            pal.block_header_colors(block.depth)
        };
        cols_header_clip.rect(
            b_rect,
            egui::CornerRadius::ZERO,
            bg,
            egui::Stroke::new(
                if is_block_focused { 1.8_f32 } else { 1.0_f32 },
                if is_block_focused {
                    pal.accent
                } else {
                    pal.block_sep
                },
            ),
            egui::StrokeKind::Inside,
        );

        let arrow_icon = if block.collapsed {
            Icon::ChevronRight
        } else {
            Icon::ChevronDown
        };
        let title_clip = cols_header_clip.with_clip_rect(b_rect.shrink2(egui::vec2(4.0, 2.0)));
        let mut grip_rect_opt = None;
        let chev_rect = if block.collapsed {
            egui::Rect::from_center_size(b_rect.center(), egui::vec2(20.0, 20.0))
        } else {
            let has_grip = block.parent_type.is_some() && block.width > 110.0;
            if has_grip {
                let g_rect = egui::Rect::from_min_size(
                    egui::pos2(b_rect.left() + 2.0, b_rect.top()),
                    egui::vec2(14.0, header_line_h),
                );
                grip_rect_opt = Some(g_rect);
                draw_icon(
                    &title_clip,
                    egui::Rect::from_center_size(g_rect.center(), egui::vec2(10.0, 14.0)),
                    Icon::GripDots,
                    fg,
                );
            }
            let cx_off = if has_grip { 22.0 } else { 12.0 };
            egui::Rect::from_min_size(
                egui::pos2(b_rect.left() + cx_off - 8.0, b_rect.top()),
                egui::vec2(20.0, header_line_h),
            )
        };

        let block_resize_rect = if block.collapsed {
            Some(egui::Rect::from_min_size(
                egui::pos2(b_rect.right() - 4.0, b_rect.top()),
                egui::vec2(8.0, h),
            ))
        } else {
            Some(egui::Rect::from_min_size(
                egui::pos2(b_rect.right() - 4.0, b_rect.top()),
                egui::vec2(8.0, header_line_h),
            ))
        };

        if block.collapsed {
            let chev_hovered = !overlay_open
                && app.dragging_block.is_none()
                && app.resizing_collapsed_width.is_none()
                && ui.input(|i| i.pointer.hover_pos()).is_some_and(|p| {
                    b_rect.contains(p)
                        && !block_resize_rect.is_some_and(|r| r.contains(p))
                        && pointer_hits_grid_layer(ui.ctx(), grid_layer_id, p)
                });
            draw_icon(
                &title_clip,
                egui::Rect::from_center_size(chev_rect.center(), egui::vec2(11.0, 11.0)),
                arrow_icon,
                if chev_hovered { pal.text_accent } else { fg },
            );
        } else {
            draw_icon(
                &title_clip,
                egui::Rect::from_center_size(chev_rect.center(), egui::vec2(11.0, 11.0)),
                arrow_icon,
                fg,
            );
            let editing_block_here = matches!(
                &app.header_rename,
                Some(hr) if matches!(hr.kind, InlineHeaderKind::Block { type_id, .. } if type_id == block.type_id)
            );
            let title_x = chev_rect.right() + 2.0;
            if editing_block_here {
                pending_inline_block_edit_rect = Some(egui::Rect::from_min_max(
                    egui::pos2(title_x, b_rect.top() + 2.0),
                    egui::pos2(
                        (b_rect.right() - 46.0).max(title_x + 80.0),
                        b_rect.bottom() - 2.0,
                    ),
                ));
            } else {
                let text_clip = cols_header_clip.with_clip_rect(egui::Rect::from_min_max(
                    egui::pos2(title_x, b_rect.top()),
                    egui::pos2((b_rect.right() - 44.0).max(title_x + 20.0), b_rect.bottom()),
                ));
                text_clip.text(
                    egui::pos2(title_x, b_rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    &block.title,
                    pal.fonts.body_font(),
                    fg,
                );
            }
        }

        // Canto superior da barra do registro na linha 2 do cabeçalho (seleciona tudo no bloco)
        if block.has_record_bar {
            let corner_bar_rect = egui::Rect::from_min_size(
                egui::pos2(bx, col_y),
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
                egui::pos2(
                    b_rect.right() - 42.0,
                    b_rect.top() + (header_line_h - 18.0) * 0.5,
                ),
                egui::vec2(17.0, 18.0),
            );
            let menu_rect = egui::Rect::from_min_size(
                egui::pos2(
                    b_rect.right() - 22.0,
                    b_rect.top() + (header_line_h - 18.0) * 0.5,
                ),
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
            draw_icon(
                &cols_header_clip,
                egui::Rect::from_center_size(plus_rect.center(), egui::vec2(11.0, 11.0)),
                Icon::Plus,
                fg,
            );
            cols_header_clip.rect(
                menu_rect,
                egui::CornerRadius::same(3),
                pal.band_even,
                egui::Stroke::new(1.0_f32, pal.ribbon_border),
                egui::StrokeKind::Inside,
            );
            draw_icon(
                &cols_header_clip,
                egui::Rect::from_center_size(menu_rect.center(), egui::vec2(12.0, 12.0)),
                Icon::MoreDots,
                fg,
            );
        }

        // Tooltips dedicados no chevron e alça de arraste (R52 / R57)
        if !overlay_open && app.dragging_block.is_none() {
            if let Some(hpos) = ui.input(|i| i.pointer.hover_pos()) {
                if pointer_hits_grid_layer(ui.ctx(), grid_layer_id, hpos) {
                    if let Some(br_rect) = block_resize_rect.filter(|r| r.contains(hpos)) {
                        let _ = br_rect;
                        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                    } else if block.collapsed && b_rect.contains(hpos) {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        let breadcrumb = app.document.schema.block_path(block.type_id).join(" › ");
                        ui.interact(
                            b_rect,
                            ui.id().with(("blk_collapsed_hdr_tip", block.type_id)),
                            egui::Sense::hover(),
                        )
                        .on_hover_text(fmt1(&app.t().grid.collapsed_label_tip, breadcrumb));
                    } else if chev_rect.contains(hpos) {
                        ui.interact(
                            chev_rect,
                            ui.id().with(("blk_chev_tip", block.type_id)),
                            egui::Sense::hover(),
                        )
                        .on_hover_text(&app.t().grid.collapse_block_tip);
                    } else if grip_rect_opt.is_some_and(|r| r.contains(hpos)) {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
                        ui.interact(
                            grip_rect_opt.unwrap(),
                            ui.id().with(("blk_grip_tip", block.type_id)),
                            egui::Sense::hover(),
                        )
                        .on_hover_text(&app.t().grid.drag_block_tip);
                    }
                }
            }
        }

        // Arrastar bloco irmão ou redimensionar bloco / largura recolhida (R57–R61)
        if !overlay_open && !scrollbar_dragged && ui.input(|i| i.pointer.primary_pressed()) {
            if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
                if cols_header_rect.contains(pos)
                    && pointer_hits_grid_layer(ui.ctx(), grid_layer_id, pos)
                {
                    if let Some(br_rect) = block_resize_rect.filter(|r| r.contains(pos)) {
                        let _ = br_rect;
                        if block.collapsed {
                            app.resizing_collapsed_width =
                                Some((pos.x, app.collapsed_block_width, b_rect.right()));
                        } else {
                            let init_widths: Vec<(FieldId, f32)> = app
                                .layout
                                .columns
                                .leaves
                                .iter()
                                .filter_map(|c| match c.kind {
                                    LeafKind::Scalar { field_id, .. }
                                        if c.owner_type == block.type_id =>
                                    {
                                        Some((field_id, c.width))
                                    }
                                    _ => None,
                                })
                                .collect();
                            let sum_w: f32 = init_widths.iter().map(|(_, w)| *w).sum();
                            if !init_widths.is_empty() && sum_w > 0.0 {
                                app.resizing_block = Some(BlockResizeState {
                                    type_id: block.type_id,
                                    start_mouse_x: pos.x,
                                    initial_widths: init_widths,
                                    initial_total_w: sum_w,
                                    guide_x: b_rect.right(),
                                });
                            }
                        }
                    } else if !block.collapsed
                        && b_rect.contains(pos)
                        && !chev_rect.contains(pos)
                        && !plus_rect_opt.is_some_and(|r| r.contains(pos))
                        && !menu_rect_opt.is_some_and(|r| r.contains(pos))
                    {
                        if let (Some(parent_type), Some(coll_fid)) =
                            (block.parent_type, block.collection_field)
                        {
                            app.dragging_block = Some(BlockDragState {
                                parent_type,
                                collection_field: coll_fid,
                                title: block.title.clone(),
                                start_x: pos.x,
                                current_x: pos.x,
                                active: grip_rect_opt.is_some_and(|r| r.contains(pos)),
                            });
                        }
                    }
                }
            }
        }

        // Alvo durante arrasto de bloco irmão
        if let Some(drag) = &app.dragging_block {
            if drag.active {
                if let Some(hpos) = ui.input(|i| i.pointer.hover_pos()) {
                    if drag.parent_type == block.parent_type.unwrap_or(block.type_id)
                        && block.parent_type.is_some()
                        && block.collection_field.is_some()
                    {
                        let subtree_right = body_rect.left() + block.subtree_end_x - app.scroll_x;
                        let span_rect = egui::Rect::from_min_max(
                            egui::pos2(b_rect.left(), block_y),
                            egui::pos2(subtree_right, block_y + header_line_h),
                        );
                        if span_rect.contains(egui::pos2(hpos.x, b_rect.center().y)) {
                            let after = hpos.x >= b_rect.center().x;
                            let drop_x = if after { subtree_right } else { b_rect.left() };
                            if let Some(target_cfid) = block.collection_field {
                                block_drop_target = Some((
                                    drag.parent_type,
                                    drag.collection_field,
                                    target_cfid,
                                    after,
                                    drop_x,
                                ));
                            }
                        }
                    }
                }
            }
        }

        // Cliques no cabeçalho do bloco (R46/R47/R52/R53)
        if !overlay_open
            && app.resizing_block.is_none()
            && app.resizing_collapsed_width.is_none()
            && !app.dragging_block.as_ref().is_some_and(|d| d.active)
        {
            if ui.input(|i| {
                i.pointer
                    .button_double_clicked(egui::PointerButton::Primary)
            }) {
                if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
                    if b_rect.contains(pos)
                        && !chev_rect.contains(pos)
                        && !plus_rect_opt.is_some_and(|r| r.contains(pos))
                        && !menu_rect_opt.is_some_and(|r| r.contains(pos))
                        && !block_resize_rect.is_some_and(|r| r.contains(pos))
                        && pointer_hits_grid_layer(ui.ctx(), grid_layer_id, pos)
                    {
                        app.start_rename_block_inline(block.type_id);
                    }
                }
            } else if ui.input(|i| i.pointer.primary_clicked()) {
                if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
                    if pointer_hits_grid_layer(ui.ctx(), grid_layer_id, pos)
                        && !block_resize_rect.is_some_and(|r| r.contains(pos))
                    {
                        if block.collapsed && b_rect.contains(pos) {
                            if let Some(cfid) = block.collection_field {
                                pending_toggle_collapse = Some((cfid, false));
                            }
                        } else if chev_rect.contains(pos) {
                            if let Some(cfid) = block.collection_field {
                                pending_toggle_collapse = Some((cfid, !block.collapsed));
                            }
                        } else if plus_rect_opt.is_some_and(|r| r.contains(pos)) {
                            // R46: `+` do cabeçalho do bloco adiciona registro raiz ou filho
                            if block.type_id == app.document.schema.root_type {
                                app.insert_root_record();
                            } else if let (Some(parent_tid), Some(cfid)) =
                                (block.parent_type, block.collection_field)
                            {
                                let parent_rec = app
                                    .find_ancestor_record_of_type(parent_tid)
                                    .or_else(|| app.view_cache.visible_roots.first().copied());
                                if let Some(pid) = parent_rec {
                                    app.insert_child_record(pid, cfid, block.type_id);
                                }
                            }
                        } else if let Some(menu_rect) = menu_rect_opt.filter(|r| r.contains(pos)) {
                            app.context_menu = Some(ContextMenuState {
                                target: ContextTarget::HeaderBlock {
                                    type_id: block.type_id,
                                    collection_field: block.collection_field,
                                },
                                pos: egui::pos2(menu_rect.left(), menu_rect.bottom()),
                                just_opened: true,
                                nav: crate::menu::MenuNavState::default(),
                            });
                        } else if b_rect.contains(pos) {
                            // R52: clique no título apenas foca/seleciona o bloco, NÃO recolhe
                            app.focused_header = Some(FocusedHeaderTarget::Block(block.type_id));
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
                        nav: crate::menu::MenuNavState::default(),
                    });
                }
            }
        }

        // Botão `+` ao fim da linha de rótulos de coluna do bloco (R44)
        if !block.collapsed {
            let end_col_plus = egui::Rect::from_center_size(
                egui::pos2(b_rect.right() - 10.0, col_y + header_line_h * 0.5),
                egui::vec2(14.0, 14.0),
            );
            let show_end_plus = b_rect.width() > 64.0;
            if show_end_plus && end_col_plus.right() <= header_rect.right() + 4.0 {
                let hovered = !overlay_open
                    && ui
                        .input(|i| i.pointer.hover_pos())
                        .is_some_and(|p| end_col_plus.expand(3.0).contains(p));
                cols_header_clip.rect(
                    end_col_plus,
                    egui::CornerRadius::same(7),
                    if hovered { pal.accent } else { pal.band_even },
                    egui::Stroke::new(1.0_f32, pal.accent),
                    egui::StrokeKind::Inside,
                );
                draw_icon(
                    &cols_header_clip,
                    end_col_plus.shrink(3.0),
                    Icon::Plus,
                    if hovered {
                        egui::Color32::WHITE
                    } else {
                        pal.text_accent
                    },
                );
                if hovered {
                    ui.interact(
                        end_col_plus,
                        ui.id().with(("add_col_end_tip", block.type_id)),
                        egui::Sense::hover(),
                    )
                    .on_hover_text(&app.t().grid.insert_col_here_tip);
                }
                if !overlay_open && ui.input(|i| i.pointer.primary_clicked()) {
                    if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
                        if end_col_plus.expand(3.0).contains(pos)
                            && pointer_hits_grid_layer(ui.ctx(), grid_layer_id, pos)
                        {
                            let end_idx = app
                                .document
                                .schema
                                .type_def(block.type_id)
                                .map(|td| td.fields.len())
                                .unwrap_or(0);
                            pending_col_insert = Some((block.type_id, end_idx));
                        }
                    }
                }
            }
        }
    }

    // Marcador fantasma `+ Nova coleção` ao fim dos blocos (R46)
    {
        let ghost_x = body_rect.left() + app.layout.columns.total_width - app.scroll_x + 6.0;
        if ghost_x < header_rect.right() - 24.0 && ghost_x + 128.0 > body_rect.left() {
            let ghost_rect = egui::Rect::from_min_size(
                egui::pos2(ghost_x, block_y + 2.0),
                egui::vec2(124.0, header_line_h - 4.0),
            );
            let hovered = !overlay_open
                && ui
                    .input(|i| i.pointer.hover_pos())
                    .is_some_and(|p| ghost_rect.contains(p));
            cols_header_clip.rect(
                ghost_rect,
                egui::CornerRadius::same(4),
                if hovered {
                    pal.accent_soft
                } else {
                    pal.band_even
                },
                egui::Stroke::new(
                    1.0_f32,
                    if hovered {
                        pal.accent
                    } else {
                        pal.ribbon_border
                    },
                ),
                egui::StrokeKind::Inside,
            );
            cols_header_clip.text(
                ghost_rect.center(),
                egui::Align2::CENTER_CENTER,
                &app.t().grid.new_collection_ghost,
                pal.fonts.small_font(),
                if hovered {
                    pal.text_accent
                } else {
                    pal.text_muted
                },
            );
            if !overlay_open && ui.input(|i| i.pointer.primary_clicked()) {
                if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
                    if ghost_rect.contains(pos)
                        && pointer_hits_grid_layer(ui.ctx(), grid_layer_id, pos)
                    {
                        let target_parent = match app.focused_header {
                            Some(FocusedHeaderTarget::Block(tid)) => tid,
                            _ => app.document.schema.root_type,
                        };
                        app.start_insert_collection_inline(target_parent);
                    }
                }
            }
        }
    }

    // Feedback visual ativo do arraste de bloco irmão (R58)
    if let Some(mut drag) = app.dragging_block.take() {
        if ui.input(|i| i.pointer.primary_down()) {
            if let Some(hpos) = ui.input(|i| i.pointer.hover_pos()) {
                drag.current_x = hpos.x;
                if (hpos.x - drag.start_x).abs() >= 8.0 {
                    drag.active = true;
                }
                if drag.active {
                    // Auto-scroll horizontal próximo às bordas da janela
                    if hpos.x < body_rect.left() + 34.0 {
                        app.scroll_x = (app.scroll_x - 10.0).max(0.0);
                    } else if hpos.x > header_rect.right() - 34.0 {
                        let max_sx = (app.layout.total_width() - body_rect.width()).max(0.0);
                        app.scroll_x = (app.scroll_x + 10.0).min(max_sx);
                    }

                    // Miniatura translúcida seguindo o cursor
                    let ghost_r = egui::Rect::from_center_size(
                        egui::pos2(hpos.x, block_y + header_line_h * 0.5),
                        egui::vec2(120.0, header_line_h - 4.0),
                    );
                    painter.rect(
                        ghost_r,
                        egui::CornerRadius::same(4),
                        egui::Color32::from_rgba_unmultiplied(
                            pal.accent.r(),
                            pal.accent.g(),
                            pal.accent.b(),
                            180,
                        ),
                        egui::Stroke::new(1.5_f32, pal.title_bar_bg),
                        egui::StrokeKind::Inside,
                    );
                    painter.text(
                        ghost_r.center(),
                        egui::Align2::CENTER_CENTER,
                        &drag.title,
                        pal.fonts.small_font(),
                        egui::Color32::WHITE,
                    );

                    if let Some((_, _, _, _, drop_x)) = block_drop_target {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                        painter.line_segment(
                            [
                                egui::pos2(drop_x, block_y),
                                egui::pos2(drop_x, body_rect.bottom()),
                            ],
                            egui::Stroke::new(2.5_f32, pal.accent),
                        );
                    } else {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::NotAllowed);
                        egui::Area::new(egui::Id::new("block_drag_invalid_hint"))
                            .order(egui::Order::Tooltip)
                            .fixed_pos(egui::pos2(hpos.x + 12.0, hpos.y + 16.0))
                            .show(ui.ctx(), |ui| {
                                egui::Frame::popup(ui.style()).show(ui, |ui| {
                                    ui.label(
                                        egui::RichText::new(&app.t().grid.drag_block_invalid_tip)
                                            .size(pal.fonts.small),
                                    );
                                });
                            });
                    }
                }
            }
            app.dragging_block = Some(drag);
        } else if drag.active {
            if let Some((parent_tid, moved_fid, target_fid, after, _)) = block_drop_target {
                app.reorder_block_sibling_to(parent_tid, moved_fid, target_fid, after);
            }
        }
    }

    // Linha 2: Colunas folha visíveis
    let leaves = visible_leaves_slice(app, plan).to_vec();
    let mut pending_inline_col_edit_rect: Option<egui::Rect> = None;

    for col in &leaves {
        let cx = body_rect.left() + col.x - app.scroll_x;
        let c_rect =
            egui::Rect::from_min_size(egui::pos2(cx, col_y), egui::vec2(col.width, header_line_h));

        match &col.kind {
            LeafKind::CollapsedBlock { .. } => {}
            LeafKind::CollapsedGroupMarker {
                group_id,
                hidden_fields,
                has_active_filter,
                ..
            } => {
                // R65 / R69: marcador visível entre colunas vizinhas para grupo recolhido
                cols_header_clip.rect(
                    c_rect,
                    egui::CornerRadius::ZERO,
                    pal.collapsed_bg,
                    egui::Stroke::new(1.0_f32, pal.grid_line),
                    egui::StrokeKind::Inside,
                );
                let mx = c_rect.center().x;
                cols_header_clip.line_segment(
                    [
                        egui::pos2(mx - 2.0, c_rect.top() + 3.0),
                        egui::pos2(mx - 2.0, c_rect.bottom() - 3.0),
                    ],
                    egui::Stroke::new(1.2_f32, pal.text_muted),
                );
                cols_header_clip.line_segment(
                    [
                        egui::pos2(mx + 2.0, c_rect.top() + 3.0),
                        egui::pos2(mx + 2.0, c_rect.bottom() - 3.0),
                    ],
                    egui::Stroke::new(1.2_f32, pal.text_muted),
                );
                if *has_active_filter {
                    cols_header_clip.circle_filled(
                        egui::pos2(c_rect.center().x, c_rect.top() + 5.0),
                        3.0,
                        pal.accent,
                    );
                }
                if !overlay_open {
                    let resp = ui
                        .interact(
                            c_rect,
                            ui.id().with(("collapsed_grp_hdr", *group_id)),
                            egui::Sense::click(),
                        )
                        .on_hover_text(fmt1(
                            &app.t().grid.group_hidden_marker_tip,
                            hidden_fields.len(),
                        ));
                    if resp.clicked() {
                        app.view.toggle_column_group(*group_id);
                        app.view_dirty = true;
                        app.rebuild_view_and_layout();
                    }
                }
            }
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
                            pending_col_insert = Some((*type_id, 0));
                        }
                    }
                }
            }
            LeafKind::Scalar {
                field_id,
                field_name,
                ..
            } => {
                app.col_header_rects.insert(*field_id, c_rect);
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
                    Some(Selection::Columns(cols))
                        if cols.contains(&(col.owner_type, *field_id))
                );
                let has_cell_selected_in_col = vis_sel
                    .selected_cells
                    .iter()
                    .any(|a| a.field_id == *field_id)
                    || vis_sel.range_boxes.iter().any(|&(min_x, max_x, ..)| {
                        (col.x + col.width) > min_x + 0.5 && col.x < max_x - 0.5
                    });
                let is_col_focused = app.focused_header
                    == Some(FocusedHeaderTarget::Column(col.owner_type, *field_id));
                let col_formula_canon = app
                    .document
                    .schema
                    .find_field(*field_id)
                    .and_then(|(_, f)| f.formula.clone());
                let active_ref_color = app
                    .formula_edit
                    .as_ref()
                    .and_then(|s| s.active_refs.iter().find(|r| r.field_id == Some(*field_id)))
                    .map(|r| pal.formula_ref_colors[r.color_index % pal.formula_ref_colors.len()]);

                cols_header_clip.rect(
                    c_rect,
                    egui::CornerRadius::ZERO,
                    if let Some(rc) = active_ref_color {
                        rc.linear_multiply(0.16)
                    } else if is_col_selected || has_cell_selected_in_col {
                        pal.record_bar_selected_bg
                    } else if has_filter || sort_dir.is_some() {
                        pal.accent_soft
                    } else {
                        pal.header_bg
                    },
                    egui::Stroke::new(
                        if active_ref_color.is_some() || is_col_focused {
                            1.8_f32
                        } else {
                            1.0_f32
                        },
                        if let Some(rc) = active_ref_color {
                            rc
                        } else if is_col_focused {
                            pal.accent
                        } else {
                            pal.grid_line
                        },
                    ),
                    egui::StrokeKind::Inside,
                );
                if is_col_selected || has_cell_selected_in_col {
                    cols_header_clip.line_segment(
                        [
                            egui::pos2(c_rect.left(), c_rect.bottom() - 1.0),
                            egui::pos2(c_rect.right(), c_rect.bottom() - 1.0),
                        ],
                        egui::Stroke::new(2.0_f32, pal.accent),
                    );
                }

                // Rename / criação inline no cabeçalho (R44 / R45)
                let editing_this_col = matches!(
                    &app.header_rename,
                    Some(hr) if matches!(hr.kind, InlineHeaderKind::Column { field_id: fid, .. } if fid == *field_id)
                );
                if editing_this_col {
                    pending_inline_col_edit_rect = Some(c_rect);
                } else {
                    let mut text_left = c_rect.left() + 6.0;
                    if col_formula_canon.is_some() {
                        let fx_ic_rect = egui::Rect::from_center_size(
                            egui::pos2(c_rect.left() + 12.0, c_rect.center().y),
                            egui::vec2(12.0, 12.0),
                        );
                        draw_icon(&cols_header_clip, fx_ic_rect, Icon::Fx, pal.accent);
                        text_left += 15.0;
                    }
                    let text_clip = cols_header_clip.with_clip_rect(egui::Rect::from_min_max(
                        c_rect.min,
                        egui::pos2(c_rect.right() - 34.0, c_rect.bottom()),
                    ));
                    text_clip.text(
                        egui::pos2(text_left, c_rect.center().y),
                        egui::Align2::LEFT_CENTER,
                        field_name,
                        pal.fonts.body_font(),
                        if has_filter || sort_dir.is_some() {
                            pal.text_accent
                        } else {
                            pal.text_primary
                        },
                    );
                    if let Some(canon) = &col_formula_canon {
                        if let Some(hpos) = ui.input(|i| i.pointer.hover_pos()) {
                            if c_rect.contains(hpos) {
                                let disp = canonical_to_display(
                                    canon,
                                    col.owner_type,
                                    &app.document.schema,
                                    app.formula_locale(),
                                );
                                ui.interact(
                                    c_rect,
                                    ui.id().with(("hdr_fx_tip", *field_id)),
                                    egui::Sense::hover(),
                                )
                                .on_hover_text(fmt1(
                                    &app.t().formulas.header_formula_tooltip,
                                    disp,
                                ));
                            }
                        }
                    }
                }

                // Botão Σ e botão ▾ estilo Excel (ícones vetoriais)
                let btn_top = c_rect.top() + (header_line_h - 16.0) * 0.5;
                let sig_rect = egui::Rect::from_min_size(
                    egui::pos2(c_rect.right() - 35.0, btn_top),
                    egui::vec2(14.0, 16.0),
                );
                let flt_w = if sort_dir.is_some() || has_filter {
                    20.0
                } else {
                    16.0
                };
                let flt_rect = egui::Rect::from_min_size(
                    egui::pos2(c_rect.right() - flt_w - 3.0, btn_top),
                    egui::vec2(flt_w, 16.0),
                );
                let resize_rect = egui::Rect::from_min_size(
                    egui::pos2(c_rect.right() - 4.0, c_rect.top() + 8.0),
                    egui::vec2(8.0, (header_line_h - 8.0).max(8.0)),
                );
                let border_plus_zone = egui::Rect::from_center_size(
                    egui::pos2(c_rect.right(), c_rect.top() + 5.0),
                    egui::vec2(12.0, 12.0),
                );

                draw_icon(
                    &cols_header_clip,
                    egui::Rect::from_center_size(sig_rect.center(), egui::vec2(10.0, 10.0)),
                    Icon::Sigma,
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
                cols_header_clip.rect(
                    flt_rect,
                    egui::CornerRadius::same(2),
                    flt_bg,
                    egui::Stroke::new(1.0_f32, pal.ribbon_border),
                    egui::StrokeKind::Inside,
                );
                match sort_dir {
                    Some(SortDirection::Asc) => {
                        draw_icon(
                            &cols_header_clip,
                            egui::Rect::from_center_size(
                                egui::pos2(flt_rect.left() + 5.5, flt_rect.center().y),
                                egui::vec2(9.0, 9.0),
                            ),
                            Icon::SortAsc,
                            flt_fg,
                        );
                        draw_icon(
                            &cols_header_clip,
                            egui::Rect::from_center_size(
                                egui::pos2(flt_rect.right() - 5.0, flt_rect.center().y),
                                egui::vec2(8.0, 8.0),
                            ),
                            Icon::ChevronDown,
                            flt_fg,
                        );
                    }
                    Some(SortDirection::Desc) => {
                        draw_icon(
                            &cols_header_clip,
                            egui::Rect::from_center_size(
                                egui::pos2(flt_rect.left() + 5.5, flt_rect.center().y),
                                egui::vec2(9.0, 9.0),
                            ),
                            Icon::SortDesc,
                            flt_fg,
                        );
                        draw_icon(
                            &cols_header_clip,
                            egui::Rect::from_center_size(
                                egui::pos2(flt_rect.right() - 5.0, flt_rect.center().y),
                                egui::vec2(8.0, 8.0),
                            ),
                            Icon::ChevronDown,
                            flt_fg,
                        );
                    }
                    None if has_filter => {
                        draw_icon(
                            &cols_header_clip,
                            egui::Rect::from_center_size(
                                egui::pos2(flt_rect.left() + 5.5, flt_rect.center().y),
                                egui::vec2(9.0, 9.0),
                            ),
                            Icon::Filter,
                            flt_fg,
                        );
                        draw_icon(
                            &cols_header_clip,
                            egui::Rect::from_center_size(
                                egui::pos2(flt_rect.right() - 5.0, flt_rect.center().y),
                                egui::vec2(8.0, 8.0),
                            ),
                            Icon::ChevronDown,
                            flt_fg,
                        );
                    }
                    None => {
                        draw_icon(
                            &cols_header_clip,
                            egui::Rect::from_center_size(flt_rect.center(), egui::vec2(9.0, 9.0)),
                            Icon::ChevronDown,
                            flt_fg,
                        );
                    }
                }

                // R44: botão `+` ao passar o mouse na borda entre colunas
                let hover_border_plus = !overlay_open
                    && app.resizing_col.is_none()
                    && ui
                        .input(|i| i.pointer.hover_pos())
                        .is_some_and(|pos| border_plus_zone.contains(pos));
                if hover_border_plus {
                    let pill = egui::Rect::from_center_size(
                        border_plus_zone.center(),
                        egui::vec2(13.0, 13.0),
                    );
                    painter.circle_filled(pill.center(), 6.5, pal.accent);
                    draw_icon(&painter, pill.shrink(2.5), Icon::Plus, egui::Color32::WHITE);
                    ui.interact(
                        pill,
                        ui.id().with(("col_mid_plus", *field_id)),
                        egui::Sense::hover(),
                    )
                    .on_hover_text(&app.t().grid.insert_col_here_tip);
                }

                // Interações no cabeçalho da coluna
                if !overlay_open {
                    if let Some(pos) = ui.input(|i| i.pointer.hover_pos()) {
                        if resize_rect.contains(pos) && !hover_border_plus {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                        }
                    }
                    if ui.input(|i| i.pointer.primary_clicked()) {
                        if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
                            if pointer_hits_grid_layer(ui.ctx(), grid_layer_id, pos) {
                                if app.formula_edit.is_some() && c_rect.contains(pos) {
                                    app.insert_formula_header_reference(col.owner_type, *field_id);
                                } else if hover_border_plus {
                                    let idx = app
                                        .document
                                        .schema
                                        .type_def(col.owner_type)
                                        .and_then(|td| {
                                            td.fields.iter().position(|f| f.id == *field_id)
                                        })
                                        .map(|p| p + 1)
                                        .unwrap_or(0);
                                    pending_col_insert = Some((col.owner_type, idx));
                                } else if flt_rect.contains(pos) {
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
                                    auto_fit_column(ui, app, pal, col.owner_type, *field_id);
                                } else if c_rect.contains(pos) {
                                    app.start_rename_column_inline(col.owner_type, *field_id);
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
                                    nav: crate::menu::MenuNavState::default(),
                                });
                            }
                        }
                    }

                    // Redimensionamento, seleção de coluna e drag-and-drop para reordenar
                    if !scrollbar_dragged
                        && ui.input(|i| i.pointer.primary_pressed())
                        && app.formula_edit.is_none()
                    {
                        if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
                            if cols_header_rect.contains(pos)
                                && pointer_hits_grid_layer(ui.ctx(), grid_layer_id, pos)
                                && !border_plus_zone.contains(pos)
                            {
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
                                        app.focused_header = Some(FocusedHeaderTarget::Column(
                                            col.owner_type,
                                            *field_id,
                                        ));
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

    if let Some((tid, idx)) = pending_col_insert {
        app.start_insert_column_inline(tid, idx);
    }

    if let Some(edit_rect) = pending_inline_col_edit_rect.or(pending_inline_block_edit_rect) {
        draw_inline_header_editor(ui.ctx(), app, pal, edit_rect);
    }

    // Atualizar resize ativo de coluna ou bloco
    if let Some((rfid, start_x, start_w)) = app.resizing_col {
        if ui.input(|i| i.pointer.primary_down()) {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
            if let Some(pos) = ui.input(|i| i.pointer.hover_pos()) {
                let new_w = (start_w + (pos.x - start_x)).clamp(52.0, 600.0);
                app.set_column_width(rfid, new_w);
            }
        } else {
            app.resizing_col = None;
        }
    }
    if let Some(mut br) = app.resizing_block.take() {
        if ui.input(|i| i.pointer.primary_down()) {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
            if let Some(pos) = ui.input(|i| i.pointer.hover_pos()) {
                let target_total = (br.initial_total_w + (pos.x - br.start_mouse_x))
                    .max((br.initial_widths.len() as f32) * 52.0);
                let scale = target_total / br.initial_total_w.max(1.0);
                for &(fid, init_w) in &br.initial_widths {
                    app.set_column_width(fid, (init_w * scale).clamp(52.0, 600.0));
                }
                if let Some(&bidx) = app.layout.columns.block_by_type.get(&br.type_id) {
                    let blk = &app.layout.columns.blocks[bidx];
                    br.guide_x = body_rect.left() + blk.x + blk.width - app.scroll_x;
                }
            }
            app.resizing_block = Some(br);
        }
    }
    if let Some((start_x, start_w, _)) = app.resizing_collapsed_width.take() {
        if ui.input(|i| i.pointer.primary_down()) {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
            let mut next_guide_x = start_x;
            if let Some(pos) = ui.input(|i| i.pointer.hover_pos()) {
                let new_w = (start_w + (pos.x - start_x))
                    .clamp(COLLAPSED_BLOCK_MIN_WIDTH, COLLAPSED_BLOCK_MAX_WIDTH);
                app.set_collapsed_block_width(new_w, false);
                next_guide_x = pos.x;
            }
            app.resizing_collapsed_width = Some((start_x, start_w, next_guide_x));
        } else {
            app.save_prefs();
        }
    }
    if ui.input(|i| i.pointer.primary_released()) {
        app.dragging_col = None;
    }
    pending_toggle_collapse
}

fn auto_fit_column(
    ui: &egui::Ui,
    app: &mut EditorApp,
    pal: &Palette,
    type_id: TypeId,
    field_id: FieldId,
) {
    let Some((_, fdef)) = app.document.schema.find_field(field_id) else {
        return;
    };
    let sk = fdef.scalar_kind().unwrap_or(ScalarKind::Text);
    let header_w = ui.fonts(|f| {
        f.layout_no_wrap(fdef.name.clone(), pal.fonts.body_font(), pal.text_primary)
            .size()
            .x
    }) + 46.0;
    let mut max_w = header_w;
    for rec in app.document.iter_records().take(500) {
        if rec.type_id == type_id {
            let addr = CellAddress::new(rec.id, field_id);
            let resolved = resolve_format(None, Some(&fdef.format), sk);
            let val = app.view_cache.eval_cell_as_value(&app.document, addr);
            let txt = format_value_with_locale(&val, &resolved, app.number_locale());
            if !txt.is_empty() {
                let font = if resolved.monospace || app.grid_monospace {
                    pal.fonts.mono_font()
                } else {
                    pal.fonts.body_font()
                };
                let tw =
                    ui.fonts(|f| f.layout_no_wrap(txt, font, pal.text_primary).size().x) + 18.0;
                max_w = max_w.max(tw);
            }
        }
    }
    let w = max_w.clamp(64.0, 460.0);
    app.set_column_width(field_id, w);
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

#[allow(clippy::too_many_arguments)]
fn draw_scrollbars(
    ui: &mut egui::Ui,
    app: &mut EditorApp,
    total_rect: egui::Rect,
    body_rect: egui::Rect,
    footer_h: f32,
    max_x: f32,
    max_y: f64,
    pal: &Palette,
) {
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
    let sy = body_rect.top() + (cell.sticky_text_y as f64 - app.scroll_y) as f32;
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

    // Editor inline em `Area` Foreground com ID fixo para preservar foco e cursor entre
    // frames no modo imediato do egui enquanto o corpo da grade usa apenas `Painter`.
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
                let y_edge = body_rect.top()
                    + ((band.y_top + band.body_height) as f64 - app.scroll_y) as f32;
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

    let local_y = f64::from(pos.y - body_rect.top()) + app.scroll_y;
    let edge_band = plan.bands.iter().find(|b| {
        let y_edge = body_rect.top() + ((b.y_top + b.body_height) as f64 - app.scroll_y) as f32;
        (pos.y - y_edge).abs() <= 3.5
    });
    let body_band = plan.bands.iter().find(|b| {
        let ly = local_y.floor() as i64;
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
                nav: crate::menu::MenuNavState::default(),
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
            let ly = f64::from(hpos.y - body_rect.top()) + app.scroll_y;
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
    let local_y = f64::from(pos.y - body_rect.top()) + app.scroll_y;

    if grid_resp.secondary_clicked() {
        for col in visible_leaves_slice(app, plan) {
            if let LeafKind::CollapsedBlock {
                collection_field,
                child_type,
                ..
            } = col.kind
            {
                let (label_w, _) = collapsed_block_lane_widths(col.width);
                if local_x >= col.x && local_x < col.x + label_w {
                    app.context_menu = Some(ContextMenuState {
                        target: ContextTarget::HeaderBlock {
                            type_id: child_type,
                            collection_field: Some(collection_field),
                        },
                        pos,
                        just_opened: true,
                        nav: crate::menu::MenuNavState::default(),
                    });
                    return;
                }
            }
        }
        if let Some((bar, _)) = hit_test_record_bar(plan, local_x, local_y) {
            app.context_menu = Some(ContextMenuState {
                target: ContextTarget::RecordBar {
                    record_id: bar.record_id,
                    type_id: bar.type_id,
                },
                pos,
                just_opened: true,
                nav: crate::menu::MenuNavState::default(),
            });
            return;
        }
        if let Some(GridTarget::Cell(addr)) = hit_test(plan, local_x, local_y) {
            if !app.is_cell_selected(addr) {
                app.set_active_cell(addr);
            }
            app.context_menu = Some(ContextMenuState {
                target: ContextTarget::Cell { address: addr },
                pos,
                just_opened: true,
                nav: crate::menu::MenuNavState::default(),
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
            let is_calc = app
                .document
                .schema
                .find_field(addr.field_id)
                .is_some_and(|(_, f)| f.is_calculated());
            let has_literal_ov = matches!(
                app.document.cell_overrides.get(&addr),
                Some(CellOverride::Literal(_))
            );
            let has_formula_ov = matches!(
                app.document.cell_overrides.get(&addr),
                Some(CellOverride::Formula(_))
            );
            if has_formula_ov || (is_calc && !has_literal_ov) {
                if let Some(rec) = app.document.record(addr.record_id) {
                    app.start_formula_edit(
                        FormulaTarget::Cell {
                            address: addr,
                            type_id: rec.type_id,
                        },
                        None,
                    );
                }
            } else {
                app.edit_literal_override = is_calc && has_literal_ov;
                app.start_cell_edit(addr, EditMode::Editing, None);
            }
        }
        return;
    }

    if ui.input(|i| i.pointer.primary_pressed()) {
        if app.edit_session.is_some() {
            let _ = app.commit_cell_edit();
        }
        let mut clicked_collapsed_label: Option<FieldId> = None;
        for col in visible_leaves_slice(app, plan) {
            if let LeafKind::CollapsedBlock {
                collection_field, ..
            } = col.kind
            {
                let (label_w, _) = collapsed_block_lane_widths(col.width);
                if local_x >= col.x && local_x < col.x + label_w {
                    clicked_collapsed_label = Some(collection_field);
                    break;
                }
            }
        }
        if let Some(cfid) = clicked_collapsed_label {
            app.view.collapsed_blocks.remove(&cfid);
            app.rebuild_view_and_layout();
            return;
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
                    let ctrl = ui.input(|i| i.modifiers.command || i.modifiers.ctrl);
                    if ctrl && shift {
                        let mut ranges = app
                            .view
                            .selection
                            .as_ref()
                            .map(Selection::all_ranges)
                            .unwrap_or_default();
                        let anchor = ranges.last().map(|r| r.anchor).unwrap_or(addr);
                        if let Some(last) = ranges.last_mut() {
                            last.focus = addr;
                        } else {
                            ranges.push(CellRange::new(anchor, addr));
                        }
                        app.active_target = Some(GridTarget::Cell(addr));
                        app.view.selection = Some(Selection::MultiRanges(ranges));
                        app.drag_select_anchor = Some(anchor);
                        app.sync_address_bar_from_cell(addr);
                        app.update_quick_summary();
                    } else if ctrl {
                        let mut ranges = app
                            .view
                            .selection
                            .as_ref()
                            .map(Selection::all_ranges)
                            .unwrap_or_default();
                        ranges.push(CellRange::new(addr, addr));
                        app.active_target = Some(GridTarget::Cell(addr));
                        app.view.selection = Some(Selection::MultiRanges(ranges));
                        app.drag_select_anchor = Some(addr);
                        app.sync_address_bar_from_cell(addr);
                        app.update_quick_summary();
                    } else if shift {
                        let mut ranges = app
                            .view
                            .selection
                            .as_ref()
                            .map(Selection::all_ranges)
                            .unwrap_or_default();
                        if ranges.len() > 1 {
                            if let Some(last) = ranges.last_mut() {
                                last.focus = addr;
                            }
                            app.active_target = Some(GridTarget::Cell(addr));
                            app.view.selection = Some(Selection::MultiRanges(ranges));
                            app.sync_address_bar_from_cell(addr);
                            app.update_quick_summary();
                        } else if let Some(first) = ranges.first() {
                            app.active_target = Some(GridTarget::Cell(addr));
                            app.view.selection = Some(Selection::VisualRange {
                                anchor: first.anchor,
                                focus: addr,
                            });
                            app.sync_address_bar_from_cell(addr);
                            app.update_quick_summary();
                        } else {
                            app.set_active_cell(addr);
                        }
                    } else {
                        let was_active = app.active_target == Some(GridTarget::Cell(addr));
                        app.set_active_cell(addr);
                        app.drag_select_anchor = Some(addr);
                        app.anchor_memory.anchor_y = None;
                        app.anchor_memory.anchor_x = None;

                        // R103/R105/R106: alternar checkbox ao clicar, abrir dropdown de lista ou abrir link
                        if let Some((_, fdef)) = app.document.schema.find_field(addr.field_id) {
                            let is_calc = fdef.is_calculated();
                            if fdef.format.bool_format == Some(nestor_core::BoolFormat::Checkbox) {
                                if is_calc {
                                    app.status_message = app.t().formulas.readonly_tooltip.clone();
                                } else {
                                    let next = !matches!(
                                        app.document.cell_value(addr),
                                        Value::Boolean(true)
                                    );
                                    let lbl = app.t().messages.op_toggle_bool.clone();
                                    app.apply_op(
                                        Operation::Data(DataOp::SetCellValue {
                                            address: addr,
                                            value: Value::Boolean(next),
                                        }),
                                        &lbl,
                                    );
                                }
                            } else if !is_calc && !fdef.list_options.is_empty() {
                                if let Some(cell_info) =
                                    plan.cells.iter().find(|c| c.address == addr)
                                {
                                    let cx = body_rect.left() + cell_info.x - app.scroll_x;
                                    let cy = body_rect.top()
                                        + (cell_info.y_top as f64 - app.scroll_y) as f32;
                                    let rect = egui::Rect::from_min_size(
                                        egui::pos2(cx, cy),
                                        egui::vec2(cell_info.width, cell_info.height as f32),
                                    );
                                    app.cell_list_dropdown = Some((addr, rect));
                                }
                            } else if was_active {
                                let eval_v = app.view_cache.eval_cell_as_value(&app.document, addr);
                                if let Value::Text(s) = eval_v {
                                    if nestor_format::is_safe_hyperlink_url(&s) {
                                        ui.ctx().open_url(egui::OpenUrl::new_tab(s.trim()));
                                    }
                                }
                            }
                        }
                    }
                    app.focused_header = None;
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
                if let Some(Selection::MultiRanges(mut ranges)) = app.view.selection.clone() {
                    if let Some(last) = ranges.last_mut() {
                        last.focus = focus;
                    }
                    app.view.selection = Some(Selection::MultiRanges(ranges));
                } else {
                    app.view.selection = Some(Selection::VisualRange { anchor, focus });
                }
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
    max_y: f64,
) {
    // Scroll com roda do mouse quando o ponteiro está sobre a grade (Ctrl+Roda reservado para zoom).
    if let Some(pos) = ui.input(|i| i.pointer.hover_pos()) {
        let cmd_held = ui.input(|i| i.modifiers.command || i.modifiers.ctrl);
        if !cmd_held && total_rect.contains(pos) && !app.has_open_overlay() {
            let delta = ui.input(|i| i.smooth_scroll_delta);
            if delta != egui::Vec2::ZERO {
                app.scroll_x = (app.scroll_x - delta.x).clamp(0.0, max_x);
                app.scroll_y = (app.scroll_y - f64::from(delta.y)).clamp(0.0, max_y);
            }
        }
    }

    // Não interceptar teclas quando algum diálogo/popover/barra de endereço está com foco.
    if app.edit_session.is_some()
        || app.formula_edit.is_some()
        || app.header_rename.is_some()
        || app.has_open_overlay()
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
                        let field_opt = app.document.schema.find_field(addr.field_id);
                        let is_bool = field_opt.and_then(|(_, f)| f.scalar_kind())
                            == Some(ScalarKind::Boolean);
                        let is_calc = field_opt.is_some_and(|(_, f)| f.is_calculated());
                        if is_bool {
                            if is_calc {
                                app.status_message = app.t().formulas.readonly_tooltip.clone();
                            } else {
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
                            }
                            return;
                        }
                    }
                }
                if !txt.chars().all(|c| c.is_control()) {
                    if let Some(GridTarget::Cell(addr)) = app.active_target {
                        if txt.starts_with('=') {
                            if let Some(rec) = app.document.record(addr.record_id) {
                                app.start_formula_edit(
                                    FormulaTarget::Cell {
                                        address: addr,
                                        type_id: rec.type_id,
                                    },
                                    Some(txt.clone()),
                                );
                            }
                            return;
                        }
                        let is_calc = app
                            .document
                            .schema
                            .find_field(addr.field_id)
                            .is_some_and(|(_, f)| f.is_calculated());
                        let has_literal_ov = matches!(
                            app.document.cell_overrides.get(&addr),
                            Some(CellOverride::Literal(_))
                        );
                        if is_calc && !has_literal_ov {
                            app.status_message = app.t().formulas.readonly_tooltip.clone();
                            return;
                        }
                        app.edit_literal_override = is_calc && has_literal_ov;
                        app.start_cell_edit(addr, EditMode::Typing, Some(txt.clone()));
                        return;
                    }
                }
            }
            egui::Event::Ime(egui::ImeEvent::Commit(txt)) => {
                if !txt.is_empty() {
                    if let Some(GridTarget::Cell(addr)) = app.active_target {
                        let is_calc = app
                            .document
                            .schema
                            .find_field(addr.field_id)
                            .is_some_and(|(_, f)| f.is_calculated());
                        let has_literal_ov = matches!(
                            app.document.cell_overrides.get(&addr),
                            Some(CellOverride::Literal(_))
                        );
                        if is_calc && !has_literal_ov {
                            app.status_message = app.t().formulas.readonly_tooltip.clone();
                            return;
                        }
                        app.edit_literal_override = is_calc && has_literal_ov;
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
            app.insert_column_right_or_row_below();
            return;
        }
        if cmd && i.key_pressed(egui::Key::Minus) {
            app.delete_selected_columns_or_rows();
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
                let anchor = app
                    .col_header_rects
                    .get(&addr.field_id)
                    .map(|r| egui::pos2(r.left(), r.bottom() + 2.0))
                    .unwrap_or_else(|| egui::pos2(200.0, 180.0));
                app.open_filter_popover(addr.field_id, anchor);
            }
            return;
        }
        if i.modifiers.alt && i.modifiers.shift && i.key_pressed(egui::Key::ArrowRight) {
            app.group_selected_columns();
            return;
        }
        if i.modifiers.alt && i.modifiers.shift && i.key_pressed(egui::Key::ArrowLeft) {
            app.ungroup_selected_columns();
            return;
        }
        // R51 / R54: acessibilidade por teclado em cabeçalhos focados
        if let Some(fh) = app.focused_header {
            match fh {
                FocusedHeaderTarget::Column(tid, fid) => {
                    if i.key_pressed(egui::Key::F2) {
                        app.start_rename_column_inline(tid, fid);
                        return;
                    }
                    if i.key_pressed(egui::Key::Insert) {
                        let idx = app
                            .document
                            .schema
                            .type_def(tid)
                            .and_then(|td| td.fields.iter().position(|f| f.id == fid))
                            .map(|p| p + 1)
                            .unwrap_or(0);
                        app.start_insert_column_inline(tid, idx);
                        return;
                    }
                    if i.key_pressed(egui::Key::Delete) {
                        app.delete_columns_with_toast(vec![(tid, fid)]);
                        return;
                    }
                }
                FocusedHeaderTarget::Block(tid) => {
                    if i.key_pressed(egui::Key::F2) {
                        app.start_rename_block_inline(tid);
                        return;
                    }
                    if i.key_pressed(egui::Key::Insert) {
                        let idx = app
                            .document
                            .schema
                            .type_def(tid)
                            .map(|td| td.fields.len())
                            .unwrap_or(0);
                        app.start_insert_column_inline(tid, idx);
                        return;
                    }
                    if i.key_pressed(egui::Key::Delete) && tid != app.document.schema.root_type {
                        app.delete_block_with_toast(tid);
                        return;
                    }
                    if !i.modifiers.alt && !cmd && i.key_pressed(egui::Key::ArrowLeft) {
                        if let Some((_, cfid)) = app.document.schema.parent_of_type(tid) {
                            app.view.collapsed_blocks.insert(cfid);
                            app.rebuild_view_and_layout();
                            return;
                        }
                    }
                    if !i.modifiers.alt && !cmd && i.key_pressed(egui::Key::ArrowRight) {
                        if let Some((_, cfid)) = app.document.schema.parent_of_type(tid) {
                            app.view.collapsed_blocks.remove(&cfid);
                            app.rebuild_view_and_layout();
                            return;
                        }
                    }
                }
            }
        }
        if i.key_pressed(egui::Key::F2) {
            if let Some(GridTarget::Cell(addr)) = app.active_target {
                let is_calc = app
                    .document
                    .schema
                    .find_field(addr.field_id)
                    .is_some_and(|(_, f)| f.is_calculated());
                let has_literal_ov = matches!(
                    app.document.cell_overrides.get(&addr),
                    Some(CellOverride::Literal(_))
                );
                let has_formula_ov = matches!(
                    app.document.cell_overrides.get(&addr),
                    Some(CellOverride::Formula(_))
                );
                if has_formula_ov || (is_calc && !has_literal_ov) {
                    if let Some(rec) = app.document.record(addr.record_id) {
                        app.start_formula_edit(
                            FormulaTarget::Cell {
                                address: addr,
                                type_id: rec.type_id,
                            },
                            None,
                        );
                    }
                } else {
                    app.edit_literal_override = is_calc && has_literal_ov;
                    app.start_cell_edit(addr, EditMode::Editing, None);
                }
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
        } else if cmd && i.key_pressed(egui::Key::ArrowLeft) {
            app.navigate(MoveDirection::JumpLeft, shift);
        } else if cmd && i.key_pressed(egui::Key::ArrowRight) {
            app.navigate(MoveDirection::JumpRight, shift);
        } else if cmd && i.key_pressed(egui::Key::ArrowUp) {
            app.navigate(MoveDirection::JumpUp, shift);
        } else if cmd && i.key_pressed(egui::Key::ArrowDown) {
            app.navigate(MoveDirection::JumpDown, shift);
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
            app.select_all_smart();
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

fn draw_dashed_vline(painter: &egui::Painter, x: f32, y0: f32, y1: f32, color: egui::Color32) {
    let mut y = y0;
    let dash = 5.0_f32;
    let gap = 3.0_f32;
    while y < y1 {
        let seg_end = (y + dash).min(y1);
        painter.line_segment(
            [egui::pos2(x, y), egui::pos2(x, seg_end)],
            egui::Stroke::new(1.3_f32, color),
        );
        y += dash + gap;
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

#[allow(clippy::too_many_arguments)]
fn draw_column_group_band(
    ui: &mut egui::Ui,
    app: &mut EditorApp,
    pal: &Palette,
    band_rect: egui::Rect,
    body_rect: egui::Rect,
    overlay_open: bool,
    grid_layer_id: egui::LayerId,
) {
    let painter = ui.painter().with_clip_rect(band_rect);
    painter.rect_filled(band_rect, egui::CornerRadius::ZERO, pal.margin_bg);
    painter.line_segment(
        [band_rect.left_bottom(), band_rect.right_bottom()],
        egui::Stroke::new(1.0_f32, pal.grid_line),
    );

    let spans = app.layout.columns.column_groups.clone();
    let mut toggle_gid = None;
    let mut toggle_summary_gid = None;
    for span in &spans {
        let sx = body_rect.left() + span.x - app.scroll_x;
        let row_y = band_rect.top() + ((span.depth.saturating_sub(1)) as f32) * GROUP_BAND_ROW_H;
        let g_rect = egui::Rect::from_min_size(
            egui::pos2(sx, row_y),
            egui::vec2(span.width.max(16.0), GROUP_BAND_ROW_H),
        );
        if g_rect.right() < band_rect.left() || g_rect.left() > band_rect.right() {
            continue;
        }
        let btn_x = if span.summary_on_left {
            g_rect.left() + 2.0
        } else {
            (g_rect.right() - 15.0).max(g_rect.left() + 2.0)
        };
        let btn_rect = egui::Rect::from_min_size(
            egui::pos2(btn_x, g_rect.center().y - 6.5),
            egui::vec2(13.0, 13.0),
        );
        // Linha do colchete
        if !span.collapsed && g_rect.width() > 22.0 {
            let line_y = g_rect.center().y;
            let x_a = if span.summary_on_left {
                btn_rect.right() + 2.0
            } else {
                g_rect.left() + 4.0
            };
            let x_b = if span.summary_on_left {
                g_rect.right() - 4.0
            } else {
                btn_rect.left() - 2.0
            };
            if x_b > x_a {
                painter.line_segment(
                    [egui::pos2(x_a, line_y), egui::pos2(x_b, line_y)],
                    egui::Stroke::new(1.2_f32, pal.text_muted),
                );
                let end_tick_x = if span.summary_on_left { x_b } else { x_a };
                painter.line_segment(
                    [
                        egui::pos2(end_tick_x, line_y),
                        egui::pos2(end_tick_x, g_rect.bottom() - 2.0),
                    ],
                    egui::Stroke::new(1.2_f32, pal.text_muted),
                );
            }
        }
        painter.rect(
            btn_rect,
            egui::CornerRadius::same(2),
            if span.collapsed {
                pal.accent_soft
            } else {
                pal.band_even
            },
            egui::Stroke::new(
                1.0_f32,
                if span.collapsed {
                    pal.accent
                } else {
                    pal.ribbon_border
                },
            ),
            egui::StrokeKind::Inside,
        );
        let sym = if span.collapsed { "+" } else { "−" };
        painter.text(
            btn_rect.center(),
            egui::Align2::CENTER_CENTER,
            sym,
            pal.fonts.small_font(),
            if span.collapsed {
                pal.text_accent
            } else {
                pal.text_primary
            },
        );
        if !overlay_open && ui.input(|i| i.pointer.primary_clicked()) {
            if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
                if btn_rect.contains(pos) && pointer_hits_grid_layer(ui.ctx(), grid_layer_id, pos) {
                    toggle_gid = Some(span.group_id);
                }
            }
        }
        if !overlay_open && ui.input(|i| i.pointer.secondary_clicked()) {
            if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
                if g_rect.contains(pos) && pointer_hits_grid_layer(ui.ctx(), grid_layer_id, pos) {
                    toggle_summary_gid = Some(span.group_id);
                }
            }
        }
    }

    if let Some(gid) = toggle_gid {
        app.view.toggle_column_group(gid);
        app.view_dirty = true;
        app.rebuild_view_and_layout();
    }
    if let Some(gid) = toggle_summary_gid {
        app.toggle_group_summary_side(gid);
    }

    // Botões de nível `1 2 3…` no canto esquerdo de cada bloco com grupos (R67)
    let mut level_action: Option<(TypeId, usize)> = None;
    for blk in &app.layout.columns.blocks {
        let max_d = app
            .layout
            .columns
            .column_groups
            .iter()
            .filter(|g| g.type_id == blk.type_id)
            .map(|g| g.depth)
            .max()
            .unwrap_or(0);
        if max_d == 0 || blk.collapsed {
            continue;
        }
        let bx = body_rect.left() + blk.x - app.scroll_x + 4.0;
        for lvl in 1..=(max_d + 1).min(5) {
            let lr = egui::Rect::from_min_size(
                egui::pos2(bx + ((lvl - 1) as f32) * 15.0, band_rect.top() + 2.0),
                egui::vec2(13.0, 14.0),
            );
            if lr.right() > band_rect.right() || lr.left() < band_rect.left() {
                continue;
            }
            painter.rect(
                lr,
                egui::CornerRadius::same(2),
                pal.band_even,
                egui::Stroke::new(1.0_f32, pal.ribbon_border),
                egui::StrokeKind::Inside,
            );
            painter.text(
                lr.center(),
                egui::Align2::CENTER_CENTER,
                lvl.to_string(),
                pal.fonts.small_font(),
                pal.text_muted,
            );
            if !overlay_open && ui.input(|i| i.pointer.primary_clicked()) {
                if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
                    if lr.contains(pos) && pointer_hits_grid_layer(ui.ctx(), grid_layer_id, pos) {
                        level_action = Some((blk.type_id, lvl));
                    }
                }
            }
        }
    }
    if let Some((tid, lvl)) = level_action {
        app.view
            .set_column_groups_to_level(&app.document.schema, Some(tid), lvl);
        app.view_dirty = true;
        app.rebuild_view_and_layout();
    }
}

fn draw_inline_header_editor(
    ctx: &egui::Context,
    app: &mut EditorApp,
    pal: &Palette,
    rect: egui::Rect,
) {
    let Some(mut hr) = app.header_rename.take() else {
        return;
    };
    let mut commit_stay = false;
    let mut commit_next = false;
    let mut cancel = false;
    let has_err = hr.error_msg.is_some();

    egui::Area::new(egui::Id::new("header_rename_area"))
        .order(egui::Order::Foreground)
        .fixed_pos(rect.min)
        .show(ctx, |ui| {
            let stroke_col = if has_err { pal.invalid_fg } else { pal.accent };
            egui::Frame::new()
                .fill(pal.band_even)
                .stroke(egui::Stroke::new(1.6_f32, stroke_col))
                .inner_margin(egui::Margin::ZERO)
                .show(ui, |ui| {
                    let out = egui::TextEdit::singleline(&mut hr.buffer)
                        .desired_width((rect.width() - 4.0).max(72.0))
                        .frame(false)
                        .show(ui);
                    if hr.request_focus {
                        out.response.request_focus();
                        hr.request_focus = false;
                    }
                    if hr.select_all {
                        let len = hr.buffer.chars().count();
                        let mut state = out.state;
                        state
                            .cursor
                            .set_char_range(Some(egui::text::CCursorRange::two(
                                egui::text::CCursor::new(0),
                                egui::text::CCursor::new(len),
                            )));
                        state.store(ctx, out.response.id);
                        hr.select_all = false;
                    }
                    if out.response.changed() {
                        hr.error_msg = None;
                    }
                    if out.response.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Tab)) {
                        commit_next = true;
                    } else if out.response.has_focus()
                        && ui.input(|i| i.key_pressed(egui::Key::Enter))
                    {
                        commit_stay = true;
                    } else if out.response.has_focus()
                        && ui.input(|i| i.key_pressed(egui::Key::Escape))
                    {
                        cancel = true;
                    } else if out.response.lost_focus() {
                        commit_stay = true;
                    }
                });
            if let Some(err) = &hr.error_msg {
                egui::Frame::new()
                    .fill(pal.invalid_bg)
                    .stroke(egui::Stroke::new(1.0_f32, pal.invalid_fg))
                    .corner_radius(egui::CornerRadius::same(4))
                    .inner_margin(egui::Margin::symmetric(6, 3))
                    .show(ui, |ui| {
                        ui.label(
                            egui::RichText::new(err)
                                .size(pal.fonts.small)
                                .color(pal.invalid_fg),
                        );
                    });
            }
        });

    if cancel {
        app.header_rename = Some(hr);
        app.cancel_inline_header_edit();
    } else if commit_next {
        app.header_rename = Some(hr);
        let _ = app.commit_inline_header_edit(true);
    } else if commit_stay {
        app.header_rename = Some(hr);
        let _ = app.commit_inline_header_edit(false);
    } else {
        app.header_rename = Some(hr);
    }
}

fn draw_cell_list_dropdown(ctx: &egui::Context, app: &mut EditorApp, pal: &Palette) {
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

fn draw_undo_toast(ctx: &egui::Context, app: &mut EditorApp, pal: &Palette, body_rect: egui::Rect) {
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

/// Formata contagens na pista compacta das pílulas (~24 px), abreviando valores `>= 1000`.
#[must_use]
fn format_collapsed_pill_count(count: usize, is_en: bool) -> String {
    let sep = if is_en { '.' } else { ',' };
    if count < 1_000 {
        format!("{count}")
    } else if count < 10_000 {
        let tenths = count / 100;
        let whole = tenths / 10;
        let frac = tenths % 10;
        if frac == 0 {
            format!("{whole}k")
        } else {
            format!("{whole}{sep}{frac}k")
        }
    } else if count < 1_000_000 {
        format!("{}k", count / 1_000)
    } else {
        let tenths = count / 100_000;
        let whole = tenths / 10;
        let frac = tenths % 10;
        if frac == 0 {
            format!("{whole}M")
        } else {
            format!("{whole}{sep}{frac}M")
        }
    }
}

/// Gera galley de linha única truncada com `…` quando excede `max_width`.
fn truncate_text_to_width(
    ui: &egui::Ui,
    text: &str,
    font: &egui::FontId,
    color: egui::Color32,
    max_width: f32,
) -> std::sync::Arc<egui::Galley> {
    let full = ui.fonts(|f| f.layout_no_wrap(text.to_string(), font.clone(), color));
    if full.size().x <= max_width {
        return full;
    }
    let chars: Vec<char> = text.chars().collect();
    let mut lo = 0usize;
    let mut hi = chars.len();
    let mut best = ui.fonts(|f| f.layout_no_wrap(String::new(), font.clone(), color));
    while lo <= hi {
        let mid = (lo + hi) / 2;
        let candidate = if mid == 0 {
            "…".to_string()
        } else {
            let mut s: String = chars[..mid].iter().collect();
            s.push('…');
            s
        };
        let g = ui.fonts(|f| f.layout_no_wrap(candidate, font.clone(), color));
        if g.size().x <= max_width {
            best = g;
            lo = mid + 1;
        } else if mid == 0 {
            break;
        } else {
            hi = mid - 1;
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::format_collapsed_pill_count;

    #[test]
    fn collapsed_pill_count_abbreviation_formats_compactly() {
        assert_eq!(format_collapsed_pill_count(0, false), "0");
        assert_eq!(format_collapsed_pill_count(42, false), "42");
        assert_eq!(format_collapsed_pill_count(999, true), "999");
        assert_eq!(format_collapsed_pill_count(1_000, false), "1k");
        assert_eq!(format_collapsed_pill_count(1_250, false), "1,2k");
        assert_eq!(format_collapsed_pill_count(1_250, true), "1.2k");
        assert_eq!(format_collapsed_pill_count(15_300, false), "15k");
        assert_eq!(format_collapsed_pill_count(1_200_000, false), "1,2M");
        assert_eq!(format_collapsed_pill_count(1_200_000, true), "1.2M");
    }
}
