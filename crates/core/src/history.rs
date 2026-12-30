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

//! Motor de aplicação de operações e histórico unificado de desfazer/refazer.
//!
//! Armazena apenas deltas locais (`InverseAction`) em vez de clonar o `Document`
//! inteiro a cada edição, mantendo baixo custo de memória mesmo com 100k+ registros
//! (`docs/03-modelo-e-arquitetura.md`).

use crate::charts::BlockChartDef;
use crate::conditional::ConditionalFormatRule;
use crate::document::Document;
use crate::format_model::Format;
use crate::ids::{CellAddress, FieldId, RecordId, TypeId};
use crate::operation::{ChangeInvalidation, DataOp, FormatOp, Operation, SchemaOp};
use crate::record::RecordSubtree;
use crate::schema::{
    ColumnGroup, CustomFormatDef, FieldDef, FieldKind, ListOption, SchemaError, TypeDef,
    UniquePolicy, UniqueScope,
};
use crate::value::{CellOverride, Value};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum OperationError {
    #[error("registro '{0}' não encontrado")]
    RecordNotFound(RecordId),
    #[error("erro de schema: {0}")]
    Schema(#[from] SchemaError),
    #[error("valor duplicado '{value}' na coluna exclusiva")]
    UniqueViolation {
        type_id: TypeId,
        field_id: FieldId,
        value: String,
    },
    #[error("operação inválida: {0}")]
    Invalid(String),
}

#[derive(Clone, Debug)]
struct HistoryEntry {
    label: String,
    forward: Operation,
    inverse: InverseAction,
}

/// Representação reversa autocontida com snapshot local mínimo (sem copiar o documento inteiro).
///
/// Serializável para gravar o efeito concreto de `Undo` no `.recovery.oplog` de forma
/// que o replay funcione mesmo após um salvamento (`Ctrl+S`) intermediário.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum InverseAction {
    Batch(Vec<InverseAction>),
    RestoreCellValue {
        address: CellAddress,
        old_value: Value,
    },
    RestoreCellOverride {
        address: CellAddress,
        old_override: Option<CellOverride>,
    },
    DeleteInsertedRecord {
        record_id: RecordId,
    },
    ReinsertRemovedSubtree {
        parent: Option<(RecordId, FieldId)>,
        index: usize,
        subtree: RecordSubtree,
        saved_cell_formats: Vec<(CellAddress, Format)>,
        saved_cell_overrides: Vec<(CellAddress, CellOverride)>,
    },
    RestoreMovedRecord {
        record_id: RecordId,
        old_parent: Option<(RecordId, FieldId)>,
        old_index: usize,
    },
    RestoreRecordOrder {
        parent: Option<(RecordId, FieldId)>,
        old_order: Vec<RecordId>,
    },
    RemoveAddedField {
        type_id: TypeId,
        field_id: FieldId,
        old_groups: Vec<ColumnGroup>,
    },
    RestoreRemovedField {
        type_id: TypeId,
        field: FieldDef,
        index: usize,
        scalar_values: Vec<(RecordId, Value)>,
        cell_formats: Vec<(CellAddress, Format)>,
        cell_overrides: Vec<(CellAddress, CellOverride)>,
        child_subtrees: Vec<(RecordId, Vec<RecordSubtree>)>,
        removed_types: Vec<TypeDef>,
        old_groups: Vec<ColumnGroup>,
        old_conditional_formats: Vec<ConditionalFormatRule>,
    },
    RestoreFieldName {
        type_id: TypeId,
        field_id: FieldId,
        old_name: String,
    },
    RestoreFieldKind {
        type_id: TypeId,
        field_id: FieldId,
        old_kind: FieldKind,
        old_values: Vec<(RecordId, Value)>,
        old_overrides: Vec<(CellAddress, CellOverride)>,
    },
    RestoreFieldOrder {
        type_id: TypeId,
        old_order: Vec<FieldId>,
    },
    RestoreFieldFormula {
        type_id: TypeId,
        field_id: FieldId,
        old_formula: Option<String>,
        old_scalar_values: Vec<(RecordId, Value)>,
        old_overrides: Vec<(CellAddress, CellOverride)>,
    },
    RemoveAddedRecordType {
        parent_type_id: TypeId,
        collection_field_id: FieldId,
        type_id: TypeId,
    },
    RestoreRecordTypeName {
        type_id: TypeId,
        old_name: String,
    },
    RestoreRemovedRecordType {
        parent_type_id: TypeId,
        collection_field: FieldDef,
        field_index: usize,
        removed_types: Vec<TypeDef>,
        child_subtrees: Vec<(RecordId, Vec<RecordSubtree>)>,
        cell_formats: Vec<(CellAddress, Format)>,
        cell_overrides: Vec<(CellAddress, CellOverride)>,
        old_groups: Vec<ColumnGroup>,
        old_conditional_formats: Vec<ConditionalFormatRule>,
    },
    RestoreColumnGroups {
        old_groups: Vec<ColumnGroup>,
    },
    RestoreFieldListOptions {
        type_id: TypeId,
        field_id: FieldId,
        old_options: Vec<ListOption>,
    },
    RestoreFieldUniqueness {
        type_id: TypeId,
        field_id: FieldId,
        old_policy: UniquePolicy,
        old_scope: UniqueScope,
    },
    RestoreCustomFormats {
        old_formats: Vec<CustomFormatDef>,
    },
    RestoreColumnFormat {
        type_id: TypeId,
        field_id: FieldId,
        old_format: Format,
    },
    RestoreCellFormat {
        address: CellAddress,
        old_format: Option<Format>,
    },
    RestoreConditionalFormats {
        old_rules: Vec<ConditionalFormatRule>,
    },
    RestoreCharts {
        old_charts: Vec<BlockChartDef>,
    },
}

/// Efeito concreto autocontido de uma mutação (`apply`, `undo` ou `redo`) gravável no `.recovery.oplog`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum ReplayEffect {
    Forward(Operation),
    Inverse(InverseAction),
}

/// Reaplica diretamente um [`ReplayEffect`] sobre `doc` durante recuperação de crash.
pub fn apply_replay_effect(
    doc: &mut Document,
    effect: &ReplayEffect,
) -> Result<ChangeInvalidation, OperationError> {
    match effect {
        ReplayEffect::Forward(op) => apply_forward(doc, op).map(|(_, inv)| inv),
        ReplayEffect::Inverse(inv_act) => apply_inverse(doc, inv_act),
    }
}

/// Histórico unificado de Desfazer/Refazer para dados, schema e formatação.
#[derive(Clone, Debug, Default)]
pub struct UndoHistory {
    entries: Vec<HistoryEntry>,
    cursor: usize,
    saved_cursor: usize,
}

impl UndoHistory {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn can_undo(&self) -> bool {
        self.cursor > 0
    }

    #[must_use]
    pub fn can_redo(&self) -> bool {
        self.cursor < self.entries.len()
    }

    #[must_use]
    pub fn position(&self) -> (usize, usize) {
        (self.cursor, self.entries.len())
    }

    #[must_use]
    pub fn is_dirty(&self) -> bool {
        self.cursor != self.saved_cursor
    }

    pub fn mark_saved(&mut self) {
        self.saved_cursor = self.cursor;
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.cursor = 0;
        self.saved_cursor = 0;
    }

    pub fn next_undo_label(&self) -> Option<&str> {
        if self.cursor > 0 {
            Some(self.entries[self.cursor - 1].label.as_str())
        } else {
            None
        }
    }

    pub fn next_redo_label(&self) -> Option<&str> {
        self.entries.get(self.cursor).map(|e| e.label.as_str())
    }

    /// Valida, aplica uma operação ao documento e grava no histórico.
    pub fn apply(
        &mut self,
        doc: &mut Document,
        op: Operation,
        label: impl Into<String>,
    ) -> Result<ChangeInvalidation, OperationError> {
        let (inverse, inv) = apply_forward(doc, &op)?;
        if self.cursor < self.entries.len() {
            self.entries.truncate(self.cursor);
            if self.saved_cursor > self.cursor {
                // O ponto salvo foi descartado por um novo ramo de edições; usar `usize::MAX`
                // garante que `is_dirty()` permaneça verdadeiro até um novo salvamento.
                self.saved_cursor = usize::MAX;
            }
        }
        self.entries.push(HistoryEntry {
            label: label.into(),
            forward: op,
            inverse,
        });
        self.cursor += 1;
        Ok(inv)
    }

    /// Desfaz a última operação aplicada.
    pub fn undo(
        &mut self,
        doc: &mut Document,
    ) -> Result<Option<ChangeInvalidation>, OperationError> {
        Ok(self.undo_with_effect(doc)?.map(|(inv, _)| inv))
    }

    /// Desfaz a última operação aplicada e retorna o efeito concreto (`ReplayEffect::Inverse`)
    /// para registro fiel no `.recovery.oplog` (inclusive após um salvamento intermediário).
    pub fn undo_with_effect(
        &mut self,
        doc: &mut Document,
    ) -> Result<Option<(ChangeInvalidation, ReplayEffect)>, OperationError> {
        if self.cursor == 0 {
            return Ok(None);
        }
        let idx = self.cursor - 1;
        let inverse = self.entries[idx].inverse.clone();
        let invalidation = apply_inverse(doc, &inverse)?;
        self.cursor -= 1;
        Ok(Some((invalidation, ReplayEffect::Inverse(inverse))))
    }

