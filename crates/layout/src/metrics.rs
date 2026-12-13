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

//! Cálculo e cache incremental de alturas variáveis e prefixos intra-faixa.
//!
//! Armazena apenas alturas de nós com coleções filhas (`record_heights`) e cria índices
//! de soma de prefixo para coleções grandes (`> PREFIX_INDEX_THRESHOLD`) visando clipping
//! O(log k) em faixas gigantes (`docs/04-grade-layout-e-desempenho.md`).

use crate::fenwick::FenwickTree;
use nestor_core::{Document, FieldId, RecordId, TypeId};
use nestor_view::{ViewCache, ViewState};
use std::collections::{HashMap, HashSet};

pub const ROW_HEIGHT: i64 = 24;
pub const MIN_ROW_HEIGHT: i64 = 18;
pub const MAX_ROW_HEIGHT: i64 = 400;
pub const SUBTOTAL_HEIGHT: i64 = 24;
/// Limite a partir do qual armazenamos somas de prefixo por coleção para busca binária intra-faixa.
const PREFIX_INDEX_THRESHOLD: usize = 16;

#[derive(Clone, Debug, Default)]
pub struct LayoutMetrics {
    pub root_heights: Vec<i64>,
    pub root_index: HashMap<RecordId, usize>,
    pub root_fenwick: FenwickTree,
    /// Altura em cache para registros de tipos que possuem coleções filhas.
    record_heights: HashMap<RecordId, i64>,
    /// Somas de prefixo para coleções grandes (virtualização intra-faixa em O(log k)).
    large_collection_prefixes: HashMap<(RecordId, FieldId), Vec<i64>>,
    /// Conjunto de tipos que possuem ao menos uma coleção filha.
    types_with_lists: HashSet<TypeId>,
    pub has_root_subtotals: bool,
}

impl LayoutMetrics {
    pub fn rebuild(&mut self, doc: &Document, view: &ViewState, cache: &ViewCache) {
        self.root_heights.clear();
        self.root_index.clear();
        self.record_heights.clear();
        self.large_collection_prefixes.clear();
        self.types_with_lists.clear();
        self.has_root_subtotals = cache.has_root_subtotals(doc, view);

        for (tid, td) in &doc.schema.types {
            if td.list_fields().next().is_some() {
                self.types_with_lists.insert(*tid);
            }
        }

        let roots = &cache.visible_roots;
        self.root_heights.reserve(roots.len());
        self.root_index.reserve(roots.len());

        for (idx, &root_id) in roots.iter().enumerate() {
            let h = self.compute_record_height(doc, view, cache, root_id, true);
            self.root_heights.push(h);
            self.root_index.insert(root_id, idx);
        }

        self.root_fenwick.rebuild(&self.root_heights);
    }

    #[must_use]
    pub fn base_row_height(view: &ViewState, record_id: RecordId) -> i64 {
        view.row_heights
            .get(&record_id)
            .copied()
            .map(|h| h.clamp(MIN_ROW_HEIGHT, MAX_ROW_HEIGHT))
            .unwrap_or(ROW_HEIGHT)
    }

    #[must_use]
    pub fn record_height(&self, _doc: &Document, record_id: RecordId) -> i64 {
        if let Some(&h) = self.record_heights.get(&record_id) {
            return h;
        }
        ROW_HEIGHT
    }

    #[must_use]
    pub fn collection_prefix_sums(&self, parent_id: RecordId, field_id: FieldId) -> Option<&[i64]> {
        self.large_collection_prefixes
            .get(&(parent_id, field_id))
            .map(Vec::as_slice)
    }

    /// Atualiza alturas apenas dos ancestrais de `record_id` e ajusta Fenwick Tree em O(log n).
    ///
    /// Interrompe a subida assim que um ancestral mantém a mesma altura, evitando
    /// recalcular o restante da árvore após edições locais.
    pub fn update_record_ancestors(
        &mut self,
        doc: &Document,
        view: &ViewState,
        cache: &ViewCache,
        record_id: RecordId,
    ) {
        let new_subtotals = cache.has_root_subtotals(doc, view);
        if new_subtotals != self.has_root_subtotals {
            self.rebuild(doc, view, cache);
            return;
        }

        let mut chain = Vec::new();
        let mut cur = Some(record_id);
        let mut guard = 0;
        while let Some(rid) = cur {
            chain.push(rid);
            cur = doc.record(rid).and_then(|r| r.parent.map(|(p, _)| p));
            guard += 1;
            if guard > 64 {
                break;
            }
        }

        let mut prev_changed = true;
        for (i, &rid) in chain.iter().enumerate() {
            if !prev_changed && i > 0 {
                break;
            }
            let is_root = i + 1 == chain.len();
            let old_h = self.record_height(doc, rid);
            let new_h = self.compute_record_height_shallow(doc, view, cache, rid, is_root);
            prev_changed = old_h != new_h;
            if is_root {
                if let Some(&idx) = self.root_index.get(&rid) {
                    let prev_root = self.root_heights[idx];
                    if prev_root != new_h {
                        self.root_heights[idx] = new_h;
                        self.root_fenwick.add(idx, new_h - prev_root);
                    }
                }
            }
        }
    }

