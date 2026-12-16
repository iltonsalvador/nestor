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

//! Ordenação não destrutiva por bloco.
//!
//! Reordena apenas os `RecordId` visíveis no `ViewCache` sem alterar a ordem física
//! persistida em `Document`, mantendo erros ao fim e células vazias sempre por último.

use crate::FastHasher;
use nestor_core::{Decimal, Document, FieldId, NaiveDate, RecordId, Value};
use nestor_formulas::EvalValue;
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::collections::HashMap;
use std::hash::BuildHasherDefault;
use std::rc::Rc;

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SortDirection {
    Asc,
    Desc,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct BlockSort {
    pub field_id: FieldId,
    pub direction: SortDirection,
}

/// Ordena um slice de `RecordId` usando um campo escalar, mantendo valores vazios sempre por último.
pub fn sort_record_ids(doc: &Document, ids: &mut [RecordId], sort: BlockSort) {
    sort_record_ids_direct(doc, ids, sort);
}

#[derive(Copy, Clone)]
enum FastDirectKey<'a> {
    Null,
    ErrorValue,
    Number(Decimal),
    Date(NaiveDate),
    Time(u32),
    DateTime(NaiveDate, u32),
    Duration(i64),
    Boolean(bool),
    TextRank(u32, &'a Value),
}

impl FastDirectKey<'_> {
    fn to_eval_value(self) -> EvalValue {
        match self {
            Self::Null => EvalValue::Null,
            Self::ErrorValue => EvalValue::Error(nestor_formulas::FormulaError::Value),
            Self::Number(d) => EvalValue::Number(d),
            Self::Date(d) => EvalValue::Date(d),
            Self::Time(t) => EvalValue::Time(t),
            Self::DateTime(d, s) => EvalValue::DateTime {
                date: d,
                seconds: s,
            },
            Self::Duration(d) => EvalValue::Duration(d),
            Self::Boolean(b) => EvalValue::Boolean(b),
            Self::TextRank(_, raw) => EvalValue::from_core_value(raw),
        }
    }
}

/// Rede de ordenação estável inline para slices de 2 ou 3 itens (sem alocações nem `Vec::sort_by`).
#[inline]
fn sort_small_direct(doc: &Document, ids: &mut [RecordId], sort: BlockSort) {
    match ids.len() {
        0 | 1 => {}
        2 => {
            if cmp_record_values_direct(doc, ids[0], ids[1], sort) == Ordering::Greater {
                ids.swap(0, 1);
            }
        }
        3 => {
            if cmp_record_values_direct(doc, ids[0], ids[1], sort) == Ordering::Greater {
                ids.swap(0, 1);
            }
            if cmp_record_values_direct(doc, ids[1], ids[2], sort) == Ordering::Greater {
                ids.swap(1, 2);
                if cmp_record_values_direct(doc, ids[0], ids[1], sort) == Ordering::Greater {
                    ids.swap(0, 1);
                }
            }
        }
        _ => {
            ids.sort_by(|&a, &b| cmp_record_values_direct(doc, a, b, sort));
        }
    }
}

