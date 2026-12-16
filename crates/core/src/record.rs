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
use serde::de::{MapAccess, Visitor};
use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::collections::HashMap;
use std::fmt;
use std::marker::PhantomData;

static NULL_VALUE: Value = Value::Null;

/// Mapa compacto indexado por `FieldId` em `Vec<(FieldId, V)>` para evitar sobrecarga de tabela hash por registro.
///
/// Em blocos típicos (1–8 campos preenchidos por registro), busca linear em slice contíguo reduz
/// o custo de heap de ~272 B por `HashMap` para apenas os elementos reais (~48 B/célula) e reduz
/// o próprio `Record` de 176 para <= 128 bytes (`[E01]`).
#[derive(Clone, Debug)]
pub struct FieldMap<V> {
    entries: Vec<(FieldId, V)>,
}

impl<V> Default for FieldMap<V> {
    fn default() -> Self {
        Self::new()
    }
}

impl<V: PartialEq> PartialEq for FieldMap<V> {
    fn eq(&self, other: &Self) -> bool {
        self.len() == other.len()
            && self
                .entries
                .iter()
                .all(|(k, v)| other.get(k).is_some_and(|ov| ov == v))
    }
}

impl<V: Eq> Eq for FieldMap<V> {}

pub enum FieldMapEntry<'a, V> {
    Occupied(FieldMapOccupiedEntry<'a, V>),
    Vacant(FieldMapVacantEntry<'a, V>),
}

pub struct FieldMapOccupiedEntry<'a, V> {
    entries: &'a mut Vec<(FieldId, V)>,
    idx: usize,
}

pub struct FieldMapVacantEntry<'a, V> {
    entries: &'a mut Vec<(FieldId, V)>,
    key: FieldId,
}

impl<'a, V> FieldMapEntry<'a, V> {
    pub fn or_insert(self, default: V) -> &'a mut V {
        match self {
            Self::Occupied(e) => e.into_mut(),
            Self::Vacant(e) => e.insert(default),
        }
    }

    pub fn or_insert_with<F: FnOnce() -> V>(self, default: F) -> &'a mut V {
        match self {
            Self::Occupied(e) => e.into_mut(),
            Self::Vacant(e) => e.insert(default()),
        }
    }

    pub fn or_default(self) -> &'a mut V
    where
        V: Default,
    {
        match self {
            Self::Occupied(e) => e.into_mut(),
            Self::Vacant(e) => e.insert(V::default()),
        }
    }
}

impl<'a, V> FieldMapOccupiedEntry<'a, V> {
    pub fn into_mut(self) -> &'a mut V {
        &mut self.entries[self.idx].1
    }
}

impl<'a, V> FieldMapVacantEntry<'a, V> {
    pub fn insert(self, value: V) -> &'a mut V {
        self.entries.push((self.key, value));
        let last = self.entries.len() - 1;
        &mut self.entries[last].1
    }
}

impl<V> FieldMap<V> {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    #[must_use]
    pub fn with_capacity(cap: usize) -> Self {
        Self {
            entries: Vec::with_capacity(cap),
        }
    }

