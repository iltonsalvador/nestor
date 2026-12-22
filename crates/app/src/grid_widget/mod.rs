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
use nestor_format::{format_value_with_locale, resolve_format};
use nestor_formulas::canonical_to_display;
use nestor_i18n::{fmt1, fmt2, Locale};
use nestor_layout::{
    collapsed_block_lane_widths, hit_test, hit_test_record_bar, CellBounds, GridTarget, LeafColumn,
    LeafKind, MoveDirection, ViewportPlan, COLLAPSED_BLOCK_MAX_WIDTH, COLLAPSED_BLOCK_MIN_WIDTH,
    MAX_ROW_HEIGHT, MIN_ROW_HEIGHT, RECORD_BAR_WIDTH,
};
use nestor_view::{AggKind, CellRange, Selection, SortDirection};

mod header;
mod interaction;
mod overlays;

use header::*;
use interaction::*;
use overlays::*;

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

/// Contexto compartilhado de pintura e interação do cabeçalho e faixas da grade (`[L06]`).
pub(crate) struct GridRenderContext<'a> {
    pub ui: &'a mut egui::Ui,
    pub app: &'a mut EditorApp,
    pub pal: &'a Palette,
    pub plan: &'a ViewportPlan,
    pub body_rect: egui::Rect,
    pub overlay_open: bool,
    pub grid_layer_id: egui::LayerId,
}

