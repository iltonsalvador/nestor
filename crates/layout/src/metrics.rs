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
use std::sync::Arc;

pub const ROW_HEIGHT: i64 = 24;
pub const MIN_ROW_HEIGHT: i64 = 18;
pub const MAX_ROW_HEIGHT: i64 = 400;
pub const SUBTOTAL_HEIGHT: i64 = 24;
/// Limite a partir do qual armazenamos somas de prefixo por coleção para busca binária intra-faixa.
const PREFIX_INDEX_THRESHOLD: usize = 16;

type ListFieldMetaMap = HashMap<TypeId, Vec<(FieldId, bool)>>;

#[derive(Clone, Debug)]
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
    /// Tabela pré-computada de campos `List` por tipo e flag `child_has_lists` (`[C01]`).
    list_fields_by_type: Arc<ListFieldMetaMap>,
    pub has_root_subtotals: bool,
    /// Altura padrão de linha derivada das métricas da fonte ativa (`[D10]`).
    pub default_row_height: i64,
    /// Altura padrão da faixa de subtotal derivada das métricas da fonte ativa (`[D10]`).
    pub subtotal_height: i64,
    /// Altura mínima derivada de `Format::font_size` em colunas do bloco (`0.4.0`).
    type_font_heights: HashMap<TypeId, i64>,
    /// Altura mínima derivada de `Format::font_size` em exceções de célula (`0.4.0`).
    record_font_heights: HashMap<RecordId, i64>,
}

impl Default for LayoutMetrics {
    fn default() -> Self {
        Self {
            root_heights: Vec::new(),
            root_index: HashMap::new(),
            root_fenwick: FenwickTree::default(),
            record_heights: HashMap::new(),
            large_collection_prefixes: HashMap::new(),
            types_with_lists: HashSet::new(),
            list_fields_by_type: Arc::new(HashMap::new()),
            has_root_subtotals: false,
            default_row_height: ROW_HEIGHT,
            subtotal_height: SUBTOTAL_HEIGHT,
            type_font_heights: HashMap::new(),
            record_font_heights: HashMap::new(),
        }
    }
}

/// Calcula a altura mínima de linha (em px) necessária para exibir `font_size_tenths` sem corte.
#[must_use]
pub fn min_row_height_for_font_tenths(font_size_tenths: u16) -> i64 {
    let pt = f32::from(font_size_tenths) / 10.0;
    ((pt * 1.45).ceil() as i64 + 8).clamp(MIN_ROW_HEIGHT, MAX_ROW_HEIGHT)
}

impl LayoutMetrics {
    fn build_list_meta(
        doc: &Document,
        types_with_lists: &HashSet<TypeId>,
    ) -> Arc<ListFieldMetaMap> {
        let mut map: ListFieldMetaMap = HashMap::with_capacity(doc.schema.types.len());
        for (tid, td) in &doc.schema.types {
            let mut entries = Vec::new();
            for f in td.list_fields() {
                let child_has_lists = f
                    .list_item_type()
                    .is_some_and(|ctid| types_with_lists.contains(&ctid));
                entries.push((f.id, child_has_lists));
            }
            if !entries.is_empty() {
                map.insert(*tid, entries);
            }
        }
        Arc::new(map)
    }

    fn recompute_font_height_maps(&mut self, doc: &Document) -> (bool, Vec<RecordId>) {
        let mut new_type_h: HashMap<TypeId, i64> = HashMap::new();
        for (&tid, td) in &doc.schema.types {
            let mut max_h = self.default_row_height;
            for f in td.scalar_fields() {
                if let Some(sz) = f.format.font_size {
                    max_h = max_h.max(min_row_height_for_font_tenths(sz));
                }
            }
            if max_h > self.default_row_height {
                new_type_h.insert(tid, max_h);
            }
        }
        let mut new_rec_h: HashMap<RecordId, i64> = HashMap::new();
        for (addr, fmt) in &doc.cell_formats {
            if let Some(sz) = fmt.font_size {
                let h = min_row_height_for_font_tenths(sz);
                if h > self.default_row_height {
                    let e = new_rec_h.entry(addr.record_id).or_insert(h);
                    if h > *e {
                        *e = h;
                    }
                }
            }
        }
        let types_changed = new_type_h != self.type_font_heights;
        let mut changed_records = Vec::new();
        if !types_changed && new_rec_h != self.record_font_heights {
            for (&rid, &h) in &new_rec_h {
                if self.record_font_heights.get(&rid).copied() != Some(h) {
                    changed_records.push(rid);
                }
            }
            for &rid in self.record_font_heights.keys() {
                if !new_rec_h.contains_key(&rid) {
                    changed_records.push(rid);
                }
            }
        }
        self.type_font_heights = new_type_h;
        self.record_font_heights = new_rec_h;
        (types_changed, changed_records)
    }