    pub fn shrink_to_fit(&mut self) {
        self.entries.shrink_to_fit();
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    #[must_use]
    pub fn get(&self, key: &FieldId) -> Option<&V> {
        self.entries.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    pub fn get_mut(&mut self, key: &FieldId) -> Option<&mut V> {
        self.entries
            .iter_mut()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v)
    }

    #[must_use]
    pub fn contains_key(&self, key: &FieldId) -> bool {
        self.entries.iter().any(|(k, _)| k == key)
    }

    pub fn insert(&mut self, key: FieldId, value: V) -> Option<V> {
        if let Some((_, slot)) = self.entries.iter_mut().find(|(k, _)| *k == key) {
            Some(std::mem::replace(slot, value))
        } else {
            self.entries.push((key, value));
            None
        }
    }

    pub fn remove(&mut self, key: &FieldId) -> Option<V> {
        let idx = self.entries.iter().position(|(k, _)| k == key)?;
        Some(self.entries.swap_remove(idx).1)
    }

    pub fn entry(&mut self, key: FieldId) -> FieldMapEntry<'_, V> {
        if let Some(idx) = self.entries.iter().position(|(k, _)| *k == key) {
            FieldMapEntry::Occupied(FieldMapOccupiedEntry {
                entries: &mut self.entries,
                idx,
            })
        } else {
            FieldMapEntry::Vacant(FieldMapVacantEntry {
                entries: &mut self.entries,
                key,
            })
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = (&FieldId, &V)> {
        self.entries.iter().map(|(k, v)| (k, v))
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = (&FieldId, &mut V)> {
        self.entries.iter_mut().map(|(k, v)| (&*k, v))
    }

    pub fn keys(&self) -> impl Iterator<Item = &FieldId> {
        self.entries.iter().map(|(k, _)| k)
    }

    pub fn values(&self) -> impl Iterator<Item = &V> {
        self.entries.iter().map(|(_, v)| v)
    }

    pub fn values_mut(&mut self) -> impl Iterator<Item = &mut V> {
        self.entries.iter_mut().map(|(_, v)| v)
    }

    #[must_use]
    pub fn to_hash_map(&self) -> HashMap<FieldId, V>
    where
        V: Clone,
    {
        self.entries.iter().map(|(k, v)| (*k, v.clone())).collect()
    }
}

impl<V> From<HashMap<FieldId, V>> for FieldMap<V> {
    fn from(map: HashMap<FieldId, V>) -> Self {
        let mut entries = Vec::with_capacity(map.len());
        entries.extend(map);
        Self { entries }
    }
}

impl<V> FromIterator<(FieldId, V)> for FieldMap<V> {
    fn from_iter<T: IntoIterator<Item = (FieldId, V)>>(iter: T) -> Self {
        let iter = iter.into_iter();
        let (low, _) = iter.size_hint();
        let mut map = Self::with_capacity(low);
        for (k, v) in iter {
            map.insert(k, v);
        }
        map
    }
}

impl<V> Extend<(FieldId, V)> for FieldMap<V> {
    fn extend<T: IntoIterator<Item = (FieldId, V)>>(&mut self, iter: T) {
        for (k, v) in iter {
            self.insert(k, v);
        }
    }
}

impl<V> IntoIterator for FieldMap<V> {
    type Item = (FieldId, V);
    type IntoIter = std::vec::IntoIter<(FieldId, V)>;

    fn into_iter(self) -> Self::IntoIter {
        self.entries.into_iter()
    }
}

pub struct FieldMapIter<'a, V> {
    inner: std::slice::Iter<'a, (FieldId, V)>,
}

impl<'a, V> Iterator for FieldMapIter<'a, V> {
    type Item = (&'a FieldId, &'a V);

    fn next(&mut self) -> Option<Self::Item> {
        self.inner.next().map(|(k, v)| (k, v))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.inner.size_hint()
    }
}

pub struct FieldMapIterMut<'a, V> {
    inner: std::slice::IterMut<'a, (FieldId, V)>,
}

impl<'a, V> Iterator for FieldMapIterMut<'a, V> {
    type Item = (&'a FieldId, &'a mut V);

    fn next(&mut self) -> Option<Self::Item> {
        self.inner.next().map(|(k, v)| (&*k, v))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.inner.size_hint()
    }
}

impl<'a, V> IntoIterator for &'a FieldMap<V> {
    type Item = (&'a FieldId, &'a V);
    type IntoIter = FieldMapIter<'a, V>;

    fn into_iter(self) -> Self::IntoIter {
        FieldMapIter {
            inner: self.entries.iter(),
        }
    }
}

impl<'a, V> IntoIterator for &'a mut FieldMap<V> {
    type Item = (&'a FieldId, &'a mut V);
    type IntoIter = FieldMapIterMut<'a, V>;

    fn into_iter(self) -> Self::IntoIter {
        FieldMapIterMut {
            inner: self.entries.iter_mut(),
        }
    }
}

impl<V: Serialize> Serialize for FieldMap<V> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.entries.len()))?;
        for (k, v) in &self.entries {
            map.serialize_entry(k, v)?;
        }
        map.end()
    }
}

impl<'de, V: Deserialize<'de>> Deserialize<'de> for FieldMap<V> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct FieldMapVisitor<V>(PhantomData<V>);

        impl<'de, V: Deserialize<'de>> Visitor<'de> for FieldMapVisitor<V> {
            type Value = FieldMap<V>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("um mapa de FieldId para valor")
            }

            fn visit_map<M: MapAccess<'de>>(self, mut access: M) -> Result<Self::Value, M::Error> {
                let mut map = FieldMap::with_capacity(access.size_hint().unwrap_or(0));
                while let Some((k, v)) = access.next_entry()? {
                    map.insert(k, v);
                }
                Ok(map)
            }
        }

        deserializer.deserialize_map(FieldMapVisitor(PhantomData))
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Record {
    pub id: RecordId,
    pub type_id: TypeId,
    pub parent: Option<(RecordId, FieldId)>,
    pub scalar_values: FieldMap<Value>,
    pub child_lists: FieldMap<Vec<RecordId>>,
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
            scalar_values: FieldMap::new(),
            child_lists: FieldMap::new(),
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
    /// Células vazias não são mantidas em `scalar_values` para reduzir memória e tamanho no `.eda`.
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
