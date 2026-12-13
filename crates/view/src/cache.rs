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

use crate::aggregate::{compute_aggregations, AggKind, AggResult};
use crate::filter::{distinct_key, CompiledColumnFilter};
use crate::sort::sort_record_ids_with;
use crate::ViewState;
use nestor_core::{
    CellAddress, ChangeInvalidation, Document, FieldId, NaiveDate, RecordId, TypeId, Value,
};
use nestor_formulas::{EvalCache, EvalValue, FormulaError, VisibilityScope};
use std::collections::{HashMap, HashSet};

/// Contexto pré-compilado uma única vez por reconstrução/atualização do `ViewCache` (`[D03]`),
/// evitando clonar `DependencyGraph`, recalcular `subtree_types` e recompilar filtros por registro.
struct FilterContext<'a> {
    direct_filters: HashMap<TypeId, Vec<(FieldId, CompiledColumnFilter<'a>)>>,
    vis_filters: HashMap<TypeId, Vec<(FieldId, CompiledColumnFilter<'a>)>>,
    subtree_has_filter: HashSet<TypeId>,
    subtree_allows_empty_parents: HashSet<TypeId>,
}

impl<'a> FilterContext<'a> {
    fn build(
        doc: &Document,
        view: &'a ViewState,
        eval_cache: &EvalCache,
        skip_field: Option<FieldId>,
    ) -> Self {
        let default_year = NaiveDate::current_system_year();
        let dag = eval_cache.dag();
        let vis_cols: HashSet<FieldId> = dag.visible_scope_columns().into_iter().collect();

        let mut direct_filters: HashMap<TypeId, Vec<(FieldId, CompiledColumnFilter<'a>)>> =
            HashMap::new();
        let mut vis_filters: HashMap<TypeId, Vec<(FieldId, CompiledColumnFilter<'a>)>> =
            HashMap::new();

        for (fid, cf) in &view.filters {
            if Some(*fid) == skip_field || cf.is_noop() {
                continue;
            }
            let Some((tid, field)) = doc.schema.find_field(*fid) else {
                continue;
            };
            let Some(sk) = field.scalar_kind() else {
                continue;
            };
            let compiled = CompiledColumnFilter::compile(cf, sk, default_year);
            if vis_cols.contains(fid) {
                vis_filters.entry(tid).or_default().push((*fid, compiled));
            } else {
                direct_filters
                    .entry(tid)
                    .or_default()
                    .push((*fid, compiled));
            }
        }

        let mut subtree_has_filter = HashSet::new();
        let mut subtree_allows_empty_parents = HashSet::new();
        for &tid in doc.schema.types.keys() {
            let mut any_filter = false;
            let mut allows_empty = true;
            for sub_tid in doc.schema.subtree_types(tid) {
                for map in [&direct_filters, &vis_filters] {
                    if let Some(list) = map.get(&sub_tid) {
                        for (_, cf) in list {
                            any_filter = true;
                            if !cf.show_empty_parents {
                                allows_empty = false;
                            }
                        }
                    }
                }
            }
            if any_filter {
                subtree_has_filter.insert(tid);
                if allows_empty {
                    subtree_allows_empty_parents.insert(tid);
                }
            }
        }

        Self {
            direct_filters,
            vis_filters,
            subtree_has_filter,
            subtree_allows_empty_parents,
        }
    }
}

/// Pré-calcula o único caminho de campos `List` do tipo `from_tid` até `target_tid` na árvore estrita.
fn compute_collection_path(
    doc: &Document,
    from_tid: TypeId,
    target_tid: TypeId,
) -> Option<Vec<FieldId>> {
    if from_tid == target_tid {
        return Some(Vec::new());
    }
    let mut rev_fields = Vec::new();
    let mut cur = target_tid;
    let mut guard = 0usize;
    while cur != from_tid {
        let (parent_tid, coll_fid) = doc.schema.parent_of_type(cur)?;
        rev_fields.push(coll_fid);
        cur = parent_tid;
        guard += 1;
        if guard > 64 {
            return None;
        }
    }
    rev_fields.reverse();
    Some(rev_fields)
}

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
    /// Contador de recálculos do total geral (instrumentação para testes `[D03]`).
    #[cfg(test)]
    pub grand_total_recompute_count: usize,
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
            let filter_ctx = FilterContext::build(doc, view, &self.eval_cache, None);
            self.visible_roots.reserve(doc.root_records.len());
            for &root_id in &doc.root_records {
                if self.eval_record_and_descendants(doc, view, root_id, &filter_ctx) {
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

            let filter_ctx = FilterContext::build(doc, view, &self.eval_cache, None);
            for root_id in &roots_to_refresh {
                self.clear_subtree_entries(doc, *root_id, &view.aggregations);
                let visible = self.eval_record_and_descendants(doc, view, *root_id, &filter_ctx);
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
                || report.roots_changed
                || !report.affected_roots.is_empty();
            if agg_touched {
                // Atualiza subtotais apenas dos raízes tocados e total geral quando agregação muda.
                let mut touched_roots = HashSet::new();
                for &rid in &inv.touched_records {
                    if let Some(root_id) = doc.root_ancestor(rid) {
                        touched_roots.insert(root_id);
                    }
                }
                for (pid_opt, _) in &inv.touched_collections {
                    if let Some(pid) = pid_opt {
                        if let Some(root_id) = doc.root_ancestor(*pid) {
                            touched_roots.insert(root_id);
                        }
                    }
                }
                for &root_id in &report.affected_roots {
                    touched_roots.insert(root_id);
                }
                for root_id in touched_roots {
                    if self.visible_roots.contains(&root_id) {
                        self.recompute_root_subtotals(doc, view, root_id);
                    }
                }
                self.recompute_grand_totals(doc, view);
            }
        }

        report
    }

    fn clear_subtree_entries(
        &mut self,
        doc: &Document,
        record_id: RecordId,
        agg_fields: &HashMap<FieldId, Vec<AggKind>>,
    ) {
        for agg_fid in agg_fields.keys() {
            self.subtotals.remove(&(record_id, *agg_fid));
        }
        if let Some(rec) = doc.record(record_id) {
            for (fid, children) in &rec.child_lists {
                self.visible_children.remove(&(record_id, *fid));
                for &cid in children {
                    self.clear_subtree_entries(doc, cid, agg_fields);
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
        ctx: &FilterContext<'_>,
    ) -> bool {
        eval_record_and_descendants_raw(
            doc,
            view,
            record_id,
            ctx,
            &self.active_filter_types,
            &self.eval_cache,
            &self.visible_roots,
            &mut self.visible_children,
            Some(&mut self.hidden_counts),
        )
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

        let active_filter_types = compute_types_with_filters_except(doc, view, target_field_id);
        let filter_ctx = FilterContext::build(doc, view, &self.eval_cache, Some(target_field_id));
        let mut visible_children: HashMap<(RecordId, FieldId), Vec<RecordId>> = HashMap::new();
        let mut visible_roots = Vec::with_capacity(doc.root_records.len());

        if active_filter_types.is_empty() && view.hidden_records.is_empty() {
            visible_roots.extend_from_slice(&doc.root_records);
        } else {
            for &root_id in &doc.root_records {
                if eval_record_and_descendants_raw(
                    doc,
                    view,
                    root_id,
                    &filter_ctx,
                    &active_filter_types,
                    &self.eval_cache,
                    &visible_roots,
                    &mut visible_children,
                    None,
                ) {
                    visible_roots.push(root_id);
                }
            }
        }

        let scope = ViewVisibilityRef {
            visible_roots: &visible_roots,
            visible_children: &visible_children,
        };
        let mut counts: HashMap<String, usize> = HashMap::new();
        let mut empty_count = 0usize;
        let path =
            compute_collection_path(doc, doc.schema.root_type, target_type_id).unwrap_or_default();
        for &root_id in &visible_roots {
            collect_field_values_along_path(
                doc,
                &scope,
                &self.eval_cache,
                root_id,
                target_field_id,
                &path,
                &mut counts,
                &mut empty_count,
            );
        }

        let mut items: Vec<(String, usize)> = counts.into_iter().collect();
        items.sort_by_cached_key(|a| a.0.to_lowercase());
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
        for (&fid, kinds) in &view.aggregations {
            if kinds.is_empty() {
                self.subtotals.remove(&(root_id, fid));
                continue;
            }
            let Some((owner_tid, _)) = doc.schema.find_field(fid) else {
                self.subtotals.remove(&(root_id, fid));
                continue;
            };
            if owner_tid == doc.schema.root_type {
                continue;
            }
            let Some(path) = compute_collection_path(doc, doc.schema.root_type, owner_tid) else {
                self.subtotals.remove(&(root_id, fid));
                continue;
            };
            let mut vals = Vec::new();
            self.collect_values_along_path(doc, root_id, fid, &path, &mut vals);
            let res = compute_aggregations(kinds, vals.iter());
            self.subtotals.insert((root_id, fid), res);
        }
    }

    fn recompute_grand_totals(&mut self, doc: &Document, view: &ViewState) {
        #[cfg(test)]
        {
            self.grand_total_recompute_count += 1;
        }
        self.grand_totals.clear();
        for (&fid, kinds) in &view.aggregations {
            if kinds.is_empty() {
                continue;
            }
            let Some((owner_tid, _)) = doc.schema.find_field(fid) else {
                continue;
            };
            let mut vals = Vec::new();
            if let Some(path) = compute_collection_path(doc, doc.schema.root_type, owner_tid) {
                if view.include_filtered_in_totals {
                    for &root_id in &doc.root_records {
                        self.collect_raw_values_along_path(doc, root_id, fid, &path, &mut vals);
                    }
                } else {
                    for &root_id in &self.visible_roots {
                        self.collect_values_along_path(doc, root_id, fid, &path, &mut vals);
                    }
                }
            } else if view.include_filtered_in_totals {
                for rec in doc.iter_records() {
                    if rec.type_id == owner_tid {
                        vals.push(self.eval_cell_as_value(doc, CellAddress::new(rec.id, fid)));
                    }
                }
            }
            let res = compute_aggregations(kinds, vals.iter());
            self.grand_totals.insert(fid, res);
        }
    }

    fn collect_values_along_path(
        &self,
        doc: &Document,
        record_id: RecordId,
        target_field_id: FieldId,
        path: &[FieldId],
        out: &mut Vec<Value>,
    ) {
        if let Some((&coll_fid, rest)) = path.split_first() {
            for &cid in self.children_for(doc, record_id, coll_fid) {
                self.collect_values_along_path(doc, cid, target_field_id, rest, out);
            }
        } else {
            out.push(self.eval_cell_as_value(doc, CellAddress::new(record_id, target_field_id)));
        }
    }

    fn collect_raw_values_along_path(
        &self,
        doc: &Document,
        record_id: RecordId,
        target_field_id: FieldId,
        path: &[FieldId],
        out: &mut Vec<Value>,
    ) {
        if let Some((&coll_fid, rest)) = path.split_first() {
            if let Some(rec) = doc.record(record_id) {
                for &cid in rec.children(coll_fid) {
                    self.collect_raw_values_along_path(doc, cid, target_field_id, rest, out);
                }
            }
        } else {
            out.push(self.eval_cell_as_value(doc, CellAddress::new(record_id, target_field_id)));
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

#[allow(clippy::too_many_arguments)]
fn eval_record_and_descendants_raw(
    doc: &Document,
    view: &ViewState,
    record_id: RecordId,
    ctx: &FilterContext<'_>,
    active_filter_types: &HashSet<TypeId>,
    eval_cache: &EvalCache,
    visible_roots: &[RecordId],
    visible_children: &mut HashMap<(RecordId, FieldId), Vec<RecordId>>,
    mut hidden_counts: Option<&mut HashMap<TypeId, usize>>,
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

    if let Some(filters) = ctx.direct_filters.get(&rec.type_id) {
        let scope = ViewVisibilityRef {
            visible_roots,
            visible_children,
        };
        for (fid, cf) in filters {
            let val = eval_cache
                .eval_cell(doc, &scope, CellAddress::new(record_id, *fid), false)
                .to_core_value();
            if !cf.matches_value(&val) {
                return false;
            }
        }
    }

    for f in td.list_fields() {
        let Some(child_tid) = f.list_item_type() else {
            continue;
        };
        let child_ids = rec.children(f.id);
        let child_needs_eval = active_filter_types.contains(&child_tid)
            || view.sorts.contains_key(&child_tid)
            || !view.hidden_records.is_empty();

        if !child_needs_eval {
            continue;
        }

        let mut visible_list = Vec::with_capacity(child_ids.len());
        let mut hidden = 0usize;
        for &cid in child_ids {
            if eval_record_and_descendants_raw(
                doc,
                view,
                cid,
                ctx,
                active_filter_types,
                eval_cache,
                visible_roots,
                visible_children,
                hidden_counts.as_deref_mut(),
            ) {
                visible_list.push(cid);
            } else {
                hidden += 1;
            }
        }

        if hidden > 0 {
            if let Some(hc) = hidden_counts.as_deref_mut() {
                *hc.entry(child_tid).or_insert(0) += hidden;
            }
        }

        let subtree_has_filter = ctx.subtree_has_filter.contains(&child_tid);
        if subtree_has_filter && (visible_list.is_empty() || child_ids.is_empty()) {
            let show_empty = ctx.subtree_allows_empty_parents.contains(&child_tid);
            if !show_empty {
                return false;
            }
        }

        if let Some(sort) = view.sorts.get(&child_tid).copied() {
            let scope = ViewVisibilityRef {
                visible_roots,
                visible_children,
            };
            sort_record_ids_with(&mut visible_list, sort.direction, |rid| {
                eval_cache.eval_cell(doc, &scope, CellAddress::new(rid, sort.field_id), false)
            });
        }

        visible_children.insert((record_id, f.id), visible_list);
    }

    if let Some(filters) = ctx.vis_filters.get(&rec.type_id) {
        let scope = ViewVisibilityRef {
            visible_roots,
            visible_children,
        };
        for (fid, cf) in filters {
            let val = eval_cache
                .eval_cell(doc, &scope, CellAddress::new(record_id, *fid), false)
                .to_core_value();
            if !cf.matches_value(&val) {
                return false;
            }
        }
    }

    true
}

#[allow(clippy::too_many_arguments)]
fn collect_field_values_along_path(
    doc: &Document,
    scope: &ViewVisibilityRef<'_>,
    eval_cache: &EvalCache,
    record_id: RecordId,
    target_field_id: FieldId,
    path: &[FieldId],
    counts: &mut HashMap<String, usize>,
    empty_count: &mut usize,
) {
    if let Some((&coll_fid, rest)) = path.split_first() {
        for &cid in scope.visible_children(doc, record_id, coll_fid) {
            collect_field_values_along_path(
                doc,
                scope,
                eval_cache,
                cid,
                target_field_id,
                rest,
                counts,
                empty_count,
            );
        }
    } else {
        let val = eval_cache
            .eval_cell(
                doc,
                scope,
                CellAddress::new(record_id, target_field_id),
                false,
            )
            .to_core_value();
        if val.is_null() {
            *empty_count += 1;
        } else {
            *counts.entry(distinct_key(&val)).or_insert(0) += 1;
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

    #[test]
    fn subtotal_keys_cleared_when_root_filtered_out_and_unrelated_edits_skip_grand_totals_d03() {
        use nestor_core::{DataOp, Operation, UndoHistory};

        let (mut doc, ids) = build_demo_document();
        let mut history = UndoHistory::default();
        let mut view = ViewState::new();
        view.aggregations.insert(ids.item_qtde, vec![AggKind::Sum]);
        view.aggregations.insert(ids.lote_val, vec![AggKind::Sum]);
        view.filters.insert(
            ids.item_qtde,
            ColumnFilter {
                condition: Some(FilterCondition {
                    op: FilterOp::Ge,
                    operand: "2".into(),
                }),
                show_empty_parents: false,
                ..Default::default()
            },
        );
        let mut cache = ViewCache::build(&doc, &view);
        let r0 = doc.root_records[0];
        assert!(cache.subtotals.contains_key(&(r0, ids.item_qtde)));
        let base_recomputes = cache.grand_total_recompute_count;

        // 1. Edição em campo não agregado/não filtrado não deve recalcular grand_totals
        let inv_unrelated = history
            .apply(
                &mut doc,
                Operation::Data(DataOp::SetCellValue {
                    address: CellAddress::new(r0, ids.ped_cliente),
                    value: Value::Text("Cliente Atualizado".into()),
                }),
                "Edit unrelated",
            )
            .unwrap();
        let rep1 = cache.apply_invalidation(&doc, &view, &inv_unrelated);
        assert!(rep1.affected_roots.is_empty());
        assert_eq!(
            cache.grand_total_recompute_count, base_recomputes,
            "edição em campo não agregado/não filtrado não deve recalcular total geral"
        );

        // 2. Zerar item_qtde de todos os itens de r0 faz r0 sair do filtro e deve limpar subtotals de r0
        let r0_items = doc.record(r0).unwrap().children(ids.ped_itens).to_vec();
        for item_id in r0_items {
            let inv = history
                .apply(
                    &mut doc,
                    Operation::Data(DataOp::SetCellValue {
                        address: CellAddress::new(item_id, ids.item_qtde),
                        value: Value::Number(Decimal::from_i64(0)),
                    }),
                    "Zero qtde",
                )
                .unwrap();
            cache.apply_invalidation(&doc, &view, &inv);
        }
        assert!(
            !cache.visible_roots.contains(&r0),
            "r0 deve sair da visão quando todos os itens falham o filtro"
        );
        assert!(
            !cache.subtotals.contains_key(&(r0, ids.item_qtde)),
            "chave de subtotal (r0, item_qtde) deve ser removida quando r0 sai da visão"
        );
        assert!(
            !cache.subtotals.contains_key(&(r0, ids.lote_val)),
            "chave de subtotal (r0, lote_val) de nível 3 também deve ser removida"
        );
    }

    #[test]
    fn distinct_and_sort_schwartzian_preserve_order_d06() {
        let (mut doc, ids) = build_demo_document();
        let mut view = ViewState::new();
        let r0 = doc.root_records[0];
        let r1 = doc.root_records[1];
        let r2 = doc.root_records[2];
        let r3 = doc.root_records[3];
        doc.record_mut(r0)
            .unwrap()
            .set_scalar(ids.ped_cliente, Value::Text("zeta".into()));
        doc.record_mut(r1)
            .unwrap()
            .set_scalar(ids.ped_cliente, Value::Text("Alfa".into()));
        doc.record_mut(r2)
            .unwrap()
            .set_scalar(ids.ped_cliente, Value::Text("beta".into()));
        doc.record_mut(r3)
            .unwrap()
            .set_scalar(ids.ped_cliente, Value::Null);

        view.sorts.insert(
            ids.root_type,
            BlockSort {
                field_id: ids.ped_cliente,
                direction: SortDirection::Asc,
            },
        );
        let cache = ViewCache::build(&doc, &view);
        assert_eq!(cache.visible_roots, vec![r1, r2, r0, r3]);

        let (distinct, empty) = cache.distinct_values_for_column(&doc, &view, ids.ped_cliente);
        assert_eq!(empty, 1);
        assert_eq!(
            distinct,
            vec![
                ("Alfa".to_string(), 1),
                ("beta".to_string(), 1),
                ("zeta".to_string(), 1),
            ]
        );
    }
}
