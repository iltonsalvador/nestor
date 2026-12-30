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
//!
//! Opera sem mutar `Document` nem alterar IDs estáveis. `ViewState` é serializado
//! no `.eda` (`saved_views`), exceto `selection` (`#[serde(skip)]`) que existe apenas
//! em memória (`docs/03-modelo-e-arquitetura.md`, `docs/04-grade-layout-e-desempenho.md`).

pub mod aggregate;
pub mod cache;
pub mod charts;
pub mod conditional;
pub mod filter;
pub mod sort;

pub use aggregate::{AggKind, AggResult};
pub use cache::{ViewCache, ViewChangeReport};
pub use charts::{
    compute_gantt_bar, compute_gantt_scale, evaluate_gantt_row, progress_value_to_ratio,
    suggest_gantt_fields, value_to_timeline_num, GanttBarState, GanttScale, GanttScaleCache,
    PreparedGanttBar,
};
pub use conditional::{
    compute_fill_ratio, contrast_foreground, evaluate_cell_conditional,
    evaluate_cell_conditional_at, interpolate_color, ConditionalCache, ConditionalDataBar,
    ConditionalIcon, ConditionalVisual,
};
pub use filter::{ColumnFilter, FilterCondition, FilterOp};
pub use sort::{sort_record_ids, sort_record_ids_with, BlockSort, SortDirection};

use nestor_core::{CellAddress, ColumnGroupId, FieldId, RecordId, Schema, TypeId};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasherDefault, Hasher};

/// Hasher rápido sem dependências externas para chaves inteiras internas (`RecordId`, `FieldId`, `TypeId`).
#[derive(Clone, Debug, Default)]
pub struct FastHasher(u64);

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
        let lo = i as u64;
        let hi = (i >> 64) as u64;
        self.write_u64(lo);
        self.write_u64(hi);
    }
}

pub type ViewHashMap<K, V> = HashMap<K, V, BuildHasherDefault<FastHasher>>;
pub type ViewHashSet<K> = HashSet<K, BuildHasherDefault<FastHasher>>;

/// Intervalo retangular de células (âncora e foco).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CellRange {
    pub anchor: CellAddress,
    pub focus: CellAddress,
}

impl CellRange {
    #[must_use]
    pub const fn new(anchor: CellAddress, focus: CellAddress) -> Self {
        Self { anchor, focus }
    }
}

/// Seleção ativa na grade (suporta múltiplos intervalos e colunas entre blocos).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Selection {
    Cell(CellAddress),
    VisualRange {
        anchor: CellAddress,
        focus: CellAddress,
    },
    MultiRanges(Vec<CellRange>),
    Records(Vec<RecordId>),
    /// Seleção de todos os registros raiz visíveis em O(1) sem clonar `visible_roots` (`[E03]`).
    AllVisible,
    Columns(Vec<(TypeId, FieldId)>),
}

impl Selection {
    #[must_use]
    pub fn primary_cell(&self) -> Option<CellAddress> {
        match self {
            Self::Cell(c) => Some(*c),
            Self::VisualRange { focus, .. } => Some(*focus),
            Self::MultiRanges(ranges) => ranges.last().map(|r| r.focus),
            Self::Records(_) | Self::AllVisible | Self::Columns(_) => None,
        }
    }

    #[must_use]
    pub fn all_ranges(&self) -> Vec<CellRange> {
        match self {
            Self::Cell(c) => vec![CellRange::new(*c, *c)],
            Self::VisualRange { anchor, focus } => vec![CellRange::new(*anchor, *focus)],
            Self::MultiRanges(ranges) => ranges.clone(),
            Self::Records(_) | Self::AllVisible | Self::Columns(_) => Vec::new(),
        }
    }

    #[must_use]
    pub fn is_multi(&self) -> bool {
        match self {
            Self::Cell(_) => false,
            Self::VisualRange { anchor, focus } => anchor != focus,
            Self::MultiRanges(ranges) => {
                ranges.len() > 1 || ranges.iter().any(|r| r.anchor != r.focus)
            }
            Self::Records(_) | Self::AllVisible | Self::Columns(_) => true,
        }
    }
}

