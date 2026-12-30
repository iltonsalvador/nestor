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

//! Planejamento de colagem quando a seleção de destino é `Selection::Records` ou `AllVisible`.
//!
//! Insere novos registros abaixo da linha selecionada (sem sobrescrever), gerando novos
//! `RecordId`s, checando compatibilidade de schema e removendo a origem só após sucesso.

use super::model::{
    ClipboardOpKind, ClipboardPayload, CopiedSubtree, PasteError, PastePlanOutput, PasteSource,
    PasteSpecialMode, PasteSummary, PasteTypeIssue,
};
use super::paste::{
    finalize_accumulator, source_to_grid, validate_source_entry, PasteAccumulator, PasteContext,
    SourceEntry, SourceGrid,
};
use super::validate::{clone_subtree_with_fresh_ids, match_compatible_schema};
use nestor_core::{
    CellAddress, DataOp, Document, FieldId, Operation, RecordId, RecordSubtree, ScalarKind, TypeId,
    Value,
};
use nestor_view::Selection;
use std::collections::HashMap;

struct SubtreePasteTarget<'a> {
    source_type: TypeId,
    subtrees: &'a [CopiedSubtree],
    source_ids: &'a [RecordId],
    is_cut: bool,
    anchor_rid: RecordId,
    target_type: TypeId,
    target_parent: Option<(RecordId, FieldId)>,
    insert_base_idx: usize,
    mode: PasteSpecialMode,
}

struct TsvRecordsTarget<'a> {
    dst_cols: &'a [(TypeId, FieldId)],
    target_type: TypeId,
    target_parent: Option<(RecordId, FieldId)>,
    insert_base_idx: usize,
}

pub(super) fn plan_paste_records_target(
    ctx: &PasteContext<'_>,
    source: &PasteSource,
    target_selection: &Selection,
    mode: PasteSpecialMode,
    skip_invalid: bool,
) -> PastePlanOutput {
    let target_ids: &[RecordId] = match target_selection {
        Selection::Records(ids) => ids,
        Selection::AllVisible => &ctx.cache.visible_roots,
        _ => return PastePlanOutput::Error(PasteError::NoEditableTarget),
    };
    let Some(&anchor_rid) = target_ids.last() else {
        return PastePlanOutput::Error(PasteError::NoEditableTarget);
    };
    let Some(anchor_rec) = ctx.doc.record(anchor_rid) else {
        return PastePlanOutput::Error(PasteError::NoEditableTarget);
    };
    let target_type = anchor_rec.type_id;
    let target_parent = anchor_rec.parent;
    let insert_base_idx = physical_index_after(ctx.doc, anchor_rid, target_parent);

    if let PasteSource::Internal(cb) = source {
        if let ClipboardPayload::Records {
            source_type,
            subtrees,
            source_ids,
        } = &cb.payload
        {
            return plan_paste_internal_subtrees(
                ctx,
                SubtreePasteTarget {
                    source_type: *source_type,
                    subtrees,
                    source_ids,
                    is_cut: cb.op == ClipboardOpKind::Cut,
                    anchor_rid,
                    target_type,
                    target_parent,
                    insert_base_idx,
                    mode,
                },
            );
        }
    }

    let Some(grid) = source_to_grid(source) else {
        return PastePlanOutput::Error(PasteError::EmptyClipboard);
    };
    let dst_cols = visible_target_columns(ctx, target_type);
    if dst_cols.is_empty() {
        return PastePlanOutput::Error(PasteError::NoEditableTarget);
    }

    let mut acc = PasteAccumulator::default();
    insert_tsv_records_below(
        ctx,
        &grid,
        TsvRecordsTarget {
            dst_cols: &dst_cols,
            target_type,
            target_parent,
            insert_base_idx,
        },
        &mut acc,
    );
    finalize_accumulator(ctx, &grid.cut_addrs, mode, skip_invalid, acc)
}