/// Ordena um slice de `RecordId` lendo `&Value` diretamente de `Document` (sem clones nem `RwLock`),
/// ranqueando textos distintos para comparação inteira O(N log N) em colunas de texto (`[E05]`).
pub fn sort_record_ids_direct(doc: &Document, ids: &mut [RecordId], sort: BlockSort) {
    if ids.len() <= 16 {
        sort_small_direct(doc, ids, sort);
        return;
    }

    let mut raw_to_uid: HashMap<&str, u32, BuildHasherDefault<FastHasher>> = HashMap::default();
    let mut unique_texts: Vec<(String, u32)> = Vec::new();
    let mut uids_or_sentinel: Vec<u32> = Vec::with_capacity(ids.len());
    let mut all_text_like = ids.len() < (u32::MAX as usize);
    let mut fallback_keys: Vec<(RecordId, FastDirectKey<'_>)> = Vec::new();

    const SENTINEL_NULL: u32 = u32::MAX;
    const SENTINEL_ERR: u32 = u32::MAX - 1;

    for (idx, &rid) in ids.iter().enumerate() {
        let val_opt = doc.record(rid).map(|r| r.get_scalar(sort.field_id));
        if all_text_like {
            match val_opt {
                None | Some(Value::Null) => uids_or_sentinel.push(SENTINEL_NULL),
                Some(Value::Invalid { .. }) => uids_or_sentinel.push(SENTINEL_ERR),
                Some(Value::Text(s)) => {
                    let uid = if let Some(&existing) = raw_to_uid.get(s.as_str()) {
                        existing
                    } else {
                        let next_uid = unique_texts.len() as u32;
                        if next_uid >= SENTINEL_ERR {
                            all_text_like = false;
                            // Fallback raro (>4B únicos).
                            fallback_keys.reserve(ids.len());
                            for &r0 in &ids[..idx] {
                                let k0 = value_to_fast_key(
                                    doc.record(r0).map(|r| r.get_scalar(sort.field_id)),
                                    &mut raw_to_uid,
                                    &mut unique_texts,
                                );
                                fallback_keys.push((r0, k0));
                            }
                            let k_cur =
                                value_to_fast_key(val_opt, &mut raw_to_uid, &mut unique_texts);
                            fallback_keys.push((rid, k_cur));
                            continue;
                        }
                        unique_texts.push((s.to_lowercase(), next_uid));
                        raw_to_uid.insert(s.as_str(), next_uid);
                        next_uid
                    };
                    uids_or_sentinel.push(uid);
                }
                _ => {
                    all_text_like = false;
                    fallback_keys.reserve(ids.len());
                    for (&r0, &u0) in ids[..idx].iter().zip(&uids_or_sentinel) {
                        let k0 = match u0 {
                            SENTINEL_NULL => FastDirectKey::Null,
                            SENTINEL_ERR => FastDirectKey::ErrorValue,
                            uid => {
                                let v0 = doc
                                    .record(r0)
                                    .map(|r| r.get_scalar(sort.field_id))
                                    .unwrap_or(&Value::Null);
                                FastDirectKey::TextRank(uid, v0)
                            }
                        };
                        fallback_keys.push((r0, k0));
                    }
                    let k_cur = value_to_fast_key(val_opt, &mut raw_to_uid, &mut unique_texts);
                    fallback_keys.push((rid, k_cur));
                }
            }
        } else {
            let k_cur = value_to_fast_key(val_opt, &mut raw_to_uid, &mut unique_texts);
            fallback_keys.push((rid, k_cur));
        }
    }

    // Ordena strings minúsculas únicas uma única vez para mapear uid -> rank canônico em u32.
    let mut uid_rank: Vec<u32> = Vec::new();
    if !unique_texts.is_empty() {
        unique_texts.sort_by(|a, b| a.0.cmp(&b.0));
        uid_rank.resize(unique_texts.len(), 0);
        let mut cur_rank: u32 = 0;
        for i in 0..unique_texts.len() {
            if i > 0 && unique_texts[i].0 != unique_texts[i - 1].0 {
                cur_rank += 1;
            }
            uid_rank[unique_texts[i].1 as usize] = cur_rank;
        }
        let max_rank = cur_rank;

        if all_text_like {
            let mut packed: Vec<u64> = Vec::with_capacity(ids.len());
            for (idx, &u) in uids_or_sentinel.iter().enumerate() {
                let rank = match u {
                    SENTINEL_NULL => SENTINEL_NULL,
                    SENTINEL_ERR => SENTINEL_ERR,
                    uid => {
                        let r = uid_rank[uid as usize];
                        match sort.direction {
                            SortDirection::Asc => r,
                            SortDirection::Desc => max_rank - r,
                        }
                    }
                };
                packed.push(((rank as u64) << 32) | (idx as u64));
            }
            packed.sort_unstable();
            let orig = ids.to_vec();
            for (slot, p) in ids.iter_mut().zip(packed) {
                *slot = orig[(p & 0xFFFF_FFFF) as usize];
            }
            return;
        }
    } else if all_text_like {
        // Todos nulos ou erros.
        let mut packed: Vec<u64> = Vec::with_capacity(ids.len());
        for (idx, &u) in uids_or_sentinel.iter().enumerate() {
            packed.push(((u as u64) << 32) | (idx as u64));
        }
        packed.sort_unstable();
        let orig = ids.to_vec();
        for (slot, p) in ids.iter_mut().zip(packed) {
            *slot = orig[(p & 0xFFFF_FFFF) as usize];
        }
        return;
    }

    // Caminho geral (numérico, data, booleano ou misto) usando `FastDirectKey` Copy + ranks resolvidos.
    if !uid_rank.is_empty() {
        for (_, k) in &mut fallback_keys {
            if let FastDirectKey::TextRank(uid, _) = k {
                *uid = uid_rank[*uid as usize];
            }
        }
    }
    fallback_keys.sort_by(|(_, a), (_, b)| match (a, b) {
        (FastDirectKey::Null, FastDirectKey::Null) => Ordering::Equal,
        (FastDirectKey::Null, _) => Ordering::Greater,
        (_, FastDirectKey::Null) => Ordering::Less,
        (FastDirectKey::ErrorValue, FastDirectKey::ErrorValue) => Ordering::Equal,
        (FastDirectKey::ErrorValue, _) => Ordering::Greater,
        (_, FastDirectKey::ErrorValue) => Ordering::Less,
        _ => {
            let ord = match (a, b) {
                (FastDirectKey::Number(x), FastDirectKey::Number(y)) => x.cmp(y),
                (FastDirectKey::Date(x), FastDirectKey::Date(y)) => x.cmp(y),
                (FastDirectKey::Time(x), FastDirectKey::Time(y)) => x.cmp(y),
                (FastDirectKey::DateTime(dx, sx), FastDirectKey::DateTime(dy, sy)) => {
                    dx.cmp(dy).then_with(|| sx.cmp(sy))
                }
                (FastDirectKey::Duration(x), FastDirectKey::Duration(y)) => x.cmp(y),
                (FastDirectKey::Boolean(x), FastDirectKey::Boolean(y)) => x.cmp(y),
                (FastDirectKey::TextRank(x, _), FastDirectKey::TextRank(y, _)) => x.cmp(y),
                _ => a.to_eval_value().cmp_for_sort(&b.to_eval_value()),
            };
            match sort.direction {
                SortDirection::Asc => ord,
                SortDirection::Desc => ord.reverse(),
            }
        }
    });

    for (slot, (rid, _)) in ids.iter_mut().zip(fallback_keys) {
        *slot = rid;
    }
}

fn value_to_fast_key<'a>(
    val_opt: Option<&'a Value>,
    raw_to_uid: &mut HashMap<&'a str, u32, BuildHasherDefault<FastHasher>>,
    unique_texts: &mut Vec<(String, u32)>,
) -> FastDirectKey<'a> {
    match val_opt {
        None | Some(Value::Null) => FastDirectKey::Null,
        Some(Value::Invalid { .. }) => FastDirectKey::ErrorValue,
        Some(Value::Number(d)) => FastDirectKey::Number(*d),
        Some(Value::Date(d)) => FastDirectKey::Date(*d),
        Some(Value::Time(t)) => FastDirectKey::Time(*t),
        Some(Value::DateTime { date, seconds }) => FastDirectKey::DateTime(*date, *seconds),
        Some(Value::Duration(d)) => FastDirectKey::Duration(*d),
        Some(Value::Boolean(b)) => FastDirectKey::Boolean(*b),
        Some(v @ Value::Text(s)) => {
            let uid = if let Some(&existing) = raw_to_uid.get(s.as_str()) {
                existing
            } else {
                let next_uid = unique_texts.len() as u32;
                unique_texts.push((s.to_lowercase(), next_uid));
                raw_to_uid.insert(s.as_str(), next_uid);
                next_uid
            };
            FastDirectKey::TextRank(uid, v)
        }
    }
}

