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

//! Documento completo em memória indexado por arena (`SlotMap`).
//!
//! Combina `SlotMap<RecordKey, Record>` (armazenamento denso com reuso seguro de slots)
//! e `id_index: HashMap<RecordId, RecordKey>` para acesso O(1) por UUID estável,
//! evitando que índices de vetor invalidem referências (`docs/03-modelo-e-arquitetura.md`).

use crate::format_model::Format;
use crate::ids::{CellAddress, FieldId, RecordId, SheetId, TypeId};
use crate::record::{FieldMap, Record, RecordSubtree};
use crate::schema::Schema;
use crate::value::{CellOverride, Value};
use serde::{Deserialize, Serialize};
use slotmap::{new_key_type, SlotMap};
use std::collections::HashMap;

new_key_type! {
    pub struct RecordKey;
}

/// Resultado da remoção de uma subárvore (`parent`, `index`, `subtree`).
pub type RemovedSubtree = (Option<(RecordId, FieldId)>, usize, RecordSubtree);

/// Perfil de importação ou exportação persistido no `.eda` (`I77`, `E38`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportProfileRecord {
    pub id: String,
    pub name: String,
    pub kind: String,
    #[serde(default)]
    pub sheet_id: Option<SheetId>,
    pub target_block: String,
    pub created_at: String,
    pub updated_at: String,
    pub format_version: u32,
    pub config_json: String,
}

/// Registro histórico de uma execução de importação persistido no `.eda` (`I124`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportHistoryEntry {
    pub id: String,
    pub occurred_at: String,
    pub source_file: String,
    pub mode: String,
    #[serde(default)]
    pub sheet_id: Option<SheetId>,
    #[serde(default)]
    pub sheet_name: Option<String>,
    pub target_blocks: Vec<String>,
    pub inserted: usize,
    pub updated: usize,
    pub deleted: usize,
    pub ignored: usize,
    pub errors: usize,
    pub profile_used: Option<String>,
    pub backup_file: Option<String>,
}

/// Documento editável em memória: título, schema, registros e metadados esparsos por célula.
///
/// `cell_formats` e `cell_overrides` ficam indexados por `CellAddress` fora de `Record`
/// para que células sem exceção tenham custo zero de memória.
#[derive(Clone, Debug)]
pub struct Document {
    pub title: String,
    pub schema: Schema,
    records: SlotMap<RecordKey, Record>,
    id_index: HashMap<RecordId, RecordKey>,
    pub root_records: Vec<RecordId>,
    pub cell_formats: HashMap<CellAddress, Format>,
    pub cell_overrides: HashMap<CellAddress, CellOverride>,
    pub import_profiles: Vec<ImportProfileRecord>,
    pub import_history: Vec<ImportHistoryEntry>,
}

impl Document {
    #[must_use]
    pub fn new_empty(title: impl Into<String>) -> Self {
        Self::new_empty_with_root(title, "Registros")
    }

    #[must_use]
    pub fn new_empty_with_root(
        title: impl Into<String>,
        root_type_name: impl Into<String>,
    ) -> Self {
        Self {
            title: title.into(),
            schema: Schema::new_empty_with_root_name(root_type_name),
            records: SlotMap::with_key(),
            id_index: HashMap::new(),
            root_records: Vec::new(),
            cell_formats: HashMap::new(),
            cell_overrides: HashMap::new(),
            import_profiles: Vec::new(),
            import_history: Vec::new(),
        }
    }

    #[must_use]
    pub fn from_parts(title: impl Into<String>, schema: Schema) -> Self {
        Self {
            title: title.into(),
            schema,
            records: SlotMap::with_key(),
            id_index: HashMap::new(),
            root_records: Vec::new(),
            cell_formats: HashMap::new(),
            cell_overrides: HashMap::new(),
            import_profiles: Vec::new(),
            import_history: Vec::new(),
        }
    }

    #[must_use]
    pub fn record(&self, id: RecordId) -> Option<&Record> {
        self.id_index.get(&id).and_then(|k| self.records.get(*k))
    }