    /// Refaz a próxima operação desfeita.
    pub fn redo(
        &mut self,
        doc: &mut Document,
    ) -> Result<Option<ChangeInvalidation>, OperationError> {
        Ok(self.redo_with_effect(doc)?.map(|(inv, _)| inv))
    }

    /// Refaz a próxima operação desfeita e retorna o efeito concreto (`ReplayEffect::Forward`)
    /// para registro fiel no `.recovery.oplog`.
    pub fn redo_with_effect(
        &mut self,
        doc: &mut Document,
    ) -> Result<Option<(ChangeInvalidation, ReplayEffect)>, OperationError> {
        if self.cursor >= self.entries.len() {
            return Ok(None);
        }
        let forward = self.entries[self.cursor].forward.clone();
        let (new_inv, invalidation) = apply_forward(doc, &forward)?;
        self.entries[self.cursor].inverse = new_inv;
        self.cursor += 1;
        Ok(Some((invalidation, ReplayEffect::Forward(forward))))
    }
}

pub(crate) fn apply_forward(
    doc: &mut Document,
    op: &Operation,
) -> Result<(InverseAction, ChangeInvalidation), OperationError> {
    apply_forward_inner(doc, op, false)
}

fn apply_forward_inner(
    doc: &mut Document,
    op: &Operation,
    defer_uniqueness: bool,
) -> Result<(InverseAction, ChangeInvalidation), OperationError> {
    match op {
        Operation::Batch(ops) => {
            let inserts = ops
                .iter()
                .filter(|o| {
                    matches!(
                        o,
                        Operation::Data(
                            DataOp::InsertRecord { .. } | DataOp::InsertChildRecord { .. }
                        )
                    )
                })
                .count();
            if inserts > 0 {
                doc.reserve_records(inserts);
            }
            let mut invs = Vec::with_capacity(ops.len());
            let mut total_invalidation = ChangeInvalidation::default();
            for sub in ops {
                match apply_forward_inner(doc, sub, true) {
                    Ok((inv, ci)) => {
                        invs.push(inv);
                        total_invalidation.merge(ci);
                    }
                    Err(e) => {
                        // Rollback das sub-operações já aplicadas neste lote para manter atomicidade.
                        for applied in invs.into_iter().rev() {
                            let _ = apply_inverse(doc, &applied);
                        }
                        return Err(e);
                    }
                }
            }
            if !defer_uniqueness {
                if let Err(e) = validate_all_enforced_uniqueness(doc) {
                    for applied in invs.into_iter().rev() {
                        let _ = apply_inverse(doc, &applied);
                    }
                    return Err(e);
                }
            }
            Ok((InverseAction::Batch(invs), total_invalidation))
        }
        Operation::Data(data_op) => apply_data_forward(doc, data_op, defer_uniqueness),
        Operation::Schema(schema_op) => apply_schema_forward(doc, schema_op),
        Operation::Format(fmt_op) => apply_format_forward(doc, fmt_op),
    }
}

fn normalize_unique_key(val: &Value) -> Option<String> {
    if val.is_null() {
        return None;
    }
    let k = val.to_raw_string().trim().to_lowercase();
    if k.is_empty() {
        None
    } else {
        Some(k)
    }
}

fn effective_unique_value<'a>(
    doc: &'a Document,
    rec: &'a crate::record::Record,
    field_id: FieldId,
) -> Option<&'a Value> {
    match doc.cell_overrides.get(&CellAddress::new(rec.id, field_id)) {
        Some(CellOverride::Literal(v)) => Some(v),
        Some(CellOverride::Formula(_)) => None,
        None => Some(rec.get_scalar(field_id)),
    }
}

fn check_single_value_unique(
    doc: &Document,
    type_id: TypeId,
    field_id: FieldId,
    parent_pid: Option<RecordId>,
    excluding_id: Option<RecordId>,
    candidate: &Value,
) -> Result<(), OperationError> {
    let Some(td) = doc.schema.type_def(type_id) else {
        return Ok(());
    };
    let Some(field) = td.field(field_id) else {
        return Ok(());
    };
    if field.unique_policy != UniquePolicy::Enforce {
        return Ok(());
    }
    let Some(cand_key) = normalize_unique_key(candidate) else {
        return Ok(());
    };
    for rec in doc.iter_records().filter(|r| r.type_id == type_id) {
        if Some(rec.id) == excluding_id {
            continue;
        }
        if field.unique_scope == UniqueScope::WithinParent
            && rec.parent.map(|(p, _)| p) != parent_pid
        {
            continue;
        }
        if let Some(val) = effective_unique_value(doc, rec, field_id) {
            if normalize_unique_key(val).as_deref() == Some(cand_key.as_str()) {
                return Err(OperationError::UniqueViolation {
                    type_id,
                    field_id,
                    value: candidate.to_raw_string(),
                });
            }
        }
    }
    Ok(())
}

fn check_subtree_uniqueness(
    doc: &Document,
    subtree: &RecordSubtree,
    parent_pid: Option<RecordId>,
    intra_seen: &mut HashMap<(FieldId, Option<RecordId>), HashSet<String>>,
) -> Result<(), OperationError> {
    if let Some(td) = doc.schema.type_def(subtree.type_id) {
        for field in td.scalar_fields() {
            if field.unique_policy != UniquePolicy::Enforce {
                continue;
            }
            if let Some(val) = subtree.scalar_values.get(&field.id) {
                if let Some(cand_key) = normalize_unique_key(val) {
                    check_single_value_unique(
                        doc,
                        subtree.type_id,
                        field.id,
                        parent_pid,
                        Some(subtree.id),
                        val,
                    )?;
                    let scope_parent = match field.unique_scope {
                        UniqueScope::Block => None,
                        UniqueScope::WithinParent => parent_pid,
                    };
                    if !intra_seen
                        .entry((field.id, scope_parent))
                        .or_default()
                        .insert(cand_key)
                    {
                        return Err(OperationError::UniqueViolation {
                            type_id: subtree.type_id,
                            field_id: field.id,
                            value: val.to_raw_string(),
                        });
                    }
                }
            }
        }
    }
    for children in subtree.children.values() {
        for child in children {
            check_subtree_uniqueness(doc, child, Some(subtree.id), intra_seen)?;
        }
    }
    Ok(())
}

fn validate_all_enforced_uniqueness(doc: &Document) -> Result<(), OperationError> {
    let mut enforced_fields: HashMap<TypeId, Vec<(FieldId, UniqueScope)>> = HashMap::new();
    for (tid, td) in &doc.schema.types {
        let fields: Vec<(FieldId, UniqueScope)> = td
            .scalar_fields()
            .filter(|f| f.unique_policy == UniquePolicy::Enforce)
            .map(|f| (f.id, f.unique_scope))
            .collect();
        if !fields.is_empty() {
            enforced_fields.insert(*tid, fields);
        }
    }
    if enforced_fields.is_empty() {
        return Ok(());
    }
    let mut seen: HashMap<(FieldId, Option<RecordId>), HashSet<String>> = HashMap::new();
    for rec in doc.iter_records() {
        let Some(fields) = enforced_fields.get(&rec.type_id) else {
            continue;
        };
        for &(fid, scope) in fields {
            if let Some(val) = effective_unique_value(doc, rec, fid) {
                if let Some(key) = normalize_unique_key(val) {
                    let parent_opt = match scope {
                        UniqueScope::Block => None,
                        UniqueScope::WithinParent => rec.parent.map(|(p, _)| p),
                    };
                    if !seen.entry((fid, parent_opt)).or_default().insert(key) {
                        return Err(OperationError::UniqueViolation {
                            type_id: rec.type_id,
                            field_id: fid,
                            value: val.to_raw_string(),
                        });
                    }
                }
            }
        }
    }
    Ok(())
}

fn collect_subtree_typed_ids(sub: &RecordSubtree, out: &mut Vec<(TypeId, RecordId)>) {
    out.push((sub.type_id, sub.id));
    for children in sub.children.values() {
        for ch in children {
            collect_subtree_typed_ids(ch, out);
        }
    }
}

