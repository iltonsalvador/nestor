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

use crate::aggregate::{AdditiveAggAccum, AggKind, AggResult, AggStream};
use crate::charts::GanttScaleCache;
use crate::conditional::ConditionalCache;
use crate::filter::{distinct_key, CompiledColumnFilter};
use crate::sort::{cmp_records_direct, sort_record_ids_direct, sort_record_ids_with};
use crate::{ViewHashMap, ViewHashSet, ViewState};
use nestor_core::{
    CellAddress, ChangeInvalidation, Document, FieldId, NaiveDate, RecordId, TypeId, Value,
};
use nestor_formulas::{EvalCache, EvalValue, FormulaError, VisibilityScope};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::RwLock;

#[derive(Clone, Debug)]
enum RootHiddenCounts {
    Empty,
    One(TypeId, usize),
    Many(Box<[(TypeId, usize)]>),
}

impl RootHiddenCounts {
    fn from_slice(src: &[(TypeId, usize)]) -> Self {
        match src {
            [] => Self::Empty,
            &[(tid, cnt)] => Self::One(tid, cnt),
            many => Self::Many(many.into()),
        }
    }

    fn subtract_from(&self, dst: &mut HashMap<TypeId, usize>) {
        let mut sub_pair = |tid: TypeId, cnt: usize| {
            if let Some(entry) = dst.get_mut(&tid) {
                *entry = entry.saturating_sub(cnt);
                if *entry == 0 {
                    dst.remove(&tid);
                }
            }
        };
        match self {
            Self::Empty => {}
            &Self::One(tid, cnt) => sub_pair(tid, cnt),
            Self::Many(pairs) => {
                for &(tid, cnt) in pairs {
                    sub_pair(tid, cnt);
                }
            }
        }
    }
}

