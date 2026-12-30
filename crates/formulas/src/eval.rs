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

//! Avaliador incremental, `EvalCache`, índice hash O(1) para `BUSCAR`/`TUDO` e execução das funções (F11–F19, F27–F33).
//!
//! Avalia células sob demanda com memoização em memória (`RwLock<EvalCacheState>`),
//! protegendo contra recursão cíclica em tempo de execução e invalidando seletivamente
//! apenas os campos dependentes no DAG (`docs/07-formulas.md`).
#![allow(clippy::too_many_arguments)]

use crate::ast::{BinaryOp, CompiledExpr, FieldRef, FormulaLocale, UnaryOp};
use crate::catalog::FuncId;
use crate::dag::DependencyGraph;
use crate::error::FormulaError;
use crate::parser::parse_formula;
use crate::translate::compile_parsed_expr;
use crate::value::{EvalValue, LookupKey};
use nestor_core::{
    CellAddress, CellOverride, ChangeInvalidation, Decimal, Document, FieldId, NaiveDate, RecordId,
    SheetId, TypeId,
};
use nestor_format::{apply_custom_format, localized_to_canonical, NumberLocale};
use nestor_i18n::Locale;
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::hash::{BuildHasherDefault, Hasher};
use std::sync::{Arc, RwLock};

thread_local! {
    static CROSS_SHEET_EVAL_DEPTH: Cell<u32> = const { Cell::new(0) };
}

const MAX_CROSS_SHEET_EVAL_DEPTH: u32 = 32;

/// Dados somente leitura de uma aba externa expostos para avaliação de fórmulas entre abas (`T41`, `T42`).
#[derive(Clone, Debug)]
pub struct ExternalSheetData {
    pub doc: Arc<Document>,
    pub data_revision: u64,
}

/// Snapshot compartilhado (`Arc`) de abas externas referenciadas por fórmulas `@X(...)`.
pub type CrossSheetSnapshot = Arc<HashMap<SheetId, ExternalSheetData>>;

#[derive(Clone, Debug)]
struct CrossLookupIndex {
    by_key: HashMap<LookupKey, Vec<RecordId>>,
}

/// Hasher rápido sem dependências externas para mapas em memória do avaliador (`[E02]`).
#[derive(Clone, Debug, Default)]
struct FastHasher(u64);

impl Hasher for FastHasher {
    #[inline]
    fn finish(&self) -> u64 {
        self.0
    }

    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = (self.0.rotate_left(5) ^ (b as u64)).wrapping_mul(0x517c_c1b7_2722_0a95);
        }
    }

    #[inline]
    fn write_u64(&mut self, i: u64) {
        self.0 = (self.0.rotate_left(5) ^ i).wrapping_mul(0x517c_c1b7_2722_0a95);
    }

    #[inline]
    fn write_u128(&mut self, i: u128) {
        self.write_u64(i as u64);
        self.write_u64((i >> 64) as u64);
    }
}

type FastMap<K, V> = HashMap<K, V, BuildHasherDefault<FastHasher>>;
type FastSet<K> = HashSet<K, BuildHasherDefault<FastHasher>>;

/// Abstração de visibilidade (desacopla `nestor-formulas` de `nestor-view`).
///
/// Permite que funções `*VISÍVEIS` (`SOMA.VISÍVEIS`, `CONTAR.VISÍVEIS`, etc.)
/// consultem apenas registros aprovados pelo filtro atual sem criar dependência
/// circular entre `nestor-formulas` e `nestor-view`.
pub trait VisibilityScope {
    fn visible_roots<'a>(&'a self, doc: &'a Document) -> &'a [RecordId];
    fn visible_children<'a>(
        &'a self,
        doc: &'a Document,
        parent_id: RecordId,
        collection_field: FieldId,
    ) -> &'a [RecordId];
}

#[derive(Copy, Clone, Debug, Default)]
pub struct AllRecordsScope;

impl VisibilityScope for AllRecordsScope {
    fn visible_roots<'a>(&'a self, doc: &'a Document) -> &'a [RecordId] {
        &doc.root_records
    }

    fn visible_children<'a>(
        &'a self,
        doc: &'a Document,
        parent_id: RecordId,
        collection_field: FieldId,
    ) -> &'a [RecordId] {
        doc.record(parent_id)
            .map(|r| r.children(collection_field))
            .unwrap_or(&[])
    }
}

type ParentScopeKey = Option<(RecordId, FieldId)>;

/// Chave interna para índices hash O(1) de `BUSCAR`/`CONT.SE`/`SOMASE`,
/// usando `Arc<str>` em textos para zero alocação por consulta repetida (`[E02]`).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum IndexKey {
    Null,
    Text(Arc<str>),
    Number(Decimal),
    Boolean(bool),
    Date(NaiveDate),
    Time(u32),
    DateTime { date: NaiveDate, seconds: u32 },
    Duration(i64),
}

const NEEDLE_TEXT_CACHE_LIMIT: usize = 4096;

impl IndexKey {
    fn intern_lower(s: &str, text_cache: &mut FastMap<String, Arc<str>>) -> Arc<str> {
        if let Some(cached) = text_cache.get(s) {
            return Arc::clone(cached);
        }
        let arc: Arc<str> = Arc::from(s.to_lowercase());
        if text_cache.len() < NEEDLE_TEXT_CACHE_LIMIT {
            text_cache.insert(s.to_owned(), Arc::clone(&arc));
        }
        arc
    }

    fn from_lookup_key(key: &LookupKey, text_cache: &mut FastMap<String, Arc<str>>) -> Self {
        match key {
            LookupKey::Null => Self::Null,
            LookupKey::Text(s) => {
                if let Some(cached) = text_cache.get(s.as_str()) {
                    Self::Text(Arc::clone(cached))
                } else {
                    let arc: Arc<str> = Arc::from(s.as_str());
                    if text_cache.len() < NEEDLE_TEXT_CACHE_LIMIT {
                        text_cache.insert(s.clone(), Arc::clone(&arc));
                    }
                    Self::Text(arc)
                }
            }
            LookupKey::Number(d) => Self::Number(*d),
            LookupKey::Boolean(b) => Self::Boolean(*b),
            LookupKey::Date(d) => Self::Date(*d),
            LookupKey::Time(t) => Self::Time(*t),
            LookupKey::DateTime { date, seconds } => Self::DateTime {
                date: *date,
                seconds: *seconds,
            },
            LookupKey::Duration(secs) => Self::Duration(*secs),
        }
    }

    fn from_eval_value(v: &EvalValue, text_cache: &mut FastMap<String, Arc<str>>) -> Option<Self> {
        match v {
            EvalValue::Null => Some(Self::Null),
            EvalValue::Text(s) => Some(Self::Text(Self::intern_lower(s, text_cache))),
            EvalValue::Number(d) => Some(Self::Number(*d)),
            EvalValue::Boolean(b) => Some(Self::Boolean(*b)),
            EvalValue::Date(d) => Some(Self::Date(*d)),
            EvalValue::Time(t) => Some(Self::Time(*t)),
            EvalValue::DateTime { date, seconds } => Some(Self::DateTime {
                date: *date,
                seconds: *seconds,
            }),
            EvalValue::Duration(secs) => Some(Self::Duration(*secs)),
            EvalValue::Error(_) | EvalValue::List(_) => None,
        }
    }

    fn from_core_value(
        v: &nestor_core::Value,
        text_cache: &mut FastMap<String, Arc<str>>,
    ) -> Option<Self> {
        match v {
            nestor_core::Value::Null => Some(Self::Null),
            nestor_core::Value::Text(s) => Some(Self::Text(Self::intern_lower(s, text_cache))),
            nestor_core::Value::Number(d) => Some(Self::Number(*d)),
            nestor_core::Value::Boolean(b) => Some(Self::Boolean(*b)),
            nestor_core::Value::Date(d) => Some(Self::Date(*d)),
            nestor_core::Value::Time(t) => Some(Self::Time(*t)),
            nestor_core::Value::DateTime { date, seconds } => Some(Self::DateTime {
                date: *date,
                seconds: *seconds,
            }),
            nestor_core::Value::Duration(secs) => Some(Self::Duration(*secs)),
            nestor_core::Value::Invalid { .. } => None,
        }
    }
}

#[derive(Clone, Debug, Default)]
struct KeyBucket {
    members: FastSet<RecordId>,
    cached_first: Option<RecordId>,
}

/// Índice invertido incremental mantido por delta de edição/inserção/exclusão (`[E02]`).
#[derive(Clone, Debug, Default)]
struct DeltaLookupIndex {
    by_key: FastMap<IndexKey, KeyBucket>,
    by_record: FastMap<RecordId, Option<IndexKey>>,
    dirty_records: FastSet<RecordId>,
    order_dirty: bool,
    lower_cache: FastMap<String, Arc<str>>,
    /// Cache direto texto bruto -> primeiro `RecordId` correspondente, invalidado em qualquer delta (`[E02]`).
    raw_text_first: FastMap<String, Option<RecordId>>,
}

/// Prefixo de `ACUMULADO` com Fenwick Tree para atualização O(log N) em edições pontuais (`[B01]`, `[E02]`).
#[derive(Clone, Debug, Default)]
struct RunningSumPrefix {
    term_numbers: Vec<Decimal>,
    fenwick: Vec<Decimal>,
    errors: BTreeMap<usize, FormulaError>,
    dirty_positions: BTreeSet<usize>,
    overflowed: bool,
}

impl RunningSumPrefix {
    #[cfg(test)]
    fn clean_prefix_len(&self) -> usize {
        self.dirty_positions
            .first()
            .copied()
            .unwrap_or(self.term_numbers.len())
    }

    fn truncate_to(&mut self, new_len: usize) {
        if new_len >= self.term_numbers.len() {
            return;
        }
        self.term_numbers.truncate(new_len);
        self.errors.split_off(&new_len);
        let kept_dirty: BTreeSet<usize> = self.dirty_positions.range(..new_len).copied().collect();
        self.dirty_positions = kept_dirty;
        self.rebuild_fenwick_from_terms();
    }

    fn rebuild_fenwick_from_terms(&mut self) {
        self.fenwick.clear();
        self.fenwick.extend_from_slice(&self.term_numbers);
        let n = self.fenwick.len();
        self.overflowed = false;
        for i in 1..=n {
            let parent = i + i.isolate_lowest_one();
            if parent <= n {
                let val = self.fenwick[i - 1];
                match self.fenwick[parent - 1].checked_add(val) {
                    Ok(sum) => self.fenwick[parent - 1] = sum,
                    Err(_) => {
                        self.overflowed = true;
                        break;
                    }
                }
            }
        }
    }

    fn fenwick_add(&mut self, idx: usize, delta: Decimal) {
        if self.overflowed || delta == Decimal::ZERO {
            return;
        }
        let n = self.fenwick.len();
        let mut i = idx + 1;
        while i <= n {
            match self.fenwick[i - 1].checked_add(delta) {
                Ok(next) => self.fenwick[i - 1] = next,
                Err(_) => {
                    self.overflowed = true;
                    return;
                }
            }
            i += i.isolate_lowest_one();
        }
    }

    fn push_term(&mut self, num: Decimal, err: Option<FormulaError>) {
        let pos = self.term_numbers.len();
        self.term_numbers.push(num);
        if let Some(e) = err {
            self.errors.insert(pos, e);
        }
        if self.overflowed {
            self.fenwick.push(Decimal::ZERO);
            return;
        }
        let i = pos + 1;
        let stop = i - i.isolate_lowest_one();
        let mut acc = num;
        let mut k = i - 1;
        while k > stop {
            match acc.checked_add(self.fenwick[k - 1]) {
                Ok(next) => acc = next,
                Err(_) => {
                    self.overflowed = true;
                    self.fenwick.push(Decimal::ZERO);
                    return;
                }
            }
            k -= k.isolate_lowest_one();
        }
        self.fenwick.push(acc);
    }

    fn update_term(&mut self, pos: usize, num: Decimal, err: Option<FormulaError>) {
        if pos >= self.term_numbers.len() {
            return;
        }
        if let Some(e) = err {
            self.errors.insert(pos, e);
        } else {
            self.errors.remove(&pos);
        }
        let old = self.term_numbers[pos];
        self.term_numbers[pos] = num;
        if old == num || self.overflowed {
            return;
        }
        match num.checked_sub(old) {
            Ok(delta) => self.fenwick_add(pos, delta),
            Err(_) => self.overflowed = true,
        }
    }

    fn prefix_sum(&self, idx: usize) -> Result<Decimal, FormulaError> {
        if !self.overflowed {
            let mut sum = Decimal::ZERO;
            let mut i = idx + 1;
            let mut ok = true;
            while i > 0 {
                match sum.checked_add(self.fenwick[i - 1]) {
                    Ok(next) => sum = next,
                    Err(_) => {
                        ok = false;
                        break;
                    }
                }
                i -= i.isolate_lowest_one();
            }
            if ok {
                return Ok(sum);
            }
        }
        // Fallback linear exato caso somas parciais do Fenwick tenham estourado o range intermediário.
        let mut sum = Decimal::ZERO;
        for &d in &self.term_numbers[..=idx] {
            sum = sum.checked_add(d).map_err(|_| FormulaError::Num)?;
        }
        Ok(sum)
    }
}

#[derive(Clone, Debug)]
struct EvalCacheState {
    dag: DependencyGraph,
    schema_built: bool,
    last_is_en: Option<bool>,
    column_exprs: FastMap<FieldId, (TypeId, String, Arc<CompiledExpr>)>,
    /// Colunas puras `=BUSCAR([campo]; TUDO(T[chave]); TUDO(T[res]))` elegíveis a invalidação por chave (`[E02]`).
    pure_all_lookups: FastMap<FieldId, (TypeId, FieldId, TypeId, FieldId, FieldId)>,
    override_exprs: HashMap<CellAddress, (TypeId, String, Arc<CompiledExpr>)>,
    override_addrs: HashSet<CellAddress>,
    values: FastMap<CellAddress, EvalValue>,
    records_by_type: HashMap<TypeId, Arc<Vec<RecordId>>>,
    lookup_indexes: FastMap<(TypeId, FieldId), DeltaLookupIndex>,
    all_agg_cache: HashMap<(FuncId, TypeId, FieldId), EvalValue>,
    running_sum_cache: HashMap<(ParentScopeKey, FieldId), RunningSumPrefix>,
    cross_sheets: CrossSheetSnapshot,
    cross_sheet_revs: HashMap<SheetId, u64>,
    cross_sheet_eval_caches: HashMap<(SheetId, u64), Arc<EvalCache>>,
    cross_all_agg_cache: HashMap<(FuncId, SheetId, TypeId, FieldId, u64), EvalValue>,
    cross_lookup_indexes: HashMap<(SheetId, TypeId, FieldId, u64), CrossLookupIndex>,
    eval_stack: Vec<CellAddress>,
    volatile_date: NaiveDate,
    volatile_time_secs: u32,
}

impl Default for EvalCacheState {
    fn default() -> Self {
        let (d, s) = NaiveDate::now_utc();
        Self {
            dag: DependencyGraph::default(),
            schema_built: false,
            last_is_en: None,
            column_exprs: FastMap::default(),
            pure_all_lookups: FastMap::default(),
            override_exprs: HashMap::new(),
            override_addrs: HashSet::new(),
            values: FastMap::default(),
            records_by_type: HashMap::new(),
            lookup_indexes: FastMap::default(),
            all_agg_cache: HashMap::new(),
            running_sum_cache: HashMap::new(),
            cross_sheets: Arc::new(HashMap::new()),
            cross_sheet_revs: HashMap::new(),
            cross_sheet_eval_caches: HashMap::new(),
            cross_all_agg_cache: HashMap::new(),
            cross_lookup_indexes: HashMap::new(),
            eval_stack: Vec::with_capacity(16),
            volatile_date: d,
            volatile_time_secs: s,
        }
    }
}

/// Cache em memória de expressões compiladas, valores avaliados e índices de busca.
///
/// Não é persistido no `.eda` v4; usa `RwLock` interno para permitir leitura/preenchimento
/// preguiçoso durante a renderização da grade sem exigir `&mut self` na UI.
#[derive(Debug, Default)]
pub struct EvalCache {
    inner: RwLock<EvalCacheState>,
}

impl Clone for EvalCache {
    fn clone(&self) -> Self {
        let st = self.inner.read().unwrap_or_else(|e| e.into_inner()).clone();
        Self {
            inner: RwLock::new(st),
        }
    }
}

impl EvalCache {
    #[must_use]
    pub fn new(doc: &Document) -> Self {
        let cache = Self::default();
        cache.rebuild_schema(doc);
        cache
    }

    /// Anexa ou atualiza o snapshot de abas externas para avaliação de fórmulas `@X(...)` (`T41`, `T42`).
    /// Retorna `true` se alguma revisão de aba externa mudou e invalidou valores em cache.
    pub fn set_cross_sheets(&self, snap: CrossSheetSnapshot) -> bool {
        let mut st = self.inner.write().unwrap_or_else(|e| e.into_inner());
        let new_revs: HashMap<SheetId, u64> = snap
            .iter()
            .map(|(&sid, ext)| (sid, ext.data_revision))
            .collect();
        if st.cross_sheet_revs == new_revs {
            st.cross_sheets = snap;
            return false;
        }
        st.cross_sheets = snap;
        st.cross_sheet_revs = new_revs.clone();
        st.values.clear();
        st.all_agg_cache.clear();
        st.running_sum_cache.clear();
        st.cross_sheet_eval_caches
            .retain(|(sid, rev), _| new_revs.get(sid) == Some(rev));
        st.cross_all_agg_cache
            .retain(|(_, sid, _, _, rev), _| new_revs.get(sid) == Some(rev));
        st.cross_lookup_indexes
            .retain(|(sid, _, _, rev), _| new_revs.get(sid) == Some(rev));
        true
    }

    pub fn rebuild_schema(&self, doc: &Document) {
        let mut st = self.inner.write().unwrap_or_else(|e| e.into_inner());
        st.dag = DependencyGraph::from_document(doc);
        st.column_exprs.clear();
        st.pure_all_lookups.clear();
        for (tid, td) in &doc.schema.types {
            for f in td.scalar_fields() {
                if let Some(canon) = &f.formula {
                    let expr = parse_formula(canon, FormulaLocale::Canonical)
                        .ok()
                        .and_then(|p| compile_parsed_expr(&p, *tid, &doc.schema).ok())
                        .unwrap_or(CompiledExpr::Error(FormulaError::Value));
                    if let CompiledExpr::Call {
                        func: FuncId::Lookup,
                        args,
                    } = &expr
                    {
                        if args.len() == 3 {
                            if let (
                                CompiledExpr::Ref(FieldRef::SameRow(needle_fid)),
                                Some((key_tid, key_fid)),
                                Some((res_tid, res_fid)),
                            ) = (&args[0], all_expr_ids(&args[1]), all_expr_ids(&args[2]))
                            {
                                if key_tid == res_tid {
                                    st.pure_all_lookups.insert(
                                        f.id,
                                        (*tid, *needle_fid, key_tid, key_fid, res_fid),
                                    );
                                }
                            }
                        }
                    }
                    st.column_exprs
                        .insert(f.id, (*tid, canon.clone(), Arc::new(expr)));
                }
            }
        }
        st.override_exprs.clear();
        st.override_addrs = doc
            .cell_overrides
            .iter()
            .filter_map(|(a, o)| matches!(o, CellOverride::Formula(_)).then_some(*a))
            .collect();
        st.values.clear();
        st.records_by_type.clear();
        st.lookup_indexes.clear();
        st.all_agg_cache.clear();
        st.running_sum_cache.clear();
        st.schema_built = true;
    }

