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

use nestor_core::{Document, FieldId, RecordId};
use nestor_formulas::EvalValue;
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;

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
    sort_record_ids_with(ids, sort.direction, |rid| {
        doc.record(rid)
            .map(|r| EvalValue::from_core_value(r.get_scalar(sort.field_id)))
            .unwrap_or(EvalValue::Null)
    });
}

/// Ordena um slice de `RecordId` usando um avaliador arbitrário (`EvalValue`), mantendo erros ao fim e vazios por último (F37).
pub fn sort_record_ids_with<F>(ids: &mut [RecordId], direction: SortDirection, mut eval_fn: F)
where
    F: FnMut(RecordId) -> EvalValue,
{
    let mut keyed: Vec<(RecordId, EvalValue, Option<String>)> = ids
        .iter()
        .copied()
        .map(|rid| {
            let v = eval_fn(rid);
            let text_lower = match &v {
                EvalValue::Text(s) => Some(s.to_lowercase()),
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
