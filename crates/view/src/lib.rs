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

//! Motor de visão não destrutiva: filtros, ordenação, agregações e seleção.

pub mod aggregate;
pub mod cache;
pub mod filter;
pub mod sort;

pub use aggregate::{AggKind, AggResult};
pub use cache::ViewCache;
pub use filter::{ColumnFilter, FilterCondition, FilterOp};
pub use sort::{BlockSort, SortDirection};

use nestor_core::{CellAddress, FieldId, RecordId, Schema, TypeId};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

/// Seleção ativa na grade.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Selection {
    Cell(CellAddress),
    VisualRange {
        anchor: CellAddress,
        focus: CellAddress,
    },
    Records(Vec<RecordId>),
    Columns {
        type_id: TypeId,
        fields: Vec<FieldId>,
    },
}

impl Selection {
    #[must_use]
    pub fn primary_cell(&self) -> Option<CellAddress> {
        match self {
            Self::Cell(c) => Some(*c),
            Self::VisualRange { focus, .. } => Some(*focus),
            Self::Records(_) | Self::Columns { .. } => None,
        }
    }
}

/// Estado completo de visualização do documento (separado de schema e dados).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ViewState {
    pub collapsed_blocks: HashSet<FieldId>,
    pub filters: HashMap<FieldId, ColumnFilter>,
    pub sorts: HashMap<TypeId, BlockSort>,
    pub aggregations: HashMap<FieldId, Vec<AggKind>>,
    pub column_widths: HashMap<FieldId, f32>,
    #[serde(default)]
    pub row_heights: HashMap<RecordId, i64>,
    #[serde(default)]
    pub hidden_records: HashSet<RecordId>,
    pub include_filtered_in_totals: bool,
    #[serde(skip)]
    pub selection: Option<Selection>,
}

impl ViewState {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn collapse_all(&mut self, schema: &Schema) {
        self.collapsed_blocks.clear();
        for (_, fid) in schema.preorder_types() {
            if let Some(id) = fid {
                self.collapsed_blocks.insert(id);
            }
        }
    }

    pub fn expand_all(&mut self) {
        self.collapsed_blocks.clear();
    }

    /// Expande até o nível `max_level` (1 = raiz, 2 = coleções diretas, ...) e recolhe o restante.
    pub fn expand_to_level(&mut self, schema: &Schema, max_level: usize) {
        self.collapsed_blocks.clear();
        for (tid, fid) in schema.preorder_types() {
            if let Some(id) = fid {
                let depth = schema.type_depth(tid);
                if depth > max_level {
                    self.collapsed_blocks.insert(id);
                }
            }
        }
    }

    #[must_use]
    pub fn has_active_filters(&self) -> bool {
        self.filters.values().any(|f| !f.is_noop())
    }

    pub fn clear_all_filters(&mut self) {
        self.filters.clear();
    }

    #[must_use]
    pub fn has_hidden_records(&self) -> bool {
        !self.hidden_records.is_empty()
    }

    pub fn unhide_all_records(&mut self) {
        self.hidden_records.clear();
    }
}