/// Compara apenas o valor escalar do campo entre dois registros (`sort_by` já é estável).
#[must_use]
pub fn cmp_record_values_direct(
    doc: &Document,
    a: RecordId,
    b: RecordId,
    sort: BlockSort,
) -> Ordering {
    if a == b {
        return Ordering::Equal;
    }
    let va = doc.record(a).map(|r| r.get_scalar(sort.field_id));
    let vb = doc.record(b).map(|r| r.get_scalar(sort.field_id));
    match (va, vb) {
        (None | Some(Value::Null), None | Some(Value::Null)) => Ordering::Equal,
        (None | Some(Value::Null), _) => Ordering::Greater,
        (_, None | Some(Value::Null)) => Ordering::Less,
        (Some(Value::Invalid { .. }), Some(Value::Invalid { .. })) => Ordering::Equal,
        (Some(Value::Invalid { .. }), _) => Ordering::Greater,
        (_, Some(Value::Invalid { .. })) => Ordering::Less,
        (Some(xa), Some(xb)) => {
            let base = match (xa, xb) {
                (Value::Number(x), Value::Number(y)) => x.cmp(y),
                (Value::Date(x), Value::Date(y)) => x.cmp(y),
                (Value::Time(x), Value::Time(y)) => x.cmp(y),
                (
                    Value::DateTime {
                        date: dx,
                        seconds: sx,
                    },
                    Value::DateTime {
                        date: dy,
                        seconds: sy,
                    },
                ) => dx.cmp(dy).then_with(|| sx.cmp(sy)),
                (Value::Duration(x), Value::Duration(y)) => x.cmp(y),
                (Value::Boolean(x), Value::Boolean(y)) => x.cmp(y),
                (Value::Text(x), Value::Text(y)) => {
                    if x == y {
                        Ordering::Equal
                    } else {
                        x.to_lowercase().cmp(&y.to_lowercase())
                    }
                }
                _ => EvalValue::from_core_value(xa).cmp_for_sort(&EvalValue::from_core_value(xb)),
            };
            match sort.direction {
                SortDirection::Asc => base,
                SortDirection::Desc => base.reverse(),
            }
        }
    }
}