    pub fn record_mut(&mut self, id: RecordId) -> Option<&mut Record> {
        self.id_index
            .get(&id)
            .copied()
            .and_then(|k| self.records.get_mut(k))
    }

    #[must_use]
    pub fn total_records(&self) -> usize {
        self.records.len()
    }

    pub fn iter_records(&self) -> impl Iterator<Item = &Record> {
        self.records.values()
    }

    pub fn iter_records_mut(&mut self) -> impl Iterator<Item = &mut Record> {
        self.records.values_mut()
    }

    pub(crate) fn insert_raw_record(&mut self, record: Record) -> bool {
        let id = record.id;
        if self.id_index.contains_key(&id) {
            return false;
        }
        let key = self.records.insert(record);
        self.id_index.insert(id, key);
        true
    }

    /// Pré-reserva capacidade interna de registros para carga em streaming (`.eda`).
    pub fn reserve_records(&mut self, additional: usize) {
        self.records.reserve(additional);
        self.id_index.reserve(additional);
    }

    /// Insere diretamente um `Record` carregado do armazenamento com seu `sibling_index`.
    ///
    /// Retorna `false` se o `RecordId` já existir no documento (evita duplicatas/ciclos).
    pub fn insert_loaded_record(&mut self, mut record: Record, sibling_index: usize) -> bool {
        record.sibling_index = sibling_index;
        self.insert_raw_record(record)
    }

    /// Verifica se uma subárvore contém algum `RecordId` já existente no documento ou repetido internamente.
    #[must_use]
    pub fn validate_new_subtree_ids(&self, subtree: &RecordSubtree) -> Option<RecordId> {
        if subtree.children.is_empty() {
            return self
                .id_index
                .contains_key(&subtree.id)
                .then_some(subtree.id);
        }
        let mut seen = std::collections::HashSet::new();
        self.find_duplicate_subtree_id(subtree, &mut seen)
    }

    /// Percorre todos os registros existentes do bloco pai de `child_type` na ordem do documento
    /// e executa `visit` para cada pai cuja coleção física de `child_type` esteja vazia.
    ///
    /// Considera todos os filhos físicos (inclusive ocultos por filtro ou em blocos recolhidos)
    /// e nunca cria pais intermediários ausentes.
    fn visit_parents_without_child(
        &self,
        child_type: TypeId,
        mut visit: impl FnMut(RecordId, FieldId),
    ) {
        let Some((parent_type, coll_field)) = self.schema.parent_of_type(child_type) else {
            return;
        };
        let mut path_from_root = Vec::new();
        let mut cur = parent_type;
        let mut guard = 0usize;
        while cur != self.schema.root_type {
            let Some((anc, fid)) = self.schema.parent_of_type(cur) else {
                return;
            };
            path_from_root.push(fid);
            cur = anc;
            guard += 1;
            if guard > self.schema.types.len() {
                return;
            }
        }
        path_from_root.reverse();

        if path_from_root.is_empty() {
            for &rid in &self.root_records {
                if self
                    .record(rid)
                    .is_some_and(|r| r.children(coll_field).is_empty())
                {
                    visit(rid, coll_field);
                }
            }
            return;
        }

        let mut current_level: Vec<RecordId> = self.root_records.clone();
        let mut next_level: Vec<RecordId> = Vec::new();
        for step_field in path_from_root {
            next_level.clear();
            for &rid in &current_level {
                if let Some(rec) = self.record(rid) {
                    next_level.extend_from_slice(rec.children(step_field));
                }
            }
            std::mem::swap(&mut current_level, &mut next_level);
            if current_level.is_empty() {
                return;
            }
        }
        for rid in current_level {
            if self
                .record(rid)
                .is_some_and(|r| r.children(coll_field).is_empty())
            {
                visit(rid, coll_field);
            }
        }
    }