struct ScrollbarLayout {
    total_rect: egui::Rect,
    body_rect: egui::Rect,
    footer_h: f32,
    max_x: f32,
    max_y: f64,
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
            Some(Selection::AllVisible) => {
                selected_records.reserve(plan.bands.len() + plan.record_bars.len());
                selected_cells.reserve(plan.cells.len());
                for band in &plan.bands {
                    selected_records.insert(band.root_id);
                }
                for bar in &plan.record_bars {
                    selected_records.insert(bar.record_id);
                }
                for cell in &plan.cells {
                    selected_cells.insert(cell.address);
                    selected_records.insert(cell.address.record_id);
                }
            }
            Some(Selection::Records(rids)) => {
                if !rids.is_empty()
                    && rids.len() == app.view_cache.visible_roots.len()
                    && rids.as_slice() == app.view_cache.visible_roots.as_slice()
                {
                    selected_records.reserve(plan.bands.len() + plan.record_bars.len());
                    selected_cells.reserve(plan.cells.len());
                    for band in &plan.bands {
                        selected_records.insert(band.root_id);
                    }
                    for bar in &plan.record_bars {
                        selected_records.insert(bar.record_id);
                    }
                    for cell in &plan.cells {
                        selected_cells.insert(cell.address);
                        selected_records.insert(cell.address.record_id);
                    }
                } else if rids.len() > 256 {
                    // Coleta primeiro o pequeno conjunto de ancestrais realmente presentes na janela.
                    let mut viewport_ancestors = std::collections::HashSet::new();
                    let collect_ancestors =
                        |rid: RecordId, set: &mut std::collections::HashSet<RecordId>| {
                            let mut cur = Some(rid);
                            let mut guard = 0usize;
                            while let Some(id) = cur {
                                if !set.insert(id) {
                                    break;
                                }
                                cur = app
                                    .document
                                    .record(id)
                                    .and_then(|r| r.parent.map(|(p, _)| p));
                                guard += 1;
                                if guard > 64 {
                                    break;
                                }
                            }
                        };
                    for band in &plan.bands {
                        viewport_ancestors.insert(band.root_id);
                    }
                    for bar in &plan.record_bars {
                        collect_ancestors(bar.record_id, &mut viewport_ancestors);
                    }
                    for cell in &plan.cells {
                        collect_ancestors(cell.address.record_id, &mut viewport_ancestors);
                    }
                    let sel_roots: std::collections::HashSet<RecordId> = rids
                        .iter()
                        .copied()
                        .filter(|id| viewport_ancestors.contains(id))
                        .collect();
                    selected_records.extend(sel_roots.iter().copied());
                    for bar in &plan.record_bars {
                        if record_has_ancestor_in(&app.document, bar.record_id, &sel_roots) {
                            selected_records.insert(bar.record_id);
                        }
                    }
                    for cell in &plan.cells {
                        if record_has_ancestor_in(&app.document, cell.address.record_id, &sel_roots)
                        {
                            selected_cells.insert(cell.address);
                            selected_records.insert(cell.address.record_id);
                        }
                    }
                } else {
                    let sel_roots: std::collections::HashSet<RecordId> =
                        rids.iter().copied().collect();
                    selected_records.extend(sel_roots.iter().copied());
                    for bar in &plan.record_bars {
                        if record_has_ancestor_in(&app.document, bar.record_id, &sel_roots) {
                            selected_records.insert(bar.record_id);
                        }
                    }
                    for cell in &plan.cells {
                        if record_has_ancestor_in(&app.document, cell.address.record_id, &sel_roots)
                        {
                            selected_cells.insert(cell.address);
                            selected_records.insert(cell.address.record_id);
                        }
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

    let default_row_h = app.layout.default_row_height() as f32;
    let default_sub_h = app.layout.subtotal_height() as f32;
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
            .min((band_rect.bottom() - default_row_h + 4.0).max(y_top_screen + 4.0));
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
                egui::vec2(body_rect.width(), default_sub_h),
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
        Some(Selection::Columns(_) | Selection::Records(_) | Selection::AllVisible)
    );
    let mut col_rec_bounds: Option<egui::Rect> = None;

    let field_meta = crate::state::FieldRenderMeta::map_from_schema(&app.document.schema);
    let no_cell_overrides = app.document.cell_overrides.is_empty();
    let has_cf_rules = !app.document.schema.conditional_formats.is_empty();
    let is_en = app.locale == Locale::En;
    let num_locale = app.number_locale();
    let translations = app.t();
    let sys_ui_fam_owned = app.system_ui_font_family().map(str::to_owned);
    let allow_sys_fonts = app.font_source == crate::prefs::FontSource::System;
    let egui_ctx = ui.ctx().clone();

    // Células visíveis
    for cell in &plan.cells {
        let sx = body_rect.left() + cell.x - app.scroll_x;
        let sy = body_rect.top() + (cell.y_top as f64 - app.scroll_y) as f32;
        let cell_rect = egui::Rect::from_min_size(
            egui::pos2(sx, sy),
            egui::vec2(cell.width, cell.height as f32),
        );

        let meta = field_meta.get(&cell.address.field_id);
        let is_calc_col = meta.is_some_and(|m| m.is_calc);
        let has_list_opts = meta.is_some_and(|m| m.has_list_opts);
        let cell_override = if no_cell_overrides {
            None
        } else {
            app.document.cell_overrides.get(&cell.address)
        };
        let mut resolved = if let Some(m) = meta {
            m.resolve_cell_format(&app.document.cell_formats, &cell.address, cell.scalar_kind)
        } else {
            std::borrow::Cow::Owned(resolve_format(
                app.document.cell_formats.get(&cell.address),
                None,
                cell.scalar_kind,
            ))
        };
        let cf_visual = if has_cf_rules {
            nestor_view::evaluate_cell_conditional(
                &app.document,
                &app.view_cache,
                cell.address,
                is_en,
            )
        } else {
            None
        };
        if let Some(ref cf) = cf_visual {
            if !cf.style_overlay.is_empty() {
                resolved.to_mut().apply_overlay(&cf.style_overlay);
            }
        }
        let cached_entry = app.formatted_cell_cache.get_or_format(
            &app.document,
            &app.view_cache,
            cell.address,
            &resolved,
            is_calc_col,
            cell_override.is_some(),
            app.locale,
            num_locale,
            app.number_locale_follow_system,
        );
        let is_invalid_value = cached_entry.is_invalid_value;
        let has_eval_err = cached_entry.eval_err.is_some();

        let effective_bg = resolved
            .background
            .or_else(|| cf_visual.as_ref().and_then(|c| c.color_scale_bg));
        if let Some(bg) = effective_bg {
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
        if let Some(bar) = cf_visual.as_ref().and_then(|c| c.data_bar.as_ref()) {
            paint_conditional_data_bar(&body_painter, cell_rect, bar, pal.dark_mode);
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
        if is_invalid_value || has_eval_err {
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
        if has_eval_err || is_invalid_value {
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
        if !app.document.cell_formats.is_empty()
            && app.document.cell_formats.contains_key(&cell.address)
        {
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
        if has_eval_err || cell_override.is_some() {
            if let Some(hpos) = ui.input(|i| i.pointer.hover_pos()) {
                if cell_rect.contains(hpos) && body_rect.contains(hpos) {
                    let tip = if let Some(err) = &cached_entry.eval_err {
                        err.description(is_en).to_string()
                    } else {
                        match cell_override {
                            Some(CellOverride::Literal(_)) => {
                                translations.formulas.override_literal_tooltip.clone()
                            }
                            Some(CellOverride::Formula(_)) => {
                                translations.formulas.override_formula_tooltip.clone()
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
            let styled = &cached_entry.styled;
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
            let cf_icon = cf_visual.as_ref().and_then(|c| c.icon.as_ref());
            let hide_text_for_cf = cf_visual
                .as_ref()
                .and_then(|c| c.data_bar.as_ref())
                .is_some_and(|b| !b.show_value)
                || cf_icon.is_some_and(|ic| ic.show_icon_only);
            let icon_left_reserve = if let Some(ic) = cf_icon {
                let icon_y = (body_rect.top()
                    + (cell.sticky_text_y as f64 - app.scroll_y) as f32
                    + (default_row_h * 0.5))
                    .clamp(cell_rect.top() + 9.0, cell_rect.bottom() - 9.0);
                let icon_x = if ic.show_icon_only {
                    cell_rect.center().x
                } else {
                    cell_rect.left() + 12.0
                };
                let ic_rect = egui::Rect::from_center_size(
                    egui::pos2(icon_x, icon_y),
                    egui::vec2(14.0, 14.0),
                );
                crate::icons::draw_conditional_icon(&body_painter, ic_rect, ic.style, ic.level);
                if ic.show_icon_only {
                    0.0
                } else {
                    18.0
                }
            } else {
                0.0
            };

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
            } else if !hide_text_for_cf
                && (!styled.text.is_empty() || styled.accounting_prefix.is_some())
            {
                let text = styled.text.as_str();
                let text_color = if has_eval_err || is_invalid_value {
                    pal.invalid_fg
                } else if styled.is_link {
                    pal.text_accent
                } else if let Some(ov) = styled.color_override {
                    EditorApp::to_color32(ov)
                } else if let Some(fg) = resolved.foreground {
                    EditorApp::to_color32(fg)
                } else if let Some(auto_fg) = cf_visual.as_ref().and_then(|c| c.auto_foreground) {
                    EditorApp::to_color32(auto_fg)
                } else {
                    pal.text_primary
                };

                let base_size = resolved.font_size_pt().unwrap_or(
                    if resolved.monospace || app.grid_monospace {
                        pal.fonts.monospace
                    } else {
                        pal.fonts.body
                    },
                );
                let (font_size, script_y_shift) = match resolved.script {
                    nestor_core::TextScript::Normal => (base_size, 0.0_f32),
                    nestor_core::TextScript::Superscript => {
                        ((base_size * 0.72).max(6.0), -(base_size * 0.16))
                    }
                    nestor_core::TextScript::Subscript => {
                        ((base_size * 0.72).max(6.0), base_size * 0.28)
                    }
                };
                let (egui_family, synth_bold, synth_italic) = app.cell_fonts.resolve_for_cell(
                    crate::fonts::CellFontQuery {
                        family: resolved.font_family.as_deref(),
                        monospace: resolved.monospace || app.grid_monospace,
                        bold: resolved.bold,
                        italic: resolved.italic,
                        system_ui_family: sys_ui_fam_owned.as_deref(),
                        allow_system_fonts: allow_sys_fonts,
                    },
                    &egui_ctx,
                );
                let font = egui::FontId::new(font_size, egui_family);
                let row_h_for_pad =
                    (cell.height as f32).min(default_row_h.max(base_size * 1.45 + 8.0));
                let text_top_pad = ((row_h_for_pad - base_size) * 0.42).max(2.0);
                let sticky_screen_y = body_rect.top()
                    + (cell.sticky_text_y as f64 - app.scroll_y) as f32
                    + text_top_pad
                    + script_y_shift;
                let left_pad = 6.0 + icon_left_reserve;
                let cell_clip =
                    body_painter.with_clip_rect(cell_rect.shrink(2.0).intersect(body_rect));
                if let Some(sym) = &styled.accounting_prefix {
                    cell_clip.text(
                        egui::pos2(cell_rect.left() + left_pad, sticky_screen_y),
                        egui::Align2::LEFT_TOP,
                        sym,
                        font.clone(),
                        text_color,
                    );
                    cell_clip.text(
                        egui::pos2(cell_rect.right() - 6.0, sticky_screen_y),
                        egui::Align2::RIGHT_TOP,
                        text,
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
                    let has_underline =
                        styled.is_link || resolved.underline != nestor_core::UnderlineStyle::None;
                    let is_double_ul = resolved.underline == nestor_core::UnderlineStyle::Double;
                    let needs_layout_job =
                        synth_italic || resolved.wrap || resolved.strikethrough || has_underline;
                    if needs_layout_job {
                        let mut job = egui::text::LayoutJob::default();
                        let fmt = egui::TextFormat {
                            font_id: font.clone(),
                            color: text_color,
                            italics: synth_italic,
                            underline: if has_underline {
                                egui::Stroke::new(1.0_f32, text_color)
                            } else {
                                egui::Stroke::NONE
                            },
                            strikethrough: if resolved.strikethrough {
                                egui::Stroke::new(1.0_f32, text_color)
                            } else {
                                egui::Stroke::NONE
                            },
                            ..Default::default()
                        };
                        job.append(text, 0.0, fmt);
                        if resolved.wrap {
                            job.wrap.max_width =
                                (cell_rect.width() - left_pad - right_pad).max(16.0);
                        }
                        let galley = ui.fonts(|f| f.layout_job(job));
                        let draw_pos = match resolved.alignment {
                            Alignment::Left => {
                                egui::pos2(cell_rect.left() + left_pad, sticky_screen_y)
                            }
                            Alignment::Center => egui::pos2(
                                ((cell_rect.left() + left_pad + cell_rect.right() - right_pad)
                                    * 0.5)
                                    - galley.size().x * 0.5,
                                sticky_screen_y,
                            ),
                            Alignment::Right => egui::pos2(
                                cell_rect.right() - right_pad - galley.size().x,
                                sticky_screen_y,
                            ),
                        };
                        let gw = galley.size().x;
                        let gh = galley.size().y;
                        cell_clip.galley(draw_pos, galley.clone(), text_color);
                        if synth_bold {
                            cell_clip.galley(draw_pos + egui::vec2(0.55, 0.0), galley, text_color);
                        }
                        if is_double_ul {
                            let y2 = draw_pos.y + gh + 1.5;
                            cell_clip.line_segment(
                                [egui::pos2(draw_pos.x, y2), egui::pos2(draw_pos.x + gw, y2)],
                                egui::Stroke::new(1.0_f32, text_color),
                            );
                        }
                    } else {
                        let (pos, align) = match resolved.alignment {
                            Alignment::Left => (
                                egui::pos2(cell_rect.left() + left_pad, sticky_screen_y),
                                egui::Align2::LEFT_TOP,
                            ),
                            Alignment::Center => (
                                egui::pos2(
                                    (cell_rect.left() + left_pad + cell_rect.right() - right_pad)
                                        * 0.5,
                                    sticky_screen_y,
                                ),
                                egui::Align2::CENTER_TOP,
                            ),
                            Alignment::Right => (
                                egui::pos2(cell_rect.right() - right_pad, sticky_screen_y),
                                egui::Align2::RIGHT_TOP,
                            ),
                        };
                        cell_clip.text(pos, align, text, font.clone(), text_color);
                        if synth_bold {
                            cell_clip.text(
                                pos + egui::vec2(0.55, 0.0),
                                align,
                                text,
                                font,
                                text_color,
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

    crate::clipboard::overlay::draw_clipboard_origin_dashed_border(
        &body_painter,
        app,
        pal,
        &plan,
        body_rect,
    );

    crate::charts::draw_visible_chart_cells(ui, &body_painter, app, pal, &plan, body_rect);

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

        let ideal_cy = sy + (app.layout.default_row_height() as f32) * 0.5;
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
    let pending_toggle_collapse = {
        let mut rctx = GridRenderContext {
            ui,
            app,
            pal,
            plan: &plan,
            body_rect,
            overlay_open,
            grid_layer_id,
        };
        draw_header(&mut rctx, header_rect, header_line_h, &vis_sel)
    };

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
        pal,
        ScrollbarLayout {
            total_rect,
            body_rect,
            footer_h,
            max_x: max_scroll_x,
            max_y: max_scroll_y,
        },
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

fn paint_conditional_data_bar(
    painter: &egui::Painter,
    cell_rect: egui::Rect,
    bar: &nestor_view::ConditionalDataBar,
    dark_mode: bool,
) {
    let inner = cell_rect.shrink2(egui::vec2(2.0, 2.5));
    if inner.width() <= 2.0 || inner.height() <= 2.0 {
        return;
    }
    let zero_x = inner.left() + inner.width() * bar.zero_ratio;
    let end_x = (zero_x + inner.width() * bar.value_ratio).clamp(inner.left(), inner.right());
    let (x0, x1) = if end_x >= zero_x {
        (zero_x, end_x)
    } else {
        (end_x, zero_x)
    };
    if x1 - x0 >= 1.0 {
        let bar_rect =
            egui::Rect::from_min_max(egui::pos2(x0, inner.top()), egui::pos2(x1, inner.bottom()));
        let col = EditorApp::to_color32(bar.color);
        let solid_alpha = if dark_mode { 135 } else { 145 };
        match bar.fill {
            nestor_core::DataBarFill::Solid => {
                painter.rect_filled(
                    bar_rect,
                    egui::CornerRadius::same(1),
                    egui::Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), solid_alpha),
                );
            }
            nestor_core::DataBarFill::Gradient => {
                let start_col = egui::Color32::from_rgba_unmultiplied(
                    col.r(),
                    col.g(),
                    col.b(),
                    if dark_mode { 155 } else { 170 },
                );
                let light = egui::Color32::from_rgba_unmultiplied(
                    col.r().saturating_add((255 - col.r()) / 2),
                    col.g().saturating_add((255 - col.g()) / 2),
                    col.b().saturating_add((255 - col.b()) / 2),
                    if dark_mode { 75 } else { 110 },
                );
                let (c_left, c_right) = if bar.value_ratio >= 0.0 {
                    (start_col, light)
                } else {
                    (light, start_col)
                };
                let mut mesh = egui::Mesh::default();
                mesh.vertices.extend_from_slice(&[
                    egui::epaint::Vertex {
                        pos: bar_rect.left_top(),
                        uv: egui::epaint::WHITE_UV,
                        color: c_left,
                    },
                    egui::epaint::Vertex {
                        pos: bar_rect.right_top(),
                        uv: egui::epaint::WHITE_UV,
                        color: c_right,
                    },
                    egui::epaint::Vertex {
                        pos: bar_rect.right_bottom(),
                        uv: egui::epaint::WHITE_UV,
                        color: c_right,
                    },
                    egui::epaint::Vertex {
                        pos: bar_rect.left_bottom(),
                        uv: egui::epaint::WHITE_UV,
                        color: c_left,
                    },
                ]);
                mesh.indices.extend_from_slice(&[0, 1, 2, 0, 2, 3]);
                painter.add(egui::Shape::mesh(mesh));
            }
        }
        if let Some(bc) = bar.border_color {
            painter.rect_stroke(
                bar_rect,
                egui::CornerRadius::same(1),
                egui::Stroke::new(1.0_f32, EditorApp::to_color32(bc)),
                egui::StrokeKind::Inside,
            );
        }
    }
    if bar.zero_ratio > 0.01 && bar.zero_ratio < 0.99 {
        painter.line_segment(
            [
                egui::pos2(zero_x, inner.top()),
                egui::pos2(zero_x, inner.bottom()),
            ],
            egui::Stroke::new(
                1.0_f32,
                egui::Color32::from_rgba_unmultiplied(80, 80, 80, 180),
            ),
        );
    }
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