fn apply_data_forward(
    doc: &mut Document,
    op: &DataOp,
    defer_uniqueness: bool,
) -> Result<(InverseAction, ChangeInvalidation), OperationError> {
    match op {
        DataOp::InsertRecord { record, index } => {
            if !doc.schema.types.contains_key(&record.type_id) {
                return Err(OperationError::Schema(SchemaError::TypeNotFound(
                    record.type_id,
                )));
            }
            if let Some(dup_id) = doc.validate_new_subtree_ids(record) {
                return Err(OperationError::Invalid(format!(
                    "RecordId duplicado '{dup_id}'"
                )));
            }
            if !defer_uniqueness {
                let mut intra_seen = HashMap::new();
                check_subtree_uniqueness(doc, record, None, &mut intra_seen)?;
            }
            let id = record.id;
            let clamped_idx = (*index).min(doc.root_records.len());
            let mut inserted_records = Vec::new();
            collect_subtree_typed_ids(record, &mut inserted_records);
            doc.insert_subtree_at(None, *index, record.clone());
            Ok((
                InverseAction::DeleteInsertedRecord { record_id: id },
                ChangeInvalidation {
                    full_rebuild: false,
                    touched_records: vec![id],
                    inserted_records,
                    touched_root_index: Some(clamped_idx),
                    ..Default::default()
                },
            ))
        }
        DataOp::InsertChildRecord {
            parent_id,
            collection_field,
            record,
            index,
        } => {
            if doc.record(*parent_id).is_none() {
                return Err(OperationError::RecordNotFound(*parent_id));
            }
            if let Some(dup_id) = doc.validate_new_subtree_ids(record) {
                return Err(OperationError::Invalid(format!(
                    "RecordId duplicado '{dup_id}'"
                )));
            }
            if !defer_uniqueness {
                let mut intra_seen = HashMap::new();
                check_subtree_uniqueness(doc, record, Some(*parent_id), &mut intra_seen)?;
            }
            let id = record.id;
            let mut inserted_records = Vec::new();
            collect_subtree_typed_ids(record, &mut inserted_records);
            doc.insert_subtree_at(
                Some((*parent_id, *collection_field)),
                *index,
                record.clone(),
            );
            Ok((
                InverseAction::DeleteInsertedRecord { record_id: id },
                ChangeInvalidation {
                    touched_records: vec![*parent_id, id],
                    touched_collections: vec![(Some(*parent_id), *collection_field)],
                    inserted_records,
                    ..Default::default()
                },
            ))
        }
        DataOp::DeleteRecord { record_id } => {
            let formats = collect_subtree_formats(doc, *record_id);
            let overrides = collect_subtree_overrides(doc, *record_id);
            let (parent, index, subtree) = doc
                .remove_subtree(*record_id)
                .ok_or(OperationError::RecordNotFound(*record_id))?;
            let mut removed_records = Vec::new();
            collect_subtree_typed_ids(&subtree, &mut removed_records);
            let touched_root_index = parent.is_none().then_some(index);
            let touched_records = match parent {
                Some((p, _)) => vec![p],
                None => vec![*record_id],
            };
            Ok((
                InverseAction::ReinsertRemovedSubtree {
                    parent,
                    index,
                    subtree,
                    saved_cell_formats: formats,
                    saved_cell_overrides: overrides,
                },
                ChangeInvalidation {
                    full_rebuild: false,
                    touched_records,
                    touched_collections: parent
                        .map(|(p, f)| vec![(Some(p), f)])
                        .unwrap_or_default(),
                    removed_records,
                    touched_root_index,
                    ..Default::default()
                },
            ))
        }
        DataOp::DeleteChildRecord {
            parent_id,
            collection_field,
            record_id,
        } => {
            if doc.record(*parent_id).is_none() {
                return Err(OperationError::RecordNotFound(*parent_id));
            }
            let formats = collect_subtree_formats(doc, *record_id);
            let overrides = collect_subtree_overrides(doc, *record_id);
            let (parent, index, subtree) = doc
                .remove_subtree(*record_id)
                .ok_or(OperationError::RecordNotFound(*record_id))?;
            let mut removed_records = Vec::new();
            collect_subtree_typed_ids(&subtree, &mut removed_records);
            Ok((
                InverseAction::ReinsertRemovedSubtree {
                    parent,
                    index,
                    subtree,
                    saved_cell_formats: formats,
                    saved_cell_overrides: overrides,
                },
                ChangeInvalidation {
                    touched_records: vec![*parent_id],
                    touched_collections: vec![(Some(*parent_id), *collection_field)],
                    removed_records,
                    ..Default::default()
                },
            ))
        }
        DataOp::MoveRecord {
            record_id,
            new_parent,
            new_index,
        } => {
            let (rec_type, old_parent) = {
                let rec = doc
                    .record(*record_id)
                    .ok_or(OperationError::RecordNotFound(*record_id))?;
                (rec.type_id, rec.parent)
            };
            match new_parent {
                None => {
                    if rec_type != doc.schema.root_type {
                        return Err(OperationError::Schema(SchemaError::IncompatibleFieldKind));
                    }
                }
                Some((pid, cfid)) => {
                    let parent_rec = doc
                        .record(*pid)
                        .ok_or(OperationError::RecordNotFound(*pid))?;
                    let parent_type = parent_rec.type_id;
                    // Rejeita ciclo: nenhum ancestral de `pid` (incluindo `pid`) pode ser `record_id`.
                    let mut anc = Some(*pid);
                    while let Some(cur) = anc {
                        if cur == *record_id {
                            return Err(OperationError::Schema(SchemaError::CycleDetected(
                                rec_type,
                            )));
                        }
                        anc = doc.record(cur).and_then(|r| r.parent.map(|(p, _)| p));
                    }
                    let valid_target = doc
                        .schema
                        .type_def(parent_type)
                        .and_then(|td| td.field(*cfid))
                        .is_some_and(|f| matches!(f.kind, FieldKind::List { item_type } if item_type == rec_type));
                    if !valid_target {
                        return Err(OperationError::Schema(SchemaError::IncompatibleFieldKind));
                    }
                }
            }
            let new_parent_pid = new_parent.map(|(p, _)| p);
            if !defer_uniqueness && old_parent.map(|(p, _)| p) != new_parent_pid {
                if let Some(td) = doc.schema.type_def(rec_type) {
                    let enforced_within: Vec<FieldId> = td
                        .scalar_fields()
                        .filter(|f| {
                            f.unique_policy == UniquePolicy::Enforce
                                && f.unique_scope == UniqueScope::WithinParent
                        })
                        .map(|f| f.id)
                        .collect();
                    if let Some(rec) = doc.record(*record_id) {
                        for fid in enforced_within {
                            if let Some(val) = effective_unique_value(doc, rec, fid) {
                                check_single_value_unique(
                                    doc,
                                    rec_type,
                                    fid,
                                    new_parent_pid,
                                    Some(*record_id),
                                    val,
                                )?;
                            }
                        }
                    }
                }
            }
            let old_index = detach_record(doc, *record_id, old_parent);
            attach_record(doc, *record_id, *new_parent, *new_index);
            Ok((
                InverseAction::RestoreMovedRecord {
                    record_id: *record_id,
                    old_parent,
                    old_index,
                },
                ChangeInvalidation {
                    full_rebuild: true,
                    ..Default::default()
                },
            ))
        }
        DataOp::SetCellValue { address, value } => {
            let (rec_type, parent_pid) = {
                let rec = doc
                    .record(address.record_id)
                    .ok_or(OperationError::RecordNotFound(address.record_id))?;
                (rec.type_id, rec.parent.map(|(p, _)| p))
            };
            if !defer_uniqueness && !doc.cell_overrides.contains_key(address) {
                check_single_value_unique(
                    doc,
                    rec_type,
                    address.field_id,
                    parent_pid,
                    Some(address.record_id),
                    value,
                )?;
            }
            let rec = doc
                .record_mut(address.record_id)
                .ok_or(OperationError::RecordNotFound(address.record_id))?;
            let old_value = rec.get_scalar(address.field_id).clone();
            rec.set_scalar(address.field_id, value.clone());
            Ok((
                InverseAction::RestoreCellValue {
                    address: *address,
                    old_value,
                },
                ChangeInvalidation {
                    touched_records: vec![address.record_id],
                    touched_fields: vec![address.field_id],
                    ..Default::default()
                },
            ))
        }
        DataOp::ClearCellValue { address } => {
            let rec = doc
                .record_mut(address.record_id)
                .ok_or(OperationError::RecordNotFound(address.record_id))?;
            let old_value = rec.get_scalar(address.field_id).clone();
            rec.set_scalar(address.field_id, Value::Null);
            Ok((
                InverseAction::RestoreCellValue {
                    address: *address,
                    old_value,
                },
                ChangeInvalidation {
                    touched_records: vec![address.record_id],
                    touched_fields: vec![address.field_id],
                    ..Default::default()
                },
            ))
        }
        DataOp::ReorderRecords { parent, new_order } => {
            let old_order = if let Some((pid, fid)) = parent {
                let old = doc
                    .record(*pid)
                    .ok_or(OperationError::RecordNotFound(*pid))?
                    .children(*fid)
                    .to_vec();
                if !is_exact_permutation(&old, new_order) {
                    return Err(OperationError::Invalid(
                        "ReorderRecords exige permutação exata dos registros".to_string(),
                    ));
                }
                if let Some(rec) = doc.record_mut(*pid) {
                    let list = rec.child_lists.entry(*fid).or_default();
                    *list = new_order.clone();
                }
                doc.reindex_sibling_slice(*parent, 0);
                old
            } else {
                if !is_exact_permutation(&doc.root_records, new_order) {
                    return Err(OperationError::Invalid(
                        "ReorderRecords exige permutação exata das raízes".to_string(),
                    ));
                }
                let old = doc.root_records.clone();
                doc.root_records = new_order.clone();
                doc.reindex_sibling_slice(None, 0);
                old
            };
            Ok((
                InverseAction::RestoreRecordOrder {
                    parent: *parent,
                    old_order,
                },
                ChangeInvalidation {
                    full_rebuild: true,
                    ..Default::default()
                },
            ))
        }
        DataOp::SetCellOverride {
            address,
            override_val,
        } => {
            let (rec_type, parent_pid) = {
                let rec = doc
                    .record(address.record_id)
                    .ok_or(OperationError::RecordNotFound(address.record_id))?;
                (rec.type_id, rec.parent.map(|(p, _)| p))
            };
            if !defer_uniqueness {
                if let CellOverride::Literal(v) = override_val {
                    check_single_value_unique(
                        doc,
                        rec_type,
                        address.field_id,
                        parent_pid,
                        Some(address.record_id),
                        v,
                    )?;
                }
            }
            let old_override = doc.cell_overrides.insert(*address, override_val.clone());
            Ok((
                InverseAction::RestoreCellOverride {
                    address: *address,
                    old_override,
                },
                ChangeInvalidation {
                    touched_records: vec![address.record_id],
                    touched_fields: vec![address.field_id],
                    ..Default::default()
                },
            ))
        }
        DataOp::ClearCellOverride { address } => {
            if doc.record(address.record_id).is_none() {
                return Err(OperationError::RecordNotFound(address.record_id));
            }
            let old_override = doc.cell_overrides.remove(address);
            Ok((
                InverseAction::RestoreCellOverride {
                    address: *address,
                    old_override,
                },
                ChangeInvalidation {
                    touched_records: vec![address.record_id],
                    touched_fields: vec![address.field_id],
                    ..Default::default()
                },
            ))
        }
    }
}

