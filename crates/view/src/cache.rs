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

//! Cache incremental do pipeline de apresentação (filtros bottom-up, ordenação e agregações).
//!
//! Armazena `visible_children` apenas para coleções efetivamente filtradas ou
//! ordenadas (economizando RAM em 100k+ registros) e acopla `eval_cache` para que
//! fórmulas `*VISÍVEIS` respeitem os filtros ativos (`docs/04-grade-layout-e-desempenho.md`).

use crate::aggregate::{compute_aggregations, AggResult};
use crate::filter::distinct_key;
use crate::sort::sort_record_ids_with;
use crate::ViewState;
use nestor_core::{CellAddress, ChangeInvalidation, Document, FieldId, RecordId, TypeId, Value};
use nestor_formulas::{EvalCache, EvalValue, FormulaError, VisibilityScope};
use std::collections::{HashMap, HashSet};

/// Resultado incremental de `ViewCache::apply_invalidation` para sincronizar `LayoutEngine`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ViewChangeReport {
    pub roots_changed: bool,
    pub affected_roots: Vec<RecordId>,
}

/// Cache derivado de exibição em memória (não persistido no `.eda`).
///
/// Recalculado de forma completa em mudanças de schema/filtro/ordenação e de forma
/// incremental quando apenas células ou coleções pontuais são editadas.
#[derive(Clone, Debug, Default)]
pub struct ViewCache {
    pub visible_roots: Vec<RecordId>,
    /// Apenas coleções filtradas ou ordenadas recebem entradas dedicadas (economia de RAM em 100k).
    visible_children: HashMap<(RecordId, FieldId), Vec<RecordId>>,
    pub hidden_counts: HashMap<TypeId, usize>,
    pub subtotals: HashMap<(RecordId, FieldId), Vec<AggResult>>,
    pub grand_totals: HashMap<FieldId, Vec<AggResult>>,
    /// Tipos cuja subárvore possui algum filtro ou ordenação ativa.
    active_filter_types: HashSet<TypeId>,
    /// Cache incremental de avaliação de fórmulas e índice hash O(1).
    pub eval_cache: EvalCache,
}

impl VisibilityScope for ViewCache {
    fn visible_roots<'a>(&'a self, _doc: &'a Document) -> &'a [RecordId] {
        &self.visible_roots
    }

    fn visible_children<'a>(
        &'a self,
        doc: &'a Document,
        parent_id: RecordId,
        collection_field: FieldId,
    ) -> &'a [RecordId] {
        self.children_for(doc, parent_id, collection_field)
    }
}

struct ViewVisibilityRef<'a> {
    visible_roots: &'a [RecordId],
    visible_children: &'a HashMap<(RecordId, FieldId), Vec<RecordId>>,
}

impl VisibilityScope for ViewVisibilityRef<'_> {
    fn visible_roots<'a>(&'a self, _doc: &'a Document) -> &'a [RecordId] {
        self.visible_roots
    }

    fn visible_children<'a>(
        &'a self,
        doc: &'a Document,
        parent_id: RecordId,
        collection_field: FieldId,
    ) -> &'a [RecordId] {
        if let Some(list) = self.visible_children.get(&(parent_id, collection_field)) {
            return list.as_slice();
        }
        doc.record(parent_id)
            .map(|r| r.children(collection_field))
            .unwrap_or(&[])
    }
}

impl ViewCache {
    #[must_use]
    pub fn build(doc: &Document, view: &ViewState) -> Self {
        let mut cache = Self::default();
        cache.rebuild(doc, view);
        cache
    }

    #[must_use]
    pub fn eval_cell(&self, doc: &Document, addr: CellAddress) -> EvalValue {
        self.eval_cache.eval_cell(doc, self, addr, false)
    }

    #[must_use]
    pub fn eval_cell_locale(&self, doc: &Document, addr: CellAddress, is_en: bool) -> EvalValue {
        self.eval_cache.eval_cell(doc, self, addr, is_en)
    }

    #[must_use]
    pub fn eval_cell_as_value(&self, doc: &Document, addr: CellAddress) -> Value {
        self.eval_cache
            .eval_cell(doc, self, addr, false)
            .to_core_value()
    }

    #[must_use]
    pub fn formula_error(&self, doc: &Document, addr: CellAddress) -> Option<FormulaError> {
        self.eval_cell(doc, addr).as_error()
    }