    /// Conta quantos registros pai diretos existentes ainda não possuem nenhum filho de `child_type`.
    /// Retorna `0` para o bloco raiz ou quando todos os pais já possuem ao menos um filho físico.
    #[must_use]
    pub fn count_parents_without_child(&self, child_type: TypeId) -> usize {
        let mut count = 0usize;
        self.visit_parents_without_child(child_type, |_, _| count += 1);
        count
    }

    /// Coleta `(parent_id, collection_field)` de todos os pais diretos existentes sem filho de `child_type`,
    /// na ordem do documento.
    #[must_use]
    pub fn collect_parents_without_child(&self, child_type: TypeId) -> Vec<(RecordId, FieldId)> {
        let mut out = Vec::new();
        self.visit_parents_without_child(child_type, |pid, fid| out.push((pid, fid)));
        out
    }

    fn find_duplicate_subtree_id(
        &self,
        subtree: &RecordSubtree,
        seen: &mut std::collections::HashSet<RecordId>,
    ) -> Option<RecordId> {
        if self.id_index.contains_key(&subtree.id) || !seen.insert(subtree.id) {
            return Some(subtree.id);
        }
        for children in subtree.children.values() {
            for ch in children {
                if let Some(dup) = self.find_duplicate_subtree_id(ch, seen) {
                    return Some(dup);
                }
            }
        }
        None
    }

    pub(crate) fn remove_raw_record(&mut self, id: RecordId) -> Option<Record> {
        let key = self.id_index.remove(&id)?;
        self.records.remove(key)
    }

    /// Captura uma subárvore inteira a partir de `record_id`.
    #[must_use]
    pub fn snapshot_subtree(&self, record_id: RecordId) -> Option<RecordSubtree> {
        let rec = self.record(record_id)?;
        let mut children = HashMap::new();
        for (fid, child_ids) in &rec.child_lists {
            let mut sub_vec = Vec::with_capacity(child_ids.len());
            for &cid in child_ids {
                if let Some(sub) = self.snapshot_subtree(cid) {
                    sub_vec.push(sub);
                }
            }
            if !sub_vec.is_empty() {
                children.insert(*fid, sub_vec);
            }
        }
        Some(RecordSubtree {
            id: rec.id,
            type_id: rec.type_id,
            scalar_values: rec.scalar_values.to_hash_map(),
            children,
        })
    }

    /// Insere uma subárvore completa em um pai ou na raiz.
    pub fn insert_subtree_at(
        &mut self,
        parent: Option<(RecordId, FieldId)>,
        index: usize,
        subtree: RecordSubtree,
    ) {
        let root_id = subtree.id;
        let pos = if let Some((pid, fid)) = parent {
            let len_before = self.record(pid).map(|r| r.children(fid).len()).unwrap_or(0);
            let pos = index.min(len_before);
            self.insert_subtree_nodes(parent, pos, subtree);
            if let Some(parent_rec) = self.record_mut(pid) {
                let list = parent_rec.child_lists.entry(fid).or_default();
                list.insert(pos, root_id);
            }
            if pos < len_before {
                self.reindex_sibling_slice(parent, pos + 1);
            }
            pos
        } else {
            let len_before = self.root_records.len();
            let pos = index.min(len_before);
            self.insert_subtree_nodes(None, pos, subtree);
            self.root_records.insert(pos, root_id);
            if pos < len_before {
                self.reindex_sibling_slice(None, pos + 1);
            }
            pos
        };
        let _ = pos;
    }

    fn insert_subtree_nodes(
        &mut self,
        parent: Option<(RecordId, FieldId)>,
        sibling_index: usize,
        subtree: RecordSubtree,
    ) {
        let rec_id = subtree.id;
        let mut rec = Record::new(rec_id, subtree.type_id, parent);
        rec.sibling_index = sibling_index;
        rec.scalar_values = FieldMap::from(subtree.scalar_values);
        rec.child_lists = FieldMap::with_capacity(subtree.children.len());
        for (fid, child_subs) in subtree.children {
            let mut ids = Vec::with_capacity(child_subs.len());
            for (c_idx, child_sub) in child_subs.into_iter().enumerate() {
                let cid = child_sub.id;
                ids.push(cid);
                self.insert_subtree_nodes(Some((rec_id, fid)), c_idx, child_sub);
            }
            rec.child_lists.insert(fid, ids);
        }
        self.insert_raw_record(rec);
    }

