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

//! Virtualização nos dois eixos (raízes via Fenwick Tree + clipping intra-faixa O(log k)).
//!
//! Emite apenas faixas, células, barras de registro e pílulas que intersectam o
//! retângulo visível, mantendo o custo de renderização proporcional à janela e não
//! ao tamanho total do documento (`docs/04-grade-layout-e-desempenho.md`).

use crate::columns::{ColumnLayout, LeafKind, RECORD_BAR_WIDTH};
use crate::metrics::LayoutMetrics;
use nestor_core::{CellAddress, ChartId, Document, FieldId, RecordId, ScalarKind, TypeId};
use nestor_view::{ViewCache, ViewState};
use std::collections::HashSet;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CellBounds {
    pub x: f32,
    pub width: f32,
    pub y_top: i64,
    pub height: i64,
}

impl CellBounds {
    #[must_use]
    pub fn range_rect(self, other: Self) -> (f32, f32, i64, i64) {
        (
            self.x.min(other.x),
            (self.x + self.width).max(other.x + other.width),
            self.y_top.min(other.y_top),
            (self.y_top + self.height).max(other.y_top + other.height),
        )
    }

    #[must_use]
    pub fn rect_intersects(
        rect: (f32, f32, i64, i64),
        x: f32,
        width: f32,
        y_top: i64,
        height: i64,
    ) -> bool {
        (x + width) > rect.0 + 0.5
            && x < rect.1 - 0.5
            && (y_top + height) > rect.2
            && y_top < rect.3
    }
}

#[derive(Clone, Debug)]
pub struct VisibleCell {
    pub address: CellAddress,
    pub scalar_kind: ScalarKind,
    pub x: f32,
    pub width: f32,
    pub y_top: i64,
    pub height: i64,
    /// Posição Y ajustada para manter conteúdo do pai visível no topo em faixas muito altas.
    pub sticky_text_y: i64,
    pub depth: usize,
    pub band_index: usize,
}

#[derive(Clone, Debug)]
pub struct VisibleAddSlot {
    pub parent_id: RecordId,
    pub collection_field: FieldId,
    pub child_type: TypeId,
    pub x: f32,
    pub width: f32,
    pub y_top: i64,
    pub height: i64,
}

#[derive(Clone, Debug)]
pub struct VisibleCollapsedBadge {
    pub parent_id: RecordId,
    pub collection_field: FieldId,
    pub count: usize,
    pub x: f32,
    pub width: f32,
    pub y_top: i64,
    pub height: i64,
}

#[derive(Clone, Debug)]
pub struct VisibleBand {
    pub root_id: RecordId,
    pub band_index: usize,
    pub y_top: i64,
    pub height: i64,
    pub body_height: i64,
    pub subtotal_y: Option<i64>,
}

#[derive(Clone, Debug)]
pub struct VisibleRecordBar {
    pub record_id: RecordId,
    pub type_id: TypeId,
    pub parent: Option<(RecordId, FieldId)>,
    pub x: f32,
    pub width: f32,
    pub y_top: i64,
    pub height: i64,
    pub band_index: usize,
}

#[derive(Clone, Debug)]
pub struct VisibleChartCell {
    pub chart_id: ChartId,
    pub record_id: RecordId,
    pub parent: Option<(RecordId, FieldId)>,
    pub type_id: TypeId,
    pub x: f32,
    pub width: f32,
    pub y_top: i64,
    pub height: i64,
    pub band_index: usize,
}

#[derive(Clone, Debug, Default)]
pub struct ViewportPlan {
    pub visible_col_start: usize,
    pub visible_col_end: usize,
    pub bands: Vec<VisibleBand>,
    pub cells: Vec<VisibleCell>,
    pub chart_cells: Vec<VisibleChartCell>,
    pub record_bars: Vec<VisibleRecordBar>,
    pub add_slots: Vec<VisibleAddSlot>,
    pub collapsed_badges: Vec<VisibleCollapsedBadge>,
}

