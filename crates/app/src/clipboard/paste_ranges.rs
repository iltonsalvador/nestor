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

//! Planejamento de colagem para intervalos (`VisualRange`, `MultiRanges`) e célula âncora.

use super::copy::{visible_records_in_display_order, visible_scalar_leaves};
use super::model::{PasteError, PasteSpecialMode, PasteTypeIssue};
use super::paste::{
    apply_entry_to_cell, can_compile_formula, validate_source_entry, PasteAccumulator,
    PasteContext, SourceEntry, SourceGrid,
};
use nestor_core::{
    CellAddress, CellOverride, DataOp, Document, FieldId, FormatOp, Operation, RecordId,
    RecordSubtree, ScalarKind, TypeId, Value,
};
use nestor_layout::CellBounds;
use nestor_view::CellRange;
use std::collections::{BTreeMap, HashMap, HashSet};

/// Resolve a grade visual `[linha][coluna]` de um `CellRange` (sem duplicar células de pai).
pub(super) fn resolve_range_grid(
    ctx: &PasteContext<'_>,
    range: CellRange,
) -> Option<Vec<Vec<Option<CellAddress>>>> {
    let a_b = ctx
        .layout
        .cell_bounds(ctx.doc, ctx.view, ctx.cache, range.anchor)?;
    let f_b = ctx
        .layout
        .cell_bounds(ctx.doc, ctx.view, ctx.cache, range.focus)?;
    let rect = a_b.range_rect(f_b);
    let vp_h = ((rect.3 - rect.2).max(24) as f32) + 48.0;
    let vp_w = ((rect.1 - rect.0).max(48.0)) + 48.0;
    let plan = ctx.layout.viewport(
        ctx.doc,
        ctx.view,
        ctx.cache,
        (rect.0 - 16.0).max(0.0),
        (rect.2.saturating_sub(16)) as f64,
        vp_w,
        vp_h,
    );

    let matched: Vec<_> = plan
        .cells
        .iter()
        .filter(|c| CellBounds::rect_intersects(rect, c.x, c.width, c.y_top, c.height))
        .collect();
    if matched.is_empty() {
        return None;
    }

    let col_index = build_column_x_index(&matched);
    let ncols = col_index.len();
    let mut by_y: BTreeMap<i64, Vec<&nestor_layout::VisibleCell>> = BTreeMap::new();
    for c in matched {
        by_y.entry(c.y_top).or_default().push(c);
    }

    let rows = by_y
        .into_values()
        .map(|cells| {
            let mut row = vec![None; ncols];
            for c in cells {
                if let Some(&ci) = col_index.get(&c.address.field_id) {
                    row[ci] = Some(c.address);
                }
            }
            row
        })
        .collect();
    Some(rows)
}

fn build_column_x_index(cells: &[&nestor_layout::VisibleCell]) -> HashMap<FieldId, usize> {
    let mut col_xs: Vec<(FieldId, f32)> = Vec::new();
    let mut seen_fids = HashSet::new();
    for c in cells {
        if seen_fids.insert(c.address.field_id) {
            col_xs.push((c.address.field_id, c.x));
        }
    }
    col_xs.sort_by(|a, b| a.1.total_cmp(&b.1));
    col_xs
        .into_iter()
        .enumerate()
        .map(|(i, (fid, _))| (fid, i))
        .collect()
}

pub(super) fn plan_paste_visual_range(
    ctx: &PasteContext<'_>,
    grid: &SourceGrid,
    anchor: CellAddress,
    focus: CellAddress,
    mode: PasteSpecialMode,
    acc: &mut PasteAccumulator,
) -> Result<(), PasteError> {
    let Some(dst_rows) = resolve_range_grid(ctx, CellRange::new(anchor, focus)) else {
        return plan_paste_from_anchor(ctx, grid, focus, mode, acc);
    };
    let dst_r = dst_rows.len();
    let dst_c = dst_rows.iter().map(Vec::len).max().unwrap_or(0);
    let src_r = grid.nrows();
    let src_c = grid.ncols();

    if grid.is_single() {
        fill_range_single(ctx, grid, &dst_rows, mode, acc);
        return Ok(());
    }

    if dst_r >= src_r && dst_c >= src_c && dst_r % src_r == 0 && dst_c % src_c == 0 {
        tile_range_grid(ctx, grid, &dst_rows, mode, acc);
        return Ok(());
    }

    let top_left = dst_rows
        .first()
        .and_then(|r| r.iter().flatten().next().copied())
        .unwrap_or(focus);
    plan_paste_from_anchor(ctx, grid, top_left, mode, acc)
}

