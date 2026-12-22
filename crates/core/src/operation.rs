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

//! Operações serializáveis sobre dados, schema e formatação.
//!
//! Toda mutação do documento passa por `Operation` para manter histórico único de
//! undo/redo e preparar futura replicação por log de operações (`docs/03-modelo-e-arquitetura.md`).

use crate::charts::BlockChartDef;
use crate::conditional::ConditionalFormatRule;
use crate::format_model::Format;
use crate::ids::{CellAddress, CustomFormatId, FieldId, OperationId, RecordId, TypeId};
use crate::record::RecordSubtree;
use crate::schema::{ColumnGroup, CustomFormatDef, FieldDef, FieldKind, ListOption, TypeDef};
use crate::value::{CellOverride, Value};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OperationEnvelope {
    pub id: OperationId,
    pub operation: Operation,
}

impl OperationEnvelope {
    #[must_use]
    pub fn new(operation: Operation) -> Self {
        Self {
            id: OperationId::new(),
            operation,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Operation {
    Data(DataOp),
    Schema(SchemaOp),
    Format(FormatOp),
    Batch(Vec<Operation>),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DataOp {
    InsertRecord {
        record: RecordSubtree,
        index: usize,
    },
    DeleteRecord {
        record_id: RecordId,
    },
    MoveRecord {
        record_id: RecordId,
        new_parent: Option<(RecordId, FieldId)>,
        new_index: usize,
    },
    SetCellValue {
        address: CellAddress,
        value: Value,
    },
    ClearCellValue {
        address: CellAddress,
    },
    InsertChildRecord {
        parent_id: RecordId,
        collection_field: FieldId,
        record: RecordSubtree,
        index: usize,
    },
    DeleteChildRecord {
        parent_id: RecordId,
        collection_field: FieldId,
        record_id: RecordId,
    },
    ReorderRecords {
        parent: Option<(RecordId, FieldId)>,
        new_order: Vec<RecordId>,
    },
    SetCellOverride {
        address: CellAddress,
        override_val: CellOverride,
    },
    ClearCellOverride {
        address: CellAddress,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SchemaOp {
    AddField {
        type_id: TypeId,
        field: FieldDef,
        index: usize,
    },
    RemoveField {
        type_id: TypeId,
        field_id: FieldId,
    },
    RenameField {
        type_id: TypeId,
        field_id: FieldId,
        new_name: String,
    },
    ChangeFieldKind {
        type_id: TypeId,
        field_id: FieldId,
        new_kind: FieldKind,
        default_year: i32,
    },
    ReorderFields {
        type_id: TypeId,
        new_order: Vec<FieldId>,
    },
    DuplicateField {
        type_id: TypeId,
        source_field_id: FieldId,
        new_field: FieldDef,
        index: usize,
    },
    SetFieldFormula {
        type_id: TypeId,
        field_id: FieldId,
        formula: Option<String>,
        preserve_existing_as_overrides: bool,
        frozen_values: Vec<(RecordId, Value)>,
    },
    AddRecordType {
        parent_type_id: TypeId,
        collection_field: FieldDef,
        new_type: TypeDef,
        field_index: usize,
    },
    RenameRecordType {
        type_id: TypeId,
        new_name: String,
    },
    RemoveRecordType {
        type_id: TypeId,
    },
    SetColumnGroups {
        groups: Vec<ColumnGroup>,
    },
    SetFieldListOptions {
        type_id: TypeId,
        field_id: FieldId,
        options: Vec<ListOption>,
    },
    SetFieldUniqueness {
        type_id: TypeId,
        field_id: FieldId,
        unique_policy: crate::schema::UniquePolicy,
        unique_scope: crate::schema::UniqueScope,
    },
    AddCustomFormat(CustomFormatDef),
    RenameCustomFormat {
        id: CustomFormatId,
        new_name: String,
    },
    RemoveCustomFormat {
        id: CustomFormatId,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FormatOp {
    SetColumnFormat {
        type_id: TypeId,
        field_id: FieldId,
        format: Format,
    },
    SetCellFormat {
        address: CellAddress,
        format: Format,
    },
    ClearCellFormat {
        address: CellAddress,
    },
    SetConditionalFormats {
        rules: Vec<ConditionalFormatRule>,
    },
    SetCharts {
        charts: Vec<BlockChartDef>,
    },
}

/// Descreve o escopo mínimo afetado por uma operação aplicada ou revertida.
///
/// Permite que `nestor_view` e `nestor_formulas` invalidem apenas os registros e
/// campos tocados em vez de reconstruir toda a grade a cada edição de célula.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChangeInvalidation {
    pub full_rebuild: bool,
    pub schema_changed: bool,
    pub touched_records: Vec<RecordId>,
    pub touched_fields: Vec<FieldId>,
    pub touched_collections: Vec<(Option<RecordId>, FieldId)>,
    pub inserted_records: Vec<(TypeId, RecordId)>,
    pub removed_records: Vec<(TypeId, RecordId)>,
    pub touched_root_index: Option<usize>,
}

impl ChangeInvalidation {
    #[must_use]
    pub fn full() -> Self {
        Self {
            full_rebuild: true,
            schema_changed: true,
            ..Self::default()
        }
    }

    pub fn merge(&mut self, other: Self) {
        self.full_rebuild |= other.full_rebuild;
        self.schema_changed |= other.schema_changed;
        self.touched_records.extend(other.touched_records);
        self.touched_fields.extend(other.touched_fields);
        self.touched_collections.extend(other.touched_collections);
        self.inserted_records.extend(other.inserted_records);
        self.removed_records.extend(other.removed_records);
        self.touched_root_index = match (self.touched_root_index, other.touched_root_index) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
    }
}
