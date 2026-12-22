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
//!
//! Separa a definição estrutural (tipos, campos, grupos de colunas e formatos
//! personalizados) dos dados em `Document`. Na v1 cada `TypeId` filho pertence a
//! exatamente um campo `List` sem ciclos, garantindo caminho único de blocos na grade
//! (`docs/03-modelo-e-arquitetura.md`).

use crate::charts::BlockChartDef;
use crate::conditional::ConditionalFormatRule;
use crate::format_model::Format;
use crate::ids::{ColumnGroupId, CustomFormatId, FieldId, TypeId};
use crate::ColorRgba;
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
    #[error("já existe um campo chamado '{0}' neste bloco")]
    DuplicateFieldName(String),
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

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FieldKind {
    Scalar(ScalarKind),
    List { item_type: TypeId },
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ListOption {
    pub value: String,
    #[serde(default)]
    pub color: Option<ColorRgba>,
}

/// Política de unicidade de valores em uma coluna escalar (`I32`, `I65`, `E30`).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UniquePolicy {
    #[default]
    None,
    Warn,
    Enforce,
}

/// Escopo em que a unicidade de valores é verificada (`E30`).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UniqueScope {
    #[default]
    Block,
    WithinParent,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ColumnGroup {
    pub id: ColumnGroupId,
    pub type_id: TypeId,
    pub fields: Vec<FieldId>,
    #[serde(default)]
    pub summary_on_left: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomFormatDef {
    pub id: CustomFormatId,
    pub name: String,
    pub canonical: String,
}

/// Definição de um campo pertencente a um `TypeDef` (coluna escalar ou bloco filho `List`).
///
/// Quando `formula` é `Some`, o campo é uma coluna calculada (`Scalar`) cujo valor
/// padrão vem da avaliação da fórmula, podendo ter exceções em `Document::cell_overrides`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldDef {
    pub id: FieldId,
    pub name: String,
    pub kind: FieldKind,
    pub format: Format,
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub list_options: Vec<ListOption>,
    #[serde(default)]
    pub formula: Option<String>,
    #[serde(default)]
    pub unique_policy: UniquePolicy,
    #[serde(default)]
    pub unique_scope: UniqueScope,
}

impl FieldDef {
    #[must_use]
    pub fn scalar(name: impl Into<String>, kind: ScalarKind) -> Self {
        Self {
            id: FieldId::new(),
            name: name.into(),
            kind: FieldKind::Scalar(kind),
            format: Format::default(),
            width: None,
            list_options: Vec::new(),
            formula: None,
            unique_policy: UniquePolicy::None,
            unique_scope: UniqueScope::Block,
        }
    }

    #[must_use]
    pub fn list(name: impl Into<String>, item_type: TypeId) -> Self {
        Self {
            id: FieldId::new(),
            name: name.into(),
            kind: FieldKind::List { item_type },
            format: Format::default(),
            width: None,
            list_options: Vec::new(),
            formula: None,
            unique_policy: UniquePolicy::None,
            unique_scope: UniqueScope::Block,
        }
    }

    #[must_use]
    pub fn is_scalar(&self) -> bool {
        matches!(self.kind, FieldKind::Scalar(_))
    }

    #[must_use]
    pub fn is_calculated(&self) -> bool {
        self.is_scalar() && self.formula.is_some()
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

/// Schema completo do documento em memória.
///
/// Mantém os tipos em `HashMap<TypeId, TypeDef>` ancorados em `root_type`, além de
/// `column_groups` (cabeçalhos hierárquicos) e `custom_formats` compartilhados.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Schema {
    pub root_type: TypeId,
    pub types: HashMap<TypeId, TypeDef>,
    #[serde(default)]
    pub column_groups: Vec<ColumnGroup>,
    #[serde(default)]
    pub custom_formats: Vec<CustomFormatDef>,
    #[serde(default)]
    pub conditional_formats: Vec<ConditionalFormatRule>,
    #[serde(default)]
    pub charts: Vec<BlockChartDef>,
}

impl Schema {
    /// Cria schema a partir do mapa de tipos e tipo raiz.
    #[must_use]
    pub fn from_types(root_type: TypeId, types: HashMap<TypeId, TypeDef>) -> Self {
        Self {
            root_type,
            types,
            column_groups: Vec::new(),
            custom_formats: Vec::new(),
            conditional_formats: Vec::new(),
            charts: Vec::new(),
        }
    }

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
        Self::from_types(root_id, types)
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