    /// Coleta células com erro de fórmula dentro do orçamento de registros (F34).
    #[must_use]
    pub fn collect_formula_error_cells(
        &self,
        doc: &Document,
        max_records_to_scan: usize,
    ) -> Vec<CellAddress> {
        let mut calc_fields: HashMap<TypeId, Vec<FieldId>> = HashMap::new();
        for (tid, td) in &doc.schema.types {
            let fids: Vec<FieldId> = td
                .scalar_fields()
                .filter(|f| f.is_calculated())
                .map(|f| f.id)
                .collect();
            if !fids.is_empty() {
                calc_fields.insert(*tid, fids);
            }
        }
        if calc_fields.is_empty() && doc.cell_overrides.is_empty() {
            return Vec::new();
        }

        let mut errors = Vec::new();
        let mut seen = HashSet::new();
        for &addr in doc.cell_overrides.keys() {
            if seen.insert(addr) && self.eval_cell(doc, addr).is_error() {
                errors.push(addr);
            }
        }
        if !calc_fields.is_empty() {
            let mut scanned = 0usize;
            for &root_id in &self.visible_roots {
                if scanned >= max_records_to_scan {
                    break;
                }
                self.scan_errors_in_subtree(
                    doc,
                    root_id,
                    &calc_fields,
                    &mut scanned,
                    max_records_to_scan,
                    &mut seen,
                    &mut errors,
                );
            }
        }
        errors
    }

    #[allow(clippy::too_many_arguments)]
    fn scan_errors_in_subtree(
        &self,
        doc: &Document,
        rid: RecordId,
        calc_fields: &HashMap<TypeId, Vec<FieldId>>,
        scanned: &mut usize,
        limit: usize,
        seen: &mut HashSet<CellAddress>,
        out: &mut Vec<CellAddress>,
    ) {
        if *scanned >= limit {
            return;
        }
        let Some(rec) = doc.record(rid) else {
            return;
        };
        *scanned += 1;
        if let Some(fids) = calc_fields.get(&rec.type_id) {
            for &fid in fids {
                let addr = CellAddress::new(rid, fid);
                if seen.insert(addr) && self.eval_cell(doc, addr).is_error() {
                    out.push(addr);
                }
            }
        }
        if let Some(td) = doc.schema.type_def(rec.type_id) {
            for lf in td.list_fields() {
                for &cid in self.children_for(doc, rid, lf.id) {
                    if *scanned >= limit {
                        return;
                    }
                    self.scan_errors_in_subtree(doc, cid, calc_fields, scanned, limit, seen, out);
                }
            }
        }
    }

    /// Reconstrução completa (chamada ao abrir documento ou alterar schema/filtros/ordenação).
    pub fn rebuild(&mut self, doc: &Document, view: &ViewState) {
        self.visible_roots.clear();
        self.visible_children.clear();
        self.hidden_counts.clear();
        self.subtotals.clear();
        self.grand_totals.clear();
        self.eval_cache.rebuild_schema(doc);
        self.active_filter_types = compute_types_with_filters(doc, view);

        let any_root_filter = self.active_filter_types.contains(&doc.schema.root_type);
        let root_sort = view.sorts.get(&doc.schema.root_type).copied();

        if !any_root_filter
            && root_sort.is_none()
            && view.hidden_records.is_empty()
            && !self.any_subtree_needs_traversal(doc, view)
        {
            self.visible_roots = doc.root_records.clone();
        } else {
            self.visible_roots.reserve(doc.root_records.len());
            for &root_id in &doc.root_records {
                if self.eval_record_and_descendants(doc, view, root_id, None) {
                    self.visible_roots.push(root_id);
                } else {
                    *self.hidden_counts.entry(doc.schema.root_type).or_insert(0) += 1;
                }
            }
            if let Some(sort) = root_sort {
                let mut tmp = self.visible_roots.clone();
                {
                    let scope = ViewVisibilityRef {
                        visible_roots: &self.visible_roots,
                        visible_children: &self.visible_children,
                    };
                    sort_record_ids_with(&mut tmp, sort.direction, |rid| {
                        self.eval_cache.eval_cell(
                            doc,
                            &scope,
                            CellAddress::new(rid, sort.field_id),
                            false,
                        )
                    });
                }
                self.visible_roots = tmp;
            }
        }

        if !view.aggregations.is_empty() {
            self.recompute_all_aggregations(doc, view);
        }
    }