    pub fn refresh_volatiles(&self) {
        let mut st = self.inner.write().unwrap_or_else(|e| e.into_inner());
        let (d, s) = NaiveDate::now_utc();
        st.volatile_date = d;
        st.volatile_time_secs = s;
        let volatile_cols: HashSet<FieldId> = st.dag.volatile_columns().into_iter().collect();
        if !volatile_cols.is_empty() {
            let trans: HashSet<FieldId> = st
                .dag
                .transitive_dependents(&volatile_cols.iter().copied().collect::<Vec<_>>())
                .into_iter()
                .collect();
            st.values.retain(|addr, _| {
                !volatile_cols.contains(&addr.field_id) && !trans.contains(&addr.field_id)
            });
            st.all_agg_cache
                .retain(|&(_, _, fid), _| !volatile_cols.contains(&fid) && !trans.contains(&fid));
            st.running_sum_cache
                .retain(|&(_, fid), _| !volatile_cols.contains(&fid) && !trans.contains(&fid));
        }
    }

    #[must_use]
    pub fn dag(&self) -> DependencyGraph {
        self.inner
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .dag
            .clone()
    }

    #[must_use]
    pub fn is_calculated_field(&self, field_id: FieldId) -> bool {
        self.inner
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .column_exprs
            .contains_key(&field_id)
    }

    /// Invalida caches seletivamente conforme a operação aplicada e retorna campos calculados afetados.
    pub fn invalidate_on_change(&self, doc: &Document, inv: &ChangeInvalidation) -> Vec<FieldId> {
        if inv.schema_changed {
            self.rebuild_schema(doc);
            let st = self.inner.read().unwrap_or_else(|e| e.into_inner());
            return st.column_exprs.keys().copied().collect();
        }

        let mut st = self.inner.write().unwrap_or_else(|e| e.into_inner());
        if !st.schema_built {
            drop(st);
            self.rebuild_schema(doc);
            return self
                .inner
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .column_exprs
                .keys()
                .copied()
                .collect();
        }

        if inv.full_rebuild {
            st.values.clear();
            st.records_by_type.clear();
            st.all_agg_cache.clear();
            st.running_sum_cache.clear();
            st.override_exprs.clear();
            st.override_addrs = doc
                .cell_overrides
                .iter()
                .filter_map(|(a, o)| matches!(o, CellOverride::Formula(_)).then_some(*a))
                .collect();

            // Preserva índices de BUSCAR(TUDO) para campos que não dependem de posição/escopo global,
            // marcando apenas ordem física como suja para reavaliar cached_first sob demanda (`[E02]`).
            let global_or_pos_cols: HashSet<FieldId> = {
                let seeds: Vec<FieldId> = st
                    .dag
                    .meta
                    .iter()
                    .filter(|(_, m)| {
                        !m.all_blocks.is_empty()
                            || !m.same_parent_blocks.is_empty()
                            || m.uses_sibling_position
                    })
                    .map(|(fid, _)| *fid)
                    .collect();
                let mut set: HashSet<FieldId> = seeds.iter().copied().collect();
                for d in st.dag.transitive_dependents(&seeds) {
                    set.insert(d);
                }
                set
            };
            st.lookup_indexes
                .retain(|(_, kfid), _| !global_or_pos_cols.contains(kfid));
            for (&(tid, _), idx) in &mut st.lookup_indexes {
                idx.order_dirty = true;
                for &(rec_tid, rid) in inv
                    .inserted_records
                    .iter()
                    .chain(inv.removed_records.iter())
                {
                    if rec_tid == tid {
                        idx.dirty_records.insert(rid);
                    }
                }
            }
            return st.column_exprs.keys().copied().collect();
        }

        let touched_parent_keys: HashSet<ParentScopeKey> = inv
            .touched_collections
            .iter()
            .map(|&(pid_opt, cfid)| pid_opt.map(|p| (p, cfid)))
            .collect();
        if !inv.removed_records.is_empty() {
            let removed_set: HashSet<RecordId> =
                inv.removed_records.iter().map(|&(_, r)| r).collect();
            st.values.retain(|a, _| !removed_set.contains(&a.record_id));
            st.override_exprs
                .retain(|a, _| !removed_set.contains(&a.record_id));
            st.override_addrs
                .retain(|a| !removed_set.contains(&a.record_id));
        }
        if !inv.touched_collections.is_empty()
            || !inv.inserted_records.is_empty()
            || !inv.removed_records.is_empty()
            || inv.touched_root_index.is_some()
        {
            st.records_by_type.clear();
            st.all_agg_cache.clear();
        }

        // Se alguma célula com fórmula por célula (`cell_overrides`) foi criada, alterada ou removida, atualiza o DAG.
        let overrides_touched = if inv.touched_fields.is_empty() {
            !inv.touched_records.is_empty()
                && st
                    .override_addrs
                    .iter()
                    .any(|a| inv.touched_records.contains(&a.record_id))
        } else {
            inv.touched_records.iter().any(|&rid| {
                inv.touched_fields.iter().any(|&fid| {
                    let addr = CellAddress::new(rid, fid);
                    doc.cell_overrides.contains_key(&addr) || st.override_addrs.contains(&addr)
                })
            })
        };
        if overrides_touched {
            st.dag = DependencyGraph::from_document(doc);
            st.override_addrs = doc
                .cell_overrides
                .iter()
                .filter_map(|(a, o)| matches!(o, CellOverride::Formula(_)).then_some(*a))
                .collect();
        }

        let mut all_affected_fields: Vec<FieldId> = inv.touched_fields.clone();
        let trans = st.dag.transitive_dependents(&inv.touched_fields);
        for fid in trans {
            if !all_affected_fields.contains(&fid) {
                all_affected_fields.push(fid);
            }
        }

        if !inv.inserted_records.is_empty() || !inv.removed_records.is_empty() {
            let mut structural_types: HashSet<TypeId> = HashSet::new();
            for &(tid, _) in inv
                .inserted_records
                .iter()
                .chain(inv.removed_records.iter())
            {
                structural_types.insert(tid);
            }
            let block_seeds: Vec<FieldId> = st
                .dag
                .meta
                .iter()
                .filter(|(_, m)| {
                    structural_types
                        .iter()
                        .any(|tid| m.all_blocks.contains(tid) || m.same_parent_blocks.contains(tid))
                })
                .map(|(fid, _)| *fid)
                .collect();
            for fid in &block_seeds {
                if !all_affected_fields.contains(fid) {
                    all_affected_fields.push(*fid);
                }
            }
            for dep in st.dag.transitive_dependents(&block_seeds) {
                if !all_affected_fields.contains(&dep) {
                    all_affected_fields.push(dep);
                }
            }
        }

        // Campos de coleção tocados também invalidam quem depende da coleção.
        if !inv.touched_collections.is_empty() || inv.touched_root_index.is_some() {
            let mut coll_fids: Vec<FieldId> =
                inv.touched_collections.iter().map(|(_, f)| *f).collect();
            if inv.touched_root_index.is_some() {
                for fid in st
                    .dag
                    .sibling_position_columns_for_type(&doc.schema, doc.schema.root_type)
                {
                    if !all_affected_fields.contains(&fid) {
                        all_affected_fields.push(fid);
                    }
                    coll_fids.push(fid);
                }
            }
            let coll_trans = st.dag.transitive_dependents(&coll_fids);
            for fid in coll_trans {
                if !all_affected_fields.contains(&fid) {
                    all_affected_fields.push(fid);
                }
            }
            for &(_, cfid) in &inv.touched_collections {
                if let Some((_, f)) = doc.schema.find_field(cfid) {
                    if let Some(child_tid) = f.list_item_type() {
                        for pfid in st
                            .dag
                            .sibling_position_columns_for_type(&doc.schema, child_tid)
                        {
                            if !all_affected_fields.contains(&pfid) {
                                all_affected_fields.push(pfid);
                            }
                            for d in st.dag.transitive_dependents(&[pfid]) {
                                if !all_affected_fields.contains(&d) {
                                    all_affected_fields.push(d);
                                }
                            }
                        }
                    }
                }
            }
        }

        // Remove overrides alterados para recompilação preguiçosa e invalida cache de valores afetados.
        let affected_set: HashSet<FieldId> = all_affected_fields.iter().copied().collect();
        if overrides_touched {
            st.all_agg_cache.clear();
            st.running_sum_cache.clear();
        } else if !affected_set.is_empty() {
            st.all_agg_cache
                .retain(|&(_, _, fid), _| !affected_set.contains(&fid));
        }
        for &rid in &inv.touched_records {
            for &fid in &inv.touched_fields {
                st.override_exprs.remove(&CellAddress::new(rid, fid));
            }
        }

        // Invalida registros tocados + cadeia de ancestrais + índices afetados por bloco pai.
        let mut touched_ancestors: HashSet<RecordId> = HashSet::new();
        for &rid in &inv.touched_records {
            let mut cur = Some(rid);
            let mut guard = 0usize;
            while let Some(id) = cur {
                touched_ancestors.insert(id);
                cur = doc.record(id).and_then(|r| r.parent.map(|(p, _)| p));
                guard += 1;
                if guard > 64 {
                    break;
                }
            }
        }
        for (pid_opt, _) in &inv.touched_collections {
            let mut cur = *pid_opt;
            let mut guard = 0usize;
            while let Some(id) = cur {
                touched_ancestors.insert(id);
                cur = doc.record(id).and_then(|r| r.parent.map(|(p, _)| p));
                guard += 1;
                if guard > 64 {
                    break;
                }
            }
        }

        let mut min_touched_idx_by_parent: HashMap<ParentScopeKey, usize> = HashMap::new();
        let mut touched_positions_by_parent: HashMap<ParentScopeKey, Vec<usize>> = HashMap::new();
        for &rid in &touched_ancestors {
            if let Some((parent_opt, idx)) = doc.record_position_in_parent(rid) {
                min_touched_idx_by_parent
                    .entry(parent_opt)
                    .and_modify(|m| *m = (*m).min(idx))
                    .or_insert(idx);
                touched_positions_by_parent
                    .entry(parent_opt)
                    .or_default()
                    .push(idx);
            }
        }
        for &pkey in &touched_parent_keys {
            min_touched_idx_by_parent.insert(pkey, 0);
        }
        if let Some(root_idx) = inv.touched_root_index {
            min_touched_idx_by_parent
                .entry(None)
                .and_modify(|m| *m = (*m).min(root_idx))
                .or_insert(root_idx);
        }

        let global_seeds: Vec<FieldId> = st
            .dag
            .meta
            .iter()
            .filter(|(_, m)| !m.all_blocks.is_empty())
            .map(|(fid, _)| *fid)
            .collect();
        let mut global_fids: HashSet<FieldId> = global_seeds.iter().copied().collect();
        for dep in st.dag.transitive_dependents(&global_seeds) {
            global_fids.insert(dep);
        }

        let same_parent_seeds: Vec<FieldId> = st
            .dag
            .meta
            .iter()
            .filter(|(_, m)| !m.same_parent_blocks.is_empty())
            .map(|(fid, _)| *fid)
            .collect();
        let mut same_parent_fids: HashSet<FieldId> = same_parent_seeds.iter().copied().collect();
        for dep in st.dag.transitive_dependents(&same_parent_seeds) {
            same_parent_fids.insert(dep);
        }

        let sibling_pos_seeds: Vec<FieldId> = st
            .dag
            .meta
            .iter()
            .filter(|(_, m)| m.uses_sibling_position)
            .map(|(fid, _)| *fid)
            .collect();
        let mut sibling_pos_fids: HashSet<FieldId> = sibling_pos_seeds.iter().copied().collect();
        for dep in st.dag.transitive_dependents(&sibling_pos_seeds) {
            sibling_pos_fids.insert(dep);
        }

        let sibling_count_seeds: Vec<FieldId> = st
            .dag
            .meta
            .iter()
            .filter(|(_, m)| m.uses_sibling_count)
            .map(|(fid, _)| *fid)
            .collect();
        let mut sibling_count_fids: HashSet<FieldId> =
            sibling_count_seeds.iter().copied().collect();
        for dep in st.dag.transitive_dependents(&sibling_count_seeds) {
            sibling_count_fids.insert(dep);
        }

        // Descendentes que dependem de campo alterado em ancestral via `ancestral[campo]`.
        let touched_types: HashSet<TypeId> = touched_ancestors
            .iter()
            .filter_map(|rid| doc.record(*rid).map(|r| r.type_id))
            .collect();
        let descendant_dependent_fids: HashSet<FieldId> = affected_set
            .iter()
            .copied()
            .filter(|fid| {
                st.column_exprs
                    .get(fid)
                    .is_some_and(|(tid, _, _)| !touched_types.contains(tid))
            })
            .collect();
        let has_override_descendant = doc.schema.types.len() > 1
            && st
                .override_addrs
                .iter()
                .any(|a| affected_set.contains(&a.field_id));

        let structural_collection_change = !inv.touched_collections.is_empty()
            || inv.touched_root_index.is_some()
            || !inv.inserted_records.is_empty()
            || !inv.removed_records.is_empty();

        // Identifica colunas `=BUSCAR([campo]; TUDO(T[chave]); TUDO(T[res]))` elegíveis à invalidação
        // seletiva apenas dos registros afetados e das chaves cujo primeiro representante mudou (`[E02]`).
        let mut selective_lookup_evictions: Vec<(Vec<FieldId>, FastSet<RecordId>)> = Vec::new();
        let mut selective_lookup_fields: FastSet<FieldId> = FastSet::default();
        let non_selective_global_seeds: Vec<FieldId> = st
            .dag
            .meta
            .iter()
            .filter(|(fid, m)| !m.all_blocks.is_empty() && !st.pure_all_lookups.contains_key(fid))
            .map(|(fid, _)| *fid)
            .collect();
        let mut non_selective_global_fids: FastSet<FieldId> =
            non_selective_global_seeds.iter().copied().collect();
        for dep in st.dag.transitive_dependents(&non_selective_global_seeds) {
            non_selective_global_fids.insert(dep);
        }

        if !structural_collection_change
            && !overrides_touched
            && !has_override_descendant
            && touched_ancestors.len() <= 64
        {
            let mut lower_scratch: FastMap<String, Arc<str>> = FastMap::default();
            for (&lookup_fid, &(col_tid, needle_fid, target_tid, key_fid, res_fid)) in
                &st.pure_all_lookups
            {
                if !affected_set.contains(&lookup_fid)
                    || selective_lookup_fields.contains(&lookup_fid)
                {
                    continue;
                }
                let key_changed = affected_set.contains(&key_fid);
                let res_changed = affected_set.contains(&res_fid);
                if (key_changed || res_changed) && (col_tid != target_tid || needle_fid != key_fid)
                {
                    continue;
                }
                if non_selective_global_fids.contains(&needle_fid)
                    || same_parent_fids.contains(&needle_fid)
                    || sibling_pos_fids.contains(&needle_fid)
                    || sibling_count_fids.contains(&needle_fid)
                    || descendant_dependent_fids.contains(&needle_fid)
                {
                    continue;
                }
                if key_changed
                    && (st.column_exprs.contains_key(&key_fid)
                        || non_selective_global_fids.contains(&key_fid)
                        || same_parent_fids.contains(&key_fid)
                        || sibling_pos_fids.contains(&key_fid)
                        || sibling_count_fids.contains(&key_fid)
                        || descendant_dependent_fids.contains(&key_fid))
                {
                    continue;
                }
                if res_changed
                    && (non_selective_global_fids.contains(&res_fid)
                        || same_parent_fids.contains(&res_fid)
                        || sibling_pos_fids.contains(&res_fid)
                        || sibling_count_fids.contains(&res_fid)
                        || descendant_dependent_fids.contains(&res_fid))
                {
                    continue;
                }
                if st.override_addrs.iter().any(|a| {
                    a.field_id == needle_fid || a.field_id == key_fid || a.field_id == res_fid
                }) {
                    continue;
                }
                let trans_deps = st.dag.transitive_dependents(&[lookup_fid]);
                let deps_compatible = trans_deps.iter().all(|dep| {
                    st.column_exprs
                        .get(dep)
                        .is_some_and(|(dt, _, _)| *dt == col_tid)
                        && !non_selective_global_fids.contains(dep)
                        && !same_parent_fids.contains(dep)
                        && !sibling_pos_fids.contains(dep)
                        && !sibling_count_fids.contains(dep)
                        && !descendant_dependent_fids.contains(dep)
                });
                if !deps_compatible {
                    continue;
                }

                let mut evict_rids: FastSet<RecordId> = FastSet::default();
                for &rid in &touched_ancestors {
                    if doc.record(rid).is_some_and(|r| r.type_id == col_tid) {
                        evict_rids.insert(rid);
                    }
                }

                if key_changed || res_changed {
                    let Some(idx) = st.lookup_indexes.get(&(target_tid, key_fid)) else {
                        continue;
                    };
                    if idx.order_dirty || !idx.dirty_records.is_empty() {
                        continue;
                    }
                    let mut dirty_keys: Vec<IndexKey> = Vec::new();
                    let mut override_bail = false;
                    for &rid in &touched_ancestors {
                        let Some(rec) = doc.record(rid) else {
                            continue;
                        };
                        if rec.type_id != target_tid {
                            continue;
                        }
                        if key_changed {
                            if doc
                                .cell_overrides
                                .contains_key(&CellAddress::new(rid, key_fid))
                            {
                                override_bail = true;
                                break;
                            }
                            if let Some(Some(old_k)) = idx.by_record.get(&rid) {
                                let affects_old = idx.by_key.get(old_k).is_none_or(|b| {
                                    b.cached_first.is_none() || b.cached_first == Some(rid)
                                });
                                if affects_old {
                                    dirty_keys.push(old_k.clone());
                                }
                            }
                            if let Some(new_k) = IndexKey::from_core_value(
                                doc.cell_value(CellAddress::new(rid, key_fid)),
                                &mut lower_scratch,
                            ) {
                                let affects_new = idx.by_key.get(&new_k).is_none_or(|b| {
                                    b.cached_first.is_none_or(|first| {
                                        !cmp_phys_order(doc, first, rid).is_lt()
                                    })
                                });
                                if affects_new {
                                    dirty_keys.push(new_k);
                                }
                            }
                        } else if res_changed {
                            if let Some(Some(cur_k)) = idx.by_record.get(&rid) {
                                let affects_cur = idx.by_key.get(cur_k).is_none_or(|b| {
                                    b.cached_first.is_none() || b.cached_first == Some(rid)
                                });
                                if affects_cur {
                                    dirty_keys.push(cur_k.clone());
                                }
                            }
                        }
                    }
                    if override_bail {
                        continue;
                    }
                    for dk in dirty_keys {
                        if let Some(bucket) = idx.by_key.get(&dk) {
                            evict_rids.extend(bucket.members.iter().copied());
                        }
                    }
                }

                let mut fields = Vec::with_capacity(1 + trans_deps.len());
                fields.push(lookup_fid);
                selective_lookup_fields.insert(lookup_fid);
                for dep in trans_deps {
                    if selective_lookup_fields.insert(dep) {
                        fields.push(dep);
                    }
                }
                selective_lookup_evictions.push((fields, evict_rids));
            }
        }

        // Atualiza `lookup_indexes` apenas por delta (ou descarta só se o campo chave depender de escopo global/posicional/ancestral) (`[E02]`).
        st.lookup_indexes.retain(|&(_, kfid), _| {
            if overrides_touched && (affected_set.contains(&kfid) || global_fids.contains(&kfid)) {
                return false;
            }
            !(affected_set.contains(&kfid)
                && (global_fids.contains(&kfid)
                    || descendant_dependent_fids.contains(&kfid)
                    || sibling_pos_fids.contains(&kfid)
                    || same_parent_fids.contains(&kfid)))
        });
        for (&(tid, kfid), idx) in &mut st.lookup_indexes {
            for &(rec_tid, rid) in &inv.inserted_records {
                if rec_tid == tid {
                    idx.dirty_records.insert(rid);
                }
            }
            for &(rec_tid, rid) in &inv.removed_records {
                if rec_tid == tid {
                    idx.dirty_records.insert(rid);
                }
            }
            if affected_set.contains(&kfid) {
                for &rid in &touched_ancestors {
                    if doc.record(rid).is_some_and(|r| r.type_id == tid) {
                        idx.dirty_records.insert(rid);
                    }
                }
            }
        }

        if !overrides_touched
            && (!affected_set.is_empty()
                || !touched_parent_keys.is_empty()
                || inv.touched_root_index.is_some())
        {
            st.running_sum_cache.retain(|&(parent_opt, fid), prefix| {
                if touched_parent_keys.contains(&parent_opt) {
                    return false;
                }
                if parent_opt.is_none() && inv.touched_root_index.is_some() {
                    let min_idx = min_touched_idx_by_parent.get(&None).copied().unwrap_or(0);
                    if min_idx == 0 {
                        return false;
                    }
                    prefix.truncate_to(min_idx);
                    return true;
                }
                if !affected_set.contains(&fid) {
                    return true;
                }
                if global_fids.contains(&fid)
                    || descendant_dependent_fids.contains(&fid)
                    || same_parent_fids.contains(&fid)
                {
                    return false;
                }
                if structural_collection_change {
                    if let Some(&min_idx) = min_touched_idx_by_parent.get(&parent_opt) {
                        if min_idx == 0 {
                            return false;
                        }
                        prefix.truncate_to(min_idx);
                    }
                } else if let Some(positions) = touched_positions_by_parent.get(&parent_opt) {
                    for &pos in positions {
                        if pos < prefix.term_numbers.len() {
                            prefix.dirty_positions.insert(pos);
                        }
                    }
                } else if let Some(&min_idx) = min_touched_idx_by_parent.get(&parent_opt) {
                    if min_idx == 0 {
                        return false;
                    }
                    prefix.truncate_to(min_idx);
                }
                true
            });
        }

        let affected_global_or_desc = has_override_descendant
            || affected_set.iter().any(|fid| {
                !selective_lookup_fields.contains(fid)
                    && (global_fids.contains(fid) || descendant_dependent_fids.contains(fid))
            });
        let affected_sibling_fids: Vec<FieldId> = affected_set
            .iter()
            .copied()
            .filter(|fid| sibling_pos_fids.contains(fid) || same_parent_fids.contains(fid))
            .collect();

        let small_direct_removal = if !structural_collection_change
            && !affected_global_or_desc
            && touched_ancestors.len() <= 64
        {
            if affected_sibling_fids.is_empty() {
                Some(0usize)
            } else {
                let mut est = 0usize;
                for (&parent_opt, &min_idx) in &min_touched_idx_by_parent {
                    let sib_len = match parent_opt {
                        Some((pid, cfid)) => {
                            doc.record(pid).map(|p| p.children(cfid).len()).unwrap_or(0)
                        }
                        None => doc.root_records.len(),
                    };
                    let span = sib_len.saturating_sub(min_idx);
                    let has_same_parent = affected_sibling_fids
                        .iter()
                        .any(|fid| same_parent_fids.contains(fid));
                    let count_per_fid = if has_same_parent { sib_len } else { span };
                    est = est.saturating_add(count_per_fid * affected_sibling_fids.len());
                }
                (est <= 256).then_some(est)
            }
        } else {
            None
        };

        if small_direct_removal.is_some() {
            for &rid in &touched_ancestors {
                for &fid in &affected_set {
                    if !selective_lookup_fields.contains(&fid) {
                        st.values.remove(&CellAddress::new(rid, fid));
                    }
                }
            }
            if !affected_sibling_fids.is_empty() {
                for (&parent_opt, &min_idx) in &min_touched_idx_by_parent {
                    let sibs: &[RecordId] = match parent_opt {
                        Some((pid, cfid)) => {
                            doc.record(pid).map(|p| p.children(cfid)).unwrap_or(&[])
                        }
                        None => &doc.root_records,
                    };
                    for &fid in &affected_sibling_fids {
                        let start = if same_parent_fids.contains(&fid) {
                            0
                        } else {
                            min_idx
                        };
                        for &sid in sibs.get(start..).unwrap_or(&[]) {
                            st.values.remove(&CellAddress::new(sid, fid));
                        }
                    }
                }
            }
            for (fields, evict_rids) in &selective_lookup_evictions {
                for &rid in evict_rids {
                    for &fid in fields {
                        st.values.remove(&CellAddress::new(rid, fid));
                    }
                }
            }
        } else {
            let mut selective_by_field: FastMap<FieldId, usize> = FastMap::default();
            for (group_idx, (fields, _)) in selective_lookup_evictions.iter().enumerate() {
                for &fid in fields {
                    selective_by_field.insert(fid, group_idx);
                }
            }
            st.values.retain(|addr, _| {
                if !affected_set.contains(&addr.field_id) {
                    return true;
                }
                if let Some(&group_idx) = selective_by_field.get(&addr.field_id) {
                    return !selective_lookup_evictions[group_idx]
                        .1
                        .contains(&addr.record_id);
                }
                if has_override_descendant
                    || global_fids.contains(&addr.field_id)
                    || descendant_dependent_fids.contains(&addr.field_id)
                {
                    return false;
                }
                if same_parent_fids.contains(&addr.field_id)
                    || sibling_pos_fids.contains(&addr.field_id)
                {
                    let Some(rec) = doc.record(addr.record_id) else {
                        return false;
                    };
                    let Some(&min_idx) = min_touched_idx_by_parent.get(&rec.parent) else {
                        return !touched_ancestors.contains(&addr.record_id);
                    };
                    if same_parent_fids.contains(&addr.field_id)
                        || touched_parent_keys.contains(&rec.parent)
                        || (rec.parent.is_none()
                            && inv.touched_root_index.is_some()
                            && sibling_count_fids.contains(&addr.field_id))
                    {
                        return false;
                    }
                    return doc
                        .record_position_in_parent(addr.record_id)
                        .is_some_and(|(_, pos)| pos < min_idx);
                }
                !touched_ancestors.contains(&addr.record_id)
            });
        }

        all_affected_fields
            .into_iter()
            .filter(|fid| st.column_exprs.contains_key(fid))
            .collect()
    }