fn visible_target_columns(ctx: &PasteContext<'_>, target_type: TypeId) -> Vec<(TypeId, FieldId)> {
    let hidden = ctx.view.hidden_fields_by_collapsed_groups(&ctx.doc.schema);
    ctx.doc
        .schema
        .type_def(target_type)
        .map(|td| {
            td.scalar_fields()
                .filter(|f| !hidden.contains(&f.id))
                .map(|f| (target_type, f.id))
                .collect()
        })
        .unwrap_or_default()
}

fn plan_paste_internal_subtrees(
    ctx: &PasteContext<'_>,
    target: SubtreePasteTarget<'_>,
) -> PastePlanOutput {
    let cross_sheet = ctx
        .source_doc
        .filter(|(src_sid, _)| *src_sid != ctx.target_sheet_id);
    let src_doc = cross_sheet.map_or(ctx.doc, |(_, d)| d);
    let Some(mapping) = match_compatible_schema(
        &src_doc.schema,
        &ctx.doc.schema,
        target.source_type,
        target.target_type,
    ) else {
        return PastePlanOutput::Error(incompatible_schema_error(
            src_doc,
            ctx.doc,
            target.source_type,
            target.target_type,
        ));
    };

    if target.is_cut
        && cross_sheet.is_none()
        && is_record_inside_any(ctx.doc, target.anchor_rid, target.source_ids)
    {
        return PastePlanOutput::Error(PasteError::CutTargetInsideSource);
    }

    let mut ops = Vec::new();
    let mut created_records = 0usize;
    let mut changed_cells = 0usize;

    for (offset, copied) in target.subtrees.iter().enumerate() {
        let (cloned, extra_ops) = clone_subtree_with_fresh_ids(copied, &mapping);
        created_records += count_subtree_nodes(&cloned);
        changed_cells += count_subtree_scalars(&cloned);
        ops.push(Operation::Data(build_insert_op(
            target.target_parent,
            cloned,
            target.insert_base_idx + offset,
        )));
        if target.mode != PasteSpecialMode::ValuesOnly {
            ops.extend(extra_ops);
        }
    }

    let mut source_cut_clear_ops = None;
    let cut_cleared = if target.is_cut {
        if let Some((src_sid, sdoc)) = cross_sheet {
            let mut src_ops = Vec::new();
            let cleared = append_cut_record_deletes(sdoc, target.source_ids, &mut src_ops);
            if cleared {
                source_cut_clear_ops = Some((src_sid, src_ops));
            }
            cleared
        } else {
            append_cut_record_deletes(ctx.doc, target.source_ids, &mut ops)
        }
    } else {
        false
    };

    PastePlanOutput::Ready {
        operations: ops,
        source_cut_clear_ops,
        summary: PasteSummary {
            changed_cells,
            skipped_calc: 0,
            skipped_invalid: 0,
            created_records,
            cut_cleared,
        },
    }
}

fn incompatible_schema_error(
    src_doc: &Document,
    dst_doc: &Document,
    src: TypeId,
    dst: TypeId,
) -> PasteError {
    let source_block = src_doc
        .schema
        .type_def(src)
        .map(|t| t.name.clone())
        .unwrap_or_default();
    let target_block = dst_doc
        .schema
        .type_def(dst)
        .map(|t| t.name.clone())
        .unwrap_or_default();
    PasteError::IncompatibleRecordSchema {
        source_block,
        target_block,
    }
}

fn build_insert_op(
    parent: Option<(RecordId, FieldId)>,
    record: RecordSubtree,
    index: usize,
) -> DataOp {
    match parent {
        Some((parent_id, collection_field)) => DataOp::InsertChildRecord {
            parent_id,
            collection_field,
            record,
            index,
        },
        None => DataOp::InsertRecord { record, index },
    }
}