fn fill_range_single(
    ctx: &PasteContext<'_>,
    grid: &SourceGrid,
    dst_rows: &[Vec<Option<CellAddress>>],
    mode: PasteSpecialMode,
    acc: &mut PasteAccumulator,
) {
    let Some(entry) = grid.single_entry() else {
        return;
    };
    for row in dst_rows {
        for addr in row.iter().flatten() {
            apply_entry_to_cell(ctx, entry, *addr, mode, grid.is_internal, acc);
        }
    }
}

fn tile_range_grid(
    ctx: &PasteContext<'_>,
    grid: &SourceGrid,
    dst_rows: &[Vec<Option<CellAddress>>],
    mode: PasteSpecialMode,
    acc: &mut PasteAccumulator,
) {
    let src_r = grid.nrows();
    let src_c = grid.ncols();
    for (r_idx, row) in dst_rows.iter().enumerate() {
        for (c_idx, addr_opt) in row.iter().enumerate() {
            if let (Some(addr), Some(entry)) =
                (addr_opt, grid.entry_at(r_idx % src_r, c_idx % src_c))
            {
                apply_entry_to_cell(ctx, entry, *addr, mode, grid.is_internal, acc);
            }
        }
    }
}

pub(super) fn plan_paste_multi_ranges(
    ctx: &PasteContext<'_>,
    grid: &SourceGrid,
    ranges: &[CellRange],
    mode: PasteSpecialMode,
    acc: &mut PasteAccumulator,
) -> Result<(), PasteError> {
    if ranges.is_empty() {
        return Err(PasteError::NoEditableTarget);
    }
    if ranges.len() == 1 {
        return plan_paste_visual_range(ctx, grid, ranges[0].anchor, ranges[0].focus, mode, acc);
    }
    for &r in ranges {
        if grid.is_single() {
            plan_paste_visual_range(ctx, grid, r.anchor, r.focus, mode, acc)?;
            continue;
        }
        if let Some(dst_rows) = resolve_range_grid(ctx, r) {
            let dst_r = dst_rows.len();
            let dst_c = dst_rows.iter().map(Vec::len).max().unwrap_or(0);
            if dst_r % grid.nrows() == 0 && dst_c % grid.ncols() == 0 {
                plan_paste_visual_range(ctx, grid, r.anchor, r.focus, mode, acc)?;
            } else {
                return Err(PasteError::IncompatibleShape {
                    source_shape: format!("{}×{}", grid.nrows(), grid.ncols()),
                    target_shape: format!("{dst_r}×{dst_c}"),
                });
            }
        }
    }
    Ok(())
}

/// Encontra o registro ancestral de `record_id` pertencente a `target_type`.
fn find_ancestor_of_type(
    doc: &Document,
    record_id: RecordId,
    target_type: TypeId,
) -> Option<RecordId> {
    let mut cur = Some(record_id);
    let mut guard = 0usize;
    while let Some(rid) = cur {
        let rec = doc.record(rid)?;
        if rec.type_id == target_type {
            return Some(rid);
        }
        cur = rec.parent.map(|(pid, _)| pid);
        guard += 1;
        if guard > 64 {
            break;
        }
    }
    None
}

fn resolve_anchor_rows(
    ctx: &PasteContext<'_>,
    start_cell: CellAddress,
    row_type: TypeId,
    dst_cols: &[(TypeId, FieldId)],
) -> Option<(Vec<RecordId>, usize)> {
    let start_rec = ctx.doc.record(start_cell.record_id)?;
    let same_child_block = start_rec.type_id == row_type
        && start_rec.parent.is_some()
        && dst_cols.iter().all(|&(tid, _)| tid == row_type);

    let all_vis = if same_child_block {
        let (pid, cfid) = start_rec.parent?;
        ctx.cache.children_for(ctx.doc, pid, cfid).to_vec()
    } else {
        visible_records_in_display_order(ctx.doc, ctx.view, ctx.cache, row_type)
    };

    let start_idx = if row_type == start_rec.type_id {
        all_vis.iter().position(|&id| id == start_cell.record_id)?
    } else {
        all_vis.iter().position(|&id| {
            find_ancestor_of_type(ctx.doc, id, start_rec.type_id) == Some(start_cell.record_id)
        })?
    };
    Some((all_vis, start_idx))
}

