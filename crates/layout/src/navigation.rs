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

//! Hit testing e navegação geométrica por direção visual com memória de linha/coluna âncora.
//!
//! A navegação por setas segue o alinhamento visual `(x, y)` na grade, não a ordem
//! lógica da árvore: células pai podem ser mais altas que seus filhos, então `AnchorMemory`
//! preserva a linha/coluna âncora ao atravessar blocos (`docs/02-interface-e-interacao.md`).

use crate::columns::{ColumnLayout, LeafKind};
use crate::metrics::LayoutMetrics;
use crate::viewport::{
    compute_cell_bounds, compute_viewport, record_y_bounds, ViewportPlan, VisibleRecordBar,
};
use nestor_core::{CellAddress, Document, FieldId, RecordId, TypeId};
use nestor_view::{ViewCache, ViewState};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GridTarget {
    Cell(CellAddress),
    AddChildSlot {
        parent_id: RecordId,
        collection_field: FieldId,
        child_type: TypeId,
    },
    CollapsedBadge {
        parent_id: RecordId,
        collection_field: FieldId,
    },
}

/// Memória da linha e coluna âncora durante navegação pelo teclado.
#[derive(Copy, Clone, Debug, Default)]
pub struct AnchorMemory {
    pub anchor_y: Option<i64>,
    pub anchor_x: Option<f32>,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum MoveDirection {
    Left,
    Right,
    Up,
    Down,
    JumpLeft,
    JumpRight,
    JumpUp,
    JumpDown,
    Tab,
    BackTab,
    Home,
    End,
    DocHome,
    DocEnd,
    PageUp,
    PageDown,
}

/// Localiza o alvo sob a coordenada `(x, y)` relativa ao corpo da grade.
#[must_use]
pub fn hit_test(plan: &ViewportPlan, x: f32, y: f64) -> Option<GridTarget> {
    let y_i = y.floor() as i64;
    for slot in &plan.add_slots {
        if x >= slot.x
            && x <= slot.x + slot.width
            && y_i >= slot.y_top
            && y_i < slot.y_top + slot.height
        {
            return Some(GridTarget::AddChildSlot {
                parent_id: slot.parent_id,
                collection_field: slot.collection_field,
                child_type: slot.child_type,
            });
        }
    }
    for badge in &plan.collapsed_badges {
        if x >= badge.x
            && x <= badge.x + badge.width
            && y_i >= badge.y_top
            && y_i < badge.y_top + badge.height
        {
            return Some(GridTarget::CollapsedBadge {
                parent_id: badge.parent_id,
                collection_field: badge.collection_field,
            });
        }
    }
    for cell in &plan.cells {
        if x >= cell.x
            && x <= cell.x + cell.width
            && y_i >= cell.y_top
            && y_i < cell.y_top + cell.height
        {
            return Some(GridTarget::Cell(cell.address));
        }
    }
    None
}

/// Localiza a barra do registro sob `(x, y)` e indica se o ponteiro está na borda inferior de redimensionamento.
#[must_use]
pub fn hit_test_record_bar(
    plan: &ViewportPlan,
    x: f32,
    y: f64,
) -> Option<(&VisibleRecordBar, bool)> {
    // Prioridade para borda inferior de redimensionamento de altura.
    for bar in &plan.record_bars {
        if x >= bar.x && x <= bar.x + bar.width {
            let bottom = (bar.y_top + bar.height) as f64;
            if (y - bottom).abs() <= 3.5 {
                return Some((bar, true));
            }
        }
    }
    for bar in &plan.record_bars {
        if x >= bar.x
            && x <= bar.x + bar.width
            && y >= bar.y_top as f64
            && y < (bar.y_top + bar.height) as f64
        {
            return Some((bar, false));
        }
    }
    None
}

#[derive(Clone, Debug)]
struct NavItem {
    target: GridTarget,
    x: f32,
    width: f32,
    y_top: i64,
    height: i64,
}

/// Calcula o próximo alvo de foco por direção visual usando memória de âncora.
///
/// Gera um `ViewportPlan` local centrado no alvo atual para decidir o próximo foco
/// pelas coordenadas reais, mantendo custo independente do total de registros.
#[allow(clippy::too_many_arguments)]
#[must_use]
pub fn move_visual(
    doc: &Document,
    view: &ViewState,
    cache: &ViewCache,
    columns: &ColumnLayout,
    metrics: &LayoutMetrics,
    current: Option<&GridTarget>,
    dir: MoveDirection,
    anchor: &mut AnchorMemory,
    page_height: f32,
) -> Option<(GridTarget, i64, f32)> {
    if cache.visible_roots.is_empty() || columns.leaves.is_empty() {
        return None;
    }

    match dir {
        MoveDirection::DocHome => {
            let root = cache.visible_roots[0];
            for col in &columns.leaves {
                if let LeafKind::Scalar { field_id, .. } = col.kind {
                    if col.owner_type == doc.schema.root_type {
                        anchor.anchor_y = Some(0);
                        anchor.anchor_x = Some(col.x + col.width * 0.5);
                        return Some((
                            GridTarget::Cell(CellAddress::new(root, field_id)),
                            0,
                            col.x,
                        ));
                    }
                }
            }
            return None;
        }
        MoveDirection::DocEnd => {
            let last_idx = cache.visible_roots.len() - 1;
            let total_h = metrics.root_fenwick.total();
            let win_y = (total_h as f64 - f64::from(page_height.max(300.0))).max(0.0);
            let plan = compute_viewport(
                doc,
                view,
                cache,
                columns,
                metrics,
                0.0,
                win_y,
                columns.total_width + 100.0,
                page_height.max(300.0) + 100.0,
            );
            let items = collect_nav_items(&plan);
            if let Some(last) = items
                .iter()
                .max_by(|a, b| a.y_top.cmp(&b.y_top).then(a.x.total_cmp(&b.x)))
            {
                anchor.anchor_y = Some(last.y_top + metrics.default_row_height / 2);
                anchor.anchor_x = Some(last.x + last.width * 0.5);
                return Some((last.target.clone(), last.y_top, last.x));
            }
            let _ = last_idx;
            return None;
        }
        MoveDirection::JumpUp | MoveDirection::JumpDown => {
            if let Some(target) = current {
                if let Some(res) = jump_vertical_column(
                    doc,
                    view,
                    cache,
                    columns,
                    metrics,
                    target,
                    dir == MoveDirection::JumpDown,
                    anchor,
                ) {
                    return Some(res);
                }
            }
        }
        _ => {}
    }

    // Estima o Y atual para gerar uma janela local suficientemente ampla para navegação.
    let cur_y_est = current
        .and_then(|t| estimate_target_y(doc, view, cache, metrics, t))
        .unwrap_or(0);
    let win_h = page_height.max(400.0) * 2.0 + 400.0;
    let win_y = (cur_y_est as f64 - f64::from(win_h) * 0.45).max(0.0);
    let plan = compute_viewport(
        doc,
        view,
        cache,
        columns,
        metrics,
        0.0,
        win_y,
        columns.total_width + 200.0,
        win_h,
    );
    let items = collect_nav_items(&plan);
    if items.is_empty() {
        return None;
    }

    let cur_item = current
        .and_then(|t| items.iter().find(|i| &i.target == t))
        .cloned()
        .unwrap_or_else(|| items[0].clone());

    let cur_anchor_y = anchor
        .anchor_y
        .unwrap_or(cur_item.y_top + metrics.default_row_height / 2);
    let cur_anchor_x = anchor.anchor_x.unwrap_or(cur_item.x + cur_item.width * 0.5);

    let chosen = match dir {
        MoveDirection::Left | MoveDirection::Right => {
            let going_right = dir == MoveDirection::Right;
            // Atualiza âncora Y apenas se ainda não estava fixada.
            anchor.anchor_y = Some(cur_anchor_y);
            // Procura células à direita/esquerda que cobrem `cur_anchor_y`; se não houver na linha, pega a mais próxima em Y.
            let mut candidates: Vec<&NavItem> = items
                .iter()
                .filter(|it| {
                    if going_right {
                        it.x > cur_item.x + 1.0
                    } else {
                        it.x + 1.0 < cur_item.x
                    }
                })
                .collect();

            candidates.sort_by(|a, b| {
                let a_covers = cur_anchor_y >= a.y_top && cur_anchor_y < a.y_top + a.height;
                let b_covers = cur_anchor_y >= b.y_top && cur_anchor_y < b.y_top + b.height;
                b_covers
                    .cmp(&a_covers)
                    .then_with(|| {
                        let da = (a.x - cur_item.x).abs();
                        let db = (b.x - cur_item.x).abs();
                        da.total_cmp(&db)
                    })
                    .then_with(|| {
                        let dya = (a.y_top + a.height / 2 - cur_anchor_y).abs();
                        let dyb = (b.y_top + b.height / 2 - cur_anchor_y).abs();
                        dya.cmp(&dyb)
                    })
            });
            candidates.into_iter().next().cloned().inspect(|it| {
                anchor.anchor_x = Some(it.x + it.width * 0.5);
            })
        }
        MoveDirection::Up | MoveDirection::Down => {
            let going_down = dir == MoveDirection::Down;
            anchor.anchor_x = Some(cur_anchor_x);
            let mut candidates: Vec<&NavItem> = items
                .iter()
                .filter(|it| {
                    if going_down {
                        it.y_top >= cur_item.y_top + cur_item.height
                    } else {
                        it.y_top + it.height <= cur_item.y_top
                    }
                })
                .collect();

            candidates.sort_by(|a, b| {
                let a_covers_x = cur_anchor_x >= a.x && cur_anchor_x <= a.x + a.width;
                let b_covers_x = cur_anchor_x >= b.x && cur_anchor_x <= b.x + b.width;
                b_covers_x
                    .cmp(&a_covers_x)
                    .then_with(|| {
                        let dya = if going_down {
                            a.y_top - (cur_item.y_top + cur_item.height)
                        } else {
                            cur_item.y_top - (a.y_top + a.height)
                        };
                        let dyb = if going_down {
                            b.y_top - (cur_item.y_top + cur_item.height)
                        } else {
                            cur_item.y_top - (b.y_top + b.height)
                        };
                        dya.cmp(&dyb)
                    })
                    .then_with(|| {
                        let dxa = (a.x + a.width * 0.5 - cur_anchor_x).abs();
                        let dxb = (b.x + b.width * 0.5 - cur_anchor_x).abs();
                        dxa.total_cmp(&dxb)
                    })
            });
            candidates.into_iter().next().cloned().inspect(|it| {
                let clamped_y =
                    (it.y_top + metrics.default_row_height / 2).min(it.y_top + it.height - 1);
                anchor.anchor_y = Some(clamped_y);
            })
        }
        MoveDirection::PageUp | MoveDirection::PageDown => {
            let delta = (page_height as i64).max(metrics.default_row_height * 4);
            let target_y = if dir == MoveDirection::PageDown {
                (cur_anchor_y + delta).min(metrics.root_fenwick.total().saturating_sub(1))
            } else {
                (cur_anchor_y - delta).max(0)
            };
            anchor.anchor_x = Some(cur_anchor_x);
            anchor.anchor_y = Some(target_y);
            let page_plan = compute_viewport(
                doc,
                view,
                cache,
                columns,
                metrics,
                0.0,
                (target_y as f64 - 120.0).max(0.0),
                columns.total_width + 100.0,
                360.0,
            );
            let page_items = collect_nav_items(&page_plan);
            page_items.into_iter().min_by(|a, b| {
                let a_cx = cur_anchor_x >= a.x && cur_anchor_x <= a.x + a.width;
                let b_cx = cur_anchor_x >= b.x && cur_anchor_x <= b.x + b.width;
                b_cx.cmp(&a_cx).then_with(|| {
                    let dya = (a.y_top - target_y).abs();
                    let dyb = (b.y_top - target_y).abs();
                    dya.cmp(&dyb)
                })
            })
        }
        MoveDirection::Home | MoveDirection::End => {
            let is_home = dir == MoveDirection::Home;
            let row_items: Vec<&NavItem> = items
                .iter()
                .filter(|it| cur_anchor_y >= it.y_top && cur_anchor_y < it.y_top + it.height)
                .collect();
            let pick = if is_home {
                row_items.into_iter().min_by(|a, b| a.x.total_cmp(&b.x))
            } else {
                row_items.into_iter().max_by(|a, b| a.x.total_cmp(&b.x))
            };
            pick.cloned().inspect(|it| {
                anchor.anchor_x = Some(it.x + it.width * 0.5);
            })
        }
        MoveDirection::Tab | MoveDirection::BackTab => {
            let forward = dir == MoveDirection::Tab;
            let mut sorted = items;
            sorted.sort_by(|a, b| a.y_top.cmp(&b.y_top).then_with(|| a.x.total_cmp(&b.x)));
            if let Some(pos) = sorted.iter().position(|it| it == &cur_item) {
                let next = if forward {
                    sorted.get(pos + 1).cloned()
                } else if pos > 0 {
                    sorted.get(pos - 1).cloned()
                } else {
                    None
                };
                next.inspect(|it| {
                    anchor.anchor_x = Some(it.x + it.width * 0.5);
                    anchor.anchor_y = Some(it.y_top + metrics.default_row_height / 2);
                })
            } else {
                None
            }
        }
        MoveDirection::JumpLeft | MoveDirection::JumpRight => {
            let going_right = dir == MoveDirection::JumpRight;
            anchor.anchor_y = Some(cur_anchor_y);
            let mut row_items: Vec<NavItem> = items
                .into_iter()
                .filter(|it| cur_anchor_y >= it.y_top && cur_anchor_y < it.y_top + it.height)
                .collect();
            row_items.sort_by(|a, b| a.x.total_cmp(&b.x));
            if let Some(cur_pos) = row_items.iter().position(|it| it == &cur_item).or_else(|| {
                row_items
                    .iter()
                    .position(|it| (it.x - cur_item.x).abs() < 1.0)
            }) {
                let picked =
                    excel_jump_target_index(row_items.len(), cur_pos, going_right, |idx| {
                        cell_has_data(doc, cache, &row_items[idx].target)
                    });
                picked.map(|idx| row_items.swap_remove(idx)).inspect(|it| {
                    anchor.anchor_x = Some(it.x + it.width * 0.5);
                })
            } else {
                None
            }
        }
        MoveDirection::JumpUp | MoveDirection::JumpDown => {
            let going_down = dir == MoveDirection::JumpDown;
            anchor.anchor_x = Some(cur_anchor_x);
            let mut col_items: Vec<NavItem> = items
                .into_iter()
                .filter(|it| cur_anchor_x >= it.x && cur_anchor_x <= it.x + it.width)
                .collect();
            col_items.sort_by_key(|it| it.y_top);
            if let Some(cur_pos) = col_items.iter().position(|it| it == &cur_item) {
                let picked = excel_jump_target_index(col_items.len(), cur_pos, going_down, |idx| {
                    cell_has_data(doc, cache, &col_items[idx].target)
                });
                picked.map(|idx| col_items.swap_remove(idx)).inspect(|it| {
                    let clamped_y =
                        (it.y_top + metrics.default_row_height / 2).min(it.y_top + it.height - 1);
                    anchor.anchor_y = Some(clamped_y);
                })
            } else {
                None
            }
        }
        MoveDirection::DocHome | MoveDirection::DocEnd => None,
    };

    chosen.map(|it| (it.target, it.y_top, it.x))
}

impl PartialEq for NavItem {
    fn eq(&self, other: &Self) -> bool {
        self.target == other.target
    }
}

fn collect_nav_items(plan: &ViewportPlan) -> Vec<NavItem> {
    let mut out = Vec::with_capacity(plan.cells.len() + plan.add_slots.len());
    for c in &plan.cells {
        out.push(NavItem {
            target: GridTarget::Cell(c.address),
            x: c.x,
            width: c.width,
            y_top: c.y_top,
            height: c.height,
        });
    }
    for s in &plan.add_slots {
        out.push(NavItem {
            target: GridTarget::AddChildSlot {
                parent_id: s.parent_id,
                collection_field: s.collection_field,
                child_type: s.child_type,
            },
            x: s.x,
            width: s.width,
            y_top: s.y_top,
            height: s.height,
        });
    }
    out
}

fn cell_has_data(doc: &Document, cache: &ViewCache, target: &GridTarget) -> bool {
    match target {
        GridTarget::Cell(addr) => !cache.eval_cell_as_value(doc, *addr).is_null(),
        GridTarget::AddChildSlot { .. } | GridTarget::CollapsedBadge { .. } => false,
    }
}

fn excel_jump_target_index<F>(
    len: usize,
    cur: usize,
    forward: bool,
    mut has_data: F,
) -> Option<usize>
where
    F: FnMut(usize) -> bool,
{
    if len == 0 || cur >= len {
        return None;
    }
    let step: isize = if forward { 1 } else { -1 };
    let next_i = cur as isize + step;
    if next_i < 0 || next_i >= len as isize {
        return None;
    }
    let next = next_i as usize;
    let cur_filled = has_data(cur);
    let next_filled = has_data(next);
    if cur_filled && next_filled {
        let mut last = next;
        let mut idx = next as isize + step;
        while idx >= 0 && idx < len as isize && has_data(idx as usize) {
            last = idx as usize;
            idx += step;
        }
        Some(last)
    } else {
        let mut idx = next as isize;
        while idx >= 0 && idx < len as isize {
            if has_data(idx as usize) {
                return Some(idx as usize);
            }
            idx += step;
        }
        Some(if forward { len - 1 } else { 0 })
    }
}

#[allow(clippy::too_many_arguments)]
fn jump_vertical_column(
    doc: &Document,
    view: &ViewState,
    cache: &ViewCache,
    columns: &ColumnLayout,
    metrics: &LayoutMetrics,
    current: &GridTarget,
    going_down: bool,
    anchor: &mut AnchorMemory,
) -> Option<(GridTarget, i64, f32)> {
    let GridTarget::Cell(addr) = *current else {
        return None;
    };
    let rec = doc.record(addr.record_id)?;
    let col = columns.leaves.iter().find(|c| {
        c.owner_type == rec.type_id
            && matches!(c.kind, LeafKind::Scalar { field_id, .. } if field_id == addr.field_id)
    })?;
    anchor.anchor_x = Some(col.x + col.width * 0.5);

    if rec.type_id == doc.schema.root_type {
        let &cur_idx = metrics.root_index.get(&addr.record_id)?;
        let target_idx =
            excel_jump_target_index(cache.visible_roots.len(), cur_idx, going_down, |i| {
                let rid = cache.visible_roots[i];
                !cache
                    .eval_cell_as_value(doc, CellAddress::new(rid, addr.field_id))
                    .is_null()
            })?;
        let target_rid = cache.visible_roots[target_idx];
        let y_top = metrics.root_fenwick.prefix_sum(target_idx);
        let h = metrics.root_heights[target_idx];
        anchor.anchor_y = Some((y_top + metrics.default_row_height / 2).min(y_top + h - 1));
        return Some((
            GridTarget::Cell(CellAddress::new(target_rid, addr.field_id)),
            y_top,
            col.x,
        ));
    }

    let (parent_id, coll_field) = rec.parent?;
    let siblings = cache.children_for(doc, parent_id, coll_field);
    let cur_pos = siblings.iter().position(|&id| id == addr.record_id)?;
    if let Some(target_pos) = excel_jump_target_index(siblings.len(), cur_pos, going_down, |i| {
        !cache
            .eval_cell_as_value(doc, CellAddress::new(siblings[i], addr.field_id))
            .is_null()
    }) {
        let target_rid = siblings[target_pos];
        let bounds = compute_cell_bounds(
            doc,
            view,
            cache,
            columns,
            metrics,
            CellAddress::new(target_rid, addr.field_id),
        )?;
        anchor.anchor_y = Some(
            (bounds.y_top + metrics.default_row_height / 2).min(bounds.y_top + bounds.height - 1),
        );
        return Some((
            GridTarget::Cell(CellAddress::new(target_rid, addr.field_id)),
            bounds.y_top,
            bounds.x,
        ));
    }

    // Na extremidade da coleção filha do pai atual: salta para o próximo registro visível do mesmo tipo.
    let root_id = doc.root_ancestor(addr.record_id)?;
    let &root_idx = metrics.root_index.get(&root_id)?;
    let mut visible_same_type = Vec::new();
    let step: isize = if going_down { 1 } else { -1 };
    let mut r_idx = root_idx as isize + step;
    while r_idx >= 0 && (r_idx as usize) < cache.visible_roots.len() {
        let candidate_root = cache.visible_roots[r_idx as usize];
        collect_visible_descendants_of_type(
            doc,
            view,
            cache,
            candidate_root,
            rec.type_id,
            &mut visible_same_type,
        );
        if !going_down {
            visible_same_type.reverse();
        }
        if let Some(&picked_rid) = visible_same_type.iter().find(|&&rid| {
            !cache
                .eval_cell_as_value(doc, CellAddress::new(rid, addr.field_id))
                .is_null()
        }) {
            let bounds = compute_cell_bounds(
                doc,
                view,
                cache,
                columns,
                metrics,
                CellAddress::new(picked_rid, addr.field_id),
            )?;
            anchor.anchor_y = Some(
                (bounds.y_top + metrics.default_row_height / 2)
                    .min(bounds.y_top + bounds.height - 1),
            );
            return Some((
                GridTarget::Cell(CellAddress::new(picked_rid, addr.field_id)),
                bounds.y_top,
                bounds.x,
            ));
        }
        visible_same_type.clear();
        r_idx += step;
    }

    None
}

fn collect_visible_descendants_of_type(
    doc: &Document,
    view: &ViewState,
    cache: &ViewCache,
    record_id: RecordId,
    target_type: TypeId,
    out: &mut Vec<RecordId>,
) {
    let Some(rec) = doc.record(record_id) else {
        return;
    };
    if rec.type_id == target_type {
        out.push(record_id);
    }
    if let Some(td) = doc.schema.type_def(rec.type_id) {
        for f in &td.fields {
            if f.list_item_type().is_some() && !view.collapsed_blocks.contains(&f.id) {
                for &cid in cache.children_for(doc, record_id, f.id) {
                    collect_visible_descendants_of_type(doc, view, cache, cid, target_type, out);
                }
            }
        }
    }
}

fn estimate_target_y(
    doc: &Document,
    view: &ViewState,
    cache: &ViewCache,
    metrics: &LayoutMetrics,
    target: &GridTarget,
) -> Option<i64> {
    let rid = match target {
        GridTarget::Cell(addr) => addr.record_id,
        GridTarget::AddChildSlot { parent_id, .. }
        | GridTarget::CollapsedBadge { parent_id, .. } => *parent_id,
    };
    if let Some((y_top, _)) = record_y_bounds(doc, view, cache, metrics, rid) {
        return Some(y_top);
    }
    let root_id = doc.root_ancestor(rid)?;
    let idx = *metrics.root_index.get(&root_id)?;
    Some(metrics.root_fenwick.prefix_sum(idx))
}
