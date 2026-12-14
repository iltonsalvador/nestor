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

//! Estrutura de registro individual e snapshot recursivo de subárvore.
//!
//! Os registros formam uma árvore em `Document` via `parent` e `child_lists`, usando
//! `RecordId` estáveis em vez de índices de linha para sobreviver a ordenação e filtros.

use crate::ids::{FieldId, RecordId, TypeId};
use crate::value::Value;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

static NULL_VALUE: Value = Value::Null;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Record {
    pub id: RecordId,
    pub type_id: TypeId,
    pub parent: Option<(RecordId, FieldId)>,
    pub scalar_values: HashMap<FieldId, Value>,
    pub child_lists: HashMap<FieldId, Vec<RecordId>>,
    /// Índice físico em `parent` (ou `root_records`), mantido em memória para consulta O(1) (`[B01]`).
    #[serde(skip, default)]
    pub(crate) sibling_index: usize,
}

impl PartialEq for Record {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
            && self.type_id == other.type_id
            && self.parent == other.parent
            && self.scalar_values == other.scalar_values
            && self.child_lists == other.child_lists
    }
}

impl Eq for Record {}

impl Record {
    #[must_use]
    pub fn new(id: RecordId, type_id: TypeId, parent: Option<(RecordId, FieldId)>) -> Self {
        Self {
            id,
            type_id,
            parent,
            scalar_values: HashMap::new(),
            child_lists: HashMap::new(),
            sibling_index: 0,
        }
    }

    /// Retorna o valor escalar ou `Value::Null` quando ausente (semântica unificada de célula vazia).
    ///
    /// Devolve referência a `NULL_VALUE` estático para evitar alocações ao consultar células vazias.
    #[must_use]
    pub fn get_scalar(&self, field_id: FieldId) -> &Value {
        self.scalar_values.get(&field_id).unwrap_or(&NULL_VALUE)
    }

    /// Define o valor de um campo escalar, removendo a chave quando `Value::Null`.
    ///
    /// Células vazias não são mantidas no `HashMap` para reduzir memória e tamanho no `.eda`.
    pub fn set_scalar(&mut self, field_id: FieldId, value: Value) {
        if value.is_null() {
            self.scalar_values.remove(&field_id);
        } else {
            self.scalar_values.insert(field_id, value);
        }
    }

    #[must_use]
    pub fn children(&self, field_id: FieldId) -> &[RecordId] {
        self.child_lists
            .get(&field_id)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }
}

/// Snapshot serializável de um registro e todos os seus descendentes (para inserção e undo).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordSubtree {
    pub id: RecordId,
    pub type_id: TypeId,
    pub scalar_values: HashMap<FieldId, Value>,
    pub children: HashMap<FieldId, Vec<RecordSubtree>>,
}

impl RecordSubtree {
    #[must_use]
    pub fn new_empty(id: RecordId, type_id: TypeId) -> Self {
        Self {
            id,
            type_id,
            scalar_values: HashMap::new(),
            children: HashMap::new(),
        }
    }
}