    fn any_subtree_needs_traversal(&self, doc: &Document, view: &ViewState) -> bool {
        !self.active_filter_types.is_empty()
            || !view.sorts.is_empty()
            || !view.hidden_records.is_empty()
            || doc.schema.types.len() > 1 && !view.filters.is_empty()
    }

    /// Atualiza o cache de forma incremental após uma operação no `Document`.
    pub fn apply_invalidation(
        &mut self,
        doc: &Document,
        view: &ViewState,
        inv: &ChangeInvalidation,
    ) -> ViewChangeReport {
        if inv.full_rebuild || inv.schema_changed {
            self.rebuild(doc, view);
            return ViewChangeReport {
                roots_changed: true,
                affected_roots: Vec::new(),
            };
        }

        let mut report = ViewChangeReport::default();

        let calc_affected = self.eval_cache.invalidate_on_change(doc, inv);
        let mut all_touched_fields = inv.touched_fields.clone();
        for fid in calc_affected {
            if !all_touched_fields.contains(&fid) {
                all_touched_fields.push(fid);
            }
        }

        // Se nenhum filtro, ordenação ou agregação depende dos campos/coleções tocados,
        // e todas as coleções tocadas não têm filtro/ordenação ativa, não há trabalho extra.
        let needs_filter_or_sort = all_touched_fields.iter().any(|fid| {
            view.filters.get(fid).is_some_and(|f| !f.is_noop())
                || view.sorts.values().any(|s| s.field_id == *fid)
        }) || !inv.touched_collections.is_empty();

        if needs_filter_or_sort {
            let mut roots_to_refresh: HashSet<RecordId> = HashSet::new();
            for &rid in &inv.touched_records {
                if let Some(root_id) = doc.root_ancestor(rid) {
                    roots_to_refresh.insert(root_id);
                }
            }
            for (pid_opt, _) in &inv.touched_collections {
                if let Some(pid) = pid_opt {
                    if let Some(root_id) = doc.root_ancestor(*pid) {
                        roots_to_refresh.insert(root_id);
                    }
                }
            }

            if roots_to_refresh.is_empty() {
                self.rebuild(doc, view);
                return ViewChangeReport {
                    roots_changed: true,
                    affected_roots: Vec::new(),
                };
            }

            for root_id in &roots_to_refresh {
                self.clear_subtree_entries(doc, *root_id);
                let visible = self.eval_record_and_descendants(doc, view, *root_id, None);
                let currently_in_roots = self.visible_roots.contains(root_id);
                if visible && !currently_in_roots {
                    // Recoloca em ordem canônica quando volta a ficar visível.
                    self.rebuild(doc, view);
                    return ViewChangeReport {
                        roots_changed: true,
                        affected_roots: Vec::new(),
                    };
                } else if !visible && currently_in_roots {
                    self.visible_roots.retain(|id| id != root_id);
                    *self.hidden_counts.entry(doc.schema.root_type).or_insert(0) += 1;
                    report.roots_changed = true;
                } else if visible {
                    report.affected_roots.push(*root_id);
                }
            }
            if let Some(sort) = view.sorts.get(&doc.schema.root_type).copied() {
                if all_touched_fields.contains(&sort.field_id) {
                    let mut tmp = self.visible_roots.clone();
                    {
                        let scope = ViewVisibilityRef {
                            visible_roots: &self.visible_roots,
                            visible_children: &self.visible_children,
                        };
                        sort_record_ids_with(&mut tmp, sort.direction, |rid| {
                            self.eval_cache.eval_cell(
                                doc,
                                &scope,
                                CellAddress::new(rid, sort.field_id),
                                false,
                            )
                        });
                    }
                    if self.visible_roots != tmp {
                        self.visible_roots = tmp;
                        report.roots_changed = true;
                    }
                }
            }
        }

        if !view.aggregations.is_empty() {
            let agg_touched = all_touched_fields
                .iter()
                .any(|fid| view.aggregations.get(fid).is_some_and(|v| !v.is_empty()))
                || !inv.touched_collections.is_empty()
                || !inv.touched_records.is_empty();
            if agg_touched {
                // Atualiza subtotais apenas dos raízes tocados e total geral das colunas tocadas.
                let mut touched_roots = HashSet::new();
                for &rid in &inv.touched_records {
                    if let Some(root_id) = doc.root_ancestor(rid) {
                        touched_roots.insert(root_id);
                    }
                }
                for root_id in touched_roots {
                    self.recompute_root_subtotals(doc, view, root_id);
                }
                self.recompute_grand_totals(doc, view);
            }
        }

        report
    }