    /// Recompõe completamente a subárvore de um registro raiz afetado por mudança de filtro.
    pub fn rebuild_root_subtree(
        &mut self,
        doc: &Document,
        view: &ViewState,
        cache: &ViewCache,
        root_id: RecordId,
    ) {
        let new_subtotals = cache.has_root_subtotals(doc, view);
        if new_subtotals != self.has_root_subtotals {
            self.rebuild(doc, view, cache);
            return;
        }
        let new_h = self.compute_record_height(doc, view, cache, root_id, true);
        if let Some(&idx) = self.root_index.get(&root_id) {
            let prev_root = self.root_heights[idx];
            if prev_root != new_h {
                self.root_heights[idx] = new_h;
                self.root_fenwick.add(idx, new_h - prev_root);
            }
        }
    }

    fn compute_record_height_shallow(
        &mut self,
        doc: &Document,
        view: &ViewState,
        cache: &ViewCache,
        record_id: RecordId,
        is_root: bool,
    ) -> i64 {
        self.compute_record_height_inner(doc, view, cache, record_id, is_root, false)
    }

    fn compute_record_height(
        &mut self,
        doc: &Document,
        view: &ViewState,
        cache: &ViewCache,
        record_id: RecordId,
        is_root: bool,
    ) -> i64 {
        self.compute_record_height_inner(doc, view, cache, record_id, is_root, true)
    }

    fn compute_record_height_inner(
        &mut self,
        doc: &Document,
        view: &ViewState,
        cache: &ViewCache,
        record_id: RecordId,
        is_root: bool,
        recurse_children: bool,
    ) -> i64 {
        let Some(rec) = doc.record(record_id) else {
            return ROW_HEIGHT;
        };
        let base_h = Self::base_row_height(view, record_id);
        if !self.types_with_lists.contains(&rec.type_id) {
            let total = if is_root && self.has_root_subtotals {
                base_h + SUBTOTAL_HEIGHT
            } else {
                base_h
            };
            if total != ROW_HEIGHT {
                self.record_heights.insert(record_id, total);
            } else {
                self.record_heights.remove(&record_id);
            }
            return total;
        }
        let Some(td) = doc.schema.type_def(rec.type_id) else {
            return base_h;
        };

        let mut max_child_block_h = base_h;
        for f in td.list_fields() {
            if view.collapsed_blocks.contains(&f.id) {
                max_child_block_h = max_child_block_h.max(base_h);
                continue;
            }
            let children = cache.children_for(doc, record_id, f.id);
            if children.is_empty() {
                // Espaço de adição ocupa 1 linha.
                max_child_block_h = max_child_block_h.max(ROW_HEIGHT);
                self.large_collection_prefixes.remove(&(record_id, f.id));
                continue;
            }
            let mut sum = 0i64;
            if children.len() > PREFIX_INDEX_THRESHOLD {
                let mut prefixes = Vec::with_capacity(children.len() + 1);
                prefixes.push(0);
                for &cid in children {
                    let ch = self.resolve_child_height(doc, view, cache, cid, recurse_children);
                    sum += ch;
                    prefixes.push(sum);
                }
                self.large_collection_prefixes
                    .insert((record_id, f.id), prefixes);
            } else {
                self.large_collection_prefixes.remove(&(record_id, f.id));
                for &cid in children {
                    sum += self.resolve_child_height(doc, view, cache, cid, recurse_children);
                }
            }
            max_child_block_h = max_child_block_h.max(sum);
        }

        let total = if is_root && self.has_root_subtotals {
            max_child_block_h + SUBTOTAL_HEIGHT
        } else {
            max_child_block_h
        };
        self.record_heights.insert(record_id, total);
        total
    }

    fn resolve_child_height(
        &mut self,
        doc: &Document,
        view: &ViewState,
        cache: &ViewCache,
        cid: RecordId,
        recurse_children: bool,
    ) -> i64 {
        let needs_init = !self.record_heights.contains_key(&cid)
            && (view.row_heights.contains_key(&cid)
                || doc
                    .record(cid)
                    .is_some_and(|r| self.types_with_lists.contains(&r.type_id)));
        if recurse_children || needs_init {
            self.compute_record_height_inner(doc, view, cache, cid, false, true)
        } else {
            self.record_height(doc, cid)
        }
    }
}