/// Contexto pré-compilado uma única vez por reconstrução/atualização do `ViewCache` (`[D03]`),
/// evitando clonar `DependencyGraph`, recalcular `subtree_types` e recompilar filtros por registro.
struct FilterContext<'a> {
    no_overrides: bool,
    direct_filters: ViewHashMap<TypeId, Vec<(FieldId, CompiledColumnFilter<'a>, bool)>>,
    vis_filters: ViewHashMap<TypeId, Vec<(FieldId, CompiledColumnFilter<'a>)>>,
    /// Campos `List` ativos por tipo: `(field_id, child_tid, subtree_has_filter, show_empty_parents)`.
    active_list_fields: ViewHashMap<TypeId, Vec<(FieldId, TypeId, bool, bool)>>,
}

impl<'a> FilterContext<'a> {
    fn build(
        doc: &Document,
        view: &'a ViewState,
        eval_cache: &EvalCache,
        active_filter_types: &HashSet<TypeId>,
        skip_field: Option<FieldId>,
    ) -> Self {
        let default_year = NaiveDate::current_system_year();
        let dag = eval_cache.dag();
        let vis_cols: HashSet<FieldId> = dag.visible_scope_columns().into_iter().collect();
        let no_overrides = doc.cell_overrides.is_empty();

        let mut direct_filters: ViewHashMap<
            TypeId,
            Vec<(FieldId, CompiledColumnFilter<'a>, bool)>,
        > = ViewHashMap::default();
        let mut vis_filters: ViewHashMap<TypeId, Vec<(FieldId, CompiledColumnFilter<'a>)>> =
            ViewHashMap::default();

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
                let is_calc = eval_cache.is_calculated_field(*fid);
                direct_filters
                    .entry(tid)
                    .or_default()
                    .push((*fid, compiled, is_calc));
            }
        }

        let mut subtree_has_filter = HashSet::new();
        let mut subtree_allows_empty_parents = HashSet::new();
        for &tid in doc.schema.types.keys() {
            let mut any_filter = false;
            let mut allows_empty = true;
            for sub_tid in doc.schema.subtree_types(tid) {
                if let Some(list) = direct_filters.get(&sub_tid) {
                    for (_, cf, _) in list {
                        any_filter = true;
                        if !cf.show_empty_parents {
                            allows_empty = false;
                        }
                    }
                }
                if let Some(list) = vis_filters.get(&sub_tid) {
                    for (_, cf) in list {
                        any_filter = true;
                        if !cf.show_empty_parents {
                            allows_empty = false;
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

        let mut active_list_fields: ViewHashMap<TypeId, Vec<(FieldId, TypeId, bool, bool)>> =
            ViewHashMap::with_capacity_and_hasher(doc.schema.types.len(), Default::default());
        let has_manual_hidden = !view.hidden_records.is_empty();
        for (&tid, td) in &doc.schema.types {
            let mut entries = Vec::new();
            for f in td.list_fields() {
                let Some(child_tid) = f.list_item_type() else {
                    continue;
                };
                if active_filter_types.contains(&child_tid)
                    || view.sorts.contains_key(&child_tid)
                    || has_manual_hidden
                {
                    entries.push((
                        f.id,
                        child_tid,
                        subtree_has_filter.contains(&child_tid),
                        subtree_allows_empty_parents.contains(&child_tid),
                    ));
                }
            }
            if !entries.is_empty() {
                active_list_fields.insert(tid, entries);
            }
        }

        Self {
            no_overrides,
            direct_filters,
            vis_filters,
            active_list_fields,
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
    pub roots_reordered_only: bool,
    pub affected_roots: Vec<RecordId>,
    pub membership_changed_roots: Vec<RecordId>,
}

/// Mapa em cache dos valores distintos e contagens de vazios por coluna.
type DistinctValuesMap = HashMap<FieldId, (Vec<(String, usize)>, usize)>;

/// Cache derivado de exibição em memória (não persistido no `.eda`).
///
/// Recalculado de forma completa em mudanças de schema/filtro/ordenação e de forma
/// incremental quando apenas células ou coleções pontuais são editadas.
#[derive(Debug, Default)]
pub struct ViewCache {
    pub visible_roots: Vec<RecordId>,
    /// Conjunto O(1) sincronizado com `visible_roots`.
    visible_root_set: ViewHashSet<RecordId>,
    /// Apenas coleções filtradas ou ordenadas (quando diferem da ordem física) recebem entradas dedicadas (economia de RAM em 100k).
    visible_children: ViewHashMap<(RecordId, FieldId), Vec<RecordId>>,
    /// Campos `List` que efetivamente receberam ao menos uma entrada personalizada em `visible_children`.
    overridden_list_fields: ViewHashSet<FieldId>,
    pub hidden_counts: HashMap<TypeId, usize>,
    /// Contagem de ocultos por subárvore raiz para manter `hidden_counts` exato em atualizações incrementais.
    root_hidden_counts: ViewHashMap<RecordId, RootHiddenCounts>,
    pub subtotals: ViewHashMap<(RecordId, FieldId), Vec<AggResult>>,
    pub grand_totals: HashMap<FieldId, Vec<AggResult>>,
    /// Acumuladores aditivos por raiz para atualização incremental O(1) do total geral (`[C03]`).
    root_agg_accums: ViewHashMap<(RecordId, FieldId), AdditiveAggAccum>,
    /// Acumuladores aditivos globais sincronizados com `root_agg_accums`.
    grand_agg_accums: HashMap<FieldId, AdditiveAggAccum>,
    /// Cache de valores distintos por coluna para popover de filtro, invalidado a cada edição.
    distinct_cache: RwLock<DistinctValuesMap>,
    /// Tipos cuja subárvore possui algum filtro ou ordenação ativa.
    active_filter_types: HashSet<TypeId>,
    /// Cache incremental de avaliação de fórmulas e índice hash O(1).
    pub eval_cache: EvalCache,
    /// Cache incremental de estatísticas e ASTs de formatação condicional (`0.4.0`).
    pub(crate) conditional_cache: RwLock<ConditionalCache>,
    /// Cache de escalas horizontais de gráficos Gantt por `(ChartId, Option<parent_id>)`.
    pub(crate) gantt_cache: RwLock<GanttScaleCache>,
    /// Contador de recálculos do total geral (instrumentação para testes `[D03]`).
    #[cfg(test)]
    pub grand_total_recompute_count: usize,
}

impl Clone for ViewCache {
    fn clone(&self) -> Self {
        let distinct = self
            .distinct_cache
            .read()
            .map(|g| g.clone())
            .unwrap_or_default();
        let conditional = self
            .conditional_cache
            .read()
            .map(|g| g.clone())
            .unwrap_or_default();
        let gantt = self
            .gantt_cache
            .read()
            .map(|g| g.clone())
            .unwrap_or_default();
        Self {
            visible_roots: self.visible_roots.clone(),
            visible_root_set: self.visible_root_set.clone(),
            visible_children: self.visible_children.clone(),
            overridden_list_fields: self.overridden_list_fields.clone(),
            hidden_counts: self.hidden_counts.clone(),
            root_hidden_counts: self.root_hidden_counts.clone(),
            subtotals: self.subtotals.clone(),
            grand_totals: self.grand_totals.clone(),
            root_agg_accums: self.root_agg_accums.clone(),
            grand_agg_accums: self.grand_agg_accums.clone(),
            distinct_cache: RwLock::new(distinct),
            active_filter_types: self.active_filter_types.clone(),
            eval_cache: self.eval_cache.clone(),
            conditional_cache: RwLock::new(conditional),
            gantt_cache: RwLock::new(gantt),
            #[cfg(test)]
            grand_total_recompute_count: self.grand_total_recompute_count,
        }
    }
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
    visible_children: &'a ViewHashMap<(RecordId, FieldId), Vec<RecordId>>,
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
        let never_cancel = AtomicBool::new(false);
        let _ = self.rebuild_with_cancel(doc, view, &never_cancel);
    }

    /// Reconstrução completa com ponto de cancelamento cooperativo para threads de fundo (`[C05]`).
    pub fn rebuild_with_cancel(
        &mut self,
        doc: &Document,
        view: &ViewState,
        cancel: &AtomicBool,
    ) -> bool {
        self.visible_roots.clear();
        self.visible_root_set.clear();
        self.visible_children.clear();
        self.overridden_list_fields.clear();
        self.hidden_counts.clear();
        self.root_hidden_counts.clear();
        self.subtotals.clear();
        self.grand_totals.clear();
        self.root_agg_accums.clear();
        self.grand_agg_accums.clear();
        self.clear_distinct_cache();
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
            self.visible_root_set = self.visible_roots.iter().copied().collect();
        } else {
            let filter_ctx =
                FilterContext::build(doc, view, &self.eval_cache, &self.active_filter_types, None);
            if !filter_ctx.active_list_fields.is_empty() {
                self.visible_children
                    .reserve(doc.root_records.len().min(4096));
            }
            let mut local_hidden_buf: Vec<(TypeId, usize)> = Vec::with_capacity(4);
            let mut scratch_children: Vec<RecordId> = Vec::with_capacity(16);
            self.visible_roots.reserve(doc.root_records.len());
            self.visible_root_set.reserve(doc.root_records.len());
            for (idx, &root_id) in doc.root_records.iter().enumerate() {
                if (idx & 2047) == 0 && cancel.load(Ordering::Relaxed) {
                    return false;
                }
                if self.eval_root_with_hidden_tracking(
                    doc,
                    view,
                    root_id,
                    &filter_ctx,
                    &mut local_hidden_buf,
                    &mut scratch_children,
                ) {
                    self.visible_roots.push(root_id);
                    self.visible_root_set.insert(root_id);
                }
            }
            if cancel.load(Ordering::Relaxed) {
                return false;
            }
            if let Some(sort) = root_sort {
                if !self.eval_cache.is_calculated_field(sort.field_id)
                    && doc.cell_overrides.is_empty()
                {
                    sort_record_ids_direct(doc, &mut self.visible_roots, sort);
                } else {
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
        }

        view.aggregations.is_empty()
            || self.recompute_all_aggregations_with_cancel(doc, view, cancel)
    }

    fn clear_distinct_cache(&self) {
        if let Ok(mut guard) = self.distinct_cache.write() {
            guard.clear();
        }
        if let Ok(mut guard) = self.conditional_cache.write() {
            guard.clear_all();
        }
        if let Ok(mut guard) = self.gantt_cache.write() {
            guard.clear();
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
        if inv.full_rebuild
            || inv.schema_changed
            || inv.touched_collections.len() > 256
            || inv.inserted_records.len() > 256
            || inv.removed_records.len() > 256
        {
            self.rebuild(doc, view);
            return ViewChangeReport {
                roots_changed: true,
                roots_reordered_only: false,
                affected_roots: Vec::new(),
                membership_changed_roots: Vec::new(),
            };
        }

        if let Ok(mut guard) = self.distinct_cache.write() {
            guard.clear();
        }
        let mut report = ViewChangeReport::default();

        let calc_affected = self.eval_cache.invalidate_on_change(doc, inv);
        let mut all_touched_fields = inv.touched_fields.clone();
        for fid in calc_affected {
            if !all_touched_fields.contains(&fid) {
                all_touched_fields.push(fid);
            }
        }
        if let Ok(mut guard) = self.conditional_cache.write() {
            if !inv.inserted_records.is_empty()
                || !inv.removed_records.is_empty()
                || !inv.touched_collections.is_empty()
            {
                guard.clear_stats();
            } else {
                guard.invalidate_fields(&all_touched_fields);
            }
        }
        if !doc.schema.charts.is_empty() {
            if let Ok(mut guard) = self.gantt_cache.write() {
                guard.clear();
            }
        }

        // Se nenhum filtro, ordenação ou agregação depende dos campos/coleções tocados,
        // e todas as coleções tocadas não têm filtro/ordenação ativa, não há trabalho extra.
        let needs_filter_or_sort = all_touched_fields.iter().any(|fid| {
            view.filters.get(fid).is_some_and(|f| !f.is_noop())
                || view.sorts.values().any(|s| s.field_id == *fid)
        }) || !inv.touched_collections.is_empty()
            || !inv.inserted_records.is_empty()
            || !inv.removed_records.is_empty()
            || inv.touched_root_index.is_some();

        let mut visibility_changed_roots: Vec<RecordId> = Vec::new();
        let mut removed_roots: Vec<RecordId> = Vec::new();
        if !inv.removed_records.is_empty() {
            for &(rem_tid, rem_id) in &inv.removed_records {
                for &agg_fid in view.aggregations.keys() {
                    self.subtotals.remove(&(rem_id, agg_fid));
                }
                if !self.visible_children.is_empty() {
                    if let Some(td) = doc.schema.type_def(rem_tid) {
                        for lf in td.list_fields() {
                            self.visible_children.remove(&(rem_id, lf.id));
                        }
                    }
                }
                if rem_tid == doc.schema.root_type {
                    if let Some(prev) = self.root_hidden_counts.remove(&rem_id) {
                        prev.subtract_from(&mut self.hidden_counts);
                    }
                    if self.visible_root_set.remove(&rem_id) {
                        self.visible_roots.retain(|id| *id != rem_id);
                        report.roots_changed = true;
                        visibility_changed_roots.push(rem_id);
                    }
                    removed_roots.push(rem_id);
                }
            }
        }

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

            if roots_to_refresh.is_empty() && inv.removed_records.is_empty() {
                self.rebuild(doc, view);
                return ViewChangeReport {
                    roots_changed: true,
                    roots_reordered_only: false,
                    affected_roots: Vec::new(),
                    membership_changed_roots: Vec::new(),
                };
            }

            let root_sort = view.sorts.get(&doc.schema.root_type).copied();
            let can_incremental_root_pos = roots_to_refresh.len() <= 8
                && doc.cell_overrides.is_empty()
                && root_sort.is_none_or(|s| !self.eval_cache.is_calculated_field(s.field_id));

            if !roots_to_refresh.is_empty() {
                let filter_ctx = FilterContext::build(
                    doc,
                    view,
                    &self.eval_cache,
                    &self.active_filter_types,
                    None,
                );
                let mut local_hidden_buf: Vec<(TypeId, usize)> = Vec::with_capacity(4);
                let mut scratch_children: Vec<RecordId> = Vec::with_capacity(16);
                for &root_id in &roots_to_refresh {
                    self.clear_subtree_entries(doc, root_id, &view.aggregations);
                    let visible = self.eval_root_with_hidden_tracking(
                        doc,
                        view,
                        root_id,
                        &filter_ctx,
                        &mut local_hidden_buf,
                        &mut scratch_children,
                    );
                    let currently_in_roots = self.visible_root_set.contains(&root_id);
                    if visible && !currently_in_roots {
                        if can_incremental_root_pos {
                            let insert_idx = if let Some(sort) = root_sort {
                                self.visible_roots.partition_point(|&other| {
                                    cmp_records_direct(doc, other, root_id, sort).is_lt()
                                })
                            } else {
                                let target_pos = doc
                                    .record_position_in_parent(root_id)
                                    .map(|(_, i)| i)
                                    .unwrap_or(usize::MAX);
                                self.visible_roots.partition_point(|&other| {
                                    doc.record_position_in_parent(other)
                                        .map(|(_, i)| i)
                                        .unwrap_or(usize::MAX)
                                        < target_pos
                                })
                            };
                            self.visible_roots.insert(insert_idx, root_id);
                            self.visible_root_set.insert(root_id);
                            report.roots_changed = true;
                            visibility_changed_roots.push(root_id);
                        } else {
                            // Recoloca em ordem canônica quando volta a ficar visível com fórmula calculada no sort.
                            self.rebuild(doc, view);
                            return ViewChangeReport {
                                roots_changed: true,
                                roots_reordered_only: false,
                                affected_roots: Vec::new(),
                                membership_changed_roots: Vec::new(),
                            };
                        }
                    } else if !visible && currently_in_roots {
                        self.visible_roots.retain(|id| *id != root_id);
                        self.visible_root_set.remove(&root_id);
                        report.roots_changed = true;
                        visibility_changed_roots.push(root_id);
                    } else if visible {
                        report.affected_roots.push(root_id);
                    }
                }
            }
            let vis_cols = {
                let dag = self.eval_cache.dag();
                dag.visible_scope_columns()
            };
            if !vis_cols.is_empty()
                && (report.roots_changed
                    || report.roots_reordered_only
                    || !report.affected_roots.is_empty()
                    || !inv.touched_collections.is_empty())
            {
                self.eval_cache.invalidate_visible_dependents();
                let dag = self.eval_cache.dag();
                for &vfid in &vis_cols {
                    if !all_touched_fields.contains(&vfid) {
                        all_touched_fields.push(vfid);
                    }
                }
                for dep in dag.transitive_dependents(&vis_cols) {
                    if !all_touched_fields.contains(&dep) {
                        all_touched_fields.push(dep);
                    }
                }
            }
            if let Some(sort) = root_sort {
                if all_touched_fields.contains(&sort.field_id) || report.roots_changed {
                    let is_direct_sort = !self.eval_cache.is_calculated_field(sort.field_id)
                        && doc.cell_overrides.is_empty();
                    if is_direct_sort && roots_to_refresh.len() <= 8 {
                        if all_touched_fields.contains(&sort.field_id) {
                            for &rid in &roots_to_refresh {
                                if !self.visible_root_set.contains(&rid) {
                                    continue;
                                }
                                if let Some(old_pos) =
                                    self.visible_roots.iter().position(|&id| id == rid)
                                {
                                    let out_of_left = old_pos > 0
                                        && cmp_records_direct(
                                            doc,
                                            self.visible_roots[old_pos - 1],
                                            rid,
                                            sort,
                                        )
                                        .is_gt();
                                    let out_of_right = old_pos + 1 < self.visible_roots.len()
                                        && cmp_records_direct(
                                            doc,
                                            rid,
                                            self.visible_roots[old_pos + 1],
                                            sort,
                                        )
                                        .is_gt();
                                    if out_of_left || out_of_right {
                                        self.visible_roots.remove(old_pos);
                                        let new_pos =
                                            self.visible_roots.partition_point(|&other| {
                                                cmp_records_direct(doc, other, rid, sort).is_lt()
                                            });
                                        self.visible_roots.insert(new_pos, rid);
                                        if !report.roots_changed && new_pos != old_pos {
                                            report.roots_reordered_only = true;
                                        }
                                    }
                                }
                            }
                        }
                    } else {
                        let mut tmp: Vec<RecordId> = doc
                            .root_records
                            .iter()
                            .copied()
                            .filter(|rid| self.visible_root_set.contains(rid))
                            .collect();
                        if is_direct_sort {
                            sort_record_ids_direct(doc, &mut tmp, sort);
                        } else {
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
                            if !report.roots_changed {
                                report.roots_reordered_only = true;
                            }
                        }
                    }
                }
            }
        }

        if report.roots_changed && visibility_changed_roots.len() <= 64 {
            report.membership_changed_roots = visibility_changed_roots.clone();
        }

        if !view.aggregations.is_empty() {
            let agg_touched = all_touched_fields
                .iter()
                .any(|fid| view.aggregations.get(fid).is_some_and(|v| !v.is_empty()))
                || !inv.touched_collections.is_empty()
                || !removed_roots.is_empty()
                || report.roots_changed
                || !report.affected_roots.is_empty();
            if agg_touched {
                // Atualiza subtotais apenas dos raízes tocados e total geral em O(1) quando aditivo.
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
                for &root_id in &visibility_changed_roots {
                    touched_roots.insert(root_id);
                }
                for &root_id in &removed_roots {
                    touched_roots.insert(root_id);
                }

                let can_incremental_grand = !view.include_filtered_in_totals
                    && inv.touched_collections.iter().all(|(p, _)| p.is_some())
                    && !view.aggregations.is_empty()
                    && view.aggregations.iter().all(|(fid, kinds)| {
                        kinds.is_empty()
                            || (AdditiveAggAccum::is_additive_kinds(kinds)
                                && doc
                                    .schema
                                    .find_field(*fid)
                                    .is_some_and(|(tid, _)| tid != doc.schema.root_type)
                                && self
                                    .grand_agg_accums
                                    .get(fid)
                                    .is_some_and(|a| !a.overflowed))
                    });

                if can_incremental_grand {
                    let no_overrides = doc.cell_overrides.is_empty();
                    for &fid in view.aggregations.keys() {
                        let kinds = &view.aggregations[&fid];
                        if kinds.is_empty() {
                            continue;
                        }
                        let Some((owner_tid, _)) = doc.schema.find_field(fid) else {
                            continue;
                        };
                        let Some(path) =
                            compute_collection_path(doc, doc.schema.root_type, owner_tid)
                        else {
                            continue;
                        };
                        let direct = no_overrides && !self.eval_cache.is_calculated_field(fid);
                        let mut grand_acc =
                            self.grand_agg_accums.get(&fid).copied().unwrap_or_default();
                        for &root_id in &touched_roots {
                            if let Some(old_acc) = self.root_agg_accums.remove(&(root_id, fid)) {
                                grand_acc.sub_assign(old_acc);
                            }
                            if self.visible_root_set.contains(&root_id) {
                                let mut stream = AggStream::new(kinds);
                                self.stream_values_along_path(
                                    doc,
                                    root_id,
                                    fid,
                                    &path,
                                    direct,
                                    &mut stream,
                                );
                                self.subtotals.insert((root_id, fid), stream.finish(kinds));
                                let new_acc = stream.additive_accum();
                                grand_acc.add_assign(new_acc);
                                self.root_agg_accums.insert((root_id, fid), new_acc);
                            }
                        }
                        self.grand_agg_accums.insert(fid, grand_acc);
                        self.grand_totals.insert(fid, grand_acc.to_results(kinds));
                    }
                    if self.grand_agg_accums.values().any(|a| a.overflowed) {
                        self.recompute_grand_totals(doc, view);
                    }
                } else {
                    for root_id in touched_roots {
                        if self.visible_root_set.contains(&root_id) {
                            self.recompute_root_subtotals(doc, view, root_id);
                        }
                    }
                    self.recompute_grand_totals(doc, view);
                }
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

    /// Avalia recursivamente uma subárvore raiz mantendo a contribuição exata em `hidden_counts`.
    fn eval_root_with_hidden_tracking(
        &mut self,
        doc: &Document,
        view: &ViewState,
        root_id: RecordId,
        ctx: &FilterContext<'_>,
        local_hidden_buf: &mut Vec<(TypeId, usize)>,
        scratch_children: &mut Vec<RecordId>,
    ) -> bool {
        if let Some(prev) = self.root_hidden_counts.remove(&root_id) {
            prev.subtract_from(&mut self.hidden_counts);
        }
        local_hidden_buf.clear();
        scratch_children.clear();
        let visible = eval_record_and_descendants_raw(
            doc,
            view,
            root_id,
            ctx,
            &self.eval_cache,
            &self.visible_roots,
            &mut self.visible_children,
            &mut self.overridden_list_fields,
            Some(local_hidden_buf),
            scratch_children,
        );
        if !visible {
            add_hidden_type_count(local_hidden_buf, doc.schema.root_type, 1);
        }
        if !local_hidden_buf.is_empty() {
            for &(tid, cnt) in local_hidden_buf.iter() {
                *self.hidden_counts.entry(tid).or_insert(0) += cnt;
            }
            self.root_hidden_counts
                .insert(root_id, RootHiddenCounts::from_slice(local_hidden_buf));
        }
        visible
    }

    /// Indica se há coleções filhas com lista visível personalizada (filtro ou ordenação ativa).
    #[must_use]
    pub fn has_visible_children_overrides(&self) -> bool {
        !self.visible_children.is_empty()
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
        if let Ok(guard) = self.distinct_cache.read() {
            if let Some(cached) = guard.get(&target_field_id) {
                return cached.clone();
            }
        }
        let Some((target_type_id, _)) = doc.schema.find_field(target_field_id) else {
            return (Vec::new(), 0);
        };

        let target_has_no_filter = view
            .filters
            .get(&target_field_id)
            .is_none_or(|f| f.is_noop());
        let direct =
            doc.cell_overrides.is_empty() && !self.eval_cache.is_calculated_field(target_field_id);
        let path =
            compute_collection_path(doc, doc.schema.root_type, target_type_id).unwrap_or_default();

        let mut counts: HashMap<String, usize> = HashMap::new();
        let mut empty_count = 0usize;

        if target_has_no_filter {
            let scope = ViewVisibilityRef {
                visible_roots: &self.visible_roots,
                visible_children: &self.visible_children,
            };
            for &root_id in &self.visible_roots {
                collect_field_values_along_path(
                    doc,
                    &scope,
                    &self.eval_cache,
                    root_id,
                    target_field_id,
                    &path,
                    direct,
                    &mut counts,
                    &mut empty_count,
                );
            }
        } else {
            let active_filter_types = compute_types_with_filters_except(doc, view, target_field_id);
            let filter_ctx = FilterContext::build(
                doc,
                view,
                &self.eval_cache,
                &active_filter_types,
                Some(target_field_id),
            );
            let mut visible_children: ViewHashMap<(RecordId, FieldId), Vec<RecordId>> =
                ViewHashMap::default();
            let mut overridden_tmp: ViewHashSet<FieldId> = ViewHashSet::default();
            let mut scratch_tmp: Vec<RecordId> = Vec::with_capacity(16);
            let mut visible_roots = Vec::with_capacity(doc.root_records.len());

            if active_filter_types.is_empty() && view.hidden_records.is_empty() {
                visible_roots.extend_from_slice(&doc.root_records);
            } else {
                for &root_id in &doc.root_records {
                    scratch_tmp.clear();
                    if eval_record_and_descendants_raw(
                        doc,
                        view,
                        root_id,
                        &filter_ctx,
                        &self.eval_cache,
                        &visible_roots,
                        &mut visible_children,
                        &mut overridden_tmp,
                        None,
                        &mut scratch_tmp,
                    ) {
                        visible_roots.push(root_id);
                    }
                }
            }

            let scope = ViewVisibilityRef {
                visible_roots: &visible_roots,
                visible_children: &visible_children,
            };
            for &root_id in &visible_roots {
                collect_field_values_along_path(
                    doc,
                    &scope,
                    &self.eval_cache,
                    root_id,
                    target_field_id,
                    &path,
                    direct,
                    &mut counts,
                    &mut empty_count,
                );
            }
        }

        let mut items: Vec<(String, usize)> = counts.into_iter().collect();
        items.sort_by_cached_key(|a| a.0.to_lowercase());
        let res = (items, empty_count);
        if let Ok(mut guard) = self.distinct_cache.write() {
            guard.insert(target_field_id, res.clone());
        }
        res
    }

    fn recompute_all_aggregations_with_cancel(
        &mut self,
        doc: &Document,
        view: &ViewState,
        cancel: &AtomicBool,
    ) -> bool {
        self.subtotals.clear();
        self.grand_totals.clear();
        self.root_agg_accums.clear();
        self.grand_agg_accums.clear();
        let no_overrides = doc.cell_overrides.is_empty();

        struct AggFieldPlan<'a> {
            fid: FieldId,
            kinds: &'a [AggKind],
            need_sum_or_avg: bool,
            need_min: bool,
            need_max: bool,
            need_distinct: bool,
            is_root_owner: bool,
            is_additive_non_root: bool,
            can_use_raw_children: bool,
            path: Vec<FieldId>,
            direct: bool,
            grand_stream: AggStream,
        }

        let mut plans: Vec<AggFieldPlan<'_>> = Vec::with_capacity(view.aggregations.len());
        let mut any_non_root = false;
        let mut additive_plans_count = 0usize;
        let collect_grand_inline = !view.include_filtered_in_totals;
        for (&fid, kinds) in &view.aggregations {
            if kinds.is_empty() {
                continue;
            }
            let Some((owner_tid, _)) = doc.schema.find_field(fid) else {
                continue;
            };
            let is_root_owner = owner_tid == doc.schema.root_type;
            let path = compute_collection_path(doc, doc.schema.root_type, owner_tid);
            if !is_root_owner {
                any_non_root = true;
            }
            let Some(path) = path else {
                continue;
            };
            let direct = no_overrides && !self.eval_cache.is_calculated_field(fid);
            let is_additive_non_root = collect_grand_inline
                && !is_root_owner
                && AdditiveAggAccum::is_additive_kinds(kinds);
            if is_additive_non_root {
                additive_plans_count += 1;
            }
            let mut need_sum_or_avg = false;
            let mut need_min = false;
            let mut need_max = false;
            let mut need_distinct = false;
            for &k in kinds {
                match k {
                    AggKind::Count => {}
                    AggKind::Sum | AggKind::Avg => need_sum_or_avg = true,
                    AggKind::Min => need_min = true,
                    AggKind::Max => need_max = true,
                    AggKind::Distinct => need_distinct = true,
                }
            }
            let can_use_raw_children =
                path.len() == 1 && !self.overridden_list_fields.contains(&path[0]);
            plans.push(AggFieldPlan {
                fid,
                kinds: kinds.as_slice(),
                need_sum_or_avg,
                need_min,
                need_max,
                need_distinct,
                is_root_owner,
                is_additive_non_root,
                can_use_raw_children,
                path,
                direct,
                grand_stream: AggStream::from_flags(
                    need_sum_or_avg,
                    need_min,
                    need_max,
                    need_distinct,
                ),
            });
        }

        if collect_grand_inline || any_non_root {
            if any_non_root {
                self.subtotals
                    .reserve(self.visible_roots.len().saturating_mul(plans.len()));
            }
            if additive_plans_count > 0 {
                self.root_agg_accums.reserve(
                    self.visible_roots
                        .len()
                        .saturating_mul(additive_plans_count),
                );
            }
            for (idx, &root_id) in self.visible_roots.iter().enumerate() {
                if (idx & 2047) == 0 && cancel.load(Ordering::Relaxed) {
                    return false;
                }
                let root_rec_opt = doc.record(root_id);
                for plan in &mut plans {
                    if plan.is_root_owner {
                        if collect_grand_inline {
                            if plan.direct {
                                if let Some(rec) = root_rec_opt {
                                    push_direct_value_to_stream(
                                        rec.get_scalar(plan.fid),
                                        &mut plan.grand_stream,
                                    );
                                }
                            } else {
                                let val = self
                                    .eval_cache
                                    .eval_cell(
                                        doc,
                                        self,
                                        CellAddress::new(root_id, plan.fid),
                                        false,
                                    )
                                    .to_core_value();
                                plan.grand_stream.push(&val);
                            }
                        }
                    } else {
                        let mut root_stream = AggStream::from_flags(
                            plan.need_sum_or_avg,
                            plan.need_min,
                            plan.need_max,
                            plan.need_distinct,
                        );
                        if plan.path.len() == 1 {
                            let coll_fid = plan.path[0];
                            let children: &[RecordId] = if plan.can_use_raw_children {
                                root_rec_opt.map(|r| r.children(coll_fid)).unwrap_or(&[])
                            } else if let Some(custom) =
                                self.visible_children.get(&(root_id, coll_fid))
                            {
                                custom.as_slice()
                            } else {
                                root_rec_opt.map(|r| r.children(coll_fid)).unwrap_or(&[])
                            };
                            if plan.direct {
                                for &cid in children {
                                    if let Some(crec) = doc.record(cid) {
                                        push_direct_value_to_stream(
                                            crec.get_scalar(plan.fid),
                                            &mut root_stream,
                                        );
                                    }
                                }
                            } else {
                                for &cid in children {
                                    let val = self
                                        .eval_cell_as_value(doc, CellAddress::new(cid, plan.fid));
                                    root_stream.push(&val);
                                }
                            }
                        } else {
                            self.stream_values_along_path(
                                doc,
                                root_id,
                                plan.fid,
                                &plan.path,
                                plan.direct,
                                &mut root_stream,
                            );
                        }
                        self.subtotals
                            .insert((root_id, plan.fid), root_stream.finish(plan.kinds));
                        if plan.is_additive_non_root {
                            self.root_agg_accums
                                .insert((root_id, plan.fid), root_stream.additive_accum());
                        }
                        if collect_grand_inline {
                            plan.grand_stream.merge(&root_stream);
                        }
                    }
                }
            }
        }

        if collect_grand_inline {
            #[cfg(test)]
            {
                self.grand_total_recompute_count += 1;
            }
            for plan in &plans {
                if plan.is_additive_non_root {
                    self.grand_agg_accums
                        .insert(plan.fid, plan.grand_stream.additive_accum());
                }
                self.grand_totals
                    .insert(plan.fid, plan.grand_stream.finish(plan.kinds));
            }
        } else {
            self.recompute_grand_totals(doc, view);
        }
        true
    }

    fn recompute_root_subtotals(&mut self, doc: &Document, view: &ViewState, root_id: RecordId) {
        let no_overrides = doc.cell_overrides.is_empty();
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
            let direct = no_overrides && !self.eval_cache.is_calculated_field(fid);
            let mut stream = AggStream::new(kinds);
            self.stream_values_along_path(doc, root_id, fid, &path, direct, &mut stream);
            self.subtotals.insert((root_id, fid), stream.finish(kinds));
        }
    }

    fn recompute_grand_totals(&mut self, doc: &Document, view: &ViewState) {
        #[cfg(test)]
        {
            self.grand_total_recompute_count += 1;
        }
        self.grand_totals.clear();
        let no_overrides = doc.cell_overrides.is_empty();
        for (&fid, kinds) in &view.aggregations {
            if kinds.is_empty() {
                continue;
            }
            let Some((owner_tid, _)) = doc.schema.find_field(fid) else {
                continue;
            };
            let direct = no_overrides && !self.eval_cache.is_calculated_field(fid);
            let mut stream = AggStream::new(kinds);
            if let Some(path) = compute_collection_path(doc, doc.schema.root_type, owner_tid) {
                if view.include_filtered_in_totals {
                    for &root_id in &doc.root_records {
                        self.stream_raw_values_along_path(
                            doc,
                            root_id,
                            fid,
                            &path,
                            direct,
                            &mut stream,
                        );
                    }
                } else {
                    for &root_id in &self.visible_roots {
                        self.stream_values_along_path(
                            doc,
                            root_id,
                            fid,
                            &path,
                            direct,
                            &mut stream,
                        );
                    }
                }
            } else if view.include_filtered_in_totals {
                for rec in doc.iter_records() {
                    if rec.type_id == owner_tid {
                        if direct {
                            push_direct_value_to_stream(rec.get_scalar(fid), &mut stream);
                        } else {
                            let val = self.eval_cell_as_value(doc, CellAddress::new(rec.id, fid));
                            stream.push(&val);
                        }
                    }
                }
            }
            self.grand_totals.insert(fid, stream.finish(kinds));
        }
    }

    fn stream_values_along_path(
        &self,
        doc: &Document,
        record_id: RecordId,
        target_field_id: FieldId,
        path: &[FieldId],
        direct: bool,
        stream: &mut AggStream,
    ) {
        if let Some((&coll_fid, rest)) = path.split_first() {
            for &cid in self.children_for(doc, record_id, coll_fid) {
                self.stream_values_along_path(doc, cid, target_field_id, rest, direct, stream);
            }
        } else if direct {
            if let Some(rec) = doc.record(record_id) {
                push_direct_value_to_stream(rec.get_scalar(target_field_id), stream);
            }
        } else {
            let val = self.eval_cell_as_value(doc, CellAddress::new(record_id, target_field_id));
            stream.push(&val);
        }
    }

    fn stream_raw_values_along_path(
        &self,
        doc: &Document,
        record_id: RecordId,
        target_field_id: FieldId,
        path: &[FieldId],
        direct: bool,
        stream: &mut AggStream,
    ) {
        if let Some((&coll_fid, rest)) = path.split_first() {
            if let Some(rec) = doc.record(record_id) {
                for &cid in rec.children(coll_fid) {
                    self.stream_raw_values_along_path(
                        doc,
                        cid,
                        target_field_id,
                        rest,
                        direct,
                        stream,
                    );
                }
            }
        } else if direct {
            if let Some(rec) = doc.record(record_id) {
                push_direct_value_to_stream(rec.get_scalar(target_field_id), stream);
            }
        } else {
            let val = self.eval_cell_as_value(doc, CellAddress::new(record_id, target_field_id));
            stream.push(&val);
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

    /// Retorna `true` se o registro raiz está visível na visão atual em O(1).
    #[must_use]
    pub fn is_root_visible(&self, root_id: RecordId) -> bool {
        self.visible_root_set.contains(&root_id)
    }

    /// Clona o mapa de filhos visíveis filtrados/ordenados (vazio quando não há filtro/ordenação em filhos).
    #[must_use]
    pub fn visible_children_clone(&self) -> ViewHashMap<(RecordId, FieldId), Vec<RecordId>> {
        self.visible_children.clone()
    }
}

fn push_direct_value_to_stream(val: &Value, stream: &mut AggStream) {
    if matches!(val, Value::Invalid { .. }) {
        let conv = EvalValue::from_core_value(val).to_core_value();
        stream.push(&conv);
    } else {
        stream.push(val);
    }
}

fn add_hidden_type_count(buf: &mut Vec<(TypeId, usize)>, tid: TypeId, delta: usize) {
    if delta == 0 {
        return;
    }
    for (existing_tid, cnt) in buf.iter_mut() {
        if *existing_tid == tid {
            *cnt += delta;
            return;
        }
    }
    buf.push((tid, delta));
}

#[allow(clippy::too_many_arguments)]
fn eval_record_and_descendants_raw(
    doc: &Document,
    view: &ViewState,
    record_id: RecordId,
    ctx: &FilterContext<'_>,
    eval_cache: &EvalCache,
    visible_roots: &[RecordId],
    visible_children: &mut ViewHashMap<(RecordId, FieldId), Vec<RecordId>>,
    overridden_list_fields: &mut ViewHashSet<FieldId>,
    mut hidden_counts: Option<&mut Vec<(TypeId, usize)>>,
    scratch: &mut Vec<RecordId>,
) -> bool {
    let Some(rec) = doc.record(record_id) else {
        return false;
    };
    if view.hidden_records.contains(&record_id) {
        return false;
    }

    if let Some(filters) = ctx.direct_filters.get(&rec.type_id) {
        for (fid, cf, is_calc) in filters {
            if !is_calc && ctx.no_overrides {
                let raw = rec.get_scalar(*fid);
                let matched = if matches!(raw, Value::Invalid { .. }) {
                    let conv = EvalValue::from_core_value(raw).to_core_value();
                    cf.matches_value(&conv)
                } else {
                    cf.matches_value(raw)
                };
                if !matched {
                    return false;
                }
            } else {
                let scope = ViewVisibilityRef {
                    visible_roots,
                    visible_children,
                };
                let val = eval_cache
                    .eval_cell(doc, &scope, CellAddress::new(record_id, *fid), false)
                    .to_core_value();
                if !cf.matches_value(&val) {
                    return false;
                }
            }
        }
    }

    if let Some(list_fields) = ctx.active_list_fields.get(&rec.type_id) {
        for &(lf_id, child_tid, subtree_has_filter, show_empty) in list_fields {
            let child_ids = rec.children(lf_id);
            let start = scratch.len();
            let mut hidden = 0usize;
            for &cid in child_ids {
                if eval_record_and_descendants_raw(
                    doc,
                    view,
                    cid,
                    ctx,
                    eval_cache,
                    visible_roots,
                    visible_children,
                    overridden_list_fields,
                    hidden_counts.as_deref_mut(),
                    scratch,
                ) {
                    scratch.push(cid);
                } else {
                    hidden += 1;
                }
            }

            if hidden > 0 {
                if let Some(hc) = hidden_counts.as_deref_mut() {
                    add_hidden_type_count(hc, child_tid, hidden);
                }
            }

            let vis_count = scratch.len() - start;
            if subtree_has_filter && (vis_count == 0 || child_ids.is_empty()) && !show_empty {
                scratch.truncate(start);
                return false;
            }

            if vis_count > 1 {
                if let Some(sort) = view.sorts.get(&child_tid).copied() {
                    if !eval_cache.is_calculated_field(sort.field_id) && ctx.no_overrides {
                        sort_record_ids_direct(doc, &mut scratch[start..], sort);
                    } else {
                        let scope = ViewVisibilityRef {
                            visible_roots,
                            visible_children,
                        };
                        sort_record_ids_with(&mut scratch[start..], sort.direction, |rid| {
                            eval_cache.eval_cell(
                                doc,
                                &scope,
                                CellAddress::new(rid, sort.field_id),
                                false,
                            )
                        });
                    }
                }
            }

            if &scratch[start..] != child_ids {
                overridden_list_fields.insert(lf_id);
                visible_children.insert((record_id, lf_id), scratch[start..].to_vec());
            }
            scratch.truncate(start);
        }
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
    direct: bool,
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
                direct,
                counts,
                empty_count,
            );
        }
    } else if direct {
        let Some(rec) = doc.record(record_id) else {
            *empty_count += 1;
            return;
        };
        let raw = rec.get_scalar(target_field_id);
        match raw {
            Value::Null => *empty_count += 1,
            Value::Text(s) => {
                if let Some(cnt) = counts.get_mut(s.as_str()) {
                    *cnt += 1;
                } else {
                    counts.insert(s.clone(), 1);
                }
            }
            Value::Invalid { .. } => {
                let conv = EvalValue::from_core_value(raw).to_core_value();
                if conv.is_null() {
                    *empty_count += 1;
                } else {
                    let key = distinct_key(&conv);
                    *counts.entry(key).or_insert(0) += 1;
                }
            }
            other => {
                let key = distinct_key(other);
                if let Some(cnt) = counts.get_mut(key.as_str()) {
                    *cnt += 1;
                } else {
                    counts.insert(key, 1);
                }
            }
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
    use crate::aggregate::{compute_aggregations, AggKind};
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

    #[test]
    fn incremental_100_edits_match_full_rebuild_equivalence_a02() {
        use nestor_core::synthetic::build_synthetic_benchmark;
        use nestor_core::{
            DataOp, FieldDef, Operation, RecordId, RecordSubtree, ScalarKind, SchemaOp, UndoHistory,
        };
        use nestor_formulas::{compile_user_formula, DependencyGraph, FormulaLocale};

        let (mut doc, ids) = build_synthetic_benchmark(80, 42);
        let mut history = UndoHistory::new();

        let add_calc = |doc: &mut Document,
                        history: &mut UndoHistory,
                        tid: TypeId,
                        name: &str,
                        formula: &str,
                        fixed_id: u128|
         -> FieldId {
            let mut f = FieldDef::scalar(name, ScalarKind::Number);
            f.id = FieldId::from_u128(fixed_id);
            let fid = f.id;
            let dag = DependencyGraph::from_schema(&doc.schema);
            let comp = compile_user_formula(
                formula,
                tid,
                Some(fid),
                &doc.schema,
                &dag,
                FormulaLocale::PtBr,
            )
            .expect("valid test formula");
            f.formula = Some(comp.canonical);
            let idx = doc
                .schema
                .type_def(tid)
                .map(|t| t.fields.len())
                .unwrap_or(0);
            history
                .apply(
                    doc,
                    Operation::Schema(SchemaOp::AddField {
                        type_id: tid,
                        index: idx,
                        field: f,
                    }),
                    "Add calc field",
                )
                .unwrap();
            fid
        };

        let f_item_tot = add_calc(
            &mut doc,
            &mut history,
            ids.item_type,
            "TotalItem",
            "=[Qtde] * [Unitário]",
            9101,
        );
        let f_ped_tot = add_calc(
            &mut doc,
            &mut history,
            ids.root_type,
            "TotalPed",
            "=SOMA(Itens[TotalItem])",
            9102,
        );
        let f_vis_unit = add_calc(
            &mut doc,
            &mut history,
            ids.root_type,
            "TotalVisUnit",
            "=SOMA_VISÍVEIS(Itens[Unitário])",
            9103,
        );
        let f_rank = add_calc(
            &mut doc,
            &mut history,
            ids.root_type,
            "Rank",
            "=NUM.REG()",
            9104,
        );
        let f_acum = add_calc(
            &mut doc,
            &mut history,
            ids.root_type,
            "Acum",
            "=ACUMULADO([TotalPed])",
            9105,
        );
        let f_dobro_acum = add_calc(
            &mut doc,
            &mut history,
            ids.root_type,
            "DobroAcum",
            "=[Acum] * 2",
            9106,
        );
        let f_busca = add_calc(
            &mut doc,
            &mut history,
            ids.root_type,
            "BuscaCliente",
            "=BUSCAR([Cliente]; TUDO(Pedido[Cliente]); TUDO(Pedido[TotalPed]))",
            9107,
        );

        let mut view = ViewState::new();
        view.filters.insert(
            ids.item_qtde,
            ColumnFilter {
                condition: Some(FilterCondition {
                    op: FilterOp::Ge,
                    operand: "5".into(),
                }),
                show_empty_parents: false,
                ..Default::default()
            },
        );
        view.sorts.insert(
            ids.root_type,
            BlockSort {
                field_id: ids.ped_cliente,
                direction: SortDirection::Asc,
            },
        );
        view.sorts.insert(
            ids.item_type,
            BlockSort {
                field_id: ids.item_unit,
                direction: SortDirection::Desc,
            },
        );
        view.aggregations
            .insert(ids.item_qtde, vec![AggKind::Sum, AggKind::Avg]);
        view.aggregations.insert(ids.pag_val, vec![AggKind::Sum]);

        let mut cache = ViewCache::build(&doc, &view);

        // Pré-aquece todas as fórmulas calculadas em cache.
        for &rid in &doc.root_records {
            for &fid in &[f_ped_tot, f_vis_unit, f_rank, f_acum, f_dobro_acum, f_busca] {
                let _ = cache.eval_cell(&doc, CellAddress::new(rid, fid));
            }
            for &iid in doc.record(rid).unwrap().children(ids.ped_itens) {
                let _ = cache.eval_cell(&doc, CellAddress::new(iid, f_item_tot));
            }
        }

        let clients = [
            "Alfa Ltda",
            "Beta Comércio",
            "Gama Serviços",
            "Delta Indústria",
            "Ômega Logística",
        ];

        for i in 0..100usize {
            let rid = doc.root_records[(i * 7) % doc.root_records.len()];
            let op = match i % 6 {
                0 => Operation::Data(DataOp::SetCellValue {
                    address: CellAddress::new(rid, ids.ped_cliente),
                    value: Value::Text(clients[(i / 6) % clients.len()].to_string()),
                }),
                1 => {
                    let item_id = doc.record(rid).unwrap().children(ids.ped_itens)[0];
                    let q = if (i / 6) % 2 == 0 { 1 } else { 9 };
                    Operation::Data(DataOp::SetCellValue {
                        address: CellAddress::new(item_id, ids.item_qtde),
                        value: Value::Number(Decimal::from_i64(q)),
                    })
                }
                2 => {
                    let item_id = doc.record(rid).unwrap().children(ids.ped_itens)[0];
                    Operation::Data(DataOp::SetCellValue {
                        address: CellAddress::new(item_id, ids.item_unit),
                        value: Value::Number(Decimal::from_i64(100 + (i as i64) * 3)),
                    })
                }
                3 => {
                    let pag_id = doc.record(rid).unwrap().children(ids.ped_pags)[0];
                    Operation::Data(DataOp::SetCellValue {
                        address: CellAddress::new(pag_id, ids.pag_val),
                        value: Value::Number(Decimal::from_i64(500 + (i as i64) * 5)),
                    })
                }
                4 => Operation::Data(DataOp::SetCellValue {
                    address: CellAddress::new(rid, ids.ped_num),
                    value: Value::Number(Decimal::from_i64(999_000 + i as i64)),
                }),
                _ => {
                    let children = doc.record(rid).unwrap().children(ids.ped_itens);
                    if children.len() > 2 {
                        let del_id = children[children.len() - 1];
                        Operation::Data(DataOp::DeleteChildRecord {
                            parent_id: rid,
                            collection_field: ids.ped_itens,
                            record_id: del_id,
                        })
                    } else {
                        let mut sub = RecordSubtree::new_empty(
                            RecordId::from_u128(9_000_000 + i as u128),
                            ids.item_type,
                        );
                        sub.scalar_values
                            .insert(ids.item_prod, Value::Text(format!("Extra {i}")));
                        sub.scalar_values
                            .insert(ids.item_qtde, Value::Number(Decimal::from_i64(7)));
                        sub.scalar_values
                            .insert(ids.item_unit, Value::Number(Decimal::from_i64(150)));
                        Operation::Data(DataOp::InsertChildRecord {
                            parent_id: rid,
                            collection_field: ids.ped_itens,
                            record: sub,
                            index: children.len(),
                        })
                    }
                }
            };
            let inv = history.apply(&mut doc, op, "Edit A02").unwrap();
            cache.apply_invalidation(&doc, &view, &inv);
        }

        let fresh = ViewCache::build(&doc, &view);
        assert_eq!(cache.visible_roots, fresh.visible_roots);
        for &rid in &doc.root_records {
            assert_eq!(
                cache.children_for(&doc, rid, ids.ped_itens),
                fresh.children_for(&doc, rid, ids.ped_itens),
                "divergência em children_for para raiz {rid:?}"
            );
        }
        assert_eq!(cache.hidden_counts, fresh.hidden_counts);
        assert_eq!(cache.grand_totals, fresh.grand_totals);
        assert_eq!(cache.subtotals, fresh.subtotals);

        for &rid in &doc.root_records {
            for &fid in &[f_ped_tot, f_vis_unit, f_rank, f_acum, f_dobro_acum, f_busca] {
                let addr = CellAddress::new(rid, fid);
                assert_eq!(
                    cache.eval_cell(&doc, addr),
                    fresh.eval_cell(&doc, addr),
                    "divergência em fórmula raiz ({rid:?}, {fid:?})"
                );
            }
            for &iid in doc.record(rid).unwrap().children(ids.ped_itens) {
                let addr = CellAddress::new(iid, f_item_tot);
                assert_eq!(
                    cache.eval_cell(&doc, addr),
                    fresh.eval_cell(&doc, addr),
                    "divergência em fórmula item ({iid:?}, {f_item_tot:?})"
                );
            }
        }
    }

    type NaiveViewOutputsC02 = (
        Vec<RecordId>,
        HashMap<(RecordId, FieldId), Vec<Value>>,
        HashMap<FieldId, Vec<Value>>,
    );

    fn naive_reference_view_outputs_c02(doc: &Document, view: &ViewState) -> NaiveViewOutputsC02 {
        let eval_cache = EvalCache::new(doc);
        let default_year = NaiveDate::current_system_year();
        let vis_cols: HashSet<FieldId> = eval_cache
            .dag()
            .visible_scope_columns()
            .into_iter()
            .collect();

        // Ordena e filtra de forma simples e direta sem otimizações incrementais.
        let root_td = doc.schema.type_def(doc.schema.root_type).unwrap();
        let mut child_vis: ViewHashMap<(RecordId, FieldId), Vec<RecordId>> = ViewHashMap::default();
        let mut roots = Vec::new();
        for &rid in &doc.root_records {
            if view.hidden_records.contains(&rid) {
                continue;
            }
            let rec = doc.record(rid).unwrap();
            let scope_pre = ViewVisibilityRef {
                visible_roots: &roots,
                visible_children: &child_vis,
            };
            let mut pass = true;
            for (fid, cf) in &view.filters {
                if cf.is_noop() || vis_cols.contains(fid) {
                    continue;
                }
                if doc.schema.find_field(*fid).map(|(t, _)| t) == Some(doc.schema.root_type) {
                    let sk = doc
                        .schema
                        .find_field(*fid)
                        .unwrap()
                        .1
                        .scalar_kind()
                        .unwrap();
                    let val = eval_cache
                        .eval_cell(doc, &scope_pre, CellAddress::new(rid, *fid), false)
                        .to_core_value();
                    if !cf.matches_value(&val, sk) {
                        pass = false;
                        break;
                    }
                }
            }
            if !pass {
                continue;
            }
            for lf in root_td.list_fields() {
                let child_tid = lf.list_item_type().unwrap();
                let mut kids = Vec::new();
                for &cid in rec.children(lf.id) {
                    if view.hidden_records.contains(&cid) {
                        continue;
                    }
                    let mut cpass = true;
                    {
                        let scope_child = ViewVisibilityRef {
                            visible_roots: &roots,
                            visible_children: &child_vis,
                        };
                        for (fid, cf) in &view.filters {
                            if cf.is_noop() {
                                continue;
                            }
                            if doc.schema.find_field(*fid).map(|(t, _)| t) == Some(child_tid) {
                                let sk = doc
                                    .schema
                                    .find_field(*fid)
                                    .unwrap()
                                    .1
                                    .scalar_kind()
                                    .unwrap();
                                let val = eval_cache
                                    .eval_cell(
                                        doc,
                                        &scope_child,
                                        CellAddress::new(cid, *fid),
                                        false,
                                    )
                                    .to_core_value();
                                if !cf.matches_value(&val, sk) {
                                    cpass = false;
                                    break;
                                }
                            }
                        }
                    }
                    if cpass {
                        kids.push(cid);
                    }
                }
                if let Some(sort) = view.sorts.get(&child_tid).copied() {
                    let keyed: Vec<(RecordId, EvalValue)> = {
                        let scope_child = ViewVisibilityRef {
                            visible_roots: &roots,
                            visible_children: &child_vis,
                        };
                        kids.iter()
                            .copied()
                            .map(|cid| {
                                (
                                    cid,
                                    eval_cache.eval_cell(
                                        doc,
                                        &scope_child,
                                        CellAddress::new(cid, sort.field_id),
                                        false,
                                    ),
                                )
                            })
                            .collect()
                    };
                    let mut keyed = keyed;
                    keyed.sort_by(|(_, a), (_, b)| match sort.direction {
                        SortDirection::Asc => a.cmp_for_sort(b),
                        SortDirection::Desc => {
                            if a.is_null() && b.is_null() {
                                std::cmp::Ordering::Equal
                            } else if a.is_null() {
                                std::cmp::Ordering::Greater
                            } else if b.is_null() {
                                std::cmp::Ordering::Less
                            } else if a.is_error() && !b.is_error() {
                                std::cmp::Ordering::Greater
                            } else if !a.is_error() && b.is_error() {
                                std::cmp::Ordering::Less
                            } else if a.is_error() && b.is_error() {
                                a.cmp_for_sort(b)
                            } else {
                                a.cmp_for_sort(b).reverse()
                            }
                        }
                    });
                    kids = keyed.into_iter().map(|(id, _)| id).collect();
                }
                child_vis.insert((rid, lf.id), kids);
            }
            let scope_post = ViewVisibilityRef {
                visible_roots: &roots,
                visible_children: &child_vis,
            };
            let _ = default_year;
            let mut post_pass = true;
            for (fid, cf) in &view.filters {
                if cf.is_noop() || !vis_cols.contains(fid) {
                    continue;
                }
                if doc.schema.find_field(*fid).map(|(t, _)| t) == Some(doc.schema.root_type) {
                    let sk = doc
                        .schema
                        .find_field(*fid)
                        .unwrap()
                        .1
                        .scalar_kind()
                        .unwrap();
                    let val = eval_cache
                        .eval_cell(doc, &scope_post, CellAddress::new(rid, *fid), false)
                        .to_core_value();
                    if !cf.matches_value(&val, sk) {
                        post_pass = false;
                        break;
                    }
                }
            }
            if post_pass {
                roots.push(rid);
            }
        }
        if let Some(sort) = view.sorts.get(&doc.schema.root_type).copied() {
            let scope_final = ViewVisibilityRef {
                visible_roots: &roots,
                visible_children: &child_vis,
            };
            let mut keyed: Vec<(RecordId, EvalValue)> = roots
                .iter()
                .copied()
                .map(|rid| {
                    (
                        rid,
                        eval_cache.eval_cell(
                            doc,
                            &scope_final,
                            CellAddress::new(rid, sort.field_id),
                            false,
                        ),
                    )
                })
                .collect();
            keyed.sort_by(|(_, a), (_, b)| match sort.direction {
                SortDirection::Asc => a.cmp_for_sort(b),
                SortDirection::Desc => {
                    if a.is_null() && b.is_null() {
                        std::cmp::Ordering::Equal
                    } else if a.is_null() {
                        std::cmp::Ordering::Greater
                    } else if b.is_null() {
                        std::cmp::Ordering::Less
                    } else if a.is_error() && !b.is_error() {
                        std::cmp::Ordering::Greater
                    } else if !a.is_error() && b.is_error() {
                        std::cmp::Ordering::Less
                    } else if a.is_error() && b.is_error() {
                        a.cmp_for_sort(b)
                    } else {
                        a.cmp_for_sort(b).reverse()
                    }
                }
            });
            roots = keyed.into_iter().map(|(id, _)| id).collect();
        }
        let mut subtotals = HashMap::new();
        let mut grand = HashMap::new();
        for (&fid, kinds) in &view.aggregations {
            if kinds.is_empty() {
                continue;
            }
            let (owner_tid, _) = doc.schema.find_field(fid).unwrap();
            let path = compute_collection_path(doc, doc.schema.root_type, owner_tid).unwrap();
            let mut all_vals = Vec::new();
            let scope_final = ViewVisibilityRef {
                visible_roots: &roots,
                visible_children: &child_vis,
            };
            let src_roots = if view.include_filtered_in_totals {
                &doc.root_records
            } else {
                &roots
            };
            if owner_tid != doc.schema.root_type {
                for &rid in &roots {
                    let mut rvals = Vec::new();
                    let mut stack = vec![rid];
                    for &coll in &path {
                        let mut next = Vec::new();
                        for pid in stack {
                            next.extend_from_slice(scope_final.visible_children(doc, pid, coll));
                        }
                        stack = next;
                    }
                    for target_id in stack {
                        rvals.push(
                            eval_cache
                                .eval_cell(
                                    doc,
                                    &scope_final,
                                    CellAddress::new(target_id, fid),
                                    false,
                                )
                                .to_core_value(),
                        );
                    }
                    let res: Vec<Value> = compute_aggregations(kinds, rvals.iter())
                        .into_iter()
                        .map(|r| r.value)
                        .collect();
                    subtotals.insert((rid, fid), res);
                }
            }
            for &rid in src_roots {
                let mut stack = vec![rid];
                for &coll in &path {
                    let mut next = Vec::new();
                    for pid in stack {
                        if view.include_filtered_in_totals {
                            next.extend_from_slice(doc.record(pid).unwrap().children(coll));
                        } else {
                            next.extend_from_slice(scope_final.visible_children(doc, pid, coll));
                        }
                    }
                    stack = next;
                }
                for target_id in stack {
                    all_vals.push(
                        eval_cache
                            .eval_cell(doc, &scope_final, CellAddress::new(target_id, fid), false)
                            .to_core_value(),
                    );
                }
            }
            let gres: Vec<Value> = compute_aggregations(kinds, all_vals.iter())
                .into_iter()
                .map(|r| r.value)
                .collect();
            grand.insert(fid, gres);
        }
        (roots, subtotals, grand)
    }

    #[test]
    fn optimized_view_rebuild_matches_exact_semantics_c02() {
        use nestor_core::synthetic::build_synthetic_benchmark;
        use nestor_core::{CellOverride, FieldDef, ScalarKind};
        use nestor_formulas::{compile_user_formula, DependencyGraph, FormulaLocale};

        let (mut doc, ids) = build_synthetic_benchmark(60, 77);
        // Misturar textos acentuados, maiúsculas/minúsculas e nulos para validar ordenação.
        let root_ids = doc.root_records.clone();
        for (idx, rid) in root_ids.into_iter().enumerate() {
            let val = match idx % 6 {
                0 => Value::Text("Ômega Logística".into()),
                1 => Value::Text("alfa ltda".into()),
                2 => Value::Text("Beta Comércio".into()),
                3 => Value::Null,
                4 => Value::Text("Gama Serviços".into()),
                _ => Value::Text("delta indústria".into()),
            };
            doc.record_mut(rid)
                .unwrap()
                .set_scalar(ids.ped_cliente, val);
        }

        // Adicionar campo calculado no pedido para testar caminho híbrido (direto + calculado).
        let mut calc_f = FieldDef::scalar("TotalQtde", ScalarKind::Number);
        let calc_fid = calc_f.id;
        let comp = compile_user_formula(
            "=SOMA(Itens[Qtde])",
            ids.root_type,
            Some(calc_fid),
            &doc.schema,
            &DependencyGraph::from_schema(&doc.schema),
            FormulaLocale::PtBr,
        )
        .unwrap();
        calc_f.formula = Some(comp.canonical);
        doc.schema
            .type_def_mut(ids.root_type)
            .unwrap()
            .fields
            .push(calc_f);

        for include_filtered in [false, true] {
            for dir in [SortDirection::Asc, SortDirection::Desc] {
                let mut view = ViewState::new();
                view.include_filtered_in_totals = include_filtered;
                view.filters.insert(
                    ids.item_qtde,
                    ColumnFilter {
                        condition: Some(FilterCondition {
                            op: FilterOp::Ge,
                            operand: "2".into(),
                        }),
                        show_empty_parents: true,
                        ..Default::default()
                    },
                );
                view.sorts.insert(
                    ids.root_type,
                    BlockSort {
                        field_id: ids.ped_cliente,
                        direction: dir,
                    },
                );
                view.sorts.insert(
                    ids.item_type,
                    BlockSort {
                        field_id: ids.item_unit,
                        direction: dir,
                    },
                );
                view.aggregations.insert(
                    ids.ped_num,
                    vec![AggKind::Count, AggKind::Min, AggKind::Max],
                );
                view.aggregations
                    .insert(ids.item_qtde, AggKind::all().to_vec());
                view.aggregations
                    .insert(calc_fid, vec![AggKind::Sum, AggKind::Avg]);

                let cache = ViewCache::build(&doc, &view);
                let (exp_roots, exp_sub, exp_grand) = naive_reference_view_outputs_c02(&doc, &view);
                assert_eq!(cache.visible_roots, exp_roots);
                for (k, exp_v) in &exp_sub {
                    let got_v: Vec<Value> =
                        cache.subtotals[k].iter().map(|r| r.value.clone()).collect();
                    assert_eq!(&got_v, exp_v, "subtotal divergente para {k:?}");
                }
                assert_eq!(cache.subtotals.len(), exp_sub.len());
                for (k, exp_v) in &exp_grand {
                    let got_v: Vec<Value> = cache.grand_totals[k]
                        .iter()
                        .map(|r| r.value.clone())
                        .collect();
                    assert_eq!(&got_v, exp_v, "total geral divergente para {k:?}");
                }
            }
        }

        // Testar também com cell_override presente (desativa fast-path sem overrides).
        let r0 = doc.root_records[0];
        doc.cell_overrides.insert(
            CellAddress::new(r0, ids.ped_cliente),
            CellOverride::Literal(Value::Text("AAA Override".into())),
        );
        let mut view = ViewState::new();
        view.sorts.insert(
            ids.root_type,
            BlockSort {
                field_id: ids.ped_cliente,
                direction: SortDirection::Asc,
            },
        );
        view.aggregations
            .insert(ids.item_qtde, AggKind::all().to_vec());
        let cache = ViewCache::build(&doc, &view);
        assert_eq!(cache.visible_roots[0], r0);
        let (exp_roots, _, _) = naive_reference_view_outputs_c02(&doc, &view);
        assert_eq!(cache.visible_roots, exp_roots);
    }

    #[test]
    fn incremental_sort_and_grand_totals_match_rebuild_c03() {
        use nestor_core::synthetic::build_synthetic_benchmark;
        use nestor_core::{DataOp, Operation, UndoHistory};

        let (mut doc, ids) = build_synthetic_benchmark(60, 123);
        let mut history = UndoHistory::new();
        let mut view = ViewState::new();
        view.filters.insert(
            ids.item_qtde,
            ColumnFilter {
                condition: Some(FilterCondition {
                    op: FilterOp::Ge,
                    operand: "3".into(),
                }),
                show_empty_parents: false,
                ..Default::default()
            },
        );
        view.sorts.insert(
            ids.root_type,
            BlockSort {
                field_id: ids.ped_cliente,
                direction: SortDirection::Asc,
            },
        );
        view.aggregations.insert(
            ids.item_qtde,
            vec![AggKind::Sum, AggKind::Avg, AggKind::Count],
        );

        let mut cache = ViewCache::build(&doc, &view);

        // 1) Editar chave de ordenação raiz para valores diferentes e iguais (empate físico).
        let target_r = doc.root_records[15];
        for cli in ["AAA Topo", "Zzz Fundo", "Alfa Ltda", "Beta Comércio"] {
            let inv = history
                .apply(
                    &mut doc,
                    Operation::Data(DataOp::SetCellValue {
                        address: CellAddress::new(target_r, ids.ped_cliente),
                        value: Value::Text(cli.into()),
                    }),
                    "Edit root sort key",
                )
                .unwrap();
            cache.apply_invalidation(&doc, &view, &inv);
            let fresh = ViewCache::build(&doc, &view);
            assert_eq!(cache.visible_roots, fresh.visible_roots);
            assert_eq!(cache.grand_totals, fresh.grand_totals);
            assert_eq!(cache.subtotals, fresh.subtotals);
        }

        // 2) Ocultar todas as linhas filhas de uma raiz para sair do filtro e depois restaurar.
        let vis_r = cache.visible_roots[3];
        let children = doc.record(vis_r).unwrap().children(ids.ped_itens).to_vec();
        let mut orig_qtde = Vec::new();
        for &cid in &children {
            orig_qtde.push((
                cid,
                doc.record(cid).unwrap().get_scalar(ids.item_qtde).clone(),
            ));
            let inv = history
                .apply(
                    &mut doc,
                    Operation::Data(DataOp::SetCellValue {
                        address: CellAddress::new(cid, ids.item_qtde),
                        value: Value::Number(Decimal::from_i64(0)),
                    }),
                    "Hide child",
                )
                .unwrap();
            cache.apply_invalidation(&doc, &view, &inv);
            let fresh = ViewCache::build(&doc, &view);
            assert_eq!(cache.visible_roots, fresh.visible_roots);
            assert_eq!(cache.grand_totals, fresh.grand_totals);
            assert_eq!(cache.subtotals, fresh.subtotals);
            assert_eq!(cache.hidden_counts, fresh.hidden_counts);
        }
        assert!(!cache.visible_roots.contains(&vis_r));

        // Restaurar um filho -> raiz reentra ordenada canonicamente e totais atualizam exatamente.
        let (first_cid, first_q) = orig_qtde.into_iter().next().unwrap();
        let restore_val = if matches!(first_q, Value::Number(d) if d >= Decimal::from_i64(3)) {
            first_q
        } else {
            Value::Number(Decimal::from_i64(8))
        };
        let inv = history
            .apply(
                &mut doc,
                Operation::Data(DataOp::SetCellValue {
                    address: CellAddress::new(first_cid, ids.item_qtde),
                    value: restore_val,
                }),
                "Restore child",
            )
            .unwrap();
        cache.apply_invalidation(&doc, &view, &inv);
        let fresh = ViewCache::build(&doc, &view);
        assert_eq!(cache.visible_roots, fresh.visible_roots);
        assert_eq!(cache.grand_totals, fresh.grand_totals);
        assert_eq!(cache.subtotals, fresh.subtotals);
        assert_eq!(cache.hidden_counts, fresh.hidden_counts);

        // 3) Adicionar Min/Max/Distinct em agregações garante fallback exato.
        view.aggregations.insert(
            ids.pag_val,
            vec![AggKind::Min, AggKind::Max, AggKind::Distinct],
        );
        cache.rebuild(&doc, &view);
        let p_cid = doc
            .record(cache.visible_roots[0])
            .unwrap()
            .children(ids.ped_pags)[0];
        let inv2 = history
            .apply(
                &mut doc,
                Operation::Data(DataOp::SetCellValue {
                    address: CellAddress::new(p_cid, ids.pag_val),
                    value: Value::Number(Decimal::from_i64(999_999)),
                }),
                "Edit non-additive agg",
            )
            .unwrap();
        cache.apply_invalidation(&doc, &view, &inv2);
        let fresh2 = ViewCache::build(&doc, &view);
        assert_eq!(cache.grand_totals, fresh2.grand_totals);
        assert_eq!(cache.subtotals, fresh2.subtotals);
    }

    #[test]
    fn distinct_values_cache_invalidates_on_edit_c03() {
        use nestor_core::synthetic::build_synthetic_benchmark;
        use nestor_core::{DataOp, Operation, UndoHistory};

        let (mut doc, ids) = build_synthetic_benchmark(50, 99);
        let mut history = UndoHistory::new();
        let mut view = ViewState::new();
        let mut allowed = HashSet::new();
        allowed.insert("Alfa Ltda".to_string());
        view.filters.insert(
            ids.ped_cliente,
            ColumnFilter {
                allowed_distinct: Some(allowed),
                show_empty_parents: false,
                ..Default::default()
            },
        );
        view.filters.insert(
            ids.item_qtde,
            ColumnFilter {
                condition: Some(FilterCondition {
                    op: FilterOp::Ge,
                    operand: "3".into(),
                }),
                show_empty_parents: false,
                ..Default::default()
            },
        );

        let mut cache = ViewCache::build(&doc, &view);
        // Coluna COM filtro próprio: deve respeitar os demais filtros (e cachear).
        let (d_cli_1, e_cli_1) = cache.distinct_values_for_column(&doc, &view, ids.ped_cliente);
        assert!(d_cli_1.len() > 1);
        let (d_cli_2, e_cli_2) = cache.distinct_values_for_column(&doc, &view, ids.ped_cliente);
        assert_eq!((d_cli_1.clone(), e_cli_1), (d_cli_2, e_cli_2));

        // Coluna SEM filtro próprio (ids.ped_num): fast-path deve bater com rebuild completo.
        let (d_num_1, e_num_1) = cache.distinct_values_for_column(&doc, &view, ids.ped_num);
        assert!(!d_num_1.is_empty());

        // Editar cliente de uma raiz visível deve invalidar cache de distintos.
        let vis_r = cache.visible_roots[0];
        let inv = history
            .apply(
                &mut doc,
                Operation::Data(DataOp::SetCellValue {
                    address: CellAddress::new(vis_r, ids.ped_cliente),
                    value: Value::Text("Cliente Novo Único".into()),
                }),
                "Edit cliente",
            )
            .unwrap();
        cache.apply_invalidation(&doc, &view, &inv);
        let (d_cli_after, e_cli_after) =
            cache.distinct_values_for_column(&doc, &view, ids.ped_cliente);
        assert_ne!(d_cli_after, d_cli_1);
        assert!(d_cli_after
            .iter()
            .any(|(name, _)| name == "Cliente Novo Único"));

        let fresh = ViewCache::build(&doc, &view);
        assert_eq!(
            (d_cli_after, e_cli_after),
            fresh.distinct_values_for_column(&doc, &view, ids.ped_cliente)
        );
        assert_eq!(
            cache.distinct_values_for_column(&doc, &view, ids.ped_num),
            fresh.distinct_values_for_column(&doc, &view, ids.ped_num)
        );
        let _ = e_num_1;
    }

    #[test]
    fn rebuild_with_cancel_aborts_when_signaled_c05() {
        use nestor_core::synthetic::build_synthetic_benchmark;

        let (doc, ids) = build_synthetic_benchmark(64, 17);
        let mut view = ViewState::new();
        view.aggregations.insert(ids.item_qtde, vec![AggKind::Sum]);
        let cancel = AtomicBool::new(true);
        let mut cache = ViewCache::default();
        assert!(!cache.rebuild_with_cancel(&doc, &view, &cancel));

        cancel.store(false, Ordering::Relaxed);
        assert!(cache.rebuild_with_cancel(&doc, &view, &cancel));
        let fresh = ViewCache::build(&doc, &view);
        assert_eq!(cache.visible_roots, fresh.visible_roots);
        assert_eq!(cache.grand_totals, fresh.grand_totals);
    }

    #[test]
    fn view_cache_rebuild_optimizations_match_naive_e05() {
        use crate::sort::cmp_record_values_direct;
        use nestor_core::schema::{FieldDef, Schema, TypeDef};
        use nestor_core::{
            CellAddress, DataOp, Decimal, FieldId, Operation, RecordSubtree, ScalarKind,
            UndoHistory, Value,
        };

        let mut schema = Schema::new_empty_with_root_name("Pedido");
        let root_tid = schema.root_type;
        let ped_cli = FieldId::new();
        let ped_num = FieldId::new();
        let ped_ok = FieldId::new();
        let ped_itens = FieldId::new();
        let item_nome_def = FieldDef::scalar("Nome", ScalarKind::Text);
        let item_nome = item_nome_def.id;
        let item_qtde_def = FieldDef::scalar("Qtde", ScalarKind::Number);
        let item_qtde = item_qtde_def.id;
        let item_td = TypeDef::new("Itens", vec![item_qtde_def, item_nome_def]);
        let item_tid = item_td.id;
        schema.types.insert(item_tid, item_td);

        {
            let td = schema.type_def_mut(root_tid).unwrap();
            td.fields.push(FieldDef {
                id: ped_cli,
                ..FieldDef::scalar("Cliente", ScalarKind::Text)
            });
            td.fields.push(FieldDef {
                id: ped_num,
                ..FieldDef::scalar("Num", ScalarKind::Number)
            });
            td.fields.push(FieldDef {
                id: ped_ok,
                ..FieldDef::scalar("Ok", ScalarKind::Boolean)
            });
            td.fields.push(FieldDef {
                id: ped_itens,
                ..FieldDef::list("Itens", item_tid)
            });
        }

        let mut doc = Document::from_parts("E05", schema);
        let mut hist = UndoHistory::new();
        let samples = [
            "zeta", "Alfa", "beta", "alfa", "", "Gama", "BETA", "Delta", "alfa", "Ômega",
        ];
        // 35 raízes para exercitar tanto redes de 2-3 itens quanto o caminho >16 no sort de raízes.
        for i in 0..35usize {
            let rid = RecordId::new();
            let mut sub = RecordSubtree::new_empty(rid, root_tid);
            if i % 7 != 0 {
                sub.scalar_values
                    .insert(ped_cli, Value::Text(samples[i % samples.len()].to_string()));
            }
            sub.scalar_values
                .insert(ped_num, Value::Number(Decimal::from_i64((i % 11) as i64)));
            sub.scalar_values.insert(ped_ok, Value::Boolean(i % 2 == 0));

            let n_items = match i % 5 {
                0 => 0,
                1 => 1,
                2 => 2,
                3 => 3,
                _ => 5,
            };
            for j in 0..n_items {
                let iid = RecordId::new();
                let mut isub = RecordSubtree::new_empty(iid, item_tid);
                let q = if (i + j) % 4 == 0 {
                    2
                } else {
                    (5 + ((i * 3 + j * 7) % 9)) as i64
                };
                isub.scalar_values
                    .insert(item_qtde, Value::Number(Decimal::from_i64(q)));
                isub.scalar_values.insert(
                    item_nome,
                    Value::Text(samples[(i + j) % samples.len()].to_string()),
                );
                sub.children.entry(ped_itens).or_default().push(isub);
            }
            hist.apply(
                &mut doc,
                Operation::Data(DataOp::InsertRecord {
                    record: sub,
                    index: i,
                }),
                "seed",
            )
            .unwrap();
        }

        // Referência ingênua explícita para visible_roots, visible_children, hidden_counts, subtotals e grand_totals.
        let mut view = ViewState::new();
        view.filters.insert(
            item_qtde,
            ColumnFilter {
                condition: Some(FilterCondition {
                    op: FilterOp::Ge,
                    operand: "5".into(),
                }),
                show_empty_parents: false,
                ..Default::default()
            },
        );
        view.aggregations.insert(
            item_qtde,
            vec![
                AggKind::Count,
                AggKind::Sum,
                AggKind::Avg,
                AggKind::Min,
                AggKind::Max,
                AggKind::Distinct,
            ],
        );
        view.aggregations
            .insert(ped_num, vec![AggKind::Sum, AggKind::Count]);

        for root_dir in [SortDirection::Asc, SortDirection::Desc] {
            for root_sort_fid in [ped_cli, ped_num, ped_ok] {
                view.sorts.insert(
                    root_tid,
                    BlockSort {
                        field_id: root_sort_fid,
                        direction: root_dir,
                    },
                );
                view.sorts.insert(
                    item_tid,
                    BlockSort {
                        field_id: item_nome,
                        direction: root_dir,
                    },
                );
                let cache = ViewCache::build(&doc, &view);

                // Referência ingênua independente:
                let mut exp_roots = Vec::new();
                let mut exp_children: HashMap<RecordId, Vec<RecordId>> = HashMap::new();
                let mut exp_hidden_roots = 0usize;
                let mut exp_hidden_items = 0usize;
                let mut exp_qtde_grand = AggStream::new(&view.aggregations[&item_qtde]);
                let mut exp_num_grand = AggStream::new(&view.aggregations[&ped_num]);

                for &rid in &doc.root_records {
                    let rec = doc.record(rid).unwrap();
                    let raw_items = rec.children(ped_itens);
                    let mut vis_items = Vec::new();
                    for &cid in raw_items {
                        let crec = doc.record(cid).unwrap();
                        let pass = crec
                            .get_scalar(item_qtde)
                            .as_number()
                            .is_some_and(|d| d >= Decimal::from_i64(5));
                        if pass {
                            vis_items.push(cid);
                        } else {
                            exp_hidden_items += 1;
                        }
                    }
                    if vis_items.is_empty() {
                        exp_hidden_roots += 1;
                        continue;
                    }
                    vis_items.sort_by(|&a, &b| {
                        cmp_record_values_direct(&doc, a, b, view.sorts[&item_tid])
                    });
                    exp_roots.push(rid);
                    let mut rs = AggStream::new(&view.aggregations[&item_qtde]);
                    for &cid in &vis_items {
                        let v = doc.record(cid).unwrap().get_scalar(item_qtde);
                        rs.push(v);
                        exp_qtde_grand.push(v);
                    }
                    assert_eq!(
                        cache.subtotals.get(&(rid, item_qtde)),
                        Some(&rs.finish(&view.aggregations[&item_qtde])),
                        "subtotal divergiu para {rid:?}"
                    );
                    exp_num_grand.push(rec.get_scalar(ped_num));
                    exp_children.insert(rid, vis_items);
                }
                exp_roots
                    .sort_by(|&a, &b| cmp_record_values_direct(&doc, a, b, view.sorts[&root_tid]));

                assert_eq!(
                    cache.visible_roots, exp_roots,
                    "visible_roots divergiu em {root_sort_fid:?} {root_dir:?}"
                );
                for &rid in &exp_roots {
                    assert_eq!(
                        cache.children_for(&doc, rid, ped_itens),
                        exp_children[&rid].as_slice(),
                        "children_for divergiu para {rid:?}"
                    );
                }
                assert_eq!(
                    cache.hidden_counts.get(&root_tid).copied().unwrap_or(0),
                    exp_hidden_roots
                );
                assert_eq!(
                    cache.hidden_counts.get(&item_tid).copied().unwrap_or(0),
                    exp_hidden_items
                );
                assert_eq!(
                    cache.grand_totals[&item_qtde],
                    exp_qtde_grand.finish(&view.aggregations[&item_qtde])
                );
                assert_eq!(
                    cache.grand_totals[&ped_num],
                    exp_num_grand.finish(&view.aggregations[&ped_num])
                );
            }
        }

        // Edita item para entrar/sair do filtro incrementalmente e compara com ViewCache::build do zero.
        let mut inc_cache = ViewCache::build(&doc, &view);
        let target_rid = doc.root_records[2];
        let target_item = doc.record(target_rid).unwrap().children(ped_itens)[0];
        let inv = hist
            .apply(
                &mut doc,
                Operation::Data(DataOp::SetCellValue {
                    address: CellAddress::new(target_item, item_qtde),
                    value: Value::Number(Decimal::from_i64(1)),
                }),
                "ed",
            )
            .unwrap();
        inc_cache.apply_invalidation(&doc, &view, &inv);
        let fresh = ViewCache::build(&doc, &view);
        assert_eq!(inc_cache.visible_roots, fresh.visible_roots);
        assert_eq!(inc_cache.hidden_counts, fresh.hidden_counts);
        assert_eq!(inc_cache.subtotals, fresh.subtotals);
        assert_eq!(inc_cache.grand_totals, fresh.grand_totals);
    }
}