/// Calcula somente blocos/células que intersectam o retângulo visível, com clipping intra-faixa.
#[allow(clippy::too_many_arguments)]
#[must_use]
pub fn compute_viewport(
    doc: &Document,
    view: &ViewState,
    cache: &ViewCache,
    columns: &ColumnLayout,
    metrics: &LayoutMetrics,
    scroll_x: f32,
    scroll_y: f64,
    viewport_w: f32,
    viewport_h: f32,
) -> ViewportPlan {
    let mut plan = ViewportPlan::default();
    let col_range = columns.visible_range(scroll_x, viewport_w, 60.0);
    plan.visible_col_start = col_range.start;
    plan.visible_col_end = col_range.end;

    if cache.visible_roots.is_empty() || col_range.is_empty() || viewport_h <= 0.0 {
        return plan;
    }

    let row_h = metrics.default_row_height;
    let sub_h = metrics.subtotal_height;
    let min_y = (scroll_y.floor() as i64 - row_h).max(0);
    let max_y = (scroll_y + f64::from(viewport_h)).ceil() as i64 + row_h;
    let scroll_y_i64 = scroll_y.max(0.0).floor() as i64;

    let visible_types: HashSet<TypeId> = columns.leaves[col_range.clone()]
        .iter()
        .map(|c| c.owner_type)
        .collect();

    let first_root = metrics.root_fenwick.lower_bound(min_y);
    if first_root >= cache.visible_roots.len() {
        return plan;
    }

    let mut cur_y = metrics.root_fenwick.prefix_sum(first_root);
    for (offset, &root_id) in cache.visible_roots[first_root..].iter().enumerate() {
        if cur_y >= max_y {
            break;
        }
        let band_index = first_root + offset;
        let band_h = metrics.root_heights[band_index];
        let body_h = if metrics.has_root_subtotals {
            (band_h - sub_h).max(row_h)
        } else {
            band_h
        };
        let subtotal_y = if metrics.has_root_subtotals {
            Some(cur_y + body_h)
        } else {
            None
        };

        plan.bands.push(VisibleBand {
            root_id,
            band_index,
            y_top: cur_y,
            height: band_h,
            body_height: body_h,
            subtotal_y,
        });

        emit_record_visible(
            doc,
            view,
            cache,
            columns,
            metrics,
            &col_range,
            &visible_types,
            root_id,
            cur_y,
            body_h,
            band_index,
            min_y,
            max_y,
            scroll_y_i64,
            &mut plan,
        );

        cur_y += band_h;
    }

    plan
}

pub(crate) fn record_y_bounds(
    doc: &Document,
    view: &ViewState,
    cache: &ViewCache,
    metrics: &LayoutMetrics,
    record_id: RecordId,
) -> Option<(i64, i64)> {
    let mut down_steps: Vec<(RecordId, FieldId, RecordId)> = Vec::new();
    let mut cur_id = record_id;
    let mut guard = 0usize;
    while let Some((pid, coll_fid)) = doc.record(cur_id).and_then(|r| r.parent) {
        down_steps.push((pid, coll_fid, cur_id));
        cur_id = pid;
        guard += 1;
        if guard > 64 {
            return None;
        }
    }
    let root_id = cur_id;
    let &root_idx = metrics.root_index.get(&root_id)?;
    let mut cur_y = metrics.root_fenwick.prefix_sum(root_idx);
    let band_h = metrics.root_heights[root_idx];
    let mut cur_h = if metrics.has_root_subtotals {
        (band_h - metrics.subtotal_height).max(metrics.default_row_height)
    } else {
        band_h
    };

    for &(parent_id, coll_fid, child_id) in down_steps.iter().rev() {
        if view.collapsed_blocks.contains(&coll_fid) {
            return None;
        }
        let children = cache.children_for(doc, parent_id, coll_fid);
        let pos = children.iter().position(|&c| c == child_id)?;
        if let Some(prefixes) = metrics.collection_prefix_sums(parent_id, coll_fid) {
            cur_y += prefixes[pos];
            cur_h = prefixes[pos + 1] - prefixes[pos];
        } else {
            for &sib in &children[..pos] {
                cur_y += metrics.record_height(doc, sib);
            }
            cur_h = metrics.record_height(doc, child_id);
        }
    }

    Some((cur_y, cur_h))
}

/// Calcula os limites geométricos de uma única célula em coordenadas de layout sem
/// construir um `ViewportPlan` global (`[D01]`).
#[must_use]
pub fn compute_cell_bounds(
    doc: &Document,
    view: &ViewState,
    cache: &ViewCache,
    columns: &ColumnLayout,
    metrics: &LayoutMetrics,
    addr: CellAddress,
) -> Option<CellBounds> {
    let rec = doc.record(addr.record_id)?;
    let col = columns.leaves.iter().find(|c| {
        c.owner_type == rec.type_id
            && matches!(c.kind, LeafKind::Scalar { field_id, .. } if field_id == addr.field_id)
    })?;
    let (y_top, height) = record_y_bounds(doc, view, cache, metrics, addr.record_id)?;
    Some(CellBounds {
        x: col.x,
        width: col.width,
        y_top,
        height,
    })
}