    pub fn set_field_width(&mut self, field_id: FieldId, width: Option<u32>) -> bool {
        for td in self.types.values_mut() {
            if let Some(f) = td.field_mut(field_id) {
                if f.width != width {
                    f.width = width;
                    return true;
                }
                return false;
            }
        }
        false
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

    /// Retorna o ancestral comum mais próximo (LCA) entre dois blocos na árvore do schema.
    #[must_use]
    pub fn lowest_common_ancestor_type(&self, a: TypeId, b: TypeId) -> Option<TypeId> {
        if !self.types.contains_key(&a) || !self.types.contains_key(&b) {
            return None;
        }
        let max_steps = self.types.len() + 1;
        let mut ancestors_a = HashSet::new();
        let mut cur = a;
        ancestors_a.insert(cur);
        let mut guard = 0usize;
        while let Some((parent, _)) = self.parent_of_type(cur) {
            ancestors_a.insert(parent);
            cur = parent;
            guard += 1;
            if guard > max_steps {
                break;
            }
        }

        let mut cur_b = b;
        guard = 0;
        loop {
            if ancestors_a.contains(&cur_b) {
                return Some(cur_b);
            }
            let (parent, _) = self.parent_of_type(cur_b)?;
            cur_b = parent;
            guard += 1;
            if guard > max_steps {
                return None;
            }
        }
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
    ///
    /// Impede ambiguidade na ordem linear das faixas de colunas e recursão infinita
    /// ao percorrer descendentes (`docs/03-modelo-e-arquitetura.md`).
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

    /// Verifica se já existe campo escalar com o mesmo nome (case-insensitive) no bloco.
    #[must_use]
    pub fn has_duplicate_field_name(
        &self,
        type_id: TypeId,
        candidate: &str,
        exclude_field: Option<FieldId>,
    ) -> bool {
        let norm = candidate.trim().to_lowercase();
        let Some(td) = self.types.get(&type_id) else {
            return false;
        };
        td.fields.iter().any(|f| {
            Some(f.id) != exclude_field && f.is_scalar() && f.name.trim().to_lowercase() == norm
        })
    }

    /// Lista grupos de colunas pertencentes a um bloco.
    #[must_use]
    pub fn groups_for_type(&self, type_id: TypeId) -> Vec<&ColumnGroup> {
        self.column_groups
            .iter()
            .filter(|g| g.type_id == type_id && !g.fields.is_empty())
            .collect()
    }

    /// Nível de aninhamento (1 = mais interno/menor conjunto ou 1..N) de um grupo no seu bloco.
    /// Retorna a profundidade hierárquica (1 = externo/maior, até N = mais interno).
    #[must_use]
    pub fn group_depth_of(&self, group_id: ColumnGroupId) -> usize {
        let Some(target) = self.column_groups.iter().find(|g| g.id == group_id) else {
            return 1;
        };
        let target_set: HashSet<FieldId> = target.fields.iter().copied().collect();
        let mut depth = 1usize;
        for g in &self.column_groups {
            if g.id == target.id || g.type_id != target.type_id {
                continue;
            }
            if g.fields.len() > target.fields.len()
                && target_set.iter().all(|fid| g.fields.contains(fid))
            {
                depth += 1;
            }
        }
        depth
    }

    /// R68: se a nova coluna escalar for inserida estritamente dentro do intervalo de um grupo,
    /// entra nele; se for inserida nas bordas (ou fora), permanece fora.
    pub fn sync_groups_on_field_insert(&mut self, type_id: TypeId, inserted_fid: FieldId) {
        let Some(td) = self.types.get(&type_id) else {
            return;
        };
        let scalar_ids: Vec<FieldId> = td.scalar_fields().map(|f| f.id).collect();
        let Some(ins_idx) = scalar_ids.iter().position(|id| *id == inserted_fid) else {
            return;
        };
        for g in &mut self.column_groups {
            if g.type_id != type_id || g.fields.contains(&inserted_fid) {
                continue;
            }
            let mut min_i = usize::MAX;
            let mut max_i = 0usize;
            let mut count = 0usize;
            for (idx, fid) in scalar_ids.iter().enumerate() {
                if g.fields.contains(fid) {
                    min_i = min_i.min(idx);
                    max_i = max_i.max(idx);
                    count += 1;
                }
            }
            if count >= 2 && min_i < ins_idx && ins_idx < max_i {
                g.fields.push(inserted_fid);
            }
        }
    }

    /// Remove um campo dos grupos de coluna ao excluí-lo, descartando grupos vazios.
    pub fn sync_groups_on_field_remove(&mut self, type_id: TypeId, removed_fid: FieldId) {
        for g in &mut self.column_groups {
            if g.type_id == type_id {
                g.fields.retain(|f| *f != removed_fid);
            }
        }
        self.column_groups.retain(|g| !g.fields.is_empty());
    }
}