    fn clear_subtree_entries(&mut self, doc: &Document, record_id: RecordId) {
        if let Some(rec) = doc.record(record_id) {
            for (fid, children) in &rec.child_lists {
                self.visible_children.remove(&(record_id, *fid));
                self.subtotals.remove(&(record_id, *fid));
                for &cid in children {
                    self.clear_subtree_entries(doc, cid);
                }
            }
        }
    }

    /// Avalia recursivamente um registro e suas coleções filhas (*bottom-up*).
    fn eval_record_and_descendants(
        &mut self,
        doc: &Document,
        view: &ViewState,
        record_id: RecordId,
        skip_field: Option<FieldId>,
    ) -> bool {
        let Some(rec) = doc.record(record_id) else {
            return false;
        };
        if view.hidden_records.contains(&record_id) {
            return false;
        }
        let Some(td) = doc.schema.type_def(rec.type_id) else {
            return false;
        };

        // 1a. Filtros nos campos escalares do próprio registro que não dependem de `_VISÍVEIS`.
        let dag = self.eval_cache.dag();
        let vis_cols: HashSet<FieldId> = dag.visible_scope_columns().into_iter().collect();
        for f in td.scalar_fields() {
            if Some(f.id) == skip_field || vis_cols.contains(&f.id) {
                continue;
            }
            if let Some(cf) = view.filters.get(&f.id) {
                if !cf.is_noop() {
                    if let Some(sk) = f.scalar_kind() {
                        let val = self.eval_cell_as_value(doc, CellAddress::new(record_id, f.id));
                        if !cf.matches_value(&val, sk) {
                            return false;
                        }
                    }
                }
            }
        }

        // 2. Avaliar cada coleção filha de baixo para cima.
        for f in td.list_fields() {
            let Some(child_tid) = f.list_item_type() else {
                continue;
            };
            let child_ids = rec.children(f.id);
            let child_needs_eval = self.active_filter_types.contains(&child_tid)
                || view.sorts.contains_key(&child_tid)
                || !view.hidden_records.is_empty();

            if !child_needs_eval {
                continue;
            }

            let mut visible_list = Vec::with_capacity(child_ids.len());
            let mut hidden = 0usize;
            for &cid in child_ids {
                if self.eval_record_and_descendants(doc, view, cid, skip_field) {
                    visible_list.push(cid);
                } else {
                    hidden += 1;
                }
            }

            if hidden > 0 {
                *self.hidden_counts.entry(child_tid).or_insert(0) += hidden;
            }

            // Política de "Exibir pais sem filhos correspondentes":
            // só oculta o pai quando há filtro ativo na subárvore de `child_tid` e `visible_list` ficou vazio.
            let subtree_has_filter =
                self.type_or_descendant_has_filter(doc, view, child_tid, skip_field);
            if subtree_has_filter && visible_list.is_empty() && !child_ids.is_empty() {
                let show_empty =
                    self.subtree_allows_empty_parents(doc, view, child_tid, skip_field);
                if !show_empty {
                    return false;
                }
            } else if subtree_has_filter && child_ids.is_empty() {
                // Pai originalmente sem filhos: se filtro ativo na coleção e show_empty_parents = false, oculta.
                let show_empty =
                    self.subtree_allows_empty_parents(doc, view, child_tid, skip_field);
                if !show_empty {
                    return false;
                }
            }

            if let Some(sort) = view.sorts.get(&child_tid).copied() {
                let scope = ViewVisibilityRef {
                    visible_roots: &self.visible_roots,
                    visible_children: &self.visible_children,
                };
                sort_record_ids_with(&mut visible_list, sort.direction, |rid| {
                    self.eval_cache.eval_cell(
                        doc,
                        &scope,
                        CellAddress::new(rid, sort.field_id),
                        false,
                    )
                });
            }

            self.visible_children
                .insert((record_id, f.id), visible_list);
        }

        // 1b. Filtros em colunas calculadas que dependem de `_VISÍVEIS`.
        if !vis_cols.is_empty() {
            for f in td.scalar_fields() {
                if Some(f.id) == skip_field || !vis_cols.contains(&f.id) {
                    continue;
                }
                if let Some(cf) = view.filters.get(&f.id) {
                    if !cf.is_noop() {
                        if let Some(sk) = f.scalar_kind() {
                            let val =
                                self.eval_cell_as_value(doc, CellAddress::new(record_id, f.id));
                            if !cf.matches_value(&val, sk) {
                                return false;
                            }
                        }
                    }
                }
            }
        }

        true
    }