fn append_cut_record_deletes(
    doc: &Document,
    source_ids: &[RecordId],
    ops: &mut Vec<Operation>,
) -> bool {
    let mut cleared = false;
    for &src_id in source_ids {
        if let Some(rec) = doc.record(src_id) {
            let del_op = match rec.parent {
                Some((parent_id, collection_field)) => DataOp::DeleteChildRecord {
                    parent_id,
                    collection_field,
                    record_id: src_id,
                },
                None => DataOp::DeleteRecord { record_id: src_id },
            };
            ops.push(Operation::Data(del_op));
            cleared = true;
        }
    }
    cleared
}

fn insert_tsv_records_below(
    ctx: &PasteContext<'_>,
    grid: &SourceGrid,
    target: TsvRecordsTarget<'_>,
    acc: &mut PasteAccumulator,
) {
    for r_off in 0..grid.nrows() {
        let new_rid = RecordId::new();
        let mut scalar_values = HashMap::new();
        let mut row_cells = 0usize;

        for (c_off, &(_, col_fid)) in target.dst_cols.iter().enumerate() {
            let Some(entry) = grid.entry_at(r_off, c_off) else {
                continue;
            };
            if populate_tsv_record_cell(ctx, entry, new_rid, col_fid, &mut scalar_values, acc) {
                row_cells += 1;
            }
        }

        let sub = RecordSubtree {
            id: new_rid,
            type_id: target.target_type,
            scalar_values,
            children: HashMap::new(),
        };
        acc.ops.push(Operation::Data(build_insert_op(
            target.target_parent,
            sub,
            target.insert_base_idx + r_off,
        )));
        acc.summary.created_records += 1;
        acc.summary.changed_cells += row_cells;
    }
}

fn populate_tsv_record_cell(
    ctx: &PasteContext<'_>,
    entry: &SourceEntry,
    new_rid: RecordId,
    col_fid: FieldId,
    scalar_values: &mut HashMap<FieldId, Value>,
    acc: &mut PasteAccumulator,
) -> bool {
    let Some((_, field_def)) = ctx.doc.schema.find_field(col_fid) else {
        return false;
    };
    if field_def.is_calculated() {
        acc.summary.skipped_calc += 1;
        return false;
    }
    let target_kind = field_def.scalar_kind().unwrap_or(ScalarKind::Text);
    match validate_source_entry(ctx, entry, target_kind, Some(&field_def.format)) {
        Ok(val) => {
            if !val.is_null() {
                scalar_values.insert(col_fid, val);
            }
            true
        }
        Err(raw_value) => {
            acc.issues.push(PasteTypeIssue {
                address: CellAddress::new(new_rid, col_fid),
                column_name: field_def.name.clone(),
                raw_value,
                expected_kind: target_kind,
            });
            false
        }
    }
}

fn physical_index_after(
    doc: &Document,
    anchor_rid: RecordId,
    parent: Option<(RecordId, FieldId)>,
) -> usize {
    let siblings: &[RecordId] = match parent {
        Some((pid, cfid)) => doc.record(pid).map_or(&[], |p| p.children(cfid)),
        None => &doc.root_records,
    };
    siblings
        .iter()
        .position(|&id| id == anchor_rid)
        .map_or(siblings.len(), |pos| pos + 1)
}

fn is_record_inside_any(doc: &Document, candidate: RecordId, ancestors: &[RecordId]) -> bool {
    let mut cur = Some(candidate);
    let mut guard = 0usize;
    while let Some(rid) = cur {
        if ancestors.contains(&rid) {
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

fn count_subtree_nodes(node: &RecordSubtree) -> usize {
    1 + node
        .children
        .values()
        .flat_map(|v| v.iter())
        .map(count_subtree_nodes)
        .sum::<usize>()
}

fn count_subtree_scalars(node: &RecordSubtree) -> usize {
    node.scalar_values.len()
        + node
            .children
            .values()
            .flat_map(|v| v.iter())
            .map(count_subtree_scalars)
            .sum::<usize>()
}