fn apply_schema_forward(
    doc: &mut Document,
    op: &SchemaOp,
) -> Result<(InverseAction, ChangeInvalidation), OperationError> {
    match op {
        SchemaOp::AddField {
            type_id,
            field,
            index,
        } => {
            if field.name.trim().is_empty() {
                return Err(OperationError::Schema(SchemaError::EmptyName));
            }
            if field.is_scalar()
                && doc
                    .schema
                    .has_duplicate_field_name(*type_id, &field.name, None)
            {
                return Err(OperationError::Schema(SchemaError::DuplicateFieldName(
                    field.name.trim().to_string(),
                )));
            }
            let fid = field.id;
            let is_scalar = field.is_scalar();
            let old_groups = doc.schema.column_groups.clone();
            let td = doc
                .schema
                .type_def_mut(*type_id)
                .ok_or(OperationError::Schema(SchemaError::TypeNotFound(*type_id)))?;
            if td.field(fid).is_some() {
                return Err(OperationError::Invalid(format!(
                    "FieldId duplicado '{fid}'"
                )));
            }
            let pos = (*index).min(td.fields.len());
            td.fields.insert(pos, field.clone());
            if let Err(err) = doc.schema.validate_strict_tree() {
                if let Some(td_revert) = doc.schema.type_def_mut(*type_id) {
                    if pos < td_revert.fields.len() {
                        td_revert.fields.remove(pos);
                    }
                }
                return Err(err.into());
            }
            if is_scalar {
                doc.schema.sync_groups_on_field_insert(*type_id, fid);
            }
            Ok((
                InverseAction::RemoveAddedField {
                    type_id: *type_id,
                    field_id: fid,
                    old_groups,
                },
                ChangeInvalidation::full(),
            ))
        }
        SchemaOp::RemoveField { type_id, field_id } => {
            let td = doc
                .schema
                .type_def(*type_id)
                .ok_or(OperationError::Schema(SchemaError::TypeNotFound(*type_id)))?;
            let index =
                td.fields
                    .iter()
                    .position(|f| f.id == *field_id)
                    .ok_or(OperationError::Schema(SchemaError::FieldNotFound(
                        *field_id, *type_id,
                    )))?;
            let field_def = td.fields[index].clone();

            let mut scalar_values = Vec::new();
            let mut cell_formats = Vec::new();
            let mut cell_overrides = Vec::new();
            let mut child_subtrees = Vec::new();
            let mut removed_types = Vec::new();

            match field_def.kind {
                FieldKind::Scalar(_) => {
                    let rec_ids: Vec<RecordId> = doc
                        .iter_records()
                        .filter(|r| r.type_id == *type_id)
                        .map(|r| r.id)
                        .collect();
                    for rid in rec_ids {
                        let addr = CellAddress::new(rid, *field_id);
                        if let Some(fmt) = doc.cell_formats.remove(&addr) {
                            cell_formats.push((addr, fmt));
                        }
                        if let Some(ovr) = doc.cell_overrides.remove(&addr) {
                            cell_overrides.push((addr, ovr));
                        }
                        if let Some(rec) = doc.record_mut(rid) {
                            if let Some(val) = rec.scalar_values.remove(field_id) {
                                scalar_values.push((rid, val));
                            }
                        }
                    }
                }
                FieldKind::List { item_type } => {
                    let parent_ids: Vec<RecordId> = doc
                        .iter_records()
                        .filter(|r| r.type_id == *type_id)
                        .map(|r| r.id)
                        .collect();
                    for pid in parent_ids {
                        let child_ids = doc
                            .record(pid)
                            .and_then(|r| r.child_lists.get(field_id))
                            .cloned()
                            .unwrap_or_default();
                        let mut subs = Vec::new();
                        for cid in child_ids {
                            cell_formats.extend(collect_subtree_formats(doc, cid));
                            cell_overrides.extend(collect_subtree_overrides(doc, cid));
                            if let Some((_, _, sub)) = doc.remove_subtree(cid) {
                                subs.push(sub);
                            }
                        }
                        if let Some(p) = doc.record_mut(pid) {
                            p.child_lists.remove(field_id);
                        }
                        if !subs.is_empty() {
                            child_subtrees.push((pid, subs));
                        }
                    }
                    for tid in doc.schema.subtree_types(item_type) {
                        if let Some(t) = doc.schema.types.remove(&tid) {
                            removed_types.push(t);
                        }
                    }
                }
            }

            let old_groups = doc.schema.column_groups.clone();
            let old_conditional_formats = doc.schema.conditional_formats.clone();
            if let Some(td_mut) = doc.schema.type_def_mut(*type_id) {
                td_mut.fields.remove(index);
            }
            doc.schema.sync_groups_on_field_remove(*type_id, *field_id);
            for rt in &removed_types {
                doc.schema.column_groups.retain(|g| g.type_id != rt.id);
            }
            {
                let types = &doc.schema.types;
                doc.schema
                    .conditional_formats
                    .retain(|r| types.values().any(|td| td.field(r.field_id).is_some()));
            }

            Ok((
                InverseAction::RestoreRemovedField {
                    type_id: *type_id,
                    field: field_def,
                    index,
                    scalar_values,
                    cell_formats,
                    cell_overrides,
                    child_subtrees,
                    removed_types,
                    old_groups,
                    old_conditional_formats,
                },
                ChangeInvalidation::full(),
            ))
        }
        SchemaOp::RenameField {
            type_id,
            field_id,
            new_name,
        } => {
            if new_name.trim().is_empty() {
                return Err(OperationError::Schema(SchemaError::EmptyName));
            }
            let is_scalar = doc
                .schema
                .type_def(*type_id)
                .and_then(|td| td.field(*field_id))
                .map(|f| f.is_scalar())
                .unwrap_or(false);
            if is_scalar
                && doc
                    .schema
                    .has_duplicate_field_name(*type_id, new_name, Some(*field_id))
            {
                return Err(OperationError::Schema(SchemaError::DuplicateFieldName(
                    new_name.trim().to_string(),
                )));
            }
            let td = doc
                .schema
                .type_def_mut(*type_id)
                .ok_or(OperationError::Schema(SchemaError::TypeNotFound(*type_id)))?;
            let f = td.field_mut(*field_id).ok_or(OperationError::Schema(
                SchemaError::FieldNotFound(*field_id, *type_id),
            ))?;
            let old_name = f.name.clone();
            f.name = new_name.clone();
            Ok((
                InverseAction::RestoreFieldName {
                    type_id: *type_id,
                    field_id: *field_id,
                    old_name,
                },
                ChangeInvalidation::full(),
            ))
        }
        SchemaOp::ChangeFieldKind {
            type_id,
            field_id,
            new_kind,
            default_year,
        } => {
            let new_scalar = match new_kind {
                FieldKind::Scalar(k) => *k,
                FieldKind::List { .. } => {
                    return Err(OperationError::Schema(SchemaError::IncompatibleFieldKind));
                }
            };
            let td = doc
                .schema
                .type_def_mut(*type_id)
                .ok_or(OperationError::Schema(SchemaError::TypeNotFound(*type_id)))?;
            let f = td.field_mut(*field_id).ok_or(OperationError::Schema(
                SchemaError::FieldNotFound(*field_id, *type_id),
            ))?;
            if !f.is_scalar() {
                return Err(OperationError::Schema(SchemaError::IncompatibleFieldKind));
            }
            let old_kind = f.kind.clone();
            f.kind = new_kind.clone();

            let mut old_values = Vec::new();
            for rec in doc.iter_records_mut() {
                if rec.type_id == *type_id {
                    let old_val = rec.get_scalar(*field_id).clone();
                    if !old_val.is_null() {
                        let converted = old_val.convert_to(new_scalar, *default_year);
                        old_values.push((rec.id, old_val));
                        rec.set_scalar(*field_id, converted);
                    }
                }
            }

            let override_targets: Vec<CellAddress> = doc
                .cell_overrides
                .keys()
                .filter(|addr| {
                    addr.field_id == *field_id
                        && doc
                            .record(addr.record_id)
                            .is_some_and(|r| r.type_id == *type_id)
                })
                .copied()
                .collect();
            let mut old_overrides = Vec::new();
            for addr in override_targets {
                if let Some(CellOverride::Literal(old_v)) = doc.cell_overrides.get(&addr).cloned() {
                    if !old_v.is_null() {
                        let converted = old_v.convert_to(new_scalar, *default_year);
                        old_overrides.push((addr, CellOverride::Literal(old_v)));
                        doc.cell_overrides
                            .insert(addr, CellOverride::Literal(converted));
                    }
                }
            }

            Ok((
                InverseAction::RestoreFieldKind {
                    type_id: *type_id,
                    field_id: *field_id,
                    old_kind,
                    old_values,
                    old_overrides,
                },
                ChangeInvalidation::full(),
            ))
        }
        SchemaOp::ReorderFields { type_id, new_order } => {
            let td = doc
                .schema
                .type_def_mut(*type_id)
                .ok_or(OperationError::Schema(SchemaError::TypeNotFound(*type_id)))?;
            let old_order: Vec<FieldId> = td.fields.iter().map(|f| f.id).collect();
            let by_id: HashMap<FieldId, FieldDef> =
                td.fields.drain(..).map(|f| (f.id, f)).collect();
            let mut reordered = Vec::with_capacity(old_order.len());
            for fid in new_order {
                if let Some(f) = by_id.get(fid) {
                    reordered.push(f.clone());
                }
            }
            // Garante preservação caso falte algum ID na ordem enviada.
            for fid in &old_order {
                if !new_order.contains(fid) {
                    if let Some(f) = by_id.get(fid) {
                        reordered.push(f.clone());
                    }
                }
            }
            td.fields = reordered;
            Ok((
                InverseAction::RestoreFieldOrder {
                    type_id: *type_id,
                    old_order,
                },
                ChangeInvalidation::full(),
            ))
        }
        SchemaOp::DuplicateField {
            type_id,
            source_field_id,
            new_field,
            index,
        } => {
            if new_field.name.trim().is_empty() {
                return Err(OperationError::Schema(SchemaError::EmptyName));
            }
            if !new_field.is_scalar() {
                return Err(OperationError::Schema(SchemaError::IncompatibleFieldKind));
            }
            if doc
                .schema
                .has_duplicate_field_name(*type_id, &new_field.name, None)
            {
                return Err(OperationError::Schema(SchemaError::DuplicateFieldName(
                    new_field.name.trim().to_string(),
                )));
            }
            let td = doc
                .schema
                .type_def(*type_id)
                .ok_or(OperationError::Schema(SchemaError::TypeNotFound(*type_id)))?;
            let src = td.field(*source_field_id).ok_or(OperationError::Schema(
                SchemaError::FieldNotFound(*source_field_id, *type_id),
            ))?;
            if !src.is_scalar() {
                return Err(OperationError::Schema(SchemaError::IncompatibleFieldKind));
            }
            let src_is_calc = src.is_calculated();
            let new_fid = new_field.id;
            let old_groups = doc.schema.column_groups.clone();
            if let Some(td_mut) = doc.schema.type_def_mut(*type_id) {
                let pos = (*index).min(td_mut.fields.len());
                td_mut.fields.insert(pos, new_field.clone());
            }
            doc.schema.sync_groups_on_field_insert(*type_id, new_fid);

            let rec_ids: Vec<RecordId> = doc
                .iter_records()
                .filter(|r| r.type_id == *type_id)
                .map(|r| r.id)
                .collect();
            for rid in rec_ids {
                let src_addr = CellAddress::new(rid, *source_field_id);
                let dst_addr = CellAddress::new(rid, new_fid);
                if let Some(fmt) = doc.cell_formats.get(&src_addr).cloned() {
                    doc.cell_formats.insert(dst_addr, fmt);
                }
                if let Some(ovr) = doc.cell_overrides.get(&src_addr).cloned() {
                    doc.cell_overrides.insert(dst_addr, ovr);
                }
                if !src_is_calc {
                    if let Some(val) = doc
                        .record(rid)
                        .map(|r| r.get_scalar(*source_field_id).clone())
                        .filter(|v| !v.is_null())
                    {
                        if let Some(rec) = doc.record_mut(rid) {
                            rec.set_scalar(new_fid, val);
                        }
                    }
                }
            }
            Ok((
                InverseAction::RemoveAddedField {
                    type_id: *type_id,
                    field_id: new_fid,
                    old_groups,
                },
                ChangeInvalidation::full(),
            ))
        }
        SchemaOp::SetFieldFormula {
            type_id,
            field_id,
            formula,
            preserve_existing_as_overrides,
            frozen_values,
        } => {
            let td = doc
                .schema
                .type_def(*type_id)
                .ok_or(OperationError::Schema(SchemaError::TypeNotFound(*type_id)))?;
            let f =
                td.field(*field_id)
                    .ok_or(OperationError::Schema(SchemaError::FieldNotFound(
                        *field_id, *type_id,
                    )))?;
            if !f.is_scalar() {
                return Err(OperationError::Schema(SchemaError::IncompatibleFieldKind));
            }
            let old_formula = f.formula.clone();

            let mut old_scalar_values = Vec::new();
            let mut old_overrides = Vec::new();
            let rec_ids: Vec<RecordId> = doc
                .iter_records()
                .filter(|r| r.type_id == *type_id)
                .map(|r| r.id)
                .collect();

            for &rid in &rec_ids {
                let addr = CellAddress::new(rid, *field_id);
                if let Some(ovr) = doc.cell_overrides.get(&addr) {
                    old_overrides.push((addr, ovr.clone()));
                }
                if let Some(rec) = doc.record(rid) {
                    let val = rec.get_scalar(*field_id);
                    if !val.is_null() {
                        old_scalar_values.push((rid, val.clone()));
                    }
                }
            }

            if let Some(new_formula) = formula {
                if old_formula.is_none() {
                    for &rid in &rec_ids {
                        let removed = doc
                            .record_mut(rid)
                            .and_then(|rec| rec.scalar_values.remove(field_id));
                        if *preserve_existing_as_overrides {
                            if let Some(val) = removed.filter(|v| !v.is_null()) {
                                doc.cell_overrides.insert(
                                    CellAddress::new(rid, *field_id),
                                    CellOverride::Literal(val),
                                );
                            }
                        }
                    }
                }
                if let Some(f_mut) = doc
                    .schema
                    .type_def_mut(*type_id)
                    .and_then(|t| t.field_mut(*field_id))
                {
                    f_mut.formula = Some(new_formula.clone());
                }
            } else {
                doc.cell_overrides
                    .retain(|addr, _| addr.field_id != *field_id);
                for &rid in &rec_ids {
                    if let Some(rec) = doc.record_mut(rid) {
                        rec.scalar_values.remove(field_id);
                    }
                }
                for (rid, val) in frozen_values {
                    if !val.is_null() {
                        if let Some(rec) = doc.record_mut(*rid) {
                            rec.set_scalar(*field_id, val.clone());
                        }
                    }
                }
                if let Some(f_mut) = doc
                    .schema
                    .type_def_mut(*type_id)
                    .and_then(|t| t.field_mut(*field_id))
                {
                    f_mut.formula = None;
                }
            }

            Ok((
                InverseAction::RestoreFieldFormula {
                    type_id: *type_id,
                    field_id: *field_id,
                    old_formula,
                    old_scalar_values,
                    old_overrides,
                },
                ChangeInvalidation::full(),
            ))
        }
        SchemaOp::AddRecordType {
            parent_type_id,
            collection_field,
            new_type,
            field_index,
        } => {
            if new_type.name.trim().is_empty() || collection_field.name.trim().is_empty() {
                return Err(OperationError::Schema(SchemaError::EmptyName));
            }
            if !doc.schema.types.contains_key(parent_type_id) {
                return Err(OperationError::Schema(SchemaError::TypeNotFound(
                    *parent_type_id,
                )));
            }
            let new_type_id = new_type.id;
            if doc.schema.types.contains_key(&new_type_id) {
                return Err(OperationError::Invalid(format!(
                    "TypeId duplicado '{new_type_id}'"
                )));
            }
            let coll_fid = collection_field.id;
            doc.schema.types.insert(new_type_id, new_type.clone());
            let mut inserted_pos = None;
            if let Some(parent_td) = doc.schema.type_def_mut(*parent_type_id) {
                let pos = (*field_index).min(parent_td.fields.len());
                parent_td.fields.insert(pos, collection_field.clone());
                inserted_pos = Some(pos);
            }
            if let Err(err) = doc.schema.validate_strict_tree() {
                if let (Some(pos), Some(parent_td)) =
                    (inserted_pos, doc.schema.type_def_mut(*parent_type_id))
                {
                    if pos < parent_td.fields.len() {
                        parent_td.fields.remove(pos);
                    }
                }
                doc.schema.types.remove(&new_type_id);
                return Err(err.into());
            }
            Ok((
                InverseAction::RemoveAddedRecordType {
                    parent_type_id: *parent_type_id,
                    collection_field_id: coll_fid,
                    type_id: new_type_id,
                },
                ChangeInvalidation::full(),
            ))
        }
        SchemaOp::RenameRecordType { type_id, new_name } => {
            if new_name.trim().is_empty() {
                return Err(OperationError::Schema(SchemaError::EmptyName));
            }
            let td = doc
                .schema
                .type_def_mut(*type_id)
                .ok_or(OperationError::Schema(SchemaError::TypeNotFound(*type_id)))?;
            let old_name = td.name.clone();
            td.name = new_name.clone();
            if let Some((parent_tid, fid)) = doc.schema.parent_of_type(*type_id) {
                if let Some(pf) = doc
                    .schema
                    .type_def_mut(parent_tid)
                    .and_then(|p| p.field_mut(fid))
                {
                    pf.name = new_name.clone();
                }
            }
            Ok((
                InverseAction::RestoreRecordTypeName {
                    type_id: *type_id,
                    old_name,
                },
                ChangeInvalidation::full(),
            ))
        }
        SchemaOp::RemoveRecordType { type_id } => {
            let (parent_tid, coll_fid) = doc
                .schema
                .parent_of_type(*type_id)
                .ok_or(OperationError::Schema(SchemaError::CannotRemoveRootType))?;
            let field_index = doc
                .schema
                .type_def(parent_tid)
                .and_then(|p| p.fields.iter().position(|f| f.id == coll_fid))
                .unwrap_or(0);
            let collection_field = doc
                .schema
                .type_def(parent_tid)
                .and_then(|p| p.fields.get(field_index))
                .cloned()
                .ok_or(OperationError::Schema(SchemaError::FieldNotFound(
                    coll_fid, parent_tid,
                )))?;

            let mut child_subtrees = Vec::new();
            let mut cell_formats = Vec::new();
            let mut cell_overrides = Vec::new();
            let parent_ids: Vec<RecordId> = doc
                .iter_records()
                .filter(|r| r.type_id == parent_tid)
                .map(|r| r.id)
                .collect();
            for pid in parent_ids {
                let cids = doc
                    .record(pid)
                    .and_then(|r| r.child_lists.get(&coll_fid))
                    .cloned()
                    .unwrap_or_default();
                let mut subs = Vec::new();
                for cid in cids {
                    cell_formats.extend(collect_subtree_formats(doc, cid));
                    cell_overrides.extend(collect_subtree_overrides(doc, cid));
                    if let Some((_, _, sub)) = doc.remove_subtree(cid) {
                        subs.push(sub);
                    }
                }
                if let Some(p) = doc.record_mut(pid) {
                    p.child_lists.remove(&coll_fid);
                }
                if !subs.is_empty() {
                    child_subtrees.push((pid, subs));
                }
            }

            let old_groups = doc.schema.column_groups.clone();
            let old_conditional_formats = doc.schema.conditional_formats.clone();
            let mut removed_types = Vec::new();
            for tid in doc.schema.subtree_types(*type_id) {
                if let Some(t) = doc.schema.types.remove(&tid) {
                    removed_types.push(t);
                }
                doc.schema.column_groups.retain(|g| g.type_id != tid);
            }
            if let Some(ptd) = doc.schema.type_def_mut(parent_tid) {
                ptd.fields.retain(|f| f.id != coll_fid);
            }
            {
                let types = &doc.schema.types;
                doc.schema
                    .conditional_formats
                    .retain(|r| types.values().any(|td| td.field(r.field_id).is_some()));
            }

            Ok((
                InverseAction::RestoreRemovedRecordType {
                    parent_type_id: parent_tid,
                    collection_field,
                    field_index,
                    removed_types,
                    child_subtrees,
                    cell_formats,
                    cell_overrides,
                    old_groups,
                    old_conditional_formats,
                },
                ChangeInvalidation::full(),
            ))
        }
        SchemaOp::SetColumnGroups { groups } => {
            let old_groups = doc.schema.column_groups.clone();
            doc.schema.column_groups = groups.clone();
            Ok((
                InverseAction::RestoreColumnGroups { old_groups },
                ChangeInvalidation::full(),
            ))
        }
        SchemaOp::SetFieldListOptions {
            type_id,
            field_id,
            options,
        } => {
            let td = doc
                .schema
                .type_def_mut(*type_id)
                .ok_or(OperationError::Schema(SchemaError::TypeNotFound(*type_id)))?;
            let f = td.field_mut(*field_id).ok_or(OperationError::Schema(
                SchemaError::FieldNotFound(*field_id, *type_id),
            ))?;
            let old_options = f.list_options.clone();
            f.list_options = options.clone();
            Ok((
                InverseAction::RestoreFieldListOptions {
                    type_id: *type_id,
                    field_id: *field_id,
                    old_options,
                },
                ChangeInvalidation {
                    touched_fields: vec![*field_id],
                    ..Default::default()
                },
            ))
        }
        SchemaOp::SetFieldUniqueness {
            type_id,
            field_id,
            unique_policy,
            unique_scope,
        } => {
            let td = doc
                .schema
                .type_def_mut(*type_id)
                .ok_or(OperationError::Schema(SchemaError::TypeNotFound(*type_id)))?;
            let f = td.field_mut(*field_id).ok_or(OperationError::Schema(
                SchemaError::FieldNotFound(*field_id, *type_id),
            ))?;
            let old_policy = f.unique_policy;
            let old_scope = f.unique_scope;
            f.unique_policy = *unique_policy;
            f.unique_scope = *unique_scope;
            Ok((
                InverseAction::RestoreFieldUniqueness {
                    type_id: *type_id,
                    field_id: *field_id,
                    old_policy,
                    old_scope,
                },
                ChangeInvalidation {
                    touched_fields: vec![*field_id],
                    ..Default::default()
                },
            ))
        }
        SchemaOp::AddCustomFormat(def) => {
            if def.name.trim().is_empty() {
                return Err(OperationError::Schema(SchemaError::EmptyName));
            }
            let old_formats = doc.schema.custom_formats.clone();
            if let Some(existing) = doc
                .schema
                .custom_formats
                .iter_mut()
                .find(|c| c.id == def.id)
            {
                *existing = def.clone();
            } else {
                doc.schema.custom_formats.push(def.clone());
            }
            Ok((
                InverseAction::RestoreCustomFormats { old_formats },
                ChangeInvalidation::full(),
            ))
        }
        SchemaOp::RenameCustomFormat { id, new_name } => {
            if new_name.trim().is_empty() {
                return Err(OperationError::Schema(SchemaError::EmptyName));
            }
            let old_formats = doc.schema.custom_formats.clone();
            if let Some(cf) = doc.schema.custom_formats.iter_mut().find(|c| c.id == *id) {
                cf.name = new_name.trim().to_string();
            }
            Ok((
                InverseAction::RestoreCustomFormats { old_formats },
                ChangeInvalidation::full(),
            ))
        }
        SchemaOp::RemoveCustomFormat { id } => {
            let old_formats = doc.schema.custom_formats.clone();
            doc.schema.custom_formats.retain(|c| c.id != *id);
            Ok((
                InverseAction::RestoreCustomFormats { old_formats },
                ChangeInvalidation::full(),
            ))
        }
    }
}