    fn type_or_descendant_has_filter(
        &self,
        doc: &Document,
        view: &ViewState,
        type_id: TypeId,
        skip_field: Option<FieldId>,
    ) -> bool {
        for tid in doc.schema.subtree_types(type_id) {
            if let Some(td) = doc.schema.type_def(tid) {
                for f in td.scalar_fields() {
                    if Some(f.id) == skip_field {
                        continue;
                    }
                    if view.filters.get(&f.id).is_some_and(|cf| !cf.is_noop()) {
                        return true;
                    }
                }
            }
        }
        false
    }

    fn subtree_allows_empty_parents(
        &self,
        doc: &Document,
        view: &ViewState,
        type_id: TypeId,
        skip_field: Option<FieldId>,
    ) -> bool {
        let mut any_filter = false;
        for tid in doc.schema.subtree_types(type_id) {
            if let Some(td) = doc.schema.type_def(tid) {
                for f in td.scalar_fields() {
                    if Some(f.id) == skip_field {
                        continue;
                    }
                    if let Some(cf) = view.filters.get(&f.id) {
                        if !cf.is_noop() {
                            any_filter = true;
                            if !cf.show_empty_parents {
                                return false;
                            }
                        }
                    }
                }
            }
        }
        any_filter
    }

    /// Retorna os IDs visíveis de uma coleção filha (O(1) sem cópia quando não filtrada/ordenada).
    #[must_use]
    pub fn children_for<'a>(
        &'a self,
        doc: &'a Document,
        parent_id: RecordId,
        field_id: FieldId,
    ) -> &'a [RecordId] {
        if let Some(list) = self.visible_children.get(&(parent_id, field_id)) {
            return list.as_slice();
        }
        doc.record(parent_id)
            .map(|r| r.children(field_id))
            .unwrap_or(&[])
    }

    /// Calcula valores distintos e contagem de ocorrências para o dropdown de filtro de `field_id`,
    /// considerando apenas os registros que passam pelos *demais* filtros ativos (estilo Excel).
    #[must_use]
    pub fn distinct_values_for_column(
        &self,
        doc: &Document,
        view: &ViewState,
        target_field_id: FieldId,
    ) -> (Vec<(String, usize)>, usize) {
        let Some((target_type_id, _)) = doc.schema.find_field(target_field_id) else {
            return (Vec::new(), 0);
        };

        let mut temp_cache = ViewCache {
            active_filter_types: compute_types_with_filters_except(doc, view, target_field_id),
            eval_cache: self.eval_cache.clone(),
            ..Default::default()
        };

        let mut visible_roots = Vec::new();
        for &root_id in &doc.root_records {
            if temp_cache.eval_record_and_descendants(doc, view, root_id, Some(target_field_id)) {
                visible_roots.push(root_id);
            }
        }

        let mut counts: HashMap<String, usize> = HashMap::new();
        let mut empty_count = 0usize;
        for &root_id in &visible_roots {
            collect_field_values_in_subtree(
                doc,
                &temp_cache,
                root_id,
                target_type_id,
                target_field_id,
                &mut counts,
                &mut empty_count,
            );
        }

        let mut items: Vec<(String, usize)> = counts.into_iter().collect();
        items.sort_by_key(|a| a.0.to_lowercase());
        (items, empty_count)
    }

    fn recompute_all_aggregations(&mut self, doc: &Document, view: &ViewState) {
        self.subtotals.clear();
        self.grand_totals.clear();
        let roots = self.visible_roots.clone();
        for root_id in roots {
            self.recompute_root_subtotals(doc, view, root_id);
        }
        self.recompute_grand_totals(doc, view);
    }

    fn recompute_root_subtotals(&mut self, doc: &Document, view: &ViewState, root_id: RecordId) {
        // Subtotais por registro raiz, agrupando por campos com agregação ativa.
        let Some(root_td) = doc.schema.type_def(doc.schema.root_type) else {
            return;
        };
        let list_fields: Vec<(FieldId, TypeId)> = root_td
            .list_fields()
            .filter_map(|f| f.list_item_type().map(|tid| (f.id, tid)))
            .collect();

        for (coll_fid, _) in list_fields {
            self.subtotals.remove(&(root_id, coll_fid));
        }

        for (&fid, kinds) in &view.aggregations {
            if kinds.is_empty() {
                continue;
            }
            let Some((owner_tid, _)) = doc.schema.find_field(fid) else {
                continue;
            };
            if owner_tid == doc.schema.root_type {
                continue;
            }
            let mut vals = Vec::new();
            self.collect_values_for_record_scope(doc, view, root_id, owner_tid, fid, &mut vals);
            let res = compute_aggregations(kinds, vals.iter());
            self.subtotals.insert((root_id, fid), res);
        }
    }

    fn recompute_grand_totals(&mut self, doc: &Document, view: &ViewState) {
        self.grand_totals.clear();
        for (&fid, kinds) in &view.aggregations {
            if kinds.is_empty() {
                continue;
            }
            let Some((owner_tid, _)) = doc.schema.find_field(fid) else {
                continue;
            };
            let mut vals = Vec::new();
            if view.include_filtered_in_totals {
                for rec in doc.iter_records() {
                    if rec.type_id == owner_tid {
                        vals.push(self.eval_cell_as_value(doc, CellAddress::new(rec.id, fid)));
                    }
                }
            } else {
                for &root_id in &self.visible_roots {
                    self.collect_values_for_record_scope(
                        doc, view, root_id, owner_tid, fid, &mut vals,
                    );
                }
            }
            let res = compute_aggregations(kinds, vals.iter());
            self.grand_totals.insert(fid, res);
        }
    }

    fn collect_values_for_record_scope(
        &self,
        doc: &Document,
        _view: &ViewState,
        record_id: RecordId,
        target_type_id: TypeId,
        target_field_id: FieldId,
        out: &mut Vec<Value>,
    ) {
        let Some(rec) = doc.record(record_id) else {
            return;
        };
        if rec.type_id == target_type_id {
            out.push(self.eval_cell_as_value(doc, CellAddress::new(record_id, target_field_id)));
            return;
        }
        let Some(td) = doc.schema.type_def(rec.type_id) else {
            return;
        };
        for f in td.list_fields() {
            for &cid in self.children_for(doc, record_id, f.id) {
                self.collect_values_for_record_scope(
                    doc,
                    _view,
                    cid,
                    target_type_id,
                    target_field_id,
                    out,
                );
            }
        }
    }

    #[must_use]
    pub fn has_root_subtotals(&self, doc: &Document, view: &ViewState) -> bool {
        view.aggregations.iter().any(|(fid, kinds)| {
            !kinds.is_empty()
                && doc
                    .schema
                    .find_field(*fid)
                    .is_some_and(|(tid, _)| tid != doc.schema.root_type)
        })
    }
}