    pub fn invalidate_visible_dependents(&self) {
        let mut st = self.inner.write().unwrap_or_else(|e| e.into_inner());
        let vis_cols = st.dag.visible_scope_columns();
        if vis_cols.is_empty() {
            return;
        }
        let mut all: HashSet<FieldId> = vis_cols.iter().copied().collect();
        for fid in st.dag.transitive_dependents(&vis_cols) {
            all.insert(fid);
        }
        st.values.retain(|addr, _| !all.contains(&addr.field_id));
        st.running_sum_cache
            .retain(|&(_, fid), _| !all.contains(&fid));
        st.all_agg_cache
            .retain(|&(_, _, fid), _| !all.contains(&fid));
    }

    #[cfg(test)]
    #[must_use]
    pub fn has_cached_all_agg(&self) -> bool {
        !self
            .inner
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .all_agg_cache
            .is_empty()
    }

    #[cfg(test)]
    #[must_use]
    pub fn has_cached_running_sum(&self) -> bool {
        !self
            .inner
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .running_sum_cache
            .is_empty()
    }

    #[cfg(test)]
    #[must_use]
    pub fn running_sum_prefix_len(
        &self,
        parent: Option<(RecordId, FieldId)>,
        fid: FieldId,
    ) -> usize {
        self.inner
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .running_sum_cache
            .get(&(parent, fid))
            .map(RunningSumPrefix::clean_prefix_len)
            .unwrap_or(0)
    }

    #[cfg(test)]
    #[must_use]
    pub fn cached_value_count(&self) -> usize {
        self.inner
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .values
            .len()
    }

    #[cfg(test)]
    #[must_use]
    pub fn has_cached_value(&self, addr: &CellAddress) -> bool {
        self.inner
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .values
            .contains_key(addr)
    }

    #[cfg(test)]
    #[must_use]
    pub fn has_lookup_index(&self, target_type: TypeId, key_field: FieldId) -> bool {
        self.inner
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .lookup_indexes
            .contains_key(&(target_type, key_field))
    }

    /// Avalia uma célula usando cache de leitura compartilhada primeiro.
    #[must_use]
    pub fn eval_cell(
        &self,
        doc: &Document,
        scope: &dyn VisibilityScope,
        addr: CellAddress,
        is_en: bool,
    ) -> EvalValue {
        // Fast path com read lock para células simples ou já cacheadas.
        {
            let st = self.inner.read().unwrap_or_else(|e| e.into_inner());
            if st.schema_built && st.last_is_en == Some(is_en) {
                if let Some(cached) = st.values.get(&addr) {
                    return cached.clone();
                }
                let has_override = doc.cell_overrides.contains_key(&addr);
                let is_calc = st.column_exprs.contains_key(&addr.field_id);
                if !has_override && !is_calc {
                    return EvalValue::from_core_value(doc.cell_value(addr));
                }
            }
        }

        let mut st = self.inner.write().unwrap_or_else(|e| e.into_inner());
        if !st.schema_built {
            drop(st);
            self.rebuild_schema(doc);
            st = self.inner.write().unwrap_or_else(|e| e.into_inner());
        }
        if st.last_is_en != Some(is_en) {
            st.values.clear();
            st.lookup_indexes.clear();
            st.all_agg_cache.clear();
            st.running_sum_cache.clear();
            st.last_is_en = Some(is_en);
        }
        let mut stack = std::mem::take(&mut st.eval_stack);
        stack.clear();
        let res = eval_cell_inner(&mut st, doc, scope, addr, is_en, &mut stack);
        st.eval_stack = stack;
        res
    }

    /// Avalia uma expressão canônica pré-compilada no contexto de `record_id`
    /// sem poluir o cache de células (usado em regras de formatação condicional).
    #[must_use]
    pub fn eval_compiled_expr(
        &self,
        doc: &Document,
        scope: &dyn VisibilityScope,
        record_id: RecordId,
        expr: &CompiledExpr,
        is_en: bool,
    ) -> EvalValue {
        let mut st = self.inner.write().unwrap_or_else(|e| e.into_inner());
        if !st.schema_built {
            drop(st);
            self.rebuild_schema(doc);
            st = self.inner.write().unwrap_or_else(|e| e.into_inner());
        }
        if st.last_is_en != Some(is_en) {
            st.values.clear();
            st.lookup_indexes.clear();
            st.all_agg_cache.clear();
            st.running_sum_cache.clear();
            st.last_is_en = Some(is_en);
        }
        let mut stack = std::mem::take(&mut st.eval_stack);
        stack.clear();
        let res = eval_expr(&mut st, doc, scope, record_id, expr, is_en, &mut stack);
        st.eval_stack = stack;
        res
    }
}

/// Compila uma fórmula canônica (`@F`/`@B`/`@C`) para o bloco `type_id`.
#[must_use]
pub fn compile_canonical_expr(
    canon: &str,
    type_id: TypeId,
    schema: &nestor_core::Schema,
) -> CompiledExpr {
    parse_formula(canon, FormulaLocale::Canonical)
        .ok()
        .and_then(|p| compile_parsed_expr(&p, type_id, schema).ok())
        .unwrap_or(CompiledExpr::Error(FormulaError::Value))
}

fn eval_cell_inner(
    st: &mut EvalCacheState,
    doc: &Document,
    scope: &dyn VisibilityScope,
    addr: CellAddress,
    is_en: bool,
    stack: &mut Vec<CellAddress>,
) -> EvalValue {
    if !doc.cell_overrides.is_empty() {
        if let Some(ovr) = doc.cell_overrides.get(&addr) {
            match ovr {
                CellOverride::Literal(v) => return EvalValue::from_core_value(v),
                CellOverride::Formula(canon) => {
                    if stack.contains(&addr) {
                        return EvalValue::Error(FormulaError::Cycle);
                    }
                    let rec_tid = doc
                        .record(addr.record_id)
                        .map(|r| r.type_id)
                        .unwrap_or(doc.schema.root_type);
                    let expr = if let Some((cached_tid, cached_canon, ex)) =
                        st.override_exprs.get(&addr)
                    {
                        if *cached_tid == rec_tid && cached_canon == canon {
                            if let Some(cached) = st.values.get(&addr) {
                                return cached.clone();
                            }
                            Arc::clone(ex)
                        } else {
                            let compiled = Arc::new(
                                parse_formula(canon, FormulaLocale::Canonical)
                                    .ok()
                                    .and_then(|p| {
                                        compile_parsed_expr(&p, rec_tid, &doc.schema).ok()
                                    })
                                    .unwrap_or(CompiledExpr::Error(FormulaError::Value)),
                            );
                            st.override_exprs
                                .insert(addr, (rec_tid, canon.clone(), Arc::clone(&compiled)));
                            compiled
                        }
                    } else {
                        let compiled = Arc::new(
                            parse_formula(canon, FormulaLocale::Canonical)
                                .ok()
                                .and_then(|p| compile_parsed_expr(&p, rec_tid, &doc.schema).ok())
                                .unwrap_or(CompiledExpr::Error(FormulaError::Value)),
                        );
                        st.override_exprs
                            .insert(addr, (rec_tid, canon.clone(), Arc::clone(&compiled)));
                        compiled
                    };
                    stack.push(addr);
                    let val = eval_expr(st, doc, scope, addr.record_id, &expr, is_en, stack);
                    stack.pop();
                    st.values.insert(addr, val.clone());
                    return val;
                }
            }
        }
    }

    if let Some(cached) = st.values.get(&addr) {
        return cached.clone();
    }

    let Some(expr) = st
        .column_exprs
        .get(&addr.field_id)
        .map(|(_, _, e)| Arc::clone(e))
    else {
        return EvalValue::from_core_value(doc.cell_value(addr));
    };

    if stack.contains(&addr) {
        return EvalValue::Error(FormulaError::Cycle);
    }
    stack.push(addr);
    let val = eval_expr(st, doc, scope, addr.record_id, &expr, is_en, stack);
    stack.pop();
    st.values.insert(addr, val.clone());
    val
}

fn eval_expr(
    st: &mut EvalCacheState,
    doc: &Document,
    scope: &dyn VisibilityScope,
    record_id: RecordId,
    expr: &CompiledExpr,
    is_en: bool,
    stack: &mut Vec<CellAddress>,
) -> EvalValue {
    match expr {
        CompiledExpr::Number(d) => EvalValue::Number(*d),
        CompiledExpr::Text(s) => EvalValue::Text(s.clone()),
        CompiledExpr::Boolean(b) => EvalValue::Boolean(*b),
        CompiledExpr::Error(e) => EvalValue::Error(*e),
        CompiledExpr::AllUnresolved
        | CompiledExpr::AllCrossSheetUnresolved
        | CompiledExpr::SameParentUnresolved => EvalValue::Error(FormulaError::Ref),
        CompiledExpr::Ref(r) => eval_field_ref(st, doc, scope, record_id, r, is_en, false, stack),
        CompiledExpr::AllCrossSheet {
            sheet_id,
            target_type,
            field_id,
        } => match eval_cross_sheet_column(st, *sheet_id, *target_type, *field_id, is_en) {
            Ok(list) => EvalValue::List(list),
            Err(err) => EvalValue::Error(err),
        },
        CompiledExpr::All {
            target_type,
            field_id,
        } => {
            let rids = ensure_records_by_type(st, doc, *target_type);
            let mut out = Vec::with_capacity(rids.len());
            for &rid in rids.iter() {
                out.push(eval_cell_inner(
                    st,
                    doc,
                    scope,
                    CellAddress::new(rid, *field_id),
                    is_en,
                    stack,
                ));
            }
            EvalValue::List(out)
        }
        CompiledExpr::SameParent {
            target_type,
            field_id,
        } => eval_same_parent(
            st,
            doc,
            scope,
            record_id,
            *target_type,
            *field_id,
            is_en,
            false,
            stack,
        ),
        CompiledExpr::Unary { op, expr } => {
            let v = eval_expr(st, doc, scope, record_id, expr, is_en, stack);
            match v {
                EvalValue::Error(e) => EvalValue::Error(e),
                EvalValue::Null => EvalValue::Number(Decimal::ZERO),
                EvalValue::Number(d) => match op {
                    UnaryOp::Plus => EvalValue::Number(d),
                    UnaryOp::Minus => Decimal::ZERO
                        .checked_sub(d)
                        .map(EvalValue::Number)
                        .unwrap_or(EvalValue::Error(FormulaError::Num)),
                },
                EvalValue::Duration(secs) => match op {
                    UnaryOp::Plus => EvalValue::Duration(secs),
                    UnaryOp::Minus => secs
                        .checked_neg()
                        .map(EvalValue::Duration)
                        .unwrap_or(EvalValue::Error(FormulaError::Num)),
                },
                _ => EvalValue::Error(FormulaError::Type),
            }
        }
        CompiledExpr::Percent(inner) => {
            let v = eval_expr(st, doc, scope, record_id, inner, is_en, stack);
            match v {
                EvalValue::Error(e) => EvalValue::Error(e),
                EvalValue::Null => EvalValue::Number(Decimal::ZERO),
                EvalValue::Number(d) => d
                    .div_rounded(Decimal::from_i64(100), 18)
                    .map(EvalValue::Number)
                    .unwrap_or(EvalValue::Error(FormulaError::Num)),
                _ => EvalValue::Error(FormulaError::Type),
            }
        }
        CompiledExpr::Binary { op, left, right } => {
            let lv = eval_expr(st, doc, scope, record_id, left, is_en, stack);
            if let EvalValue::Error(e) = lv {
                return EvalValue::Error(e);
            }
            let rv = eval_expr(st, doc, scope, record_id, right, is_en, stack);
            if let EvalValue::Error(e) = rv {
                return EvalValue::Error(e);
            }
            eval_binary(*op, lv, rv, is_en)
        }
        CompiledExpr::Call { func, args } => {
            eval_call(st, doc, scope, record_id, *func, args, is_en, stack)
        }
    }
}