    pub fn sync_font_heights_on_change(
        &mut self,
        doc: &Document,
        view: &ViewState,
        cache: &ViewCache,
    ) -> bool {
        let (types_changed, changed_records) = self.recompute_font_height_maps(doc);
        if types_changed {
            self.rebuild(doc, view, cache);
            return true;
        }
        if !changed_records.is_empty() {
            for rid in changed_records {
                if doc.record(rid).is_some() {
                    self.update_record_ancestors(doc, view, cache, rid);
                }
            }
            return true;
        }
        false
    }

    #[inline]
    fn has_any_custom_row_heights(&self, view: &ViewState) -> bool {
        !view.row_heights.is_empty()
            || !self.type_font_heights.is_empty()
            || !self.record_font_heights.is_empty()
    }

    #[inline]
    fn effective_base_row_height(
        &self,
        view: &ViewState,
        record_id: RecordId,
        type_id: TypeId,
    ) -> i64 {
        if let Some(&manual) = view.row_heights.get(&record_id) {
            return manual.clamp(MIN_ROW_HEIGHT, MAX_ROW_HEIGHT);
        }
        let mut h = self.default_row_height;
        if let Some(&th) = self.type_font_heights.get(&type_id) {
            h = h.max(th);
        }
        if let Some(&rh) = self.record_font_heights.get(&record_id) {
            h = h.max(rh);
        }
        h
    }

    pub fn rebuild(&mut self, doc: &Document, view: &ViewState, cache: &ViewCache) {
        let never_cancel = std::sync::atomic::AtomicBool::new(false);
        let _ = self.rebuild_with_cancel(doc, view, cache, &never_cancel);
    }

    pub fn rebuild_with_cancel(
        &mut self,
        doc: &Document,
        view: &ViewState,
        cache: &ViewCache,
        cancel: &std::sync::atomic::AtomicBool,
    ) -> bool {
        self.root_heights.clear();
        self.root_index.clear();
        self.record_heights.clear();
        self.large_collection_prefixes.clear();
        self.types_with_lists.clear();
        self.has_root_subtotals = cache.has_root_subtotals(doc, view);
        let _ = self.recompute_font_height_maps(doc);

        for (tid, td) in &doc.schema.types {
            if td.list_fields().next().is_some() {
                self.types_with_lists.insert(*tid);
            }
        }
        let meta = Self::build_list_meta(doc, &self.types_with_lists);
        self.list_fields_by_type = Arc::clone(&meta);

        let roots = &cache.visible_roots;
        self.root_heights.reserve(roots.len());
        self.root_index.reserve(roots.len());
        let expected_parents = roots.len().saturating_mul(2);
        if self.record_heights.capacity() < expected_parents {
            self.record_heights
                .reserve(expected_parents - self.record_heights.capacity());
        }

        let has_children_overrides = cache.has_visible_children_overrides();
        let no_custom_row_heights = !self.has_any_custom_row_heights(view);
        let any_collapsed = !view.collapsed_blocks.is_empty();

        for (idx, &root_id) in roots.iter().enumerate() {
            if (idx & 2047) == 0 && cancel.load(std::sync::atomic::Ordering::Relaxed) {
                return false;
            }
            let h = self.compute_record_height_fast(
                doc,
                view,
                cache,
                &meta,
                root_id,
                true,
                true,
                true,
                has_children_overrides,
                no_custom_row_heights,
                any_collapsed,
            );
            self.root_heights.push(h);
            self.root_index.insert(root_id, idx);
        }

        self.root_fenwick.rebuild(&self.root_heights);
        true
    }

    /// Reordena alturas de raízes existentes a partir de `record_heights` sem reconstruir subárvores (`[C01]`).
    pub fn reorder_roots_fast(&mut self, cache: &ViewCache) {
        let roots = &cache.visible_roots;
        self.root_heights.clear();
        self.root_index.clear();
        self.root_heights.reserve(roots.len());
        self.root_index.reserve(roots.len());
        let fallback_h = if self.has_root_subtotals {
            self.default_row_height + self.subtotal_height
        } else {
            self.default_row_height
        };
        for (idx, &root_id) in roots.iter().enumerate() {
            let h = self
                .record_heights
                .get(&root_id)
                .copied()
                .unwrap_or(fallback_h);
            self.root_heights.push(h);
            self.root_index.insert(root_id, idx);
        }
        self.root_fenwick.rebuild(&self.root_heights);
    }