fn collect_field_values_in_subtree(
    doc: &Document,
    cache: &ViewCache,
    record_id: RecordId,
    target_type_id: TypeId,
    target_field_id: FieldId,
    counts: &mut HashMap<String, usize>,
    empty_count: &mut usize,
) {
    let Some(rec) = doc.record(record_id) else {
        return;
    };
    if rec.type_id == target_type_id {
        let val = cache.eval_cell_as_value(doc, CellAddress::new(record_id, target_field_id));
        if val.is_null() {
            *empty_count += 1;
        } else {
            *counts.entry(distinct_key(&val)).or_insert(0) += 1;
        }
        return;
    }
    let Some(td) = doc.schema.type_def(rec.type_id) else {
        return;
    };
    for f in td.list_fields() {
        for &cid in cache.children_for(doc, record_id, f.id) {
            collect_field_values_in_subtree(
                doc,
                cache,
                cid,
                target_type_id,
                target_field_id,
                counts,
                empty_count,
            );
        }
    }
}

fn compute_types_with_filters(doc: &Document, view: &ViewState) -> HashSet<TypeId> {
    let mut set = HashSet::new();
    for (fid, cf) in &view.filters {
        if !cf.is_noop() {
            if let Some((mut tid, _)) = doc.schema.find_field(*fid) {
                set.insert(tid);
                while let Some((parent, _)) = doc.schema.parent_of_type(tid) {
                    set.insert(parent);
                    tid = parent;
                }
            }
        }
    }
    for tid in view.sorts.keys() {
        set.insert(*tid);
        let mut cur = *tid;
        while let Some((parent, _)) = doc.schema.parent_of_type(cur) {
            set.insert(parent);
            cur = parent;
        }
    }
    set
}