fn eval_field_ref(
    st: &mut EvalCacheState,
    doc: &Document,
    scope: &dyn VisibilityScope,
    record_id: RecordId,
    r: &FieldRef,
    is_en: bool,
    visible_only: bool,
    stack: &mut Vec<CellAddress>,
) -> EvalValue {
    match r {
        FieldRef::UnresolvedRef => EvalValue::Error(FormulaError::Ref),
        FieldRef::SameRow(fid) => eval_cell_inner(
            st,
            doc,
            scope,
            CellAddress::new(record_id, *fid),
            is_en,
            stack,
        ),
        FieldRef::Collection(coll_fid) => {
            let child_ids = if visible_only {
                scope.visible_children(doc, record_id, *coll_fid).to_vec()
            } else {
                doc.record(record_id)
                    .map(|rec| rec.children(*coll_fid).to_vec())
                    .unwrap_or_default()
            };
            let list = child_ids
                .into_iter()
                .map(|_| EvalValue::Boolean(true))
                .collect();
            EvalValue::List(list)
        }
        FieldRef::Scoped {
            target_type,
            field_id,
        } => {
            let Some(rec) = doc.record(record_id) else {
                return EvalValue::Error(FormulaError::Ref);
            };
            if rec.type_id == *target_type {
                return eval_cell_inner(
                    st,
                    doc,
                    scope,
                    CellAddress::new(record_id, *field_id),
                    is_en,
                    stack,
                );
            }
            // Tenta subir para ancestral do tipo `target_type`.
            let mut cur = rec.parent.map(|(p, _)| p);
            let mut guard = 0usize;
            while let Some(pid) = cur {
                if let Some(prec) = doc.record(pid) {
                    if prec.type_id == *target_type {
                        return eval_cell_inner(
                            st,
                            doc,
                            scope,
                            CellAddress::new(pid, *field_id),
                            is_en,
                            stack,
                        );
                    }
                    cur = prec.parent.map(|(p, _)| p);
                } else {
                    break;
                }
                guard += 1;
                if guard > 64 {
                    break;
                }
            }
            // Caso contrário, coleta descendentes de `record_id` que possuem `type_id == target_type`.
            let mut desc_ids = Vec::new();
            collect_descendants_of_type(
                doc,
                scope,
                record_id,
                *target_type,
                visible_only,
                &mut desc_ids,
            );
            let mut out = Vec::with_capacity(desc_ids.len());
            for did in desc_ids {
                out.push(eval_cell_inner(
                    st,
                    doc,
                    scope,
                    CellAddress::new(did, *field_id),
                    is_en,
                    stack,
                ));
            }
            EvalValue::List(out)
        }
    }
}

fn collect_descendants_of_type(
    doc: &Document,
    scope: &dyn VisibilityScope,
    record_id: RecordId,
    target_type: TypeId,
    visible_only: bool,
    out: &mut Vec<RecordId>,
) {
    let Some(rec) = doc.record(record_id) else {
        return;
    };
    let Some(td) = doc.schema.type_def(rec.type_id) else {
        return;
    };
    for f in td.list_fields() {
        let child_ids = if visible_only {
            scope.visible_children(doc, record_id, f.id)
        } else {
            rec.children(f.id)
        };
        for &cid in child_ids {
            if let Some(crec) = doc.record(cid) {
                if crec.type_id == target_type {
                    out.push(cid);
                } else {
                    collect_descendants_of_type(doc, scope, cid, target_type, visible_only, out);
                }
            }
        }
    }
}

fn ensure_records_by_type(
    st: &mut EvalCacheState,
    doc: &Document,
    target_type: TypeId,
) -> Arc<Vec<RecordId>> {
    if let Some(cached) = st.records_by_type.get(&target_type) {
        return Arc::clone(cached);
    }
    let mut rids = Vec::new();
    for &root_id in &doc.root_records {
        collect_all_records_of_type_phys(doc, root_id, target_type, &mut rids);
    }
    let arc = Arc::new(rids);
    st.records_by_type.insert(target_type, Arc::clone(&arc));
    arc
}

fn collect_all_records_of_type_phys(
    doc: &Document,
    rid: RecordId,
    target_type: TypeId,
    out: &mut Vec<RecordId>,
) {
    let Some(rec) = doc.record(rid) else {
        return;
    };
    if rec.type_id == target_type {
        out.push(rid);
        return;
    }
    let Some(td) = doc.schema.type_def(rec.type_id) else {
        return;
    };
    for f in td.list_fields() {
        for &cid in rec.children(f.id) {
            collect_all_records_of_type_phys(doc, cid, target_type, out);
        }
    }
}

fn cmp_phys_order(doc: &Document, a: RecordId, b: RecordId) -> std::cmp::Ordering {
    if a == b {
        return std::cmp::Ordering::Equal;
    }
    fn collect_chain(doc: &Document, mut rid: RecordId) -> ([usize; 8], usize, Vec<usize>) {
        let mut stack_buf = [0usize; 8];
        let mut len = 0usize;
        let mut heap_rev: Vec<usize> = Vec::new();
        while let Some((parent_opt, pos)) = doc.record_position_in_parent(rid) {
            if len < 8 && heap_rev.is_empty() {
                stack_buf[7 - len] = pos;
                len += 1;
            } else {
                if heap_rev.is_empty() {
                    heap_rev.reserve(len + 4);
                    for i in 0..len {
                        heap_rev.push(stack_buf[7 - i]);
                    }
                }
                heap_rev.push(pos);
            }
            match parent_opt {
                Some((pid, _)) => rid = pid,
                None => break,
            }
        }
        (stack_buf, len, heap_rev)
    }

    let (sa, la, ha) = collect_chain(doc, a);
    let (sb, lb, hb) = collect_chain(doc, b);
    if ha.is_empty() && hb.is_empty() {
        sa[8 - la..].cmp(&sb[8 - lb..])
    } else {
        let iter_a: Box<dyn Iterator<Item = usize>> = if ha.is_empty() {
            Box::new(sa[8 - la..].iter().copied())
        } else {
            Box::new(ha.iter().rev().copied())
        };
        let iter_b: Box<dyn Iterator<Item = usize>> = if hb.is_empty() {
            Box::new(sb[8 - lb..].iter().copied())
        } else {
            Box::new(hb.iter().rev().copied())
        };
        iter_a.cmp(iter_b)
    }
}

fn ensure_lookup_index(
    st: &mut EvalCacheState,
    doc: &Document,
    scope: &dyn VisibilityScope,
    target_type: TypeId,
    key_field: FieldId,
    is_en: bool,
    stack: &mut Vec<CellAddress>,
) {
    let pair = (target_type, key_field);
    if !st.lookup_indexes.contains_key(&pair) {
        let rids = ensure_records_by_type(st, doc, target_type);
        let mut temp_idx = DeltaLookupIndex {
            by_key: FastMap::with_capacity_and_hasher(rids.len().min(4096), Default::default()),
            by_record: FastMap::with_capacity_and_hasher(rids.len(), Default::default()),
            dirty_records: FastSet::default(),
            order_dirty: false,
            lower_cache: FastMap::default(),
            raw_text_first: FastMap::default(),
        };
        for &rid in rids.iter() {
            let val = eval_cell_inner(
                st,
                doc,
                scope,
                CellAddress::new(rid, key_field),
                is_en,
                stack,
            );
            let key_opt = IndexKey::from_eval_value(&val, &mut temp_idx.lower_cache);
            if let Some(ref k) = key_opt {
                let bucket = temp_idx.by_key.entry(k.clone()).or_default();
                if bucket.cached_first.is_none() {
                    bucket.cached_first = Some(rid);
                }
                bucket.members.insert(rid);
            }
            temp_idx.by_record.insert(rid, key_opt);
        }
        st.lookup_indexes.insert(pair, temp_idx);
        return;
    }

    let (need_order_reset, dirty_list): (bool, Vec<RecordId>) = {
        let Some(idx) = st.lookup_indexes.get_mut(&pair) else {
            return;
        };
        let od = std::mem::take(&mut idx.order_dirty);
        if !od && idx.dirty_records.is_empty() {
            return;
        }
        let dirty: Vec<RecordId> = idx.dirty_records.drain().collect();
        (od, dirty)
    };

    let mut idx = st.lookup_indexes.remove(&pair).unwrap_or_default();
    idx.raw_text_first.clear();
    if need_order_reset {
        for bucket in idx.by_key.values_mut() {
            bucket.cached_first = None;
        }
    }
    for rid in dirty_list {
        if let Some(Some(old_key)) = idx.by_record.remove(&rid) {
            let remove_bucket = if let Some(bucket) = idx.by_key.get_mut(&old_key) {
                bucket.members.remove(&rid);
                if bucket.cached_first == Some(rid) {
                    bucket.cached_first = None;
                }
                bucket.members.is_empty()
            } else {
                false
            };
            if remove_bucket {
                idx.by_key.remove(&old_key);
            }
        }
        if doc.record(rid).is_some() {
            let val = eval_cell_inner(
                st,
                doc,
                scope,
                CellAddress::new(rid, key_field),
                is_en,
                stack,
            );
            let new_key_opt = IndexKey::from_eval_value(&val, &mut idx.lower_cache);
            if let Some(ref new_key) = new_key_opt {
                let bucket = idx.by_key.entry(new_key.clone()).or_default();
                if bucket.members.is_empty() {
                    bucket.cached_first = Some(rid);
                } else if let Some(cur_first) = bucket.cached_first {
                    if cmp_phys_order(doc, rid, cur_first).is_lt() {
                        bucket.cached_first = Some(rid);
                    }
                }
                bucket.members.insert(rid);
            }
            idx.by_record.insert(rid, new_key_opt);
        }
    }
    st.lookup_indexes.insert(pair, idx);
}

fn find_first_in_bucket(
    doc: &Document,
    target_type: TypeId,
    bucket: &mut KeyBucket,
) -> Option<RecordId> {
    if let Some(first) = bucket.cached_first {
        return Some(first);
    }
    let len = bucket.members.len();
    let found = if len == 0 {
        None
    } else if len == 1 {
        bucket.members.iter().next().copied()
    } else if target_type == doc.schema.root_type
        && len.saturating_mul(16) >= doc.root_records.len()
    {
        doc.root_records
            .iter()
            .copied()
            .find(|rid| bucket.members.contains(rid))
    } else {
        bucket
            .members
            .iter()
            .copied()
            .min_by(|&a, &b| cmp_phys_order(doc, a, b))
    };
    bucket.cached_first = found;
    found
}

fn eval_binary(op: BinaryOp, left: EvalValue, right: EvalValue, is_en: bool) -> EvalValue {
    match op {
        BinaryOp::Concat => EvalValue::Text(format!(
            "{}{}",
            left.to_concat_string(is_en),
            right.to_concat_string(is_en)
        )),
        BinaryOp::Add => match (left, right) {
            (EvalValue::Null, EvalValue::Null) => EvalValue::Number(Decimal::ZERO),
            (EvalValue::Null, EvalValue::Number(b)) | (EvalValue::Number(b), EvalValue::Null) => {
                EvalValue::Number(b)
            }
            (EvalValue::Number(a), EvalValue::Number(b)) => a
                .checked_add(b)
                .map(EvalValue::Number)
                .unwrap_or(EvalValue::Error(FormulaError::Num)),
            (EvalValue::Date(d), EvalValue::Number(n))
            | (EvalValue::Number(n), EvalValue::Date(d)) => {
                let Some(delta) = decimal_to_i64_days(n) else {
                    return EvalValue::Error(FormulaError::Num);
                };
                d.to_epoch_days()
                    .checked_add(delta)
                    .and_then(|days| NaiveDate::from_epoch_days(days).ok())
                    .map(EvalValue::Date)
                    .unwrap_or(EvalValue::Error(FormulaError::Num))
            }
            (EvalValue::Duration(a), EvalValue::Duration(b)) => a
                .checked_add(b)
                .map(EvalValue::Duration)
                .unwrap_or(EvalValue::Error(FormulaError::Num)),
            _ => EvalValue::Error(FormulaError::Type),
        },
        BinaryOp::Sub => match (left, right) {
            (EvalValue::Null, EvalValue::Null) => EvalValue::Number(Decimal::ZERO),
            (EvalValue::Null, EvalValue::Number(b)) => Decimal::ZERO
                .checked_sub(b)
                .map(EvalValue::Number)
                .unwrap_or(EvalValue::Error(FormulaError::Num)),
            (EvalValue::Number(a), EvalValue::Null) => EvalValue::Number(a),
            (EvalValue::Number(a), EvalValue::Number(b)) => a
                .checked_sub(b)
                .map(EvalValue::Number)
                .unwrap_or(EvalValue::Error(FormulaError::Num)),
            (EvalValue::Date(a), EvalValue::Date(b)) => {
                EvalValue::Number(Decimal::from_i64(a.to_epoch_days() - b.to_epoch_days()))
            }
            (EvalValue::Date(d), EvalValue::Number(n)) => {
                let Some(delta) = decimal_to_i64_days(n) else {
                    return EvalValue::Error(FormulaError::Num);
                };
                d.to_epoch_days()
                    .checked_sub(delta)
                    .and_then(|days| NaiveDate::from_epoch_days(days).ok())
                    .map(EvalValue::Date)
                    .unwrap_or(EvalValue::Error(FormulaError::Num))
            }
            (
                EvalValue::DateTime {
                    date: da,
                    seconds: sa,
                },
                EvalValue::DateTime {
                    date: db,
                    seconds: sb,
                },
            ) => {
                let Some(diff) = (da.to_epoch_days() - db.to_epoch_days())
                    .checked_mul(86_400)
                    .and_then(|d| d.checked_add(i64::from(sa) - i64::from(sb)))
                else {
                    return EvalValue::Error(FormulaError::Num);
                };
                EvalValue::Duration(diff)
            }
            (EvalValue::Duration(a), EvalValue::Duration(b)) => a
                .checked_sub(b)
                .map(EvalValue::Duration)
                .unwrap_or(EvalValue::Error(FormulaError::Num)),
            _ => EvalValue::Error(FormulaError::Type),
        },
        BinaryOp::Mul => match (left, right) {
            (EvalValue::Null, EvalValue::Number(_))
            | (EvalValue::Number(_), EvalValue::Null)
            | (EvalValue::Null, EvalValue::Null) => EvalValue::Number(Decimal::ZERO),
            (EvalValue::Number(a), EvalValue::Number(b)) => a
                .checked_mul(b)
                .map(EvalValue::Number)
                .unwrap_or(EvalValue::Error(FormulaError::Num)),
            _ => EvalValue::Error(FormulaError::Type),
        },
        BinaryOp::Div => match (left, right) {
            (EvalValue::Null, EvalValue::Number(b)) => {
                if b.is_zero() {
                    EvalValue::Error(FormulaError::DivZero)
                } else {
                    EvalValue::Number(Decimal::ZERO)
                }
            }
            (EvalValue::Number(_), EvalValue::Null) | (EvalValue::Null, EvalValue::Null) => {
                EvalValue::Error(FormulaError::DivZero)
            }
            (EvalValue::Number(a), EvalValue::Number(b)) => {
                if b.is_zero() {
                    EvalValue::Error(FormulaError::DivZero)
                } else {
                    a.div_rounded(b, 12)
                        .map(EvalValue::Number)
                        .unwrap_or(EvalValue::Error(FormulaError::Num))
                }
            }
            _ => EvalValue::Error(FormulaError::Type),
        },
        BinaryOp::Pow => {
            let a = match left {
                EvalValue::Null => Decimal::ZERO,
                EvalValue::Number(d) => d,
                _ => return EvalValue::Error(FormulaError::Type),
            };
            let b = match right {
                EvalValue::Null => Decimal::ZERO,
                EvalValue::Number(d) => d,
                _ => return EvalValue::Error(FormulaError::Type),
            };
            if a.is_zero() && b.mantissa() < 0 {
                return EvalValue::Error(FormulaError::DivZero);
            }
            let res = a.to_f64().powf(b.to_f64());
            Decimal::from_f64_checked(res)
                .map(EvalValue::Number)
                .unwrap_or(EvalValue::Error(FormulaError::Num))
        }
        BinaryOp::Eq | BinaryOp::Ne | BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge => {
            eval_compare(op, &left, &right)
        }
    }
}

fn eval_compare(op: BinaryOp, left: &EvalValue, right: &EvalValue) -> EvalValue {
    match (left, right) {
        (EvalValue::Null, EvalValue::Null) => {
            EvalValue::Boolean(matches!(op, BinaryOp::Eq | BinaryOp::Le | BinaryOp::Ge))
        }
        (EvalValue::Null, _) | (_, EvalValue::Null) => match op {
            BinaryOp::Eq => EvalValue::Boolean(false),
            BinaryOp::Ne => EvalValue::Boolean(true),
            _ => EvalValue::Boolean(false),
        },
        (EvalValue::Number(a), EvalValue::Number(b)) => cmp_res(a.cmp(b), op),
        (EvalValue::Date(a), EvalValue::Date(b)) => cmp_res(a.cmp(b), op),
        (EvalValue::Time(a), EvalValue::Time(b)) => cmp_res(a.cmp(b), op),
        (
            EvalValue::DateTime {
                date: da,
                seconds: sa,
            },
            EvalValue::DateTime {
                date: db,
                seconds: sb,
            },
        ) => cmp_res(da.cmp(db).then_with(|| sa.cmp(sb)), op),
        (EvalValue::Duration(a), EvalValue::Duration(b)) => cmp_res(a.cmp(b), op),
        (EvalValue::Boolean(a), EvalValue::Boolean(b)) => cmp_res(a.cmp(b), op),
        (EvalValue::Text(a), EvalValue::Text(b)) => {
            cmp_res(a.to_lowercase().cmp(&b.to_lowercase()), op)
        }
        _ => match op {
            BinaryOp::Eq => EvalValue::Boolean(false),
            BinaryOp::Ne => EvalValue::Boolean(true),
            _ => EvalValue::Error(FormulaError::Type),
        },
    }
}

fn cmp_res(ord: std::cmp::Ordering, op: BinaryOp) -> EvalValue {
    use std::cmp::Ordering;
    let b = match op {
        BinaryOp::Eq => ord == Ordering::Equal,
        BinaryOp::Ne => ord != Ordering::Equal,
        BinaryOp::Lt => ord == Ordering::Less,
        BinaryOp::Le => ord != Ordering::Greater,
        BinaryOp::Gt => ord == Ordering::Greater,
        BinaryOp::Ge => ord != Ordering::Less,
        _ => false,
    };
    EvalValue::Boolean(b)
}