/// Compara dois registros de mesmo bloco usando leitura direta e desempate canônico
/// pela ordem física em `Document` (`O(1)` via `record_position_in_parent`).
#[must_use]
pub fn cmp_records_direct(doc: &Document, a: RecordId, b: RecordId, sort: BlockSort) -> Ordering {
    let ord = cmp_record_values_direct(doc, a, b, sort);
    if ord != Ordering::Equal {
        return ord;
    }
    let ia = doc
        .record_position_in_parent(a)
        .map(|(_, i)| i)
        .unwrap_or(usize::MAX);
    let ib = doc
        .record_position_in_parent(b)
        .map(|(_, i)| i)
        .unwrap_or(usize::MAX);
    ia.cmp(&ib)
}

/// Ordena um slice de `RecordId` usando um avaliador arbitrário (`EvalValue`), mantendo erros ao fim e vazios por último (F37).
pub fn sort_record_ids_with<F>(ids: &mut [RecordId], direction: SortDirection, mut eval_fn: F)
where
    F: FnMut(RecordId) -> EvalValue,
{
    if ids.len() <= 1 {
        return;
    }
    let mut lower_cache: HashMap<String, Rc<str>> = HashMap::new();
    let mut keyed: Vec<(RecordId, EvalValue, Option<Rc<str>>)> = ids
        .iter()
        .copied()
        .map(|rid| {
            let v = eval_fn(rid);
            let text_lower = match &v {
                EvalValue::Text(s) => {
                    if let Some(cached) = lower_cache.get(s.as_str()) {
                        Some(Rc::clone(cached))
                    } else {
                        let rc: Rc<str> = Rc::from(s.to_lowercase());
                        lower_cache.insert(s.clone(), Rc::clone(&rc));
                        Some(rc)
                    }
                }
                _ => None,
            };
            (rid, v, text_lower)
        })
        .collect();
    keyed.sort_by(|(_, a, a_low), (_, b, b_low)| {
        if a.is_null() && b.is_null() {
            Ordering::Equal
        } else if a.is_null() {
            Ordering::Greater
        } else if b.is_null() {
            Ordering::Less
        } else if a.is_error() && !b.is_error() {
            Ordering::Greater
        } else if !a.is_error() && b.is_error() {
            Ordering::Less
        } else if a.is_error() && b.is_error() {
            a.cmp_for_sort(b)
        } else {
            let ord = match (a_low, b_low) {
                (Some(al), Some(bl)) => al.cmp(bl),
                _ => a.cmp_for_sort(b),
            };
            match direction {
                SortDirection::Asc => ord,
                SortDirection::Desc => ord.reverse(),
            }
        }
    });
    for (slot, (rid, _, _)) in ids.iter_mut().zip(keyed) {
        *slot = rid;
    }
}
