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

//! Definição de schema em árvore estrita na v1.

use crate::format_model::Format;
use crate::ids::{FieldId, TypeId};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use thiserror::Error;

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum SchemaError {
    #[error("tipo '{0}' não encontrado no schema")]
    TypeNotFound(TypeId),
    #[error("campo '{0}' não encontrado no tipo '{1}'")]
    FieldNotFound(FieldId, TypeId),
    #[error("campo '{0}' não encontrado")]
    GlobalFieldNotFound(FieldId),
    #[error("não é possível remover o tipo raiz")]
    CannotRemoveRootType,
    #[error("ciclo detectado no schema envolvendo o tipo '{0}'")]
    CycleDetected(TypeId),
    #[error("o tipo '{0}' é referenciado por mais de uma coleção (violação da árvore estrita)")]
    SharedTypeNotAllowed(TypeId),
    #[error("nome inválido ou vazio")]
    EmptyName,
    #[error("operação incompatível com o tipo do campo")]
    IncompatibleFieldKind,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ScalarKind {
    Text,
    Number,
    Date,
    Boolean,
}

impl ScalarKind {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Text => "Texto",
            Self::Number => "Número",
            Self::Date => "Data",
            Self::Boolean => "Booleano",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FieldKind {
    Scalar(ScalarKind),
    List { item_type: TypeId },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldDef {
    pub id: FieldId,
    pub name: String,
    pub kind: FieldKind,
    pub format: Format,
}

impl FieldDef {
    #[must_use]
    pub fn scalar(name: impl Into<String>, kind: ScalarKind) -> Self {
        Self {
            id: FieldId::new(),
            name: name.into(),
            kind: FieldKind::Scalar(kind),
            format: Format::default(),
        }
    }

    #[must_use]
    pub fn list(name: impl Into<String>, item_type: TypeId) -> Self {
        Self {
            id: FieldId::new(),
            name: name.into(),
            kind: FieldKind::List { item_type },
            format: Format::default(),
        }
    }

    #[must_use]
    pub fn is_scalar(&self) -> bool {
        matches!(self.kind, FieldKind::Scalar(_))
    }

    #[must_use]
    pub fn scalar_kind(&self) -> Option<ScalarKind> {
        match self.kind {
            FieldKind::Scalar(k) => Some(k),
            FieldKind::List { .. } => None,
        }
    }

    #[must_use]
    pub fn list_item_type(&self) -> Option<TypeId> {
        match self.kind {
            FieldKind::List { item_type } => Some(item_type),
            FieldKind::Scalar(_) => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TypeDef {
    pub id: TypeId,
    pub name: String,
    pub fields: Vec<FieldDef>,
}

impl TypeDef {
    #[must_use]
    pub fn new(name: impl Into<String>, fields: Vec<FieldDef>) -> Self {
        Self {
            id: TypeId::new(),
            name: name.into(),
            fields,
        }
    }

    pub fn scalar_fields(&self) -> impl Iterator<Item = &FieldDef> {
        self.fields.iter().filter(|f| f.is_scalar())
    }

    pub fn list_fields(&self) -> impl Iterator<Item = &FieldDef> {
        self.fields.iter().filter(|f| !f.is_scalar())
    }

    #[must_use]
    pub fn field(&self, field_id: FieldId) -> Option<&FieldDef> {
        self.fields.iter().find(|f| f.id == field_id)
    }

    pub fn field_mut(&mut self, field_id: FieldId) -> Option<&mut FieldDef> {
        self.fields.iter_mut().find(|f| f.id == field_id)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Schema {
    pub root_type: TypeId,
    pub types: HashMap<TypeId, TypeDef>,
}

impl Schema {
    /// Cria schema vazio válido com tipo raiz `"Registros"` pronto para receber campos.
    #[must_use]
    pub fn new_empty_default() -> Self {
        Self::new_empty_with_root_name("Registros")
    }

    /// Cria schema vazio válido com nome de tipo raiz customizado.
    #[must_use]
    pub fn new_empty_with_root_name(name: impl Into<String>) -> Self {
        let root = TypeDef::new(name, Vec::new());
        let root_id = root.id;
        let mut types = HashMap::new();
        types.insert(root_id, root);
        Self {
            root_type: root_id,
            types,
        }
    }

    #[must_use]
    pub fn type_def(&self, type_id: TypeId) -> Option<&TypeDef> {
        self.types.get(&type_id)
    }

    pub fn type_def_mut(&mut self, type_id: TypeId) -> Option<&mut TypeDef> {
        self.types.get_mut(&type_id)
    }

    #[must_use]
    pub fn find_field(&self, field_id: FieldId) -> Option<(TypeId, &FieldDef)> {
        for (tid, td) in &self.types {
            if let Some(f) = td.field(field_id) {
                return Some((*tid, f));
            }
        }
        None
    }

    /// Retorna `(parent_type_id, collection_field_id)` para um tipo filho.
    #[must_use]
    pub fn parent_of_type(&self, type_id: TypeId) -> Option<(TypeId, FieldId)> {
        if type_id == self.root_type {
            return None;
        }
        for (tid, td) in &self.types {
            for f in &td.fields {
                if f.list_item_type() == Some(type_id) {
                    return Some((*tid, f.id));
                }
            }
        }
        None
    }

    /// Nível hierárquico (1 = raiz, 2 = coleção direta do raiz, ...).
    #[must_use]
    pub fn type_depth(&self, mut type_id: TypeId) -> usize {
        let mut depth = 1;
        let mut guard = 0;
        while let Some((parent, _)) = self.parent_of_type(type_id) {
            depth += 1;
            type_id = parent;
            guard += 1;
            if guard > self.types.len() {
                break;
            }
        }
        depth
    }

    /// Caminho legível dos blocos até o tipo informado (ex.: `["Pedido", "Itens", "Lotes"]`).
    #[must_use]
    pub fn block_path(&self, mut type_id: TypeId) -> Vec<String> {
        let mut parts = Vec::new();
        let mut guard = 0;
        while let Some(td) = self.types.get(&type_id) {
            if let Some((parent_tid, fid)) = self.parent_of_type(type_id) {
                let name = self
                    .types
                    .get(&parent_tid)
                    .and_then(|p| p.field(fid))
                    .map(|f| f.name.clone())
                    .unwrap_or_else(|| td.name.clone());
                parts.push(name);
                type_id = parent_tid;
            } else {
                parts.push(td.name.clone());
                break;
            }
            guard += 1;
            if guard > self.types.len() {
                break;
            }
        }
        parts.reverse();
        parts
    }

    /// Coleta todos os `TypeId` em ordem de pré-ordem a partir da raiz.
    #[must_use]
    pub fn preorder_types(&self) -> Vec<(TypeId, Option<FieldId>)> {
        let mut out = Vec::new();
        self.collect_preorder(self.root_type, None, &mut out, &mut HashSet::new());
        out
    }

    fn collect_preorder(
        &self,
        type_id: TypeId,
        via_field: Option<FieldId>,
        out: &mut Vec<(TypeId, Option<FieldId>)>,
        visited: &mut HashSet<TypeId>,
    ) {
        if !visited.insert(type_id) {
            return;
        }
        out.push((type_id, via_field));
        if let Some(td) = self.types.get(&type_id) {
            for f in td.list_fields() {
                if let Some(child_tid) = f.list_item_type() {
                    self.collect_preorder(child_tid, Some(f.id), out, visited);
                }
            }
        }
    }

    /// Coleta tipos descendentes (inclusive o próprio `type_id`).
    #[must_use]
    pub fn subtree_types(&self, type_id: TypeId) -> Vec<TypeId> {
        let mut out = Vec::new();
        let mut pairs = Vec::new();
        self.collect_preorder(type_id, None, &mut pairs, &mut HashSet::new());
        for (tid, _) in pairs {
            out.push(tid);
        }
        out
    }

    /// Garante que o schema forma uma árvore estrita sem ciclos nem compartilhamento de `TypeId`.
    pub fn validate_strict_tree(&self) -> Result<(), SchemaError> {
        if !self.types.contains_key(&self.root_type) {
            return Err(SchemaError::TypeNotFound(self.root_type));
        }
        let mut visiting = HashSet::new();
        let mut visited = HashSet::new();
        let mut parents: HashMap<TypeId, FieldId> = HashMap::new();
        self.dfs_validate(self.root_type, &mut visiting, &mut visited, &mut parents)?;
        Ok(())
    }

    fn dfs_validate(
        &self,
        type_id: TypeId,
        visiting: &mut HashSet<TypeId>,
        visited: &mut HashSet<TypeId>,
        parents: &mut HashMap<TypeId, FieldId>,
    ) -> Result<(), SchemaError> {
        if !visiting.insert(type_id) {
            return Err(SchemaError::CycleDetected(type_id));
        }
        let td = self
            .types
            .get(&type_id)
            .ok_or(SchemaError::TypeNotFound(type_id))?;
        for f in &td.fields {
            if let FieldKind::List { item_type } = f.kind {
                if item_type == self.root_type {
                    return Err(SchemaError::CycleDetected(item_type));
                }
                if visiting.contains(&item_type) {
                    return Err(SchemaError::CycleDetected(item_type));
                }
                if let Some(prev) = parents.insert(item_type, f.id) {
                    if prev != f.id {
                        return Err(SchemaError::SharedTypeNotAllowed(item_type));
                    }
                }
                if !visited.contains(&item_type) {
                    self.dfs_validate(item_type, visiting, visited, parents)?;
                }
            }
        }
        visiting.remove(&type_id);
        visited.insert(type_id);
        Ok(())
    }
}