fn apply_format_forward(
    doc: &mut Document,
    op: &FormatOp,
) -> Result<(InverseAction, ChangeInvalidation), OperationError> {
    match op {
        FormatOp::SetColumnFormat {
            type_id,
            field_id,
            format,
        } => {
            let td = doc
                .schema
                .type_def_mut(*type_id)
                .ok_or(OperationError::Schema(SchemaError::TypeNotFound(*type_id)))?;
            let f = td.field_mut(*field_id).ok_or(OperationError::Schema(
                SchemaError::FieldNotFound(*field_id, *type_id),
            ))?;
            let old_format = f.format.clone();
            f.format = format.clone();
            Ok((
                InverseAction::RestoreColumnFormat {
                    type_id: *type_id,
                    field_id: *field_id,
                    old_format,
                },
                ChangeInvalidation {
                    touched_fields: vec![*field_id],
                    ..Default::default()
                },
            ))
        }
        FormatOp::SetCellFormat { address, format } => {
            if doc.record(address.record_id).is_none() {
                return Err(OperationError::RecordNotFound(address.record_id));
            }
            let old_format = if format.is_empty() {
                doc.cell_formats.remove(address)
            } else {
                doc.cell_formats.insert(*address, format.clone())
            };
            Ok((
                InverseAction::RestoreCellFormat {
                    address: *address,
                    old_format,
                },
                ChangeInvalidation {
                    touched_records: vec![address.record_id],
                    touched_fields: vec![address.field_id],
                    ..Default::default()
                },
            ))
        }
        FormatOp::ClearCellFormat { address } => {
            let old_format = doc.cell_formats.remove(address);
            Ok((
                InverseAction::RestoreCellFormat {
                    address: *address,
                    old_format,
                },
                ChangeInvalidation {
                    touched_records: vec![address.record_id],
                    touched_fields: vec![address.field_id],
                    ..Default::default()
                },
            ))
        }
        FormatOp::SetConditionalFormats { rules } => {
            let mut touched_fields: Vec<FieldId> = doc
                .schema
                .conditional_formats
                .iter()
                .map(|r| r.field_id)
                .chain(rules.iter().map(|r| r.field_id))
                .collect();
            touched_fields.sort_unstable();
            touched_fields.dedup();
            let old_rules = doc.schema.conditional_formats.clone();
            doc.schema.conditional_formats = rules.clone();
            Ok((
                InverseAction::RestoreConditionalFormats { old_rules },
                ChangeInvalidation {
                    touched_fields,
                    ..Default::default()
                },
            ))
        }
        FormatOp::SetCharts { charts } => {
            let old_charts = doc.schema.charts.clone();
            doc.schema.charts = charts.clone();
            Ok((
                InverseAction::RestoreCharts { old_charts },
                ChangeInvalidation {
                    schema_changed: true,
                    ..Default::default()
                },
            ))
        }
    }
}