    /// Atualiza `sibling_index` dos registros a partir de `start_idx` na coleção `parent`.
    pub fn reindex_sibling_slice(&mut self, parent: Option<(RecordId, FieldId)>, start_idx: usize) {
        match parent {
            None => {
                if start_idx >= self.root_records.len() {
                    return;
                }
                for (offset, &rid) in self.root_records[start_idx..].iter().enumerate() {
                    if let Some(&key) = self.id_index.get(&rid) {
                        if let Some(rec) = self.records.get_mut(key) {
                            rec.sibling_index = start_idx + offset;
                        }
                    }
                }
            }
            Some((pid, fid)) => {
                let Some(slice) = self
                    .record(pid)
                    .and_then(|p| p.child_lists.get(&fid))
                    .filter(|v| start_idx < v.len())
                    .map(|v| v[start_idx..].to_vec())
                else {
                    return;
                };
                for (offset, rid) in slice.into_iter().enumerate() {
                    if let Some(rec) = self.record_mut(rid) {
                        rec.sibling_index = start_idx + offset;
                    }
                }
            }
        }
    }

    /// Recalcula `sibling_index` de todo o documento (ex.: após carregar `.eda`).
    pub fn refresh_sibling_indices(&mut self) {
        self.reindex_sibling_slice(None, 0);
        let child_updates: Vec<(RecordId, usize)> = self
            .records
            .values()
            .flat_map(|r| {
                r.child_lists
                    .values()
                    .flat_map(|list| list.iter().enumerate().map(|(i, &cid)| (cid, i)))
            })
            .collect();
        for (cid, idx) in child_updates {
            if let Some(rec) = self.record_mut(cid) {
                rec.sibling_index = idx;
            }
        }
    }

    /// Remove um registro e todos os seus descendentes (e exceções de formato dessas células).
    ///
    /// Limpa também `cell_formats` e `cell_overrides` da subárvore para não deixar entradas órfãs.
    pub fn remove_subtree(&mut self, record_id: RecordId) -> Option<RemovedSubtree> {
        let snap = self.snapshot_subtree(record_id)?;
        let parent = self.record(record_id).and_then(|r| r.parent);
        let index = if let Some((pid, fid)) = parent {
            let pos = self
                .record(pid)
                .and_then(|p| p.child_lists.get(&fid))
                .and_then(|v| v.iter().position(|id| *id == record_id))
                .unwrap_or(0);
            if let Some(p) = self.record_mut(pid) {
                if let Some(v) = p.child_lists.get_mut(&fid) {
                    v.retain(|id| *id != record_id);
                }
            }
            pos
        } else {
            let pos = self
                .root_records
                .iter()
                .position(|id| *id == record_id)
                .unwrap_or(0);
            self.root_records.retain(|id| *id != record_id);
            pos
        };
        let mut removed_ids = std::collections::HashSet::new();
        Self::collect_subtree_ids(&snap, &mut removed_ids);
        if !self.cell_formats.is_empty() {
            self.cell_formats
                .retain(|addr, _| !removed_ids.contains(&addr.record_id));
        }
        if !self.cell_overrides.is_empty() {
            self.cell_overrides
                .retain(|addr, _| !removed_ids.contains(&addr.record_id));
        }
        for rid in removed_ids {
            self.remove_raw_record(rid);
        }
        self.reindex_sibling_slice(parent, index);
        Some((parent, index, snap))
    }

    fn collect_subtree_ids(snap: &RecordSubtree, out: &mut std::collections::HashSet<RecordId>) {
        out.insert(snap.id);
        for subs in snap.children.values() {
            for child in subs {
                Self::collect_subtree_ids(child, out);
            }
        }
    }