fn eval_call(
    st: &mut EvalCacheState,
    doc: &Document,
    scope: &dyn VisibilityScope,
    record_id: RecordId,
    func: FuncId,
    args: &[CompiledExpr],
    is_en: bool,
    stack: &mut Vec<CellAddress>,
) -> EvalValue {
    match func {
        FuncId::If => {
            let cond = eval_expr(st, doc, scope, record_id, &args[0], is_en, stack);
            let b = match to_bool(&cond) {
                Ok(v) => v,
                Err(e) => return EvalValue::Error(e),
            };
            if b {
                eval_expr(st, doc, scope, record_id, &args[1], is_en, stack)
            } else if let Some(f_expr) = args.get(2) {
                eval_expr(st, doc, scope, record_id, f_expr, is_en, stack)
            } else {
                EvalValue::Null
            }
        }
        FuncId::And => {
            let mut all_true = true;
            for a in args {
                let v = eval_expr(st, doc, scope, record_id, a, is_en, stack);
                if let EvalValue::List(items) = v {
                    for it in items {
                        match to_bool(&it) {
                            Ok(true) => {}
                            Ok(false) => all_true = false,
                            Err(e) => return EvalValue::Error(e),
                        }
                    }
                } else {
                    match to_bool(&v) {
                        Ok(true) => {}
                        Ok(false) => all_true = false,
                        Err(e) => return EvalValue::Error(e),
                    }
                }
                if !all_true {
                    return EvalValue::Boolean(false);
                }
            }
            EvalValue::Boolean(all_true)
        }
        FuncId::Or => {
            for a in args {
                let v = eval_expr(st, doc, scope, record_id, a, is_en, stack);
                if let EvalValue::List(items) = v {
                    for it in items {
                        match to_bool(&it) {
                            Ok(true) => return EvalValue::Boolean(true),
                            Ok(false) => {}
                            Err(e) => return EvalValue::Error(e),
                        }
                    }
                } else {
                    match to_bool(&v) {
                        Ok(true) => return EvalValue::Boolean(true),
                        Ok(false) => {}
                        Err(e) => return EvalValue::Error(e),
                    }
                }
            }
            EvalValue::Boolean(false)
        }
        FuncId::Not => {
            let v = eval_expr(st, doc, scope, record_id, &args[0], is_en, stack);
            match to_bool(&v) {
                Ok(b) => EvalValue::Boolean(!b),
                Err(e) => EvalValue::Error(e),
            }
        }
        FuncId::IfError => {
            let v = eval_expr(st, doc, scope, record_id, &args[0], is_en, stack);
            if v.is_error() {
                eval_expr(st, doc, scope, record_id, &args[1], is_en, stack)
            } else {
                v
            }
        }
        FuncId::IsBlank => {
            let v = eval_expr(st, doc, scope, record_id, &args[0], is_en, stack);
            if let EvalValue::Error(e) = v {
                EvalValue::Error(e)
            } else {
                EvalValue::Boolean(v.is_null())
            }
        }

        // Agregações (todos os registros vs. apenas visíveis)
        FuncId::Sum
        | FuncId::SumVisible
        | FuncId::Average
        | FuncId::AverageVisible
        | FuncId::Min
        | FuncId::MinVisible
        | FuncId::Max
        | FuncId::MaxVisible
        | FuncId::Count
        | FuncId::CountVisible
        | FuncId::CountNum
        | FuncId::CountNumVisible
        | FuncId::Distinct
        | FuncId::DistinctVisible => {
            let visible_only = matches!(
                func,
                FuncId::SumVisible
                    | FuncId::AverageVisible
                    | FuncId::MinVisible
                    | FuncId::MaxVisible
                    | FuncId::CountVisible
                    | FuncId::CountNumVisible
                    | FuncId::DistinctVisible
            );
            if !visible_only && args.len() == 1 {
                if let Some((tid, fid)) = all_expr_ids(&args[0]) {
                    if let Some(cached) = st.all_agg_cache.get(&(func, tid, fid)) {
                        return cached.clone();
                    }
                    let rids = ensure_records_by_type(st, doc, tid);
                    let mut items = Vec::with_capacity(rids.len());
                    for &rid in rids.iter() {
                        items.push(eval_cell_inner(
                            st,
                            doc,
                            scope,
                            CellAddress::new(rid, fid),
                            is_en,
                            stack,
                        ));
                    }
                    let res = eval_agg(func, &items);
                    if !matches!(res, EvalValue::Error(FormulaError::Cycle)) {
                        st.all_agg_cache.insert((func, tid, fid), res.clone());
                    }
                    return res;
                }
                if let CompiledExpr::AllCrossSheet {
                    sheet_id,
                    target_type,
                    field_id,
                } = &args[0]
                {
                    let Some(rev) = st.cross_sheets.get(sheet_id).map(|e| e.data_revision) else {
                        return EvalValue::Error(FormulaError::Ref);
                    };
                    let key = (func, *sheet_id, *target_type, *field_id, rev);
                    if let Some(cached) = st.cross_all_agg_cache.get(&key) {
                        return cached.clone();
                    }
                    let res = match eval_cross_sheet_column(
                        st,
                        *sheet_id,
                        *target_type,
                        *field_id,
                        is_en,
                    ) {
                        Ok(items) => eval_agg(func, &items),
                        Err(e) => EvalValue::Error(e),
                    };
                    if !matches!(res, EvalValue::Error(FormulaError::Cycle)) {
                        st.cross_all_agg_cache.insert(key, res.clone());
                    }
                    return res;
                }
            }
            let mut items = Vec::new();
            for a in args {
                let v =
                    eval_arg_with_scope(st, doc, scope, record_id, a, is_en, visible_only, stack);
                match v {
                    EvalValue::Error(e) => return EvalValue::Error(e),
                    EvalValue::List(l) => items.extend(l),
                    other => items.push(other),
                }
            }
            eval_agg(func, &items)
        }

        // Condicionais (F12)
        FuncId::SumIf | FuncId::AverageIf => {
            eval_single_cond_agg(st, doc, scope, record_id, func, args, is_en, stack)
        }
        FuncId::CountIf => {
            let crit = eval_expr(st, doc, scope, record_id, &args[1], is_en, stack);
            if let EvalValue::Error(e) = crit {
                return EvalValue::Error(e);
            }
            if let Some((tid, fid)) = all_expr_ids(&args[0]) {
                if let Some(lk) = exact_eq_key(&crit) {
                    ensure_lookup_index(st, doc, scope, tid, fid, is_en, stack);
                    let cnt = if let Some(idx) = st.lookup_indexes.get_mut(&(tid, fid)) {
                        let ik = IndexKey::from_lookup_key(&lk, &mut idx.lower_cache);
                        idx.by_key.get(&ik).map(|b| b.members.len()).unwrap_or(0) as i64
                    } else {
                        0
                    };
                    return EvalValue::Number(Decimal::from_i64(cnt));
                }
            }
            let list = eval_as_list(st, doc, scope, record_id, &args[0], is_en, stack);
            let matcher = CriteriaMatcher::from_eval(&crit, is_en);
            let cnt = list.iter().filter(|v| matcher.matches(v)).count() as i64;
            EvalValue::Number(Decimal::from_i64(cnt))
        }
        FuncId::SumIfs
        | FuncId::CountIfs
        | FuncId::AverageIfs
        | FuncId::MaxIfs
        | FuncId::MinIfs => {
            eval_multi_cond_agg(st, doc, scope, record_id, func, args, is_en, stack)
        }

        // Relacionar (F14)
        FuncId::Lookup => eval_lookup(st, doc, scope, record_id, args, is_en, stack),
        FuncId::Filter => eval_filter_fn(st, doc, scope, record_id, args, is_en, stack),

        // Texto (F15)
        FuncId::Concat => {
            let mut buf = String::new();
            for a in args {
                let v = eval_expr(st, doc, scope, record_id, a, is_en, stack);
                if let EvalValue::Error(e) = v {
                    return EvalValue::Error(e);
                }
                if let EvalValue::List(items) = v {
                    for it in items {
                        if let EvalValue::Error(e) = it {
                            return EvalValue::Error(e);
                        }
                        buf.push_str(&it.to_concat_string(is_en));
                    }
                } else {
                    buf.push_str(&v.to_concat_string(is_en));
                }
            }
            EvalValue::Text(buf)
        }
        FuncId::Left
        | FuncId::Right
        | FuncId::Mid
        | FuncId::Upper
        | FuncId::Lower
        | FuncId::Trim
        | FuncId::Len
        | FuncId::Text => eval_text_fn(st, doc, scope, record_id, func, args, is_en, stack),

        // Data e Hora (F16)
        FuncId::Today => EvalValue::Date(st.volatile_date),
        FuncId::Now => EvalValue::DateTime {
            date: st.volatile_date,
            seconds: st.volatile_time_secs,
        },
        FuncId::Date
        | FuncId::Year
        | FuncId::Month
        | FuncId::Day
        | FuncId::Hour
        | FuncId::Minute
        | FuncId::Second
        | FuncId::Days
        | FuncId::Edate => eval_date_fn(st, doc, scope, record_id, func, args, is_en, stack),

        // Matemáticas (F17)
        FuncId::Round
        | FuncId::RoundUp
        | FuncId::RoundDown
        | FuncId::Abs
        | FuncId::Mod
        | FuncId::Power
        | FuncId::Sqrt => eval_math_fn(st, doc, scope, record_id, func, args, is_en, stack),

        // Estatísticas (F18)
        FuncId::Median | FuncId::Mode | FuncId::Stdev | FuncId::Percentile => {
            eval_stats_fn(st, doc, scope, record_id, func, args, is_en, stack)
        }

        // Posicionais (F19)
        FuncId::RowNum | FuncId::Siblings | FuncId::RunningSum => {
            eval_positional_fn(st, doc, scope, record_id, func, args, is_en, stack)
        }

        FuncId::All | FuncId::SameParent => EvalValue::Error(FormulaError::Value),
    }
}

fn eval_arg_with_scope(
    st: &mut EvalCacheState,
    doc: &Document,
    scope: &dyn VisibilityScope,
    record_id: RecordId,
    expr: &CompiledExpr,
    is_en: bool,
    visible_only: bool,
    stack: &mut Vec<CellAddress>,
) -> EvalValue {
    match expr {
        CompiledExpr::Ref(r) => {
            eval_field_ref(st, doc, scope, record_id, r, is_en, visible_only, stack)
        }
        CompiledExpr::SameParent {
            target_type,
            field_id,
        } => eval_same_parent(
            st,
            doc,
            scope,
            record_id,
            *target_type,
            *field_id,
            is_en,
            visible_only,
            stack,
        ),
        other => eval_expr(st, doc, scope, record_id, other, is_en, stack),
    }
}

fn eval_same_parent(
    st: &mut EvalCacheState,
    doc: &Document,
    scope: &dyn VisibilityScope,
    record_id: RecordId,
    target_type: TypeId,
    field_id: FieldId,
    is_en: bool,
    visible_only: bool,
    stack: &mut Vec<CellAddress>,
) -> EvalValue {
    let Some(rec) = doc.record(record_id) else {
        return EvalValue::Error(FormulaError::Ref);
    };
    let mut rids = Vec::new();
    if rec.type_id == target_type {
        if let Some((parent_tid, _)) = doc.schema.parent_of_type(rec.type_id) {
            let mut anchor_opt = None;
            let mut cur = rec.parent.map(|(p, _)| p);
            let mut guard = 0usize;
            while let Some(pid) = cur {
                if let Some(prec) = doc.record(pid) {
                    if prec.type_id == parent_tid {
                        anchor_opt = Some(pid);
                        break;
                    }
                    cur = prec.parent.map(|(p, _)| p);
                } else {
                    break;
                }
                guard += 1;
                if guard > 64 {
                    break;
                }
            }
            let Some(anchor_rid) = anchor_opt else {
                return EvalValue::Error(FormulaError::Ref);
            };
            collect_descendants_of_type(
                doc,
                scope,
                anchor_rid,
                target_type,
                visible_only,
                &mut rids,
            );
        } else if visible_only {
            rids.extend_from_slice(scope.visible_roots(doc));
        } else {
            rids.extend_from_slice(&doc.root_records);
        }
    } else {
        let Some(lca_tid) = doc
            .schema
            .lowest_common_ancestor_type(rec.type_id, target_type)
        else {
            return EvalValue::Error(FormulaError::Ref);
        };
        let mut anchor_opt = None;
        let mut cur = Some(record_id);
        let mut guard = 0usize;
        while let Some(cid) = cur {
            if let Some(crec) = doc.record(cid) {
                if crec.type_id == lca_tid {
                    anchor_opt = Some(cid);
                    break;
                }
                cur = crec.parent.map(|(p, _)| p);
            } else {
                break;
            }
            guard += 1;
            if guard > 64 {
                break;
            }
        }
        let Some(anchor_rid) = anchor_opt else {
            return EvalValue::Error(FormulaError::Ref);
        };
        if lca_tid == target_type {
            rids.push(anchor_rid);
        } else {
            collect_descendants_of_type(
                doc,
                scope,
                anchor_rid,
                target_type,
                visible_only,
                &mut rids,
            );
        }
    }

    let mut out = Vec::with_capacity(rids.len());
    for rid in rids {
        out.push(eval_cell_inner(
            st,
            doc,
            scope,
            CellAddress::new(rid, field_id),
            is_en,
            stack,
        ));
    }
    EvalValue::List(out)
}

fn to_bool(v: &EvalValue) -> Result<bool, FormulaError> {
    match v {
        EvalValue::Error(e) => Err(*e),
        EvalValue::Boolean(b) => Ok(*b),
        EvalValue::Null => Ok(false),
        EvalValue::Number(d) => Ok(!d.is_zero()),
        _ => Err(FormulaError::Type),
    }
}

fn to_number_strict(v: &EvalValue) -> Result<Decimal, FormulaError> {
    match v {
        EvalValue::Error(e) => Err(*e),
        EvalValue::Number(d) => Ok(*d),
        EvalValue::Null => Ok(Decimal::ZERO),
        _ => Err(FormulaError::Type),
    }
}

fn eval_agg(func: FuncId, items: &[EvalValue]) -> EvalValue {
    for v in items {
        if let EvalValue::Error(e) = v {
            return EvalValue::Error(*e);
        }
    }
    match func {
        FuncId::Sum | FuncId::SumVisible => {
            let mut sum = Decimal::ZERO;
            for v in items {
                match v {
                    EvalValue::Null => {}
                    EvalValue::Number(d) => {
                        let Ok(next) = sum.checked_add(*d) else {
                            return EvalValue::Error(FormulaError::Num);
                        };
                        sum = next;
                    }
                    _ => return EvalValue::Error(FormulaError::Type),
                }
            }
            EvalValue::Number(sum)
        }
        FuncId::Average | FuncId::AverageVisible => {
            let mut sum = Decimal::ZERO;
            let mut count = 0i64;
            for v in items {
                match v {
                    EvalValue::Null => {}
                    EvalValue::Number(d) => {
                        let Ok(next) = sum.checked_add(*d) else {
                            return EvalValue::Error(FormulaError::Num);
                        };
                        sum = next;
                        count += 1;
                    }
                    _ => return EvalValue::Error(FormulaError::Type),
                }
            }
            if count == 0 {
                EvalValue::Error(FormulaError::DivZero)
            } else {
                sum.div_rounded(Decimal::from_i64(count), 12)
                    .map(EvalValue::Number)
                    .unwrap_or(EvalValue::Error(FormulaError::Num))
            }
        }
        FuncId::Min | FuncId::MinVisible => {
            let mut best: Option<&EvalValue> = None;
            for v in items {
                if v.is_null() {
                    continue;
                }
                best = Some(match best {
                    None => v,
                    Some(cur) => {
                        if v.cmp_for_sort(cur).is_lt() {
                            v
                        } else {
                            cur
                        }
                    }
                });
            }
            best.cloned().unwrap_or(EvalValue::Null)
        }
        FuncId::Max | FuncId::MaxVisible => {
            let mut best: Option<&EvalValue> = None;
            for v in items {
                if v.is_null() {
                    continue;
                }
                best = Some(match best {
                    None => v,
                    Some(cur) => {
                        if v.cmp_for_sort(cur).is_gt() {
                            v
                        } else {
                            cur
                        }
                    }
                });
            }
            best.cloned().unwrap_or(EvalValue::Null)
        }
        FuncId::Count | FuncId::CountVisible => {
            let c = items.iter().filter(|v| !v.is_null()).count() as i64;
            EvalValue::Number(Decimal::from_i64(c))
        }
        FuncId::CountNum | FuncId::CountNumVisible => {
            let c = items
                .iter()
                .filter(|v| matches!(v, EvalValue::Number(_)))
                .count() as i64;
            EvalValue::Number(Decimal::from_i64(c))
        }
        FuncId::Distinct | FuncId::DistinctVisible => {
            let mut keys = HashSet::new();
            for v in items {
                if v.is_null() {
                    continue;
                }
                if let Some(k) = v.to_lookup_key() {
                    keys.insert(k);
                }
            }
            EvalValue::Number(Decimal::from_i64(keys.len() as i64))
        }
        _ => EvalValue::Error(FormulaError::Value),
    }
}

fn eval_as_list(
    st: &mut EvalCacheState,
    doc: &Document,
    scope: &dyn VisibilityScope,
    record_id: RecordId,
    expr: &CompiledExpr,
    is_en: bool,
    stack: &mut Vec<CellAddress>,
) -> Vec<EvalValue> {
    match eval_expr(st, doc, scope, record_id, expr, is_en, stack) {
        EvalValue::List(l) => l,
        other => vec![other],
    }
}

fn all_expr_ids(expr: &CompiledExpr) -> Option<(TypeId, FieldId)> {
    match expr {
        CompiledExpr::All {
            target_type,
            field_id,
        } => Some((*target_type, *field_id)),
        _ => None,
    }
}

fn all_cross_sheet_ids(expr: &CompiledExpr) -> Option<(SheetId, TypeId, FieldId)> {
    match expr {
        CompiledExpr::AllCrossSheet {
            sheet_id,
            target_type,
            field_id,
        } => Some((*sheet_id, *target_type, *field_id)),
        _ => None,
    }
}

fn ensure_cross_sheet_eval_cache(
    st: &mut EvalCacheState,
    sheet_id: SheetId,
) -> Result<(Arc<Document>, u64, Arc<EvalCache>), FormulaError> {
    let Some(ext) = st.cross_sheets.get(&sheet_id) else {
        return Err(FormulaError::Ref);
    };
    let doc = Arc::clone(&ext.doc);
    let rev = ext.data_revision;
    if let Some(cache) = st.cross_sheet_eval_caches.get(&(sheet_id, rev)) {
        return Ok((doc, rev, Arc::clone(cache)));
    }
    let cache = Arc::new(EvalCache::new(&doc));
    cache.set_cross_sheets(Arc::clone(&st.cross_sheets));
    st.cross_sheet_eval_caches
        .insert((sheet_id, rev), Arc::clone(&cache));
    Ok((doc, rev, cache))
}

fn eval_cross_sheet_column(
    st: &mut EvalCacheState,
    sheet_id: SheetId,
    target_type: TypeId,
    field_id: FieldId,
    is_en: bool,
) -> Result<Vec<EvalValue>, FormulaError> {
    let depth = CROSS_SHEET_EVAL_DEPTH.with(Cell::get);
    if depth >= MAX_CROSS_SHEET_EVAL_DEPTH {
        return Err(FormulaError::Cycle);
    }
    let (ext_doc, _rev, ext_cache) = ensure_cross_sheet_eval_cache(st, sheet_id)?;
    if ext_doc
        .schema
        .type_def(target_type)
        .and_then(|td| td.field(field_id))
        .is_none()
    {
        return Err(FormulaError::Ref);
    }
    let mut rids = Vec::new();
    for &root_id in &ext_doc.root_records {
        collect_all_records_of_type_phys(&ext_doc, root_id, target_type, &mut rids);
    }
    CROSS_SHEET_EVAL_DEPTH.with(|c| c.set(depth + 1));
    let mut out = Vec::with_capacity(rids.len());
    for rid in rids {
        out.push(ext_cache.eval_cell(
            &ext_doc,
            &AllRecordsScope,
            CellAddress::new(rid, field_id),
            is_en,
        ));
    }
    CROSS_SHEET_EVAL_DEPTH.with(|c| c.set(depth));
    Ok(out)
}