pub(crate) fn apply_inverse(
    doc: &mut Document,
    action: &InverseAction,
) -> Result<ChangeInvalidation, OperationError> {
    match action {
        InverseAction::Batch(items) => {
            let mut total = ChangeInvalidation::default();
            for item in items.iter().rev() {
                total.merge(apply_inverse(doc, item)?);
            }
            Ok(total)
        }
        InverseAction::RestoreCellValue { address, old_value } => {
            let rec = doc
                .record_mut(address.record_id)
                .ok_or(OperationError::RecordNotFound(address.record_id))?;
            rec.set_scalar(address.field_id, old_value.clone());
            Ok(ChangeInvalidation {
                touched_records: vec![address.record_id],
                touched_fields: vec![address.field_id],
                ..Default::default()
            })
        }
        InverseAction::RestoreCellOverride {
            address,
            old_override,
        } => {
            match old_override {
                Some(ovr) => {
                    doc.cell_overrides.insert(*address, ovr.clone());
                }
                None => {
                    doc.cell_overrides.remove(address);
                }
            }
            Ok(ChangeInvalidation {
                touched_records: vec![address.record_id],
                touched_fields: vec![address.field_id],
                ..Default::default()
            })
        }
        InverseAction::DeleteInsertedRecord { record_id } => {
            let Some((parent, index, subtree)) = doc.remove_subtree(*record_id) else {
                return Ok(ChangeInvalidation::default());
            };
            let mut removed_records = Vec::new();
            collect_subtree_typed_ids(&subtree, &mut removed_records);
            let touched_root_index = parent.is_none().then_some(index);
            let touched_records = match parent {
                Some((p, _)) => vec![p],
                None => vec![*record_id],
            };
            Ok(ChangeInvalidation {
                full_rebuild: false,
                touched_records,
                touched_collections: parent.map(|(p, f)| vec![(Some(p), f)]).unwrap_or_default(),
                removed_records,
                touched_root_index,
                ..Default::default()
            })
        }
        InverseAction::ReinsertRemovedSubtree {
            parent,
            index,
            subtree,
            saved_cell_formats,
            saved_cell_overrides,
        } => {
            let clamped_root_idx = parent
                .is_none()
                .then(|| (*index).min(doc.root_records.len()));
            let mut inserted_records = Vec::new();
            collect_subtree_typed_ids(subtree, &mut inserted_records);
            doc.insert_subtree_at(*parent, *index, subtree.clone());
            for (addr, fmt) in saved_cell_formats {
                doc.cell_formats.insert(*addr, fmt.clone());
            }
            for (addr, ovr) in saved_cell_overrides {
                doc.cell_overrides.insert(*addr, ovr.clone());
            }
            let touched_records = match parent {
                Some((p, _)) => vec![*p, subtree.id],
                None => vec![subtree.id],
            };
            Ok(ChangeInvalidation {
                full_rebuild: false,
                touched_records,
                touched_collections: parent.map(|(p, f)| vec![(Some(p), f)]).unwrap_or_default(),
                inserted_records,
                touched_root_index: clamped_root_idx,
                ..Default::default()
            })
        }
        InverseAction::RestoreMovedRecord {
            record_id,
            old_parent,
            old_index,
        } => {
            let cur_parent = doc.record(*record_id).and_then(|r| r.parent);
            detach_record(doc, *record_id, cur_parent);
            attach_record(doc, *record_id, *old_parent, *old_index);
            Ok(ChangeInvalidation {
                full_rebuild: true,
                ..Default::default()
            })
        }
        InverseAction::RestoreRecordOrder { parent, old_order } => {
            if let Some((pid, fid)) = parent {
                if let Some(p) = doc.record_mut(*pid) {
                    p.child_lists.insert(*fid, old_order.clone());
                }
            } else {
                doc.root_records = old_order.clone();
            }
            doc.reindex_sibling_slice(*parent, 0);
            Ok(ChangeInvalidation {
                full_rebuild: true,
                ..Default::default()
            })
        }
        InverseAction::RemoveAddedField {
            type_id,
            field_id,
            old_groups,
        } => {
            if let Some(td) = doc.schema.type_def_mut(*type_id) {
                td.fields.retain(|f| f.id != *field_id);
            }
            doc.schema.column_groups = old_groups.clone();
            doc.cell_formats
                .retain(|addr, _| addr.field_id != *field_id);
            doc.cell_overrides
                .retain(|addr, _| addr.field_id != *field_id);
            for rec in doc.iter_records_mut() {
                if rec.type_id == *type_id {
                    rec.scalar_values.remove(field_id);
                }
            }
            Ok(ChangeInvalidation::full())
        }
        InverseAction::RestoreRemovedField {
            type_id,
            field,
            index,
            scalar_values,
            cell_formats,
            cell_overrides,
            child_subtrees,
            removed_types,
            old_groups,
            old_conditional_formats,
        } => {
            for t in removed_types {
                doc.schema.types.insert(t.id, t.clone());
            }
            if let Some(td) = doc.schema.type_def_mut(*type_id) {
                let pos = (*index).min(td.fields.len());
                td.fields.insert(pos, field.clone());
            }
            doc.schema.column_groups = old_groups.clone();
            doc.schema.conditional_formats = old_conditional_formats.clone();
            for (rid, val) in scalar_values {
                if let Some(rec) = doc.record_mut(*rid) {
                    rec.set_scalar(field.id, val.clone());
                }
            }
            for (pid, subs) in child_subtrees {
                for (i, sub) in subs.iter().enumerate() {
                    doc.insert_subtree_at(Some((*pid, field.id)), i, sub.clone());
                }
            }
            for (addr, fmt) in cell_formats {
                doc.cell_formats.insert(*addr, fmt.clone());
            }
            for (addr, ovr) in cell_overrides {
                doc.cell_overrides.insert(*addr, ovr.clone());
            }
            Ok(ChangeInvalidation::full())
        }
        InverseAction::RestoreFieldName {
            type_id,
            field_id,
            old_name,
        } => {
            if let Some(f) = doc
                .schema
                .type_def_mut(*type_id)
                .and_then(|td| td.field_mut(*field_id))
            {
                f.name = old_name.clone();
            }
            Ok(ChangeInvalidation::full())
        }
        InverseAction::RestoreFieldKind {
            type_id,
            field_id,
            old_kind,
            old_values,
            old_overrides,
        } => {
            if let Some(f) = doc
                .schema
                .type_def_mut(*type_id)
                .and_then(|td| td.field_mut(*field_id))
            {
                f.kind = old_kind.clone();
            }
            for rec in doc.iter_records_mut() {
                if rec.type_id == *type_id {
                    rec.scalar_values.remove(field_id);
                }
            }
            for (rid, val) in old_values {
                if let Some(rec) = doc.record_mut(*rid) {
                    rec.set_scalar(*field_id, val.clone());
                }
            }
            for (addr, ov) in old_overrides {
                doc.cell_overrides.insert(*addr, ov.clone());
            }
            Ok(ChangeInvalidation::full())
        }
        InverseAction::RestoreFieldOrder { type_id, old_order } => {
            if let Some(td) = doc.schema.type_def_mut(*type_id) {
                let by_id: HashMap<FieldId, FieldDef> =
                    td.fields.drain(..).map(|f| (f.id, f)).collect();
                for fid in old_order {
                    if let Some(f) = by_id.get(fid) {
                        td.fields.push(f.clone());
                    }
                }
            }
            Ok(ChangeInvalidation::full())
        }
        InverseAction::RestoreFieldFormula {
            type_id,
            field_id,
            old_formula,
            old_scalar_values,
            old_overrides,
        } => {
            if let Some(f) = doc
                .schema
                .type_def_mut(*type_id)
                .and_then(|td| td.field_mut(*field_id))
            {
                f.formula = old_formula.clone();
            }
            doc.cell_overrides
                .retain(|addr, _| addr.field_id != *field_id);
            for (addr, ovr) in old_overrides {
                doc.cell_overrides.insert(*addr, ovr.clone());
            }
            for rec in doc.iter_records_mut() {
                if rec.type_id == *type_id {
                    rec.scalar_values.remove(field_id);
                }
            }
            for (rid, val) in old_scalar_values {
                if let Some(rec) = doc.record_mut(*rid) {
                    rec.set_scalar(*field_id, val.clone());
                }
            }
            Ok(ChangeInvalidation::full())
        }
        InverseAction::RemoveAddedRecordType {
            parent_type_id,
            collection_field_id,
            type_id,
        } => {
            if let Some(ptd) = doc.schema.type_def_mut(*parent_type_id) {
                ptd.fields.retain(|f| f.id != *collection_field_id);
            }
            doc.schema.types.remove(type_id);
            Ok(ChangeInvalidation::full())
        }
        InverseAction::RestoreRecordTypeName { type_id, old_name } => {
            if let Some(td) = doc.schema.type_def_mut(*type_id) {
                td.name = old_name.clone();
            }
            if let Some((parent_tid, fid)) = doc.schema.parent_of_type(*type_id) {
                if let Some(pf) = doc
                    .schema
                    .type_def_mut(parent_tid)
                    .and_then(|p| p.field_mut(fid))
                {
                    pf.name = old_name.clone();
                }
            }
            Ok(ChangeInvalidation::full())
        }
        InverseAction::RestoreRemovedRecordType {
            parent_type_id,
            collection_field,
            field_index,
            removed_types,
            child_subtrees,
            cell_formats,
            cell_overrides,
            old_groups,
            old_conditional_formats,
        } => {
            for t in removed_types {
                doc.schema.types.insert(t.id, t.clone());
            }
            if let Some(ptd) = doc.schema.type_def_mut(*parent_type_id) {
                let pos = (*field_index).min(ptd.fields.len());
                ptd.fields.insert(pos, collection_field.clone());
            }
            doc.schema.column_groups = old_groups.clone();
            doc.schema.conditional_formats = old_conditional_formats.clone();
            for (pid, subs) in child_subtrees {
                for (i, sub) in subs.iter().enumerate() {
                    doc.insert_subtree_at(Some((*pid, collection_field.id)), i, sub.clone());
                }
            }
            for (addr, fmt) in cell_formats {
                doc.cell_formats.insert(*addr, fmt.clone());
            }
            for (addr, ovr) in cell_overrides {
                doc.cell_overrides.insert(*addr, ovr.clone());
            }
            Ok(ChangeInvalidation::full())
        }
        InverseAction::RestoreColumnGroups { old_groups } => {
            doc.schema.column_groups = old_groups.clone();
            Ok(ChangeInvalidation::full())
        }
        InverseAction::RestoreFieldListOptions {
            type_id,
            field_id,
            old_options,
        } => {
            if let Some(f) = doc
                .schema
                .type_def_mut(*type_id)
                .and_then(|td| td.field_mut(*field_id))
            {
                f.list_options = old_options.clone();
            }
            Ok(ChangeInvalidation {
                touched_fields: vec![*field_id],
                ..Default::default()
            })
        }
        InverseAction::RestoreFieldUniqueness {
            type_id,
            field_id,
            old_policy,
            old_scope,
        } => {
            if let Some(f) = doc
                .schema
                .type_def_mut(*type_id)
                .and_then(|td| td.field_mut(*field_id))
            {
                f.unique_policy = *old_policy;
                f.unique_scope = *old_scope;
            }
            Ok(ChangeInvalidation {
                touched_fields: vec![*field_id],
                ..Default::default()
            })
        }
        InverseAction::RestoreCustomFormats { old_formats } => {
            doc.schema.custom_formats = old_formats.clone();
            Ok(ChangeInvalidation::full())
        }
        InverseAction::RestoreColumnFormat {
            type_id,
            field_id,
            old_format,
        } => {
            if let Some(f) = doc
                .schema
                .type_def_mut(*type_id)
                .and_then(|td| td.field_mut(*field_id))
            {
                f.format = old_format.clone();
            }
            Ok(ChangeInvalidation {
                touched_fields: vec![*field_id],
                ..Default::default()
            })
        }
        InverseAction::RestoreCellFormat {
            address,
            old_format,
        } => {
            match old_format {
                Some(fmt) => {
                    doc.cell_formats.insert(*address, fmt.clone());
                }
                None => {
                    doc.cell_formats.remove(address);
                }
            }
            Ok(ChangeInvalidation {
                touched_records: vec![address.record_id],
                touched_fields: vec![address.field_id],
                ..Default::default()
            })
        }
        InverseAction::RestoreConditionalFormats { old_rules } => {
            let mut touched_fields: Vec<FieldId> = doc
                .schema
                .conditional_formats
                .iter()
                .map(|r| r.field_id)
                .chain(old_rules.iter().map(|r| r.field_id))
                .collect();
            touched_fields.sort_unstable();
            touched_fields.dedup();
            doc.schema.conditional_formats = old_rules.clone();
            Ok(ChangeInvalidation {
                touched_fields,
                ..Default::default()
            })
        }
        InverseAction::RestoreCharts { old_charts } => {
            doc.schema.charts = old_charts.clone();
            Ok(ChangeInvalidation {
                schema_changed: true,
                ..Default::default()
            })
        }
    }
}