/// Estado completo de visualização do documento (separado de schema e dados).
///
/// Mantém recolhimento, filtros, ordenação, agregações e larguras/alturas sem
/// modificar o modelo; `selection` é descartada na serialização por ser transitória.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ViewState {
    pub collapsed_blocks: HashSet<FieldId>,
    #[serde(default)]
    pub collapsed_column_groups: HashSet<ColumnGroupId>,
    pub filters: HashMap<FieldId, ColumnFilter>,
    pub sorts: HashMap<TypeId, BlockSort>,
    pub aggregations: HashMap<FieldId, Vec<AggKind>>,
    #[serde(skip)]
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

    pub fn collapse_other_blocks(&mut self, schema: &Schema, keep_type_id: TypeId) {
        let ancestor_keep: HashSet<TypeId> = {
            let mut set = HashSet::new();
            let mut cur = Some(keep_type_id);
            let mut guard = 0usize;
            while let Some(tid) = cur {
                set.insert(tid);
                cur = schema.parent_of_type(tid).map(|(p, _)| p);
                guard += 1;
                if guard > schema.types.len() {
                    break;
                }
            }
            set
        };
        for (tid, fid) in schema.preorder_types() {
            if let Some(id) = fid {
                if ancestor_keep.contains(&tid) {
                    self.collapsed_blocks.remove(&id);
                } else {
                    self.collapsed_blocks.insert(id);
                }
            }
        }
    }

    pub fn toggle_column_group(&mut self, group_id: ColumnGroupId) {
        if !self.collapsed_column_groups.remove(&group_id) {
            self.collapsed_column_groups.insert(group_id);
        }
    }

    pub fn collapse_all_column_groups(&mut self, schema: &Schema) {
        for g in &schema.column_groups {
            self.collapsed_column_groups.insert(g.id);
        }
    }

    pub fn expand_all_column_groups(&mut self) {
        self.collapsed_column_groups.clear();
    }

    pub fn set_column_groups_to_level(
        &mut self,
        schema: &Schema,
        type_id_filter: Option<TypeId>,
        max_level: usize,
    ) {
        for g in &schema.column_groups {
            if let Some(tid) = type_id_filter {
                if g.type_id != tid {
                    continue;
                }
            }
            let depth = schema.group_depth_of(g.id);
            if depth >= max_level {
                self.collapsed_column_groups.insert(g.id);
            } else {
                self.collapsed_column_groups.remove(&g.id);
            }
        }
    }

    /// Retorna o conjunto de `FieldId` ocultos por grupos de colunas recolhidos (R65/R69).
    #[must_use]
    pub fn hidden_fields_by_collapsed_groups(&self, schema: &Schema) -> HashSet<FieldId> {
        let mut hidden = HashSet::new();
        for g in &schema.column_groups {
            if self.collapsed_column_groups.contains(&g.id) {
                hidden.extend(g.fields.iter().copied());
            }
        }
        hidden
    }

    /// Remapeia todos os identificadores deste `ViewState` para uma aba duplicada (`T12`).
    #[must_use]
    pub fn remap_cloned(&self, id_map: &nestor_core::SheetCloneIdMap, include_data: bool) -> Self {
        let mut out = Self {
            include_filtered_in_totals: self.include_filtered_in_totals,
            ..Self::default()
        };
        for &fid in &self.collapsed_blocks {
            if let Some(&nfid) = id_map.fields.get(&fid) {
                out.collapsed_blocks.insert(nfid);
            }
        }
        for &gid in &self.collapsed_column_groups {
            if let Some(&ngid) = id_map.column_groups.get(&gid) {
                out.collapsed_column_groups.insert(ngid);
            }
        }
        for (fid, flt) in &self.filters {
            if let Some(&nfid) = id_map.fields.get(fid) {
                out.filters.insert(nfid, flt.clone());
            }
        }
        for (tid, srt) in &self.sorts {
            if let (Some(&ntid), Some(&nfid)) =
                (id_map.types.get(tid), id_map.fields.get(&srt.field_id))
            {
                out.sorts.insert(
                    ntid,
                    BlockSort {
                        field_id: nfid,
                        direction: srt.direction,
                    },
                );
            }
        }
        for (fid, aggs) in &self.aggregations {
            if let Some(&nfid) = id_map.fields.get(fid) {
                out.aggregations.insert(nfid, aggs.clone());
            }
        }
        for (fid, &w) in &self.column_widths {
            if let Some(&nfid) = id_map.fields.get(fid) {
                out.column_widths.insert(nfid, w);
            }
        }
        if include_data {
            for (rid, &h) in &self.row_heights {
                if let Some(&nrid) = id_map.records.get(rid) {
                    out.row_heights.insert(nrid, h);
                }
            }
            for rid in &self.hidden_records {
                if let Some(&nrid) = id_map.records.get(rid) {
                    out.hidden_records.insert(nrid);
                }
            }
        }
        out
    }
}