fn ensure_cross_lookup_index(
    st: &mut EvalCacheState,
    sheet_id: SheetId,
    target_type: TypeId,
    key_field: FieldId,
    is_en: bool,
) -> Result<(Arc<Document>, u64, Arc<EvalCache>), FormulaError> {
    let depth = CROSS_SHEET_EVAL_DEPTH.with(Cell::get);
    if depth >= MAX_CROSS_SHEET_EVAL_DEPTH {
        return Err(FormulaError::Cycle);
    }
    let (ext_doc, rev, ext_cache) = ensure_cross_sheet_eval_cache(st, sheet_id)?;
    if ext_doc
        .schema
        .type_def(target_type)
        .and_then(|td| td.field(key_field))
        .is_none()
    {
        return Err(FormulaError::Ref);
    }
    let idx_key = (sheet_id, target_type, key_field, rev);
    st.cross_lookup_indexes.entry(idx_key).or_insert_with(|| {
        let mut rids = Vec::new();
        for &root_id in &ext_doc.root_records {
            collect_all_records_of_type_phys(&ext_doc, root_id, target_type, &mut rids);
        }
        let mut by_key: HashMap<LookupKey, Vec<RecordId>> =
            HashMap::with_capacity(rids.len().min(4096));
        CROSS_SHEET_EVAL_DEPTH.with(|c| c.set(depth + 1));
        for rid in rids {
            let v = ext_cache.eval_cell(
                &ext_doc,
                &AllRecordsScope,
                CellAddress::new(rid, key_field),
                is_en,
            );
            if let Some(k) = v.to_lookup_key() {
                by_key.entry(k).or_default().push(rid);
            }
        }
        CROSS_SHEET_EVAL_DEPTH.with(|c| c.set(depth));
        CrossLookupIndex { by_key }
    });
    Ok((ext_doc, rev, ext_cache))
}

fn exact_eq_key(crit: &EvalValue) -> Option<LookupKey> {
    match crit {
        EvalValue::Text(s) => {
            let t = s.trim();
            if t.starts_with("<>")
                || t.starts_with(">=")
                || t.starts_with("<=")
                || t.starts_with('>')
                || t.starts_with('<')
                || t.starts_with('=')
                || t.contains('*')
                || t.contains('?')
            {
                return None;
            }
            if t.is_empty() {
                Some(LookupKey::Null)
            } else {
                Some(LookupKey::Text(t.to_lowercase()))
            }
        }
        other => other.to_lookup_key(),
    }
}

fn eval_single_cond_agg(
    st: &mut EvalCacheState,
    doc: &Document,
    scope: &dyn VisibilityScope,
    record_id: RecordId,
    func: FuncId,
    args: &[CompiledExpr],
    is_en: bool,
    stack: &mut Vec<CellAddress>,
) -> EvalValue {
    // Fast path via lookup_indexes antes de materializar listas para `TUDO(...)` (`[D04]`).
    if args.len() == 2 {
        if let Some((tid, fid)) = all_expr_ids(&args[0]) {
            let crit = eval_expr(st, doc, scope, record_id, &args[1], is_en, stack);
            if let EvalValue::Error(e) = crit {
                return EvalValue::Error(e);
            }
            if let Some(key) = exact_eq_key(&crit) {
                ensure_lookup_index(st, doc, scope, tid, fid, is_en, stack);
                let mut members: Vec<RecordId> =
                    if let Some(idx) = st.lookup_indexes.get_mut(&(tid, fid)) {
                        let ik = IndexKey::from_lookup_key(&key, &mut idx.lower_cache);
                        idx.by_key
                            .get(&ik)
                            .map(|b| b.members.iter().copied().collect())
                            .unwrap_or_default()
                    } else {
                        Vec::new()
                    };
                if members.len() > 1 {
                    members.sort_by(|&a, &b| cmp_phys_order(doc, a, b));
                }
                let mut selected = Vec::with_capacity(members.len());
                for rid in members {
                    let v =
                        eval_cell_inner(st, doc, scope, CellAddress::new(rid, fid), is_en, stack);
                    if let EvalValue::Error(e) = v {
                        return EvalValue::Error(e);
                    }
                    selected.push(v);
                }
                return match func {
                    FuncId::SumIf => eval_agg(FuncId::Sum, &selected),
                    FuncId::AverageIf => eval_agg(FuncId::Average, &selected),
                    _ => EvalValue::Error(FormulaError::Value),
                };
            }
        }
    } else if args.len() >= 3 {
        if let (Some((s_tid, s_fid)), Some((c_tid, c_fid))) =
            (all_expr_ids(&args[0]), all_expr_ids(&args[1]))
        {
            if s_tid == c_tid {
                let crit = eval_expr(st, doc, scope, record_id, &args[2], is_en, stack);
                if let EvalValue::Error(e) = crit {
                    return EvalValue::Error(e);
                }
                if let Some(key) = exact_eq_key(&crit) {
                    return eval_indexed_cond_agg(
                        st, doc, scope, func, c_tid, c_fid, s_fid, &key, is_en, stack,
                    );
                }
            }
        } else if let (Some((c_tid, c_fid)), None, Some((s_tid, s_fid))) = (
            all_expr_ids(&args[0]),
            all_expr_ids(&args[1]),
            all_expr_ids(&args[2]),
        ) {
            if c_tid == s_tid {
                let crit = eval_expr(st, doc, scope, record_id, &args[1], is_en, stack);
                if let EvalValue::Error(e) = crit {
                    return EvalValue::Error(e);
                }
                if !matches!(crit, EvalValue::List(_)) {
                    if let Some(key) = exact_eq_key(&crit) {
                        return eval_indexed_cond_agg(
                            st, doc, scope, func, c_tid, c_fid, s_fid, &key, is_en, stack,
                        );
                    }
                }
            }
        }
    }

    // Suporta 2 args: SOMASE(lista; critério)
    // e 3 args em ambas ordens: SOMASE(lista_soma; lista_critério; critério) ou SOMASE(lista_critério; critério; lista_soma).
    let (sum_list, crit_list, crit_val) = if args.len() == 2 {
        let list = eval_as_list(st, doc, scope, record_id, &args[0], is_en, stack);
        let crit = eval_expr(st, doc, scope, record_id, &args[1], is_en, stack);
        (list.clone(), list, crit)
    } else {
        let a0 = eval_expr(st, doc, scope, record_id, &args[0], is_en, stack);
        let a1 = eval_expr(st, doc, scope, record_id, &args[1], is_en, stack);
        let a2 = eval_expr(st, doc, scope, record_id, &args[2], is_en, stack);
        if let EvalValue::Error(e) = a0 {
            return EvalValue::Error(e);
        }
        if matches!(a1, EvalValue::List(_)) {
            let sum_l = match a0 {
                EvalValue::List(l) => l,
                x => vec![x],
            };
            let crit_l = match a1 {
                EvalValue::List(l) => l,
                _ => unreachable!(),
            };
            (sum_l, crit_l, a2)
        } else {
            // Ordem Excel clássica: (crit_range; crit; sum_range)
            let crit_l = match a0 {
                EvalValue::List(l) => l,
                x => vec![x],
            };
            let sum_l = match a2 {
                EvalValue::List(l) => l,
                x => vec![x],
            };
            (sum_l, crit_l, a1)
        }
    };

    if let EvalValue::Error(e) = crit_val {
        return EvalValue::Error(e);
    }
    let matcher = CriteriaMatcher::from_eval(&crit_val, is_en);
    let len = sum_list.len().min(crit_list.len());
    let mut selected = Vec::new();
    for i in 0..len {
        if let EvalValue::Error(e) = sum_list[i] {
            return EvalValue::Error(e);
        }
        if matcher.matches(&crit_list[i]) {
            selected.push(sum_list[i].clone());
        }
    }
    match func {
        FuncId::SumIf => eval_agg(FuncId::Sum, &selected),
        FuncId::AverageIf => eval_agg(FuncId::Average, &selected),
        _ => EvalValue::Error(FormulaError::Value),
    }
}

fn eval_indexed_cond_agg(
    st: &mut EvalCacheState,
    doc: &Document,
    scope: &dyn VisibilityScope,
    func: FuncId,
    target_type: TypeId,
    crit_field: FieldId,
    sum_field: FieldId,
    key: &LookupKey,
    is_en: bool,
    stack: &mut Vec<CellAddress>,
) -> EvalValue {
    ensure_lookup_index(st, doc, scope, target_type, crit_field, is_en, stack);
    let mut members: Vec<RecordId> =
        if let Some(idx) = st.lookup_indexes.get_mut(&(target_type, crit_field)) {
            let ik = IndexKey::from_lookup_key(key, &mut idx.lower_cache);
            idx.by_key
                .get(&ik)
                .map(|b| b.members.iter().copied().collect())
                .unwrap_or_default()
        } else {
            Vec::new()
        };
    if members.len() > 1 {
        members.sort_by(|&a, &b| cmp_phys_order(doc, a, b));
    }
    let mut selected = Vec::with_capacity(members.len());
    for rid in members {
        let v = eval_cell_inner(
            st,
            doc,
            scope,
            CellAddress::new(rid, sum_field),
            is_en,
            stack,
        );
        if let EvalValue::Error(e) = v {
            return EvalValue::Error(e);
        }
        selected.push(v);
    }
    match func {
        FuncId::SumIf => eval_agg(FuncId::Sum, &selected),
        FuncId::AverageIf => eval_agg(FuncId::Average, &selected),
        _ => EvalValue::Error(FormulaError::Value),
    }
}

fn eval_multi_cond_agg(
    st: &mut EvalCacheState,
    doc: &Document,
    scope: &dyn VisibilityScope,
    record_id: RecordId,
    func: FuncId,
    args: &[CompiledExpr],
    is_en: bool,
    stack: &mut Vec<CellAddress>,
) -> EvalValue {
    let (target_list, pair_start) = if func == FuncId::CountIfs {
        (Vec::new(), 0usize)
    } else {
        (
            eval_as_list(st, doc, scope, record_id, &args[0], is_en, stack),
            1usize,
        )
    };
    let rem = &args[pair_start..];
    if rem.is_empty() || !rem.len().is_multiple_of(2) {
        return EvalValue::Error(FormulaError::Value);
    }
    let mut pairs: Vec<(Vec<EvalValue>, CriteriaMatcher)> = Vec::with_capacity(rem.len() / 2);
    for chunk in rem.as_chunks::<2>().0 {
        let clist = eval_as_list(st, doc, scope, record_id, &chunk[0], is_en, stack);
        let cval = eval_expr(st, doc, scope, record_id, &chunk[1], is_en, stack);
        if let EvalValue::Error(e) = cval {
            return EvalValue::Error(e);
        }
        pairs.push((clist, CriteriaMatcher::from_eval(&cval, is_en)));
    }
    let len = if func == FuncId::CountIfs {
        pairs.iter().map(|(l, _)| l.len()).min().unwrap_or(0)
    } else {
        pairs
            .iter()
            .map(|(l, _)| l.len())
            .fold(target_list.len(), usize::min)
    };

    if func == FuncId::CountIfs {
        let mut count = 0i64;
        for i in 0..len {
            if pairs.iter().all(|(l, m)| m.matches(&l[i])) {
                count += 1;
            }
        }
        return EvalValue::Number(Decimal::from_i64(count));
    }

    let mut selected = Vec::new();
    for i in 0..len {
        if let EvalValue::Error(e) = target_list[i] {
            return EvalValue::Error(e);
        }
        if pairs.iter().all(|(l, m)| m.matches(&l[i])) {
            selected.push(target_list[i].clone());
        }
    }
    match func {
        FuncId::SumIfs => eval_agg(FuncId::Sum, &selected),
        FuncId::AverageIfs => eval_agg(FuncId::Average, &selected),
        FuncId::MaxIfs => eval_agg(FuncId::Max, &selected),
        FuncId::MinIfs => eval_agg(FuncId::Min, &selected),
        _ => EvalValue::Error(FormulaError::Value),
    }
}

fn eval_lookup(
    st: &mut EvalCacheState,
    doc: &Document,
    scope: &dyn VisibilityScope,
    record_id: RecordId,
    args: &[CompiledExpr],
    is_en: bool,
    stack: &mut Vec<CellAddress>,
) -> EvalValue {
    // Fast path O(1) para `BUSCAR(valor; TUDO(OutraAba!Bloco[Chave]); TUDO(OutraAba!Bloco[Res]))` (`T42`).
    if let (Some((key_sid, key_tid, key_fid)), Some((res_sid, res_tid, res_fid))) =
        (all_cross_sheet_ids(&args[1]), all_cross_sheet_ids(&args[2]))
    {
        if key_sid == res_sid && key_tid == res_tid {
            let needle = eval_expr(st, doc, scope, record_id, &args[0], is_en, stack);
            if let EvalValue::Error(e) = needle {
                return EvalValue::Error(e);
            }
            let (ext_doc, rev, ext_cache) =
                match ensure_cross_lookup_index(st, key_sid, key_tid, key_fid, is_en) {
                    Ok(v) => v,
                    Err(e) => return EvalValue::Error(e),
                };
            if ext_doc
                .schema
                .type_def(res_tid)
                .and_then(|td| td.field(res_fid))
                .is_none()
            {
                return EvalValue::Error(FormulaError::Ref);
            }
            let Some(lk) = needle.to_lookup_key() else {
                return EvalValue::Error(FormulaError::NotFound);
            };
            let target_rid_opt = st
                .cross_lookup_indexes
                .get(&(key_sid, key_tid, key_fid, rev))
                .and_then(|idx| idx.by_key.get(&lk))
                .and_then(|v| v.first().copied());
            if let Some(target_rid) = target_rid_opt {
                let depth = CROSS_SHEET_EVAL_DEPTH.with(Cell::get);
                if depth >= MAX_CROSS_SHEET_EVAL_DEPTH {
                    return EvalValue::Error(FormulaError::Cycle);
                }
                CROSS_SHEET_EVAL_DEPTH.with(|c| c.set(depth + 1));
                let val = ext_cache.eval_cell(
                    &ext_doc,
                    &AllRecordsScope,
                    CellAddress::new(target_rid, res_fid),
                    is_en,
                );
                CROSS_SHEET_EVAL_DEPTH.with(|c| c.set(depth));
                return val;
            }
            return EvalValue::Error(FormulaError::NotFound);
        }
    }

    // Fast path O(1) quando ambas as colunas usam `TUDO(...)` (F28) com índice delta (`[E02]`).
    if let (Some((key_tid, key_fid)), Some((res_tid, res_fid))) =
        (all_expr_ids(&args[1]), all_expr_ids(&args[2]))
    {
        if key_tid == res_tid {
            // Se args[0] é referência direta escalar no mesmo registro, evita clonar String no needle.
            let direct_val = match &args[0] {
                CompiledExpr::Ref(FieldRef::SameRow(nfid))
                    if !st.column_exprs.contains_key(nfid)
                        && (doc.cell_overrides.is_empty()
                            || !doc
                                .cell_overrides
                                .contains_key(&CellAddress::new(record_id, *nfid))) =>
                {
                    let v = doc.cell_value(CellAddress::new(record_id, *nfid));
                    if matches!(v, nestor_core::Value::Invalid { .. }) {
                        None
                    } else {
                        Some(v)
                    }
                }
                _ => None,
            };

            let needle_eval = if direct_val.is_some() {
                None
            } else {
                let n = eval_expr(st, doc, scope, record_id, &args[0], is_en, stack);
                if let EvalValue::Error(e) = n {
                    return EvalValue::Error(e);
                }
                Some(n)
            };

            ensure_lookup_index(st, doc, scope, key_tid, key_fid, is_en, stack);
            let target_rid_opt = if let Some(idx) = st.lookup_indexes.get_mut(&(key_tid, key_fid)) {
                if let Some(nestor_core::Value::Text(s)) = direct_val {
                    if let Some(&cached) = idx.raw_text_first.get(s.as_str()) {
                        cached
                    } else {
                        let ik = IndexKey::Text(IndexKey::intern_lower(s, &mut idx.lower_cache));
                        let resolved = idx
                            .by_key
                            .get_mut(&ik)
                            .and_then(|bucket| find_first_in_bucket(doc, key_tid, bucket));
                        if idx.raw_text_first.len() < NEEDLE_TEXT_CACHE_LIMIT {
                            idx.raw_text_first.insert(s.clone(), resolved);
                        }
                        resolved
                    }
                } else {
                    let ik_opt = if let Some(raw_v) = direct_val {
                        IndexKey::from_core_value(raw_v, &mut idx.lower_cache)
                    } else if let Some(ref ev) = needle_eval {
                        IndexKey::from_eval_value(ev, &mut idx.lower_cache)
                    } else {
                        None
                    };
                    ik_opt.and_then(|ik| {
                        idx.by_key
                            .get_mut(&ik)
                            .and_then(|bucket| find_first_in_bucket(doc, key_tid, bucket))
                    })
                }
            } else {
                None
            };
            if let Some(target_rid) = target_rid_opt {
                return eval_cell_inner(
                    st,
                    doc,
                    scope,
                    CellAddress::new(target_rid, res_fid),
                    is_en,
                    stack,
                );
            }
            return EvalValue::Error(FormulaError::NotFound);
        }
    }

    let needle = eval_expr(st, doc, scope, record_id, &args[0], is_en, stack);
    if let EvalValue::Error(e) = needle {
        return EvalValue::Error(e);
    }
    let Some(key) = needle.to_lookup_key() else {
        return EvalValue::Error(FormulaError::NotFound);
    };

    let keys = eval_as_list(st, doc, scope, record_id, &args[1], is_en, stack);
    let results = eval_as_list(st, doc, scope, record_id, &args[2], is_en, stack);
    let len = keys.len().min(results.len());
    for i in 0..len {
        if keys[i].to_lookup_key().as_ref() == Some(&key) {
            return results[i].clone();
        }
    }
    EvalValue::Error(FormulaError::NotFound)
}

fn eval_filter_fn(
    st: &mut EvalCacheState,
    doc: &Document,
    scope: &dyn VisibilityScope,
    record_id: RecordId,
    args: &[CompiledExpr],
    is_en: bool,
    stack: &mut Vec<CellAddress>,
) -> EvalValue {
    // Suporta `FILTRAR(lista; listaBool)` ou `FILTRAR(Bloco[Col]; Bloco[Outra] > 10)` avaliando no contexto de cada registro correspondente quando possível.
    if let (
        CompiledExpr::Ref(FieldRef::Scoped {
            target_type: t_vals,
            field_id: f_vals,
        }),
        cond_expr,
    ) = (&args[0], &args[1])
    {
        if let Some(rec) = doc.record(record_id) {
            if rec.type_id != *t_vals {
                let mut desc = Vec::new();
                collect_descendants_of_type(doc, scope, record_id, *t_vals, false, &mut desc);
                let mut out = Vec::new();
                for did in desc {
                    let cval = eval_expr(st, doc, scope, did, cond_expr, is_en, stack);
                    if let EvalValue::Error(e) = cval {
                        return EvalValue::Error(e);
                    }
                    if matches!(cval, EvalValue::Boolean(true)) {
                        out.push(eval_cell_inner(
                            st,
                            doc,
                            scope,
                            CellAddress::new(did, *f_vals),
                            is_en,
                            stack,
                        ));
                    }
                }
                return EvalValue::List(out);
            }
        }
    }

    let vals = eval_as_list(st, doc, scope, record_id, &args[0], is_en, stack);
    let cond_arg = eval_expr(st, doc, scope, record_id, &args[1], is_en, stack);
    match cond_arg {
        EvalValue::Error(e) => EvalValue::Error(e),
        EvalValue::List(flags) => {
            let mut out = Vec::new();
            for (v, f) in vals.into_iter().zip(flags) {
                if matches!(f, EvalValue::Boolean(true)) {
                    out.push(v);
                }
            }
            EvalValue::List(out)
        }
        other => {
            let matcher = CriteriaMatcher::from_eval(&other, is_en);
            EvalValue::List(vals.into_iter().filter(|v| matcher.matches(v)).collect())
        }
    }
}