fn collect_subtree_formats(doc: &Document, record_id: RecordId) -> Vec<(CellAddress, Format)> {
    let mut out = Vec::new();
    let mut stack = vec![record_id];
    while let Some(rid) = stack.pop() {
        for (addr, fmt) in &doc.cell_formats {
            if addr.record_id == rid {
                out.push((*addr, fmt.clone()));
            }
        }
        if let Some(rec) = doc.record(rid) {
            for children in rec.child_lists.values() {
                stack.extend(children.iter().copied());
            }
        }
    }
    out
}

fn collect_subtree_overrides(
    doc: &Document,
    record_id: RecordId,
) -> Vec<(CellAddress, CellOverride)> {
    let mut out = Vec::new();
    let mut stack = vec![record_id];
    while let Some(rid) = stack.pop() {
        for (addr, ovr) in &doc.cell_overrides {
            if addr.record_id == rid {
                out.push((*addr, ovr.clone()));
            }
        }
        if let Some(rec) = doc.record(rid) {
            for children in rec.child_lists.values() {
                stack.extend(children.iter().copied());
            }
        }
    }
    out
}

fn detach_record(
    doc: &mut Document,
    record_id: RecordId,
    old_parent: Option<(RecordId, FieldId)>,
) -> usize {
    if let Some((pid, fid)) = old_parent {
        let idx = doc
            .record(pid)
            .and_then(|p| p.child_lists.get(&fid))
            .and_then(|v| v.iter().position(|id| *id == record_id))
            .unwrap_or(0);
        if let Some(p) = doc.record_mut(pid) {
            if let Some(v) = p.child_lists.get_mut(&fid) {
                v.retain(|id| *id != record_id);
            }
        }
        doc.reindex_sibling_slice(old_parent, idx);
        idx
    } else {
        let idx = doc
            .root_records
            .iter()
            .position(|id| *id == record_id)
            .unwrap_or(0);
        doc.root_records.retain(|id| *id != record_id);
        doc.reindex_sibling_slice(None, idx);
        idx
    }
}

fn attach_record(
    doc: &mut Document,
    record_id: RecordId,
    new_parent: Option<(RecordId, FieldId)>,
    new_index: usize,
) {
    if let Some(rec) = doc.record_mut(record_id) {
        rec.parent = new_parent;
    }
    if let Some((pid, fid)) = new_parent {
        let pos = if let Some(p) = doc.record_mut(pid) {
            let list = p.child_lists.entry(fid).or_default();
            let pos = new_index.min(list.len());
            list.insert(pos, record_id);
            pos
        } else {
            return;
        };
        doc.reindex_sibling_slice(new_parent, pos);
    } else {
        let pos = new_index.min(doc.root_records.len());
        doc.root_records.insert(pos, record_id);
        doc.reindex_sibling_slice(None, pos);
    }
}

fn is_exact_permutation(old_order: &[RecordId], new_order: &[RecordId]) -> bool {
    if old_order.len() != new_order.len() {
        return false;
    }
    let old_set: HashSet<RecordId> = old_order.iter().copied().collect();
    let mut seen = HashSet::with_capacity(new_order.len());
    new_order
        .iter()
        .all(|id| old_set.contains(id) && seen.insert(*id))
}