    /// Indica se o campo possui algum valor preenchido ou exceção registrada.
    #[must_use]
    pub fn column_has_any_data(&self, field_id: FieldId) -> bool {
        self.cell_overrides.keys().any(|a| a.field_id == field_id)
            || self
                .records
                .values()
                .any(|r| !r.get_scalar(field_id).is_null())
    }

    /// Retorna o valor escalar efetivo de uma célula.
    #[must_use]
    pub fn cell_value(&self, addr: CellAddress) -> &Value {
        static NULL_REF: Value = Value::Null;
        self.record(addr.record_id)
            .map(|r| r.get_scalar(addr.field_id))
            .unwrap_or(&NULL_REF)
    }

    /// Retorna o registro raiz ancestral de `record_id`.
    #[must_use]
    pub fn root_ancestor(&self, mut record_id: RecordId) -> Option<RecordId> {
        let mut guard = 0;
        while let Some(rec) = self.record(record_id) {
            match rec.parent {
                Some((pid, _)) => record_id = pid,
                None => return Some(record_id),
            }
            guard += 1;
            if guard > self.total_records() + 1 {
                break;
            }
        }
        None
    }

    /// Gera um endereço legível apenas até o registro (ex.: `Pedido 501 › Itens › 2`).
    #[must_use]
    pub fn readable_record_address(&self, record_id: RecordId) -> String {
        self.readable_record_address_with_fallbacks(record_id, "Coleção", "Registro")
    }

    /// Gera um endereço legível apenas até o registro usando fallbacks localizados.
    #[must_use]
    pub fn readable_record_address_with_fallbacks(
        &self,
        record_id: RecordId,
        fallback_collection: &str,
        fallback_record: &str,
    ) -> String {
        let mut segments = Vec::new();
        let mut cur_id = record_id;
        let mut guard = 0;
        while let Some(rec) = self.record(cur_id) {
            if let Some((pid, fid)) = rec.parent {
                let col_name = self
                    .schema
                    .find_field(fid)
                    .map(|(_, f)| f.name.clone())
                    .unwrap_or_else(|| fallback_collection.to_string());
                let pos = self
                    .record(pid)
                    .and_then(|p| p.child_lists.get(&fid))
                    .and_then(|list| list.iter().position(|id| *id == cur_id))
                    .map(|i| i + 1)
                    .unwrap_or(1);
                segments.push(format!("{col_name} › {pos}"));
                cur_id = pid;
            } else {
                let type_name = self
                    .schema
                    .type_def(rec.type_id)
                    .map(|t| t.name.clone())
                    .unwrap_or_else(|| fallback_record.to_string());
                let first_val = self
                    .schema
                    .type_def(rec.type_id)
                    .and_then(|td| td.scalar_fields().next())
                    .map(|f| rec.get_scalar(f.id).to_raw_string())
                    .filter(|s| !s.is_empty());
                let label = match first_val {
                    Some(v) => format!("{type_name} {v}"),
                    None => {
                        let pos = self
                            .root_records
                            .iter()
                            .position(|id| *id == cur_id)
                            .map(|i| i + 1)
                            .unwrap_or(1);
                        format!("{type_name} #{pos}")
                    }
                };
                segments.push(label);
                break;
            }
            guard += 1;
            if guard > 64 {
                break;
            }
        }

        segments.reverse();
        segments.join(" › ")
    }

    /// Gera um endereço legível para barra de status / barra de endereço (ex.: `Pedido 501 › Itens › 2 › Qtde`).
    #[must_use]
    pub fn readable_address(&self, addr: CellAddress) -> String {
        self.readable_address_with_fallbacks(addr, "Coleção", "Registro", "Campo")
    }

    /// Gera um endereço legível para barra de status / barra de endereço usando fallbacks localizados.
    #[must_use]
    pub fn readable_address_with_fallbacks(
        &self,
        addr: CellAddress,
        fallback_collection: &str,
        fallback_record: &str,
        fallback_field: &str,
    ) -> String {
        let field_name = self
            .schema
            .find_field(addr.field_id)
            .map(|(_, f)| f.name.clone())
            .unwrap_or_else(|| fallback_field.to_string());
        let rec_path = self.readable_record_address_with_fallbacks(
            addr.record_id,
            fallback_collection,
            fallback_record,
        );
        if rec_path.is_empty() {
            field_name
        } else {
            format!("{rec_path} › {field_name}")
        }
    }