fn eval_text_fn(
    st: &mut EvalCacheState,
    doc: &Document,
    scope: &dyn VisibilityScope,
    record_id: RecordId,
    func: FuncId,
    args: &[CompiledExpr],
    is_en: bool,
    stack: &mut Vec<CellAddress>,
) -> EvalValue {
    let v0 = eval_expr(st, doc, scope, record_id, &args[0], is_en, stack);
    if let EvalValue::Error(e) = v0 {
        return EvalValue::Error(e);
    }
    if func == FuncId::Text {
        let fmt_v = eval_expr(st, doc, scope, record_id, &args[1], is_en, stack);
        if let EvalValue::Error(e) = fmt_v {
            return EvalValue::Error(e);
        }
        let fmt_raw = fmt_v.to_concat_string(is_en);
        let canonical = if is_en {
            fmt_raw
        } else {
            localized_to_canonical(&fmt_raw, NumberLocale::PT_BR)
        };
        let nloc = if is_en {
            NumberLocale::EN
        } else {
            NumberLocale::PT_BR
        };
        let styled = apply_custom_format(&v0.to_core_value_locale(is_en), &canonical, nloc);
        return EvalValue::Text(styled.text);
    }

    let s = v0.to_concat_string(is_en);
    match func {
        FuncId::Upper => EvalValue::Text(s.to_uppercase()),
        FuncId::Lower => EvalValue::Text(s.to_lowercase()),
        FuncId::Trim => {
            let collapsed: Vec<&str> = s.split_whitespace().collect();
            EvalValue::Text(collapsed.join(" "))
        }
        FuncId::Len => EvalValue::Number(Decimal::from_i64(s.chars().count() as i64)),
        FuncId::Left => {
            let n = if let Some(a1) = args.get(1) {
                let nv = eval_expr(st, doc, scope, record_id, a1, is_en, stack);
                let Ok(d) = to_number_strict(&nv) else {
                    return EvalValue::Error(nv.as_error().unwrap_or(FormulaError::Type));
                };
                let k = d.to_f64().trunc() as i64;
                if k < 0 {
                    return EvalValue::Error(FormulaError::Value);
                }
                k as usize
            } else {
                1
            };
            EvalValue::Text(s.chars().take(n).collect())
        }
        FuncId::Right => {
            let n = if let Some(a1) = args.get(1) {
                let nv = eval_expr(st, doc, scope, record_id, a1, is_en, stack);
                let Ok(d) = to_number_strict(&nv) else {
                    return EvalValue::Error(nv.as_error().unwrap_or(FormulaError::Type));
                };
                let k = d.to_f64().trunc() as i64;
                if k < 0 {
                    return EvalValue::Error(FormulaError::Value);
                }
                k as usize
            } else {
                1
            };
            let chars: Vec<char> = s.chars().collect();
            let start = chars.len().saturating_sub(n);
            EvalValue::Text(chars[start..].iter().collect())
        }
        FuncId::Mid => {
            let p_v = eval_expr(st, doc, scope, record_id, &args[1], is_en, stack);
            let n_v = eval_expr(st, doc, scope, record_id, &args[2], is_en, stack);
            let Ok(pd) = to_number_strict(&p_v) else {
                return EvalValue::Error(p_v.as_error().unwrap_or(FormulaError::Type));
            };
            let Ok(nd) = to_number_strict(&n_v) else {
                return EvalValue::Error(n_v.as_error().unwrap_or(FormulaError::Type));
            };
            let start_1 = pd.to_f64().trunc() as i64;
            let count = nd.to_f64().trunc() as i64;
            if start_1 < 1 || count < 0 {
                return EvalValue::Error(FormulaError::Value);
            }
            EvalValue::Text(
                s.chars()
                    .skip((start_1 - 1) as usize)
                    .take(count as usize)
                    .collect(),
            )
        }
        _ => EvalValue::Error(FormulaError::Value),
    }
}

fn eval_date_fn(
    st: &mut EvalCacheState,
    doc: &Document,
    scope: &dyn VisibilityScope,
    record_id: RecordId,
    func: FuncId,
    args: &[CompiledExpr],
    is_en: bool,
    stack: &mut Vec<CellAddress>,
) -> EvalValue {
    match func {
        FuncId::Date => {
            let yv = eval_expr(st, doc, scope, record_id, &args[0], is_en, stack);
            let mv = eval_expr(st, doc, scope, record_id, &args[1], is_en, stack);
            let dv = eval_expr(st, doc, scope, record_id, &args[2], is_en, stack);
            let (Ok(y), Ok(m), Ok(d)) = (
                to_number_strict(&yv),
                to_number_strict(&mv),
                to_number_strict(&dv),
            ) else {
                return EvalValue::Error(
                    yv.as_error()
                        .or(mv.as_error())
                        .or(dv.as_error())
                        .unwrap_or(FormulaError::Type),
                );
            };
            let yi = y.to_f64().trunc() as i32;
            let mi = m.to_f64().trunc() as i64;
            let di = d.to_f64().trunc() as i64;
            if !(1..=12).contains(&mi) || !(1..=31).contains(&di) {
                return EvalValue::Error(FormulaError::Num);
            }
            NaiveDate::from_ymd(yi, mi as u8, di as u8)
                .map(EvalValue::Date)
                .unwrap_or(EvalValue::Error(FormulaError::Num))
        }
        FuncId::Year | FuncId::Month | FuncId::Day => {
            let v = eval_expr(st, doc, scope, record_id, &args[0], is_en, stack);
            let d = match v {
                EvalValue::Error(e) => return EvalValue::Error(e),
                EvalValue::Date(d) | EvalValue::DateTime { date: d, .. } => d,
                EvalValue::Null => return EvalValue::Null,
                _ => return EvalValue::Error(FormulaError::Type),
            };
            let n = match func {
                FuncId::Year => i64::from(d.year),
                FuncId::Month => i64::from(d.month),
                FuncId::Day => i64::from(d.day),
                _ => 0,
            };
            EvalValue::Number(Decimal::from_i64(n))
        }
        FuncId::Hour | FuncId::Minute | FuncId::Second => {
            let v = eval_expr(st, doc, scope, record_id, &args[0], is_en, stack);
            let secs = match v {
                EvalValue::Error(e) => return EvalValue::Error(e),
                EvalValue::Time(s) | EvalValue::DateTime { seconds: s, .. } => i64::from(s),
                EvalValue::Duration(d) => match d.checked_abs() {
                    Some(a) => a,
                    None => return EvalValue::Error(FormulaError::Num),
                },
                EvalValue::Null => return EvalValue::Null,
                _ => return EvalValue::Error(FormulaError::Type),
            };
            let val = match func {
                FuncId::Hour => secs / 3600,
                FuncId::Minute => (secs % 3600) / 60,
                FuncId::Second => secs % 60,
                _ => 0,
            };
            EvalValue::Number(Decimal::from_i64(val))
        }
        FuncId::Days => {
            let v1 = eval_expr(st, doc, scope, record_id, &args[0], is_en, stack);
            let v2 = eval_expr(st, doc, scope, record_id, &args[1], is_en, stack);
            let d1 = match v1 {
                EvalValue::Error(e) => return EvalValue::Error(e),
                EvalValue::Date(d) | EvalValue::DateTime { date: d, .. } => d,
                _ => return EvalValue::Error(FormulaError::Type),
            };
            let d2 = match v2 {
                EvalValue::Error(e) => return EvalValue::Error(e),
                EvalValue::Date(d) | EvalValue::DateTime { date: d, .. } => d,
                _ => return EvalValue::Error(FormulaError::Type),
            };
            EvalValue::Number(Decimal::from_i64(d1.to_epoch_days() - d2.to_epoch_days()))
        }
        FuncId::Edate => {
            let v1 = eval_expr(st, doc, scope, record_id, &args[0], is_en, stack);
            let v2 = eval_expr(st, doc, scope, record_id, &args[1], is_en, stack);
            let d1 = match v1 {
                EvalValue::Error(e) => return EvalValue::Error(e),
                EvalValue::Date(d) | EvalValue::DateTime { date: d, .. } => d,
                _ => return EvalValue::Error(FormulaError::Type),
            };
            let Ok(m) = to_number_strict(&v2) else {
                return EvalValue::Error(v2.as_error().unwrap_or(FormulaError::Type));
            };
            d1.add_months_clamped(m.to_f64().trunc() as i32)
                .map(EvalValue::Date)
                .unwrap_or(EvalValue::Error(FormulaError::Num))
        }
        _ => EvalValue::Error(FormulaError::Value),
    }
}

fn eval_math_fn(
    st: &mut EvalCacheState,
    doc: &Document,
    scope: &dyn VisibilityScope,
    record_id: RecordId,
    func: FuncId,
    args: &[CompiledExpr],
    is_en: bool,
    stack: &mut Vec<CellAddress>,
) -> EvalValue {
    let v0 = eval_expr(st, doc, scope, record_id, &args[0], is_en, stack);
    let Ok(d0) = to_number_strict(&v0) else {
        return EvalValue::Error(v0.as_error().unwrap_or(FormulaError::Type));
    };
    match func {
        FuncId::Abs => d0
            .mantissa()
            .checked_abs()
            .and_then(|m| Decimal::from_parts(m, d0.scale()).ok())
            .map(EvalValue::Number)
            .unwrap_or(EvalValue::Error(FormulaError::Num)),
        FuncId::Sqrt => {
            if d0.mantissa() < 0 {
                return EvalValue::Error(FormulaError::Num);
            }
            Decimal::from_f64_checked(d0.to_f64().sqrt())
                .map(EvalValue::Number)
                .unwrap_or(EvalValue::Error(FormulaError::Num))
        }
        FuncId::Power => {
            let v1 = eval_expr(st, doc, scope, record_id, &args[1], is_en, stack);
            let Ok(d1) = to_number_strict(&v1) else {
                return EvalValue::Error(v1.as_error().unwrap_or(FormulaError::Type));
            };
            if d0.is_zero() && d1.mantissa() < 0 {
                return EvalValue::Error(FormulaError::DivZero);
            }
            Decimal::from_f64_checked(d0.to_f64().powf(d1.to_f64()))
                .map(EvalValue::Number)
                .unwrap_or(EvalValue::Error(FormulaError::Num))
        }
        FuncId::Mod => {
            let v1 = eval_expr(st, doc, scope, record_id, &args[1], is_en, stack);
            let Ok(d1) = to_number_strict(&v1) else {
                return EvalValue::Error(v1.as_error().unwrap_or(FormulaError::Type));
            };
            match d0.rem_euclid_excel(d1) {
                Ok(r) => EvalValue::Number(r),
                Err(nestor_core::DecimalError::DivisionByZero) => {
                    EvalValue::Error(FormulaError::DivZero)
                }
                Err(_) => EvalValue::Error(FormulaError::Num),
            }
        }
        FuncId::Round | FuncId::RoundUp | FuncId::RoundDown => {
            let v1 = eval_expr(st, doc, scope, record_id, &args[1], is_en, stack);
            let Ok(d1) = to_number_strict(&v1) else {
                return EvalValue::Error(v1.as_error().unwrap_or(FormulaError::Type));
            };
            let digits = decimal_to_i32_digits(d1);
            let res = match func {
                FuncId::Round => d0.round_dp_signed(digits),
                FuncId::RoundUp => d0.round_up_dp(digits),
                FuncId::RoundDown => d0.round_down_dp(digits),
                _ => Ok(d0),
            };
            res.map(EvalValue::Number)
                .unwrap_or(EvalValue::Error(FormulaError::Num))
        }
        _ => EvalValue::Error(FormulaError::Value),
    }
}

fn eval_stats_fn(
    st: &mut EvalCacheState,
    doc: &Document,
    scope: &dyn VisibilityScope,
    record_id: RecordId,
    func: FuncId,
    args: &[CompiledExpr],
    is_en: bool,
    stack: &mut Vec<CellAddress>,
) -> EvalValue {
    let extract_nums = |items: Vec<EvalValue>| -> Result<Vec<Decimal>, FormulaError> {
        let mut nums = Vec::new();
        for it in items {
            match it {
                EvalValue::Error(e) => return Err(e),
                EvalValue::Null => {}
                EvalValue::Number(d) => nums.push(d),
                _ => return Err(FormulaError::Type),
            }
        }
        Ok(nums)
    };

    if func == FuncId::Percentile {
        let list = eval_as_list(st, doc, scope, record_id, &args[0], is_en, stack);
        let kv = eval_expr(st, doc, scope, record_id, &args[1], is_en, stack);
        let Ok(kd) = to_number_strict(&kv) else {
            return EvalValue::Error(kv.as_error().unwrap_or(FormulaError::Type));
        };
        let k = kd.to_f64();
        if !(0.0..=1.0).contains(&k) {
            return EvalValue::Error(FormulaError::Num);
        }
        let mut nums = match extract_nums(list) {
            Ok(v) => v,
            Err(e) => return EvalValue::Error(e),
        };
        if nums.is_empty() {
            return EvalValue::Error(FormulaError::Num);
        }
        nums.sort();
        let pos = k * ((nums.len() - 1) as f64);
        let lo = pos.floor() as usize;
        let hi = pos.ceil() as usize;
        let frac = pos - (lo as f64);
        let v = nums[lo].to_f64() + frac * (nums[hi].to_f64() - nums[lo].to_f64());
        return Decimal::from_f64_checked(v)
            .map(EvalValue::Number)
            .unwrap_or(EvalValue::Error(FormulaError::Num));
    }

    let mut items = Vec::new();
    for a in args {
        match eval_expr(st, doc, scope, record_id, a, is_en, stack) {
            EvalValue::Error(e) => return EvalValue::Error(e),
            EvalValue::List(l) => items.extend(l),
            other => items.push(other),
        }
    }
    let mut nums = match extract_nums(items) {
        Ok(v) => v,
        Err(e) => return EvalValue::Error(e),
    };
    if nums.is_empty() {
        return EvalValue::Error(FormulaError::Num);
    }
    match func {
        FuncId::Median => {
            nums.sort();
            let n = nums.len();
            if n % 2 == 1 {
                EvalValue::Number(nums[n / 2])
            } else {
                nums[n / 2 - 1]
                    .checked_add(nums[n / 2])
                    .and_then(|s| s.div_rounded(Decimal::from_i64(2), 12))
                    .map(EvalValue::Number)
                    .unwrap_or(EvalValue::Error(FormulaError::Num))
            }
        }
        FuncId::Mode => {
            let mut counts: HashMap<Decimal, usize> = HashMap::new();
            for n in &nums {
                *counts.entry(*n).or_insert(0) += 1;
            }
            let max_c = counts.values().copied().max().unwrap_or(0);
            if max_c <= 1 {
                return EvalValue::Error(FormulaError::NotFound);
            }
            let winner = nums
                .into_iter()
                .find(|n| counts.get(n).copied().unwrap_or(0) == max_c)
                .unwrap();
            EvalValue::Number(winner)
        }
        FuncId::Stdev => {
            if nums.len() < 2 {
                return EvalValue::Error(FormulaError::DivZero);
            }
            let n = nums.len() as f64;
            let mean = nums.iter().map(|d| d.to_f64()).sum::<f64>() / n;
            let var = nums
                .iter()
                .map(|d| {
                    let diff = d.to_f64() - mean;
                    diff * diff
                })
                .sum::<f64>()
                / (n - 1.0);
            Decimal::from_f64_checked(var.sqrt())
                .map(EvalValue::Number)
                .unwrap_or(EvalValue::Error(FormulaError::Num))
        }
        _ => EvalValue::Error(FormulaError::Value),
    }
}

fn eval_positional_fn(
    st: &mut EvalCacheState,
    doc: &Document,
    scope: &dyn VisibilityScope,
    record_id: RecordId,
    func: FuncId,
    args: &[CompiledExpr],
    is_en: bool,
    stack: &mut Vec<CellAddress>,
) -> EvalValue {
    match func {
        FuncId::RowNum => match doc.record_position_in_parent(record_id) {
            Some((_, idx)) => EvalValue::Number(Decimal::from_i64((idx + 1) as i64)),
            None => EvalValue::Error(FormulaError::Ref),
        },
        FuncId::Siblings => match doc.sibling_count(record_id) {
            Some(cnt) => EvalValue::Number(Decimal::from_i64(cnt as i64)),
            None => EvalValue::Error(FormulaError::Ref),
        },
        FuncId::RunningSum => {
            let Some(CompiledExpr::Ref(FieldRef::SameRow(fid))) = args.first() else {
                return EvalValue::Error(FormulaError::Value);
            };
            let target_fid = *fid;
            let Some((parent_opt, idx)) = doc.record_position_in_parent(record_id) else {
                return EvalValue::Error(FormulaError::Ref);
            };
            let siblings_len = match parent_opt {
                Some((pid, cfid)) => doc.record(pid).map(|p| p.children(cfid).len()).unwrap_or(0),
                None => doc.root_records.len(),
            };
            if idx >= siblings_len {
                return EvalValue::Error(FormulaError::Ref);
            }

            let mut prefix = st
                .running_sum_cache
                .remove(&(parent_opt, target_fid))
                .unwrap_or_default();
            if prefix.term_numbers.len() > siblings_len {
                prefix.truncate_to(siblings_len);
            }

            let sibling_at = |pos: usize| -> Option<RecordId> {
                match parent_opt {
                    Some((pid, cfid)) => doc
                        .record(pid)
                        .and_then(|p| p.children(cfid).get(pos).copied()),
                    None => doc.root_records.get(pos).copied(),
                }
            };

            let mut had_circular = false;

            // 1. Atualiza apenas posições sujas `<= idx` via Fenwick Tree O(log N) (`[E02]`).
            let dirty_up_to: Vec<usize> = prefix.dirty_positions.range(..=idx).copied().collect();
            for pos in dirty_up_to {
                prefix.dirty_positions.remove(&pos);
                let Some(sid) = sibling_at(pos) else {
                    prefix.update_term(pos, Decimal::ZERO, Some(FormulaError::Ref));
                    continue;
                };
                let v = eval_cell_inner(
                    st,
                    doc,
                    scope,
                    CellAddress::new(sid, target_fid),
                    is_en,
                    stack,
                );
                match v {
                    EvalValue::Error(e) => {
                        if matches!(e, FormulaError::Cycle) {
                            had_circular = true;
                        }
                        prefix.update_term(pos, Decimal::ZERO, Some(e));
                    }
                    EvalValue::Null => prefix.update_term(pos, Decimal::ZERO, None),
                    EvalValue::Number(d) => prefix.update_term(pos, d, None),
                    _ => prefix.update_term(pos, Decimal::ZERO, Some(FormulaError::Type)),
                }
            }

            // 2. Se já existe erro até `idx` (após limpar posições sujas), retorna-o em O(1).
            if let Some((_, &err)) = prefix.errors.range(..=idx).next() {
                if !had_circular {
                    st.running_sum_cache
                        .insert((parent_opt, target_fid), prefix);
                }
                return EvalValue::Error(err);
            }

            // 3. Estende sob demanda `old_len..=idx` parando imediatamente em qualquer erro.
            let old_len = prefix.term_numbers.len();
            if idx >= old_len {
                let extra = (idx + 1) - old_len;
                prefix.term_numbers.reserve(extra);
                prefix.fenwick.reserve(extra);
                for pos in old_len..=idx {
                    let Some(sid) = sibling_at(pos) else {
                        prefix.push_term(Decimal::ZERO, Some(FormulaError::Ref));
                        break;
                    };
                    let v = eval_cell_inner(
                        st,
                        doc,
                        scope,
                        CellAddress::new(sid, target_fid),
                        is_en,
                        stack,
                    );
                    match v {
                        EvalValue::Error(e) => {
                            if matches!(e, FormulaError::Cycle) {
                                had_circular = true;
                            }
                            prefix.push_term(Decimal::ZERO, Some(e));
                            break;
                        }
                        EvalValue::Null => prefix.push_term(Decimal::ZERO, None),
                        EvalValue::Number(d) => {
                            prefix.push_term(d, None);
                            if prefix.overflowed {
                                prefix.errors.insert(pos, FormulaError::Num);
                                break;
                            }
                        }
                        _ => {
                            prefix.push_term(Decimal::ZERO, Some(FormulaError::Type));
                            break;
                        }
                    }
                }
            }

            let out = if let Some((_, &err)) = prefix.errors.range(..=idx).next() {
                EvalValue::Error(err)
            } else {
                match prefix.prefix_sum(idx) {
                    Ok(sum) => EvalValue::Number(sum),
                    Err(err) => EvalValue::Error(err),
                }
            };
            if !had_circular {
                st.running_sum_cache
                    .insert((parent_opt, target_fid), prefix);
            } else if old_len > 0 {
                prefix.truncate_to(old_len);
                st.running_sum_cache
                    .insert((parent_opt, target_fid), prefix);
            }
            out
        }
        _ => EvalValue::Error(FormulaError::Value),
    }
}

