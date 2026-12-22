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

//! Planejamento de colagem para seleção de colunas (`Selection::Columns`).

use super::copy::visible_records_in_display_order;
use super::model::{PasteError, PasteSpecialMode};
use super::paste::{apply_entry_to_cell, PasteAccumulator, PasteContext, SourceGrid};
use nestor_core::{CellAddress, FieldId, RecordId, TypeId};

struct ColumnTargetGroup {
    type_id: TypeId,
    fields: Vec<FieldId>,
    records: Vec<RecordId>,
}

/// Colagem quando a seleção alvo é `Selection::Columns` (substitui valores visíveis,
/// sem criar/remover colunas; entre blocos diferentes exige mesma quantidade de registros).
pub(super) fn plan_paste_columns(
    ctx: &PasteContext<'_>,
    grid: &SourceGrid,
    cols: &[(TypeId, FieldId)],
    mode: PasteSpecialMode,
    acc: &mut PasteAccumulator,
) -> Result<(), PasteError> {
    if cols.is_empty() {
        return Err(PasteError::NoEditableTarget);
    }
    let groups = collect_column_target_groups(ctx, cols);
    if groups.is_empty() {
        return Err(PasteError::NoEditableTarget);
    }

    if grid.is_single() {
        fill_columns_single_value(ctx, grid, &groups, mode, acc);
        return Ok(());
    }

    validate_column_paste_shape(grid, &groups)?;
    apply_column_paste_grid(ctx, grid, &groups, mode, acc);
    Ok(())
}

fn collect_column_target_groups(
    ctx: &PasteContext<'_>,
    cols: &[(TypeId, FieldId)],
) -> Vec<ColumnTargetGroup> {
    let hidden = ctx.view.hidden_fields_by_collapsed_groups(&ctx.doc.schema);
    let mut groups = Vec::new();
    for (tid, _) in ctx.doc.schema.preorder_types() {
        let Some(td) = ctx.doc.schema.type_def(tid) else {
            continue;
        };
        let fields: Vec<FieldId> = td
            .scalar_fields()
            .filter(|f| cols.contains(&(tid, f.id)) && !hidden.contains(&f.id))
            .map(|f| f.id)
            .collect();
        if fields.is_empty() {
            continue;
        }
        let records = visible_records_in_display_order(ctx.doc, ctx.view, ctx.cache, tid);
        groups.push(ColumnTargetGroup {
            type_id: tid,
            fields,
            records,
        });
    }
    groups
}

fn fill_columns_single_value(
    ctx: &PasteContext<'_>,
    grid: &SourceGrid,
    groups: &[ColumnTargetGroup],
    mode: PasteSpecialMode,
    acc: &mut PasteAccumulator,
) {
    let Some(entry) = grid.single_entry() else {
        return;
    };
    for group in groups {
        for &rid in &group.records {
            for &fid in &group.fields {
                apply_entry_to_cell(
                    ctx,
                    entry,
                    CellAddress::new(rid, fid),
                    mode,
                    grid.is_internal,
                    acc,
                );
            }
        }
    }
}

fn validate_column_paste_shape(
    grid: &SourceGrid,
    groups: &[ColumnTargetGroup],
) -> Result<(), PasteError> {
    let src_rows = grid.nrows();
    if src_rows > 1 {
        for group in groups {
            let cross_block = grid
                .single_source_type
                .is_some_and(|st| st != group.type_id)
                || groups.len() > 1;
            if cross_block && group.records.len() != src_rows {
                return Err(PasteError::MismatchedColumnRowCounts {
                    source_rows: src_rows,
                    target_rows: group.records.len(),
                });
            }
        }
    }

    let total_cols: usize = groups.iter().map(|g| g.fields.len()).sum();
    let src_cols = grid.ncols();
    if groups.len() > 1 && src_cols != total_cols && src_cols != 1 {
        return Err(PasteError::IncompatibleShape {
            source_shape: format!("{src_rows}×{src_cols}"),
            target_shape: format!("{total_cols} cols"),
        });
    }
    Ok(())
}

fn apply_column_paste_grid(
    ctx: &PasteContext<'_>,
    grid: &SourceGrid,
    groups: &[ColumnTargetGroup],
    mode: PasteSpecialMode,
    acc: &mut PasteAccumulator,
) {
    let src_rows = grid.nrows();
    let src_cols = grid.ncols();
    let mut col_offset = 0usize;

    for group in groups {
        let n = group.records.len();
        let row_limit = if src_rows == 1 || (n >= src_rows && n % src_rows == 0) {
            n
        } else {
            n.min(src_rows)
        };
        for (r_idx, &rid) in group.records.iter().take(row_limit).enumerate() {
            let sr = r_idx % src_rows;
            for (c_local, &fid) in group.fields.iter().enumerate() {
                let sc = if src_cols == 1 {
                    0
                } else {
                    (col_offset + c_local) % src_cols
                };
                if let Some(entry) = grid.entry_at(sr, sc) {
                    apply_entry_to_cell(
                        ctx,
                        entry,
                        CellAddress::new(rid, fid),
                        mode,
                        grid.is_internal,
                        acc,
                    );
                }
            }
        }
        col_offset += group.fields.len();
    }
}