/// Cola a partir de uma célula ativa, mapeando colunas de níveis diferentes ao registro
/// do seu próprio nível e criando linhas faltantes no pai da última linha de destino.
pub(super) fn plan_paste_from_anchor(
    ctx: &PasteContext<'_>,
    grid: &SourceGrid,
    start_cell: CellAddress,
    mode: PasteSpecialMode,
    acc: &mut PasteAccumulator,
) -> Result<(), PasteError> {
    let start_rec = ctx
        .doc
        .record(start_cell.record_id)
        .ok_or(PasteError::NoEditableTarget)?;
    let leaves = visible_scalar_leaves(ctx.layout);
    let start_col_idx = leaves
        .iter()
        .position(|&(_, fid, _)| fid == start_cell.field_id)
        .ok_or(PasteError::NoEditableTarget)?;

    let dst_cols: Vec<(TypeId, FieldId)> = leaves[start_col_idx..]
        .iter()
        .take(grid.ncols())
        .map(|&(tid, fid, _)| (tid, fid))
        .collect();
    if dst_cols.is_empty() {
        return Err(PasteError::NoEditableTarget);
    }

    let row_type = dst_cols
        .iter()
        .map(|&(tid, _)| tid)
        .max_by_key(|&tid| ctx.doc.schema.block_path(tid).len())
        .unwrap_or(start_rec.type_id);

    let (all_vis, start_row_idx) = resolve_anchor_rows(ctx, start_cell, row_type, &dst_cols)
        .ok_or(PasteError::NoEditableTarget)?;

    let existing_count = grid.nrows().min(all_vis.len() - start_row_idx);
    paste_existing_anchor_rows(
        ctx,
        grid,
        &all_vis[start_row_idx..start_row_idx + existing_count],
        &dst_cols,
        row_type,
        mode,
        acc,
    );

    let extra_needed = grid.nrows().saturating_sub(existing_count);
    if extra_needed > 0 && mode != PasteSpecialMode::FormatOnly {
        let last_existing = all_vis[start_row_idx + existing_count.saturating_sub(1)];
        let target_parent = ctx.doc.record(last_existing).and_then(|r| r.parent);
        let spec = ExtraRowsSpec {
            dst_cols: &dst_cols,
            row_type,
            target_parent,
            start_row: existing_count,
            mode,
        };
        create_extra_rows_for_paste(ctx, grid, spec, acc);
    }
    Ok(())
}

fn paste_existing_anchor_rows(
    ctx: &PasteContext<'_>,
    grid: &SourceGrid,
    target_rows: &[RecordId],
    dst_cols: &[(TypeId, FieldId)],
    row_type: TypeId,
    mode: PasteSpecialMode,
    acc: &mut PasteAccumulator,
) {
    for (r_off, &row_rid) in target_rows.iter().enumerate() {
        for (c_off, &(col_tid, col_fid)) in dst_cols.iter().enumerate() {
            let Some(entry) = grid.entry_at(r_off, c_off) else {
                continue;
            };
            let target_rid = if col_tid == row_type {
                Some(row_rid)
            } else {
                find_ancestor_of_type(ctx.doc, row_rid, col_tid)
            };
            if let Some(rid) = target_rid {
                apply_entry_to_cell(
                    ctx,
                    entry,
                    CellAddress::new(rid, col_fid),
                    mode,
                    grid.is_internal,
                    acc,
                );
            }
        }
    }
}

struct ExtraRowsSpec<'a> {
    dst_cols: &'a [(TypeId, FieldId)],
    row_type: TypeId,
    target_parent: Option<(RecordId, FieldId)>,
    start_row: usize,
    mode: PasteSpecialMode,
}

struct ExtraRowBuilder {
    row_type: TypeId,
    mode: PasteSpecialMode,
    is_internal: bool,
    scalar_values: HashMap<FieldId, Value>,
    post_ops: Vec<Operation>,
}