#[allow(clippy::too_many_arguments)]
fn emit_record_visible(
    doc: &Document,
    view: &ViewState,
    cache: &ViewCache,
    columns: &ColumnLayout,
    metrics: &LayoutMetrics,
    col_range: &std::ops::Range<usize>,
    visible_types: &HashSet<TypeId>,
    record_id: RecordId,
    y_top: i64,
    height: i64,
    band_index: usize,
    min_y: i64,
    max_y: i64,
    scroll_y_i64: i64,
    plan: &mut ViewportPlan,
) {
    let y_bottom = y_top + height;
    if y_bottom <= min_y || y_top >= max_y {
        return;
    }
    let Some(rec) = doc.record(record_id) else {
        return;
    };
    let Some(td) = doc.schema.type_def(rec.type_id) else {
        return;
    };

    if visible_types.contains(&rec.type_id) {
        if let Some(&b_idx) = columns.block_by_type.get(&rec.type_id) {
            let block = &columns.blocks[b_idx];
            if block.has_record_bar {
                plan.record_bars.push(VisibleRecordBar {
                    record_id,
                    type_id: rec.type_id,
                    parent: rec.parent,
                    x: block.x,
                    width: RECORD_BAR_WIDTH,
                    y_top,
                    height,
                    band_index,
                });
            }
        }
        // Mantém o texto da célula pai preso ao topo visível quando a faixa é mais alta que a janela.
        let sticky = y_top
            .max(scroll_y_i64)
            .min((y_bottom - metrics.default_row_height).max(y_top));
        for col in &columns.leaves[col_range.clone()] {
            if col.owner_type == rec.type_id {
                match col.kind {
                    LeafKind::Scalar {
                        field_id,
                        scalar_kind,
                        ..
                    } => {
                        plan.cells.push(VisibleCell {
                            address: CellAddress::new(record_id, field_id),
                            scalar_kind,
                            x: col.x,
                            width: col.width,
                            y_top,
                            height,
                            sticky_text_y: sticky,
                            depth: col.depth,
                            band_index,
                        });
                    }
                    LeafKind::SiblingChart { chart_id, .. } => {
                        plan.chart_cells.push(VisibleChartCell {
                            chart_id,
                            record_id,
                            parent: rec.parent,
                            type_id: rec.type_id,
                            x: col.x,
                            width: col.width,
                            y_top,
                            height,
                            band_index,
                        });
                    }
                    _ => {}
                }
            }
        }
    }

    for f in td.list_fields() {
        let Some(child_tid) = f.list_item_type() else {
            continue;
        };
        if view.collapsed_blocks.contains(&f.id) {
            if visible_types.contains(&child_tid) {
                for col in &columns.leaves[col_range.clone()] {
                    if let LeafKind::CollapsedBlock {
                        collection_field, ..
                    } = col.kind
                    {
                        if collection_field == f.id {
                            let count = cache.children_for(doc, record_id, f.id).len();
                            plan.collapsed_badges.push(VisibleCollapsedBadge {
                                parent_id: record_id,
                                collection_field: f.id,
                                count,
                                x: col.x,
                                width: col.width,
                                y_top,
                                height,
                            });
                        }
                    }
                }
            }
            continue;
        }

        let children = cache.children_for(doc, record_id, f.id);
        if children.is_empty() {
            // Emite espaço "+ Adicionar filho" ocupando a largura do bloco filho (sem barra do registro).
            if columns.leaves[col_range.clone()]
                .iter()
                .any(|c| c.owner_type == child_tid)
            {
                if let Some(&b_idx) = columns.block_by_type.get(&child_tid) {
                    let block = &columns.blocks[b_idx];
                    plan.add_slots.push(VisibleAddSlot {
                        parent_id: record_id,
                        collection_field: f.id,
                        child_type: child_tid,
                        x: block.x,
                        width: block.width,
                        y_top,
                        height: metrics.default_row_height.min(height),
                    });
                }
            }
            continue;
        }

        // Clipping intra-faixa: usar prefixos se disponíveis para pular O(log k) filhos fora da tela.
        if let Some(prefixes) = metrics.collection_prefix_sums(record_id, f.id) {
            let local_min = (min_y - y_top).max(0);
            let start_idx = prefixes
                .partition_point(|&p| p <= local_min)
                .saturating_sub(1);
            let mut child_y = y_top + prefixes[start_idx];
            for (idx, &cid) in children[start_idx..].iter().enumerate() {
                if child_y >= max_y {
                    break;
                }
                let ch = prefixes[start_idx + idx + 1] - prefixes[start_idx + idx];
                emit_record_visible(
                    doc,
                    view,
                    cache,
                    columns,
                    metrics,
                    col_range,
                    visible_types,
                    cid,
                    child_y,
                    ch,
                    band_index,
                    min_y,
                    max_y,
                    scroll_y_i64,
                    plan,
                );
                child_y += ch;
            }
        } else {
            let mut child_y = y_top;
            for &cid in children {
                if child_y >= max_y {
                    break;
                }
                let ch = metrics.record_height(doc, cid);
                if child_y + ch > min_y {
                    emit_record_visible(
                        doc,
                        view,
                        cache,
                        columns,
                        metrics,
                        col_range,
                        visible_types,
                        cid,
                        child_y,
                        ch,
                        band_index,
                        min_y,
                        max_y,
                        scroll_y_i64,
                        plan,
                    );
                }
                child_y += ch;
            }
        }
    }
}