    /// Atualiza apenas as raízes cuja visibilidade mudou ou cuja subárvore foi afetada,
    /// e recompõe `root_heights`/`root_index`/`root_fenwick` sem percorrer subárvores não afetadas (`[E04]`).
    pub fn update_roots_membership_fast(
        &mut self,
        doc: &Document,
        view: &ViewState,
        cache: &ViewCache,
        membership_changed_roots: &[RecordId],
        affected_roots: &[RecordId],
    ) {
        let new_subtotals = cache.has_root_subtotals(doc, view);
        if new_subtotals != self.has_root_subtotals {
            self.rebuild(doc, view, cache);
            return;
        }
        if self.list_fields_by_type.is_empty() && !self.types_with_lists.is_empty() {
            self.list_fields_by_type = Self::build_list_meta(doc, &self.types_with_lists);
        }
        let meta = Arc::clone(&self.list_fields_by_type);
        let has_children_overrides = cache.has_visible_children_overrides();
        let no_custom_row_heights = !self.has_any_custom_row_heights(view);
        let any_collapsed = !view.collapsed_blocks.is_empty();

        for &root_id in membership_changed_roots {
            if cache.is_root_visible(root_id) {
                self.compute_record_height_fast(
                    doc,
                    view,
                    cache,
                    &meta,
                    root_id,
                    true,
                    true,
                    false,
                    has_children_overrides,
                    no_custom_row_heights,
                    any_collapsed,
                );
            } else {
                self.record_heights.remove(&root_id);
            }
        }
        for &root_id in affected_roots {
            if cache.is_root_visible(root_id) {
                self.compute_record_height_fast(
                    doc,
                    view,
                    cache,
                    &meta,
                    root_id,
                    true,
                    true,
                    false,
                    has_children_overrides,
                    no_custom_row_heights,
                    any_collapsed,
                );
            }
        }

        self.reorder_roots_fast(cache);
    }

    #[must_use]
    pub fn base_row_height(view: &ViewState, record_id: RecordId) -> i64 {
        Self::base_row_height_with_default(view, record_id, ROW_HEIGHT)
    }

    #[must_use]
    pub fn base_row_height_with_default(
        view: &ViewState,
        record_id: RecordId,
        default_row_height: i64,
    ) -> i64 {
        if view.row_heights.is_empty() {
            return default_row_height;
        }
        view.row_heights
            .get(&record_id)
            .copied()
            .map(|h| h.clamp(MIN_ROW_HEIGHT, MAX_ROW_HEIGHT))
            .unwrap_or(default_row_height)
    }