fn create_extra_rows_for_paste(
    ctx: &PasteContext<'_>,
    grid: &SourceGrid,
    spec: ExtraRowsSpec<'_>,
    acc: &mut PasteAccumulator,
) {
    let base_idx = match spec.target_parent {
        Some((pid, cfid)) => ctx.doc.record(pid).map_or(0, |p| p.children(cfid).len()),
        None => ctx.doc.root_records.len(),
    };

    for (extra_i, r_off) in (spec.start_row..grid.nrows()).enumerate() {
        let new_rid = RecordId::new();
        let mut builder = ExtraRowBuilder {
            row_type: spec.row_type,
            mode: spec.mode,
            is_internal: grid.is_internal,
            scalar_values: HashMap::new(),
            post_ops: Vec::new(),
        };
        let mut row_cells_changed = 0usize;

        for (c_off, &(col_tid, col_fid)) in spec.dst_cols.iter().enumerate() {
            if col_tid != spec.row_type {
                continue;
            }
            let Some(entry) = grid.entry_at(r_off, c_off) else {
                continue;
            };
            if populate_extra_row_cell(
                ctx,
                entry,
                CellAddress::new(new_rid, col_fid),
                &mut builder,
                acc,
            ) {
                row_cells_changed += 1;
            }
        }

        let sub = RecordSubtree {
            id: new_rid,
            type_id: spec.row_type,
            scalar_values: builder.scalar_values,
            children: HashMap::new(),
        };
        let insert_op = match spec.target_parent {
            Some((pid, cfid)) => DataOp::InsertChildRecord {
                parent_id: pid,
                collection_field: cfid,
                record: sub,
                index: base_idx + extra_i,
            },
            None => DataOp::InsertRecord {
                record: sub,
                index: base_idx + extra_i,
            },
        };
        acc.ops.push(Operation::Data(insert_op));
        acc.ops.extend(builder.post_ops);
        acc.summary.created_records += 1;
        acc.summary.changed_cells += row_cells_changed;
    }
}

fn populate_extra_row_cell(
    ctx: &PasteContext<'_>,
    entry: &SourceEntry,
    addr: CellAddress,
    builder: &mut ExtraRowBuilder,
    acc: &mut PasteAccumulator,
) -> bool {
    let Some((_, field_def)) = ctx.doc.schema.find_field(addr.field_id) else {
        return false;
    };
    if field_def.is_calculated() {
        acc.summary.skipped_calc += 1;
        return false;
    }
    if builder.mode == PasteSpecialMode::FormulasOnly {
        return push_extra_row_formula(ctx, entry, addr, builder.row_type, &mut builder.post_ops);
    }

    let target_kind = field_def.scalar_kind().unwrap_or(ScalarKind::Text);
    match validate_source_entry(ctx, entry, target_kind, Some(&field_def.format)) {
        Ok(val) => {
            if !val.is_null() {
                builder.scalar_values.insert(addr.field_id, val);
            }
            if builder.mode == PasteSpecialMode::All && builder.is_internal {
                push_extra_row_format(entry, addr, &mut builder.post_ops);
            }
            true
        }
        Err(raw_value) => {
            acc.issues.push(PasteTypeIssue {
                address: addr,
                column_name: field_def.name.clone(),
                raw_value,
                expected_kind: target_kind,
            });
            false
        }
    }
}

fn push_extra_row_formula(
    ctx: &PasteContext<'_>,
    entry: &SourceEntry,
    addr: CellAddress,
    row_type: TypeId,
    post_ops: &mut Vec<Operation>,
) -> bool {
    let SourceEntry::Internal(c) = entry else {
        return false;
    };
    let Some(canon) = c
        .formula
        .as_ref()
        .filter(|f| can_compile_formula(ctx, f, row_type))
    else {
        return false;
    };
    post_ops.push(Operation::Data(DataOp::SetCellOverride {
        address: addr,
        override_val: CellOverride::Formula(canon.clone()),
    }));
    true
}

fn push_extra_row_format(entry: &SourceEntry, addr: CellAddress, post_ops: &mut Vec<Operation>) {
    if let SourceEntry::Internal(c) = entry {
        if let Some(fmt) = &c.format {
            post_ops.push(Operation::Format(FormatOp::SetCellFormat {
                address: addr,
                format: fmt.clone(),
            }));
        }
    }
}
