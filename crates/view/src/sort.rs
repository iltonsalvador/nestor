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

use nestor_core::{Document, FieldId, RecordId};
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
    ids.sort_by(|&a_id, &b_id| {
        let va = doc.record(a_id).map(|r| r.get_scalar(sort.field_id));
        let vb = doc.record(b_id).map(|r| r.get_scalar(sort.field_id));
        match (va, vb) {
            (Some(a), Some(b)) => {
                if a.is_null() && b.is_null() {
                    Ordering::Equal
                } else if a.is_null() {
                    Ordering::Greater
                } else if b.is_null() {
                    Ordering::Less
                } else {
                    let ord = a.cmp_for_sort(b);
                    match sort.direction {
                        SortDirection::Asc => ord,
                        SortDirection::Desc => ord.reverse(),
                    }
                }
            }
            _ => Ordering::Equal,
        }
    });
}