fn compute_types_with_filters_except(
    doc: &Document,
    view: &ViewState,
    skip_field: FieldId,
) -> HashSet<TypeId> {
    let mut set = HashSet::new();
    for (fid, cf) in &view.filters {
        if *fid != skip_field && !cf.is_noop() {
            if let Some((mut tid, _)) = doc.schema.find_field(*fid) {
                set.insert(tid);
                while let Some((parent, _)) = doc.schema.parent_of_type(tid) {
                    set.insert(parent);
                    tid = parent;
                }
            }
        }
    }
    set
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aggregate::AggKind;
    use crate::filter::{ColumnFilter, FilterCondition, FilterOp};
    use crate::sort::{BlockSort, SortDirection};
    use nestor_core::synthetic::build_demo_document;
    use nestor_core::{Decimal, Value};

    #[test]
    fn deep_filter_and_empty_parents_semantics() {
        let (doc, ids) = build_demo_document();
        let mut view = ViewState::new();

        // Filtrar Lote == "L-101" (presente apenas no Pedido 501).
        let mut allowed = HashSet::new();
        allowed.insert("L-101".to_string());
        view.filters.insert(
            ids.lote_cod,
            ColumnFilter {
                allowed_distinct: Some(allowed.clone()),
                show_empty_parents: false,
                ..Default::default()
            },
        );
        let cache = ViewCache::build(&doc, &view);
        assert_eq!(cache.visible_roots.len(), 1);
        let root1 = cache.visible_roots[0];
        // Pedido 501 só deve exibir o 1º item (que contém L-101).
        assert_eq!(cache.children_for(&doc, root1, ids.ped_itens).len(), 1);

        // Com show_empty_parents = true, todos os 4 pedidos permanecem visíveis.
        view.filters
            .get_mut(&ids.lote_cod)
            .unwrap()
            .show_empty_parents = true;
        let cache2 = ViewCache::build(&doc, &view);
        assert_eq!(cache2.visible_roots.len(), 4);
    }

    #[test]
    fn leaf_avg_and_non_destructive_sort() {
        let (doc, ids) = build_demo_document();
        let mut view = ViewState::new();
        view.aggregations.insert(
            ids.item_qtde,
            vec![AggKind::Sum, AggKind::Avg, AggKind::Count],
        );
        view.sorts.insert(
            ids.item_type,
            BlockSort {
                field_id: ids.item_qtde,
                direction: SortDirection::Desc,
            },
        );

        let cache = ViewCache::build(&doc, &view);
        // Pedido 501: itens originais (3, 5, 2) -> ordenados Desc na visão (5, 3, 2).
        let r0 = doc.root_records[0];
        let vis_items = cache.children_for(&doc, r0, ids.ped_itens);
        assert_eq!(
            doc.record(vis_items[0]).unwrap().get_scalar(ids.item_qtde),
            &Value::Number(Decimal::from_i64(5))
        );
        // Ordem física no documento permanece inalterada (primeiro é 3).
        let phys_items = doc.record(r0).unwrap().children(ids.ped_itens);
        assert_eq!(
            doc.record(phys_items[0]).unwrap().get_scalar(ids.item_qtde),
            &Value::Number(Decimal::from_i64(3))
        );

        // Total geral de itens visíveis: 3+5+2 + 1+2 + 4+2 + 1 = 20 em 8 itens -> Média = 2.5
        let gt = &cache.grand_totals[&ids.item_qtde];
        assert_eq!(gt[0].value, Value::Number(Decimal::from_i64(20)));
        assert_eq!(
            gt[1].value,
            Value::Number(Decimal::parse_canonical("2.5").unwrap())
        );
        assert_eq!(gt[2].value, Value::Number(Decimal::from_i64(8)));
    }

    #[test]
    fn numeric_condition_filter() {
        let (doc, ids) = build_demo_document();
        let mut view = ViewState::new();
        view.filters.insert(
            ids.item_qtde,
            ColumnFilter {
                condition: Some(FilterCondition {
                    op: FilterOp::Ge,
                    operand: "4".into(),
                }),
                show_empty_parents: false,
                ..Default::default()
            },
        );
        let cache = ViewCache::build(&doc, &view);
        // Pedido 501 (Mouse=5) e Pedido 503 (Webcam=4) passam.
        assert_eq!(cache.visible_roots.len(), 2);
    }

    #[test]
    fn hidden_records_hides_rows_without_hiding_parent_and_restores() {
        let (doc, ids) = build_demo_document();
        let mut view = ViewState::new();
        let root1 = doc.root_records[0];
        let root2 = doc.root_records[1];
        let p1_items = doc.record(root1).unwrap().children(ids.ped_itens).to_vec();

        // Oculta todos os itens do Pedido 501 e oculta o Pedido 502 inteiro.
        for &item_id in &p1_items {
            view.hidden_records.insert(item_id);
        }
        view.hidden_records.insert(root2);

        let cache = ViewCache::build(&doc, &view);
        // Pedido 501 continua visível mesmo com todos os itens ocultos manualmente.
        assert_eq!(cache.visible_roots.len(), 3);
        assert!(cache.visible_roots.contains(&root1));
        assert!(!cache.visible_roots.contains(&root2));
        assert_eq!(cache.children_for(&doc, root1, ids.ped_itens).len(), 0);
        assert_eq!(cache.hidden_counts.get(&ids.root_type).copied(), Some(1));
        assert_eq!(
            cache.hidden_counts.get(&ids.item_type).copied(),
            Some(p1_items.len())
        );

        view.unhide_all_records();
        let cache2 = ViewCache::build(&doc, &view);
        assert_eq!(cache2.visible_roots.len(), 4);
        assert_eq!(
            cache2.children_for(&doc, root1, ids.ped_itens).len(),
            p1_items.len()
        );
    }

    #[test]
    fn calculated_column_filter_sort_totals_and_visible_scope() {
        use nestor_core::{FieldDef, ScalarKind};
        use nestor_formulas::{compile_user_formula, DependencyGraph, FormulaLocale};

        let (mut doc, ids) = build_demo_document();
        let mut total_f = FieldDef::scalar("Total", ScalarKind::Number);
        let total_fid = total_f.id;
        let comp = compile_user_formula(
            "=[Qtde] * [Unitário]",
            ids.item_type,
            Some(total_fid),
            &doc.schema,
            &DependencyGraph::from_schema(&doc.schema),
            FormulaLocale::PtBr,
        )
        .unwrap();
        total_f.formula = Some(comp.canonical);
        doc.schema
            .type_def_mut(ids.item_type)
            .unwrap()
            .fields
            .push(total_f);

        let mut vis_sum_f = FieldDef::scalar("SomaVisivel", ScalarKind::Number);
        let vis_sum_fid = vis_sum_f.id;
        let comp2 = compile_user_formula(
            "=SOMA_VISÍVEIS(Itens[Total])",
            ids.root_type,
            Some(vis_sum_fid),
            &doc.schema,
            &DependencyGraph::from_schema(&doc.schema),
            FormulaLocale::PtBr,
        )
        .unwrap();
        vis_sum_f.formula = Some(comp2.canonical);
        doc.schema
            .type_def_mut(ids.root_type)
            .unwrap()
            .fields
            .push(vis_sum_f);

        let mut view = ViewState::new();
        view.aggregations.insert(total_fid, vec![AggKind::Sum]);
        view.filters.insert(
            total_fid,
            ColumnFilter {
                condition: Some(FilterCondition {
                    op: FilterOp::Ge,
                    operand: "500".into(),
                }),
                show_empty_parents: false,
                ..Default::default()
            },
        );
        let cache = ViewCache::build(&doc, &view);
        // Pedido 501 tem Teclado (720) e Mouse (750) >= 500; Cabo (100) fica oculto.
        let r0 = doc.root_records[0];
        assert_eq!(cache.children_for(&doc, r0, ids.ped_itens).len(), 2);
        assert_eq!(
            cache.eval_cell_as_value(&doc, CellAddress::new(r0, vis_sum_fid)),
            Value::Number(Decimal::from_i64(1470))
        );
        // Subtotal Σ de Pedido 501 em `Total` também deve ser 1470.
        assert_eq!(
            cache.subtotals[&(r0, total_fid)][0].value,
            Value::Number(Decimal::from_i64(1470))
        );
    }
}