    #[must_use]
    pub fn record_height(&self, _doc: &Document, record_id: RecordId) -> i64 {
        if let Some(&h) = self.record_heights.get(&record_id) {
            return h;
        }
        self.default_row_height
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
        if self.list_fields_by_type.is_empty() && !self.types_with_lists.is_empty() {
            self.list_fields_by_type = Self::build_list_meta(doc, &self.types_with_lists);
        }
        let meta = Arc::clone(&self.list_fields_by_type);
        let has_children_overrides = cache.has_visible_children_overrides();
        let no_custom_row_heights = !self.has_any_custom_row_heights(view);
        let any_collapsed = !view.collapsed_blocks.is_empty();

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
            let new_h = self.compute_record_height_fast(
                doc,
                view,
                cache,
                &meta,
                rid,
                is_root,
                false,
                false,
                has_children_overrides,
                no_custom_row_heights,
                any_collapsed,
            );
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
        if self.list_fields_by_type.is_empty() && !self.types_with_lists.is_empty() {
            self.list_fields_by_type = Self::build_list_meta(doc, &self.types_with_lists);
        }
        let meta = Arc::clone(&self.list_fields_by_type);
        let has_children_overrides = cache.has_visible_children_overrides();
        let no_custom_row_heights = !self.has_any_custom_row_heights(view);
        let any_collapsed = !view.collapsed_blocks.is_empty();
        let new_h = self.compute_record_height_fast(
            doc,
            view,
            cache,
            &meta,
            root_id,
            true,
            true,
            false,
            has_children_overrides,
            no_custom_row_heights,
            any_collapsed,
        );
        if let Some(&idx) = self.root_index.get(&root_id) {
            let prev_root = self.root_heights[idx];
            if prev_root != new_h {
                self.root_heights[idx] = new_h;
                self.root_fenwick.add(idx, new_h - prev_root);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn compute_record_height_fast(
        &mut self,
        doc: &Document,
        view: &ViewState,
        cache: &ViewCache,
        meta: &ListFieldMetaMap,
        record_id: RecordId,
        is_root: bool,
        recurse_children: bool,
        is_full_rebuild: bool,
        has_children_overrides: bool,
        no_custom_row_heights: bool,
        any_collapsed: bool,
    ) -> i64 {
        let Some(rec) = doc.record(record_id) else {
            return self.default_row_height;
        };
        let base_h = if no_custom_row_heights {
            self.default_row_height
        } else {
            self.effective_base_row_height(view, record_id, rec.type_id)
        };
        let Some(list_fields) = meta.get(&rec.type_id) else {
            let total = if is_root && self.has_root_subtotals {
                base_h + self.subtotal_height
            } else {
                base_h
            };
            if total != self.default_row_height {
                self.record_heights.insert(record_id, total);
            } else if !is_full_rebuild {
                self.record_heights.remove(&record_id);
            }
            return total;
        };

        let mut max_child_block_h = base_h;
        for &(fid, child_has_lists) in list_fields {
            if any_collapsed && view.collapsed_blocks.contains(&fid) {
                max_child_block_h = max_child_block_h.max(base_h);
                continue;
            }
            let children: &[RecordId] = if has_children_overrides {
                cache.children_for(doc, record_id, fid)
            } else {
                rec.children(fid)
            };
            if children.is_empty() {
                // Espaço de adição ocupa 1 linha.
                max_child_block_h = max_child_block_h.max(self.default_row_height);
                if !is_full_rebuild {
                    self.large_collection_prefixes.remove(&(record_id, fid));
                }
                continue;
            }

            // Fast-path O(1) para blocos folha sem alturas customizadas (`[C01]`).
            if !child_has_lists && no_custom_row_heights {
                let len = children.len();
                let sum = (len as i64) * self.default_row_height;
                if len > PREFIX_INDEX_THRESHOLD {
                    let prefixes: Vec<i64> = (0..=len)
                        .map(|i| (i as i64) * self.default_row_height)
                        .collect();
                    self.large_collection_prefixes
                        .insert((record_id, fid), prefixes);
                } else if !is_full_rebuild {
                    self.large_collection_prefixes.remove(&(record_id, fid));
                }
                max_child_block_h = max_child_block_h.max(sum);
                continue;
            }

            let mut sum = 0i64;
            if children.len() > PREFIX_INDEX_THRESHOLD {
                let mut prefixes = Vec::with_capacity(children.len() + 1);
                prefixes.push(0);
                for &cid in children {
                    let ch = self.resolve_child_height(
                        doc,
                        view,
                        cache,
                        meta,
                        cid,
                        recurse_children,
                        is_full_rebuild,
                        has_children_overrides,
                        no_custom_row_heights,
                        any_collapsed,
                    );
                    sum += ch;
                    prefixes.push(sum);
                }
                self.large_collection_prefixes
                    .insert((record_id, fid), prefixes);
            } else {
                if !is_full_rebuild {
                    self.large_collection_prefixes.remove(&(record_id, fid));
                }
                for &cid in children {
                    sum += self.resolve_child_height(
                        doc,
                        view,
                        cache,
                        meta,
                        cid,
                        recurse_children,
                        is_full_rebuild,
                        has_children_overrides,
                        no_custom_row_heights,
                        any_collapsed,
                    );
                }
            }
            max_child_block_h = max_child_block_h.max(sum);
        }

        let total = if is_root && self.has_root_subtotals {
            max_child_block_h + self.subtotal_height
        } else {
            max_child_block_h
        };
        self.record_heights.insert(record_id, total);
        total
    }

    #[allow(clippy::too_many_arguments)]
    fn resolve_child_height(
        &mut self,
        doc: &Document,
        view: &ViewState,
        cache: &ViewCache,
        meta: &ListFieldMetaMap,
        cid: RecordId,
        recurse_children: bool,
        is_full_rebuild: bool,
        has_children_overrides: bool,
        no_custom_row_heights: bool,
        any_collapsed: bool,
    ) -> i64 {
        if recurse_children {
            return self.compute_record_height_fast(
                doc,
                view,
                cache,
                meta,
                cid,
                false,
                true,
                is_full_rebuild,
                has_children_overrides,
                no_custom_row_heights,
                any_collapsed,
            );
        }
        let needs_init = !self.record_heights.contains_key(&cid)
            && ((!no_custom_row_heights
                && (view.row_heights.contains_key(&cid)
                    || self.record_font_heights.contains_key(&cid)))
                || doc.record(cid).is_some_and(|r| {
                    self.types_with_lists.contains(&r.type_id)
                        || self.type_font_heights.contains_key(&r.type_id)
                }));
        if needs_init {
            self.compute_record_height_fast(
                doc,
                view,
                cache,
                meta,
                cid,
                false,
                true,
                is_full_rebuild,
                has_children_overrides,
                no_custom_row_heights,
                any_collapsed,
            )
        } else {
            self.record_height(doc, cid)
        }
    }
}