    /// Conta recursivamente todos os registros descendentes (excluindo o próprio `record_id`).
    #[must_use]
    pub fn count_descendants(&self, record_id: RecordId) -> usize {
        let Some(rec) = self.record(record_id) else {
            return 0;
        };
        let mut count = 0usize;
        for children in rec.child_lists.values() {
            for &cid in children {
                count += 1 + self.count_descendants(cid);
            }
        }
        count
    }

    /// Retorna `(parent, index)` físico de `record_id` em `root_records` ou na lista filha do pai em O(1).
    #[must_use]
    pub fn record_position_in_parent(
        &self,
        record_id: RecordId,
    ) -> Option<(Option<(RecordId, FieldId)>, usize)> {
        let rec = self.record(record_id)?;
        let siblings: &[RecordId] = match rec.parent {
            Some((pid, fid)) => self.record(pid)?.children(fid),
            None => &self.root_records,
        };
        if siblings.get(rec.sibling_index) == Some(&record_id) {
            return Some((rec.parent, rec.sibling_index));
        }
        let idx = siblings.iter().position(|id| *id == record_id)?;
        Some((rec.parent, idx))
    }

    /// Retorna o total de irmãos (incluindo o próprio `record_id`) no bloco pai em O(1).
    #[must_use]
    pub fn sibling_count(&self, record_id: RecordId) -> Option<usize> {
        let rec = self.record(record_id)?;
        let siblings: &[RecordId] = match rec.parent {
            Some((pid, fid)) => self.record(pid)?.children(fid),
            None => &self.root_records,
        };
        Some(siblings.len())
    }

    /// Verifica se existem registros em `type_id` e retorna quantos valores não nulos existem em `field_id`.
    #[must_use]
    pub fn count_non_null_in_field(&self, type_id: TypeId, field_id: FieldId) -> usize {
        self.records
            .values()
            .filter(|r| r.type_id == type_id && !r.get_scalar(field_id).is_null())
            .count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::synthetic::build_demo_document;

    #[test]
    fn insert_raw_record_rejects_duplicate_id() {
        let (mut doc, ids) = build_demo_document();
        let existing_id = doc.root_records[0];
        let count_before = doc.total_records();
        let dup = Record::new(existing_id, ids.root_type, None);
        assert!(!doc.insert_raw_record(dup));
        assert_eq!(doc.total_records(), count_before);
        assert!(doc.record(existing_id).is_some());
    }

    #[test]
    fn remove_subtree_clears_formats_and_overrides_for_entire_subtree_d06() {
        let (mut doc, ids) = build_demo_document();
        let r0 = doc.root_records[0];
        let r1 = doc.root_records[1];
        let child0 = doc.record(r0).unwrap().children(ids.ped_itens)[0];
        let fmt_r0 = CellAddress::new(r0, ids.ped_cliente);
        let fmt_c0 = CellAddress::new(child0, ids.item_prod);
        let ovr_c0 = CellAddress::new(child0, ids.item_qtde);
        let keep_r1 = CellAddress::new(r1, ids.ped_cliente);

        doc.cell_formats.insert(fmt_r0, Format::default());
        doc.cell_formats.insert(fmt_c0, Format::default());
        doc.cell_formats.insert(keep_r1, Format::default());
        doc.cell_overrides
            .insert(ovr_c0, CellOverride::Literal(Value::Null));

        assert!(doc.remove_subtree(r0).is_some());
        assert!(!doc.cell_formats.contains_key(&fmt_r0));
        assert!(!doc.cell_formats.contains_key(&fmt_c0));
        assert!(!doc.cell_overrides.contains_key(&ovr_c0));
        assert!(doc.cell_formats.contains_key(&keep_r1));
        assert!(doc.record(child0).is_none());
    }
}
