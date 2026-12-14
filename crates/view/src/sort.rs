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

use nestor_core::{Decimal, Document, FieldId, NaiveDate, RecordId, Value};
use nestor_formulas::EvalValue;
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::collections::HashMap;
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

enum DirectKey<'a> {
    Null,
    ErrorValue,
    Number(Decimal),
    Date(NaiveDate),
    Time(u32),
    DateTime(NaiveDate, u32),
    Duration(i64),
    Boolean(bool),
    Text(Rc<str>, &'a Value),
}

impl DirectKey<'_> {
    fn to_eval_value(&self) -> EvalValue {
        match self {
            Self::Null => EvalValue::Null,
            Self::ErrorValue => EvalValue::Error(nestor_formulas::FormulaError::Value),
            Self::Number(d) => EvalValue::Number(*d),
            Self::Date(d) => EvalValue::Date(*d),
            Self::Time(t) => EvalValue::Time(*t),
            Self::DateTime(d, s) => EvalValue::DateTime {
                date: *d,
                seconds: *s,
            },
            Self::Duration(d) => EvalValue::Duration(*d),
            Self::Boolean(b) => EvalValue::Boolean(*b),
            Self::Text(_, raw) => EvalValue::from_core_value(raw),
        }
    }
}

/// Ordena um slice de `RecordId` lendo `&Value` diretamente de `Document` (sem clones nem `RwLock`),
/// deduplicando `to_lowercase()` em textos de baixa cardinalidade.
pub fn sort_record_ids_direct(doc: &Document, ids: &mut [RecordId], sort: BlockSort) {
    if ids.len() <= 1 {
        return;
    }
    if ids.len() <= 16 {
        ids.sort_by(|&a, &b| cmp_record_values_direct(doc, a, b, sort));
        return;
    }
    let mut lower_cache: HashMap<&str, Rc<str>> = HashMap::new();
    let mut keyed: Vec<(RecordId, DirectKey<'_>)> = Vec::with_capacity(ids.len());
    for &rid in ids.iter() {
        let key = match doc.record(rid).map(|r| r.get_scalar(sort.field_id)) {
            None | Some(Value::Null) => DirectKey::Null,
            Some(Value::Invalid { .. }) => DirectKey::ErrorValue,
            Some(Value::Number(d)) => DirectKey::Number(*d),
            Some(Value::Date(d)) => DirectKey::Date(*d),
            Some(Value::Time(t)) => DirectKey::Time(*t),
            Some(Value::DateTime { date, seconds }) => DirectKey::DateTime(*date, *seconds),
            Some(Value::Duration(d)) => DirectKey::Duration(*d),
            Some(Value::Boolean(b)) => DirectKey::Boolean(*b),
            Some(v @ Value::Text(s)) => {
                let low = if let Some(cached) = lower_cache.get(s.as_str()) {
                    Rc::clone(cached)
                } else {
                    let rc: Rc<str> = Rc::from(s.to_lowercase());
                    lower_cache.insert(s.as_str(), Rc::clone(&rc));
                    rc
                };
                DirectKey::Text(low, v)
            }
        };
        keyed.push((rid, key));
    }

    keyed.sort_by(|(_, a), (_, b)| match (a, b) {
        (DirectKey::Null, DirectKey::Null) => Ordering::Equal,
        (DirectKey::Null, _) => Ordering::Greater,
        (_, DirectKey::Null) => Ordering::Less,
        (DirectKey::ErrorValue, DirectKey::ErrorValue) => Ordering::Equal,
        (DirectKey::ErrorValue, _) => Ordering::Greater,
        (_, DirectKey::ErrorValue) => Ordering::Less,
        _ => {
            let ord = match (a, b) {
                (DirectKey::Number(x), DirectKey::Number(y)) => x.cmp(y),
                (DirectKey::Date(x), DirectKey::Date(y)) => x.cmp(y),
                (DirectKey::Time(x), DirectKey::Time(y)) => x.cmp(y),
                (DirectKey::DateTime(dx, sx), DirectKey::DateTime(dy, sy)) => {
                    dx.cmp(dy).then_with(|| sx.cmp(sy))
                }
                (DirectKey::Duration(x), DirectKey::Duration(y)) => x.cmp(y),
                (DirectKey::Boolean(x), DirectKey::Boolean(y)) => x.cmp(y),
                (DirectKey::Text(x, _), DirectKey::Text(y, _)) => x.cmp(y),
                _ => a.to_eval_value().cmp_for_sort(&b.to_eval_value()),
            };
            match sort.direction {
                SortDirection::Asc => ord,
                SortDirection::Desc => ord.reverse(),
            }
        }
    });

    for (slot, (rid, _)) in ids.iter_mut().zip(keyed) {
        *slot = rid;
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