#[derive(Clone, Debug)]
enum CriteriaMatcher {
    IsBlank,
    NotBlank,
    Exact(EvalValue),
    Cmp(BinaryOp, EvalValue),
    Wildcard(String),
}

impl CriteriaMatcher {
    fn from_eval(crit: &EvalValue, _is_en: bool) -> Self {
        let EvalValue::Text(raw) = crit else {
            return if crit.is_null() {
                Self::IsBlank
            } else {
                Self::Exact(crit.clone())
            };
        };
        let s = raw.trim();
        if s.is_empty() {
            return Self::IsBlank;
        }
        if let Some(rest) = s.strip_prefix("<>") {
            let r = rest.trim();
            if r.is_empty() {
                return Self::NotBlank;
            }
            return Self::Cmp(BinaryOp::Ne, parse_criteria_operand(r));
        }
        for (prefix, op) in [
            (">=", BinaryOp::Ge),
            ("<=", BinaryOp::Le),
            (">", BinaryOp::Gt),
            ("<", BinaryOp::Lt),
            ("=", BinaryOp::Eq),
        ] {
            if let Some(rest) = s.strip_prefix(prefix) {
                let r = rest.trim();
                if r.is_empty() && op == BinaryOp::Eq {
                    return Self::IsBlank;
                }
                return Self::Cmp(op, parse_criteria_operand(r));
            }
        }
        if s.contains('*') || s.contains('?') {
            Self::Wildcard(s.to_lowercase())
        } else {
            Self::Exact(EvalValue::Text(s.to_string()))
        }
    }

    fn matches(&self, val: &EvalValue) -> bool {
        if val.is_error() {
            return false;
        }
        match self {
            Self::IsBlank => val.is_null() || matches!(val, EvalValue::Text(t) if t.is_empty()),
            Self::NotBlank => !val.is_null() && !matches!(val, EvalValue::Text(t) if t.is_empty()),
            Self::Exact(target) => match (val, target) {
                (EvalValue::Text(a), EvalValue::Text(b)) => a.to_lowercase() == b.to_lowercase(),
                _ => matches!(
                    eval_compare(BinaryOp::Eq, val, target),
                    EvalValue::Boolean(true)
                ),
            },
            Self::Cmp(op, rhs) => {
                if *op == BinaryOp::Eq {
                    if let (EvalValue::Text(a), EvalValue::Text(b)) = (val, rhs) {
                        if b.contains('*') || b.contains('?') {
                            return wildcard_match(&b.to_lowercase(), &a.to_lowercase());
                        }
                        return a.to_lowercase() == b.to_lowercase();
                    }
                }
                matches!(eval_compare(*op, val, rhs), EvalValue::Boolean(true))
            }
            Self::Wildcard(pat) => match val {
                EvalValue::Null => false,
                other => wildcard_match(pat, &other.to_concat_string(false).to_lowercase()),
            },
        }
    }
}

fn parse_criteria_operand(raw: &str) -> EvalValue {
    if let Ok(d) = Decimal::parse_user_input(raw) {
        return EvalValue::Number(d);
    }
    if let Ok(dt) = NaiveDate::parse_user_input(raw, NaiveDate::current_system_year()) {
        return EvalValue::Date(dt);
    }
    let up = raw.trim().to_uppercase();
    for &loc in Locale::all() {
        let kw = &loc.strings().formulas.keywords;
        if kw.bool_true.trim().to_uppercase() == up
            || kw
                .bool_true_aliases
                .iter()
                .any(|a| a.trim().to_uppercase() == up)
        {
            return EvalValue::Boolean(true);
        }
        if kw.bool_false.trim().to_uppercase() == up
            || kw
                .bool_false_aliases
                .iter()
                .any(|a| a.trim().to_uppercase() == up)
        {
            return EvalValue::Boolean(false);
        }
    }
    EvalValue::Text(raw.to_string())
}

fn wildcard_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star_idx, mut match_idx) = (None, 0usize);

    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_idx = Some(pi);
            match_idx = ti;
            pi += 1;
        } else if let Some(si) = star_idx {
            pi = si + 1;
            match_idx += 1;
            ti = match_idx;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

fn decimal_to_i64_days(n: Decimal) -> Option<i64> {
    let rounded = n.round_dp_signed(0).ok()?;
    i64::try_from(rounded.mantissa()).ok()
}

fn decimal_to_i32_digits(n: Decimal) -> i32 {
    let trunc = n.round_down_dp(0).unwrap_or(n);
    trunc
        .mantissa()
        .clamp(i128::from(i32::MIN), i128::from(i32::MAX)) as i32
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compile_user_formula;
    use nestor_core::{
        DataOp, FieldDef, Operation, RecordId, RecordSubtree, ScalarKind, Schema, TypeDef,
        UndoHistory, Value,
    };

    #[test]
    fn delta_lookup_index_and_fenwick_running_sum_match_naive_e02() {
        let mut schema = Schema::new_empty_with_root_name("Pedido");
        let root_tid = schema.root_type;

        let cli_f = FieldDef::scalar("Cliente", ScalarKind::Text);
        let cli_fid = cli_f.id;
        let val_f = FieldDef::scalar("Valor", ScalarKind::Number);
        let val_fid = val_f.id;
        let busca_f = FieldDef::scalar("Busca", ScalarKind::Number);
        let busca_fid = busca_f.id;
        let cont_f = FieldDef::scalar("Cont", ScalarKind::Number);
        let cont_fid = cont_f.id;
        let soma_f = FieldDef::scalar("SomaSe", ScalarKind::Number);
        let soma_fid = soma_f.id;
        let num_f = FieldDef::scalar("NumReg", ScalarKind::Number);
        let num_fid = num_f.id;
        let acum_f = FieldDef::scalar("Acum", ScalarKind::Number);
        let acum_fid = acum_f.id;

        let item_qty_f = FieldDef::scalar("Qtde", ScalarKind::Number);
        let item_qty_fid = item_qty_f.id;
        let item_td = TypeDef::new("Itens", vec![item_qty_f]);
        let item_tid = item_td.id;
        schema.types.insert(item_tid, item_td);
        let items_list_f = FieldDef::list("Itens", item_tid);
        let items_list_fid = items_list_f.id;

        schema.type_def_mut(root_tid).unwrap().fields.extend([
            cli_f,
            val_f,
            busca_f,
            cont_f,
            soma_f,
            num_f,
            acum_f,
            items_list_f,
        ]);

        let dag0 = DependencyGraph::from_schema(&schema);
        let formulas = [
            (
                busca_fid,
                "=BUSCAR([Cliente]; TUDO(Pedido[Cliente]); TUDO(Pedido[Valor]))",
            ),
            (cont_fid, "=CONT.SE(TUDO(Pedido[Cliente]); [Cliente])"),
            (
                soma_fid,
                "=SOMASE(TUDO(Pedido[Cliente]); [Cliente]; TUDO(Pedido[Valor]))",
            ),
            (num_fid, "=NUM.REG()"),
            (acum_fid, "=ACUMULADO([Valor])"),
        ];
        for (fid, src) in formulas {
            let comp = compile_user_formula(
                src,
                root_tid,
                Some(fid),
                &schema,
                &dag0,
                FormulaLocale::PtBr,
            )
            .unwrap();
            schema
                .type_def_mut(root_tid)
                .unwrap()
                .field_mut(fid)
                .unwrap()
                .formula = Some(comp.canonical);
        }

        let mut doc = Document::from_parts("e02-test", schema);
        let clients = ["Alfa", "alfa", "Beta", "Gama"];
        for i in 0..400usize {
            let mut r = RecordSubtree::new_empty(RecordId::from_u128(1000 + i as u128), root_tid);
            if i % 17 != 0 {
                r.scalar_values
                    .insert(cli_fid, Value::Text(clients[i % clients.len()].to_string()));
            }
            r.scalar_values.insert(
                val_fid,
                Value::Number(Decimal::from_i64(((i % 25) + 1) as i64)),
            );
            let mut c = RecordSubtree::new_empty(RecordId::from_u128(50_000 + i as u128), item_tid);
            c.scalar_values
                .insert(item_qty_fid, Value::Number(Decimal::from_i64(2)));
            r.children.insert(items_list_fid, vec![c]);
            doc.insert_subtree_at(None, i, r);
        }

        let verify_all = |d: &Document, inc: &EvalCache| {
            let fresh = EvalCache::new(d);
            let scope = AllRecordsScope;
            let keys: Vec<Option<LookupKey>> = d
                .root_records
                .iter()
                .map(|&rid| {
                    EvalValue::from_core_value(d.cell_value(CellAddress::new(rid, cli_fid)))
                        .to_lookup_key()
                })
                .collect();
            let vals: Vec<EvalValue> = d
                .root_records
                .iter()
                .map(|&rid| {
                    if let Some(CellOverride::Literal(v)) =
                        d.cell_overrides.get(&CellAddress::new(rid, val_fid))
                    {
                        EvalValue::from_core_value(v)
                    } else if matches!(
                        d.cell_overrides.get(&CellAddress::new(rid, val_fid)),
                        Some(CellOverride::Formula(_))
                    ) {
                        fresh.eval_cell(d, &scope, CellAddress::new(rid, val_fid), false)
                    } else {
                        EvalValue::from_core_value(d.cell_value(CellAddress::new(rid, val_fid)))
                    }
                })
                .collect();
            let mut naive_run = Decimal::ZERO;
            for (pos, &rid) in d.root_records.iter().enumerate() {
                // Comparação ingênua O(N) vs incremental
                let needle = keys[pos].clone();
                let mut exp_busca = EvalValue::Error(FormulaError::NotFound);
                let mut exp_cnt = 0i64;
                let mut exp_sum = Decimal::ZERO;
                if let Some(nk) = &needle {
                    for j in 0..d.root_records.len() {
                        if keys[j].as_ref() == Some(nk) {
                            if matches!(exp_busca, EvalValue::Error(FormulaError::NotFound)) {
                                exp_busca = vals[j].clone();
                            }
                            exp_cnt += 1;
                            if let EvalValue::Number(nv) = vals[j] {
                                exp_sum = exp_sum.checked_add(nv).unwrap();
                            }
                        }
                    }
                }
                if let EvalValue::Number(nv) = vals[pos] {
                    naive_run = naive_run.checked_add(nv).unwrap();
                }
                let got_busca = inc.eval_cell(d, &scope, CellAddress::new(rid, busca_fid), false);
                assert_eq!(got_busca, exp_busca, "BUSCAR divergiu em pos={pos}");
                assert_eq!(
                    got_busca,
                    fresh.eval_cell(d, &scope, CellAddress::new(rid, busca_fid), false)
                );
                let got_cont = inc.eval_cell(d, &scope, CellAddress::new(rid, cont_fid), false);
                assert_eq!(
                    got_cont,
                    EvalValue::Number(Decimal::from_i64(exp_cnt)),
                    "CONT.SE divergiu em pos={pos}"
                );
                let got_soma = inc.eval_cell(d, &scope, CellAddress::new(rid, soma_fid), false);
                assert_eq!(
                    got_soma,
                    EvalValue::Number(exp_sum),
                    "SOMASE divergiu em pos={pos}"
                );
                assert_eq!(
                    inc.eval_cell(d, &scope, CellAddress::new(rid, num_fid), false),
                    EvalValue::Number(Decimal::from_i64((pos + 1) as i64))
                );
                assert_eq!(
                    inc.eval_cell(d, &scope, CellAddress::new(rid, acum_fid), false),
                    EvalValue::Number(naive_run),
                    "ACUMULADO divergiu em pos={pos}"
                );
            }
        };

        let cache = EvalCache::new(&doc);
        let mut hist = UndoHistory::new();
        verify_all(&doc, &cache);
        assert!(cache.has_lookup_index(root_tid, cli_fid));

        // 1. Edita a 1ª ocorrência de "Alfa" (r1) -> r2/r4 deve assumir como 1ª ocorrência sem destruir o índice,
        // enquanto chaves não afetadas (ex.: "Gama" em pos 3) preservam seu valor já cacheado em BUSCAR.
        let r1 = doc.root_records[1];
        let untouched_gama_rid = doc.root_records[3]; // clients[3] == "Gama"
        assert!(cache.has_cached_value(&CellAddress::new(untouched_gama_rid, busca_fid)));
        let inv1 = hist
            .apply(
                &mut doc,
                Operation::Data(DataOp::SetCellValue {
                    address: CellAddress::new(r1, cli_fid),
                    value: Value::Text("DeltaUnico".into()),
                }),
                "edit cli",
            )
            .unwrap();
        cache.invalidate_on_change(&doc, &inv1);
        assert!(
            cache.has_lookup_index(root_tid, cli_fid),
            "índice de BUSCAR(TUDO) deve ser mantido por delta após edição"
        );
        assert!(
            cache.has_cached_value(&CellAddress::new(untouched_gama_rid, busca_fid)),
            "BUSCAR(TUDO) de chave não afetada ('Gama') deve permanecer cacheado após editar 'Alfa'"
        );
        verify_all(&doc, &cache);

        // 1b. Editar Valor de uma ocorrência não-primeira de "Gama" (pos 7) NÃO deve invalidar outras chaves nem outros "Gama".
        let second_gama_rid = doc.root_records[7];
        let untouched_beta_rid = doc.root_records[6]; // clients[6] == "Beta"
        assert!(cache.has_cached_value(&CellAddress::new(untouched_gama_rid, busca_fid)));
        assert!(cache.has_cached_value(&CellAddress::new(untouched_beta_rid, busca_fid)));
        let inv1b = hist
            .apply(
                &mut doc,
                Operation::Data(DataOp::SetCellValue {
                    address: CellAddress::new(second_gama_rid, val_fid),
                    value: Value::Number(Decimal::from_i64(555)),
                }),
                "edit non-first val",
            )
            .unwrap();
        cache.invalidate_on_change(&doc, &inv1b);
        assert!(cache.has_cached_value(&CellAddress::new(untouched_gama_rid, busca_fid)));
        assert!(cache.has_cached_value(&CellAddress::new(untouched_beta_rid, busca_fid)));
        verify_all(&doc, &cache);

        // 2. Edita valor na posição 5 (ACUMULADO + SOMASE + BUSCAR)
        let r5 = doc.root_records[5];
        let inv2 = hist
            .apply(
                &mut doc,
                Operation::Data(DataOp::SetCellValue {
                    address: CellAddress::new(r5, val_fid),
                    value: Value::Number(Decimal::from_i64(999)),
                }),
                "edit val",
            )
            .unwrap();
        cache.invalidate_on_change(&doc, &inv2);
        assert!(cache.has_lookup_index(root_tid, cli_fid));
        verify_all(&doc, &cache);

        // 3. Limpa célula chave
        let r2 = doc.root_records[2];
        let inv3 = hist
            .apply(
                &mut doc,
                Operation::Data(DataOp::ClearCellValue {
                    address: CellAddress::new(r2, cli_fid),
                }),
                "clear cli",
            )
            .unwrap();
        cache.invalidate_on_change(&doc, &inv3);
        assert!(cache.has_lookup_index(root_tid, cli_fid));
        verify_all(&doc, &cache);

        // 4. Insere raiz no início (index 0)
        let mut new_r = RecordSubtree::new_empty(RecordId::from_u128(999_001), root_tid);
        new_r
            .scalar_values
            .insert(cli_fid, Value::Text("ALFA".into()));
        new_r
            .scalar_values
            .insert(val_fid, Value::Number(Decimal::from_i64(777)));
        let inv4 = hist
            .apply(
                &mut doc,
                Operation::Data(DataOp::InsertRecord {
                    record: new_r,
                    index: 0,
                }),
                "insert root 0",
            )
            .unwrap();
        cache.invalidate_on_change(&doc, &inv4);
        assert!(cache.has_lookup_index(root_tid, cli_fid));
        verify_all(&doc, &cache);

        // 5. Exclui o registro recém-inserido (era a 1ª ocorrência de ALFA!)
        let inv5 = hist
            .apply(
                &mut doc,
                Operation::Data(DataOp::DeleteRecord {
                    record_id: RecordId::from_u128(999_001),
                }),
                "delete root 0",
            )
            .unwrap();
        cache.invalidate_on_change(&doc, &inv5);
        assert!(cache.has_lookup_index(root_tid, cli_fid));
        verify_all(&doc, &cache);

        // 6. Move raiz do fim para índice 2
        let last_r = *doc.root_records.last().unwrap();
        let inv6 = hist
            .apply(
                &mut doc,
                Operation::Data(DataOp::MoveRecord {
                    record_id: last_r,
                    new_parent: None,
                    new_index: 2,
                }),
                "move root",
            )
            .unwrap();
        cache.invalidate_on_change(&doc, &inv6);
        assert!(cache.has_lookup_index(root_tid, cli_fid));
        verify_all(&doc, &cache);

        // 7. Override literal + clear override + undo em cascata
        let r10 = doc.root_records[10];
        let inv7 = hist
            .apply(
                &mut doc,
                Operation::Data(DataOp::SetCellOverride {
                    address: CellAddress::new(r10, busca_fid),
                    override_val: CellOverride::Literal(Value::Number(Decimal::from_i64(12345))),
                }),
                "override busca",
            )
            .unwrap();
        cache.invalidate_on_change(&doc, &inv7);
        assert_eq!(
            cache.eval_cell(
                &doc,
                &AllRecordsScope,
                CellAddress::new(r10, busca_fid),
                false
            ),
            EvalValue::Number(Decimal::from_i64(12345))
        );
        while let Some(inv_u) = hist.undo(&mut doc).unwrap() {
            cache.invalidate_on_change(&doc, &inv_u);
            verify_all(&doc, &cache);
        }
        while let Some(inv_r) = hist.redo(&mut doc).unwrap() {
            cache.invalidate_on_change(&doc, &inv_r);
        }
    }
}
