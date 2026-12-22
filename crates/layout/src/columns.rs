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

//! Geração de colunas folha e cabeçalhos de blocos com clipping horizontal O(log C).
//!
//! Reserva espaço físico para blocos recolhidos (`CollapsedBlock`, 36–64 px) e grupos
//! recolhidos no próprio fluxo horizontal de colunas para evitar widgets flutuantes e
//! manter a rolagem horizontal consistente (`docs/04-grade-layout-e-desempenho.md`).

use nestor_core::{ChartId, ColumnGroupId, FieldId, ScalarKind, Schema, TypeId};
use nestor_view::ViewState;
use std::collections::{HashMap, HashSet};
use std::ops::Range;

pub const DEFAULT_COLUMN_WIDTH: f32 = 130.0;
pub const COLLAPSED_BLOCK_WIDTH: f32 = 44.0;
pub const COLLAPSED_BLOCK_MIN_WIDTH: f32 = 36.0;
pub const COLLAPSED_BLOCK_MAX_WIDTH: f32 = 64.0;
pub const COLLAPSED_GROUP_MARKER_WIDTH: f32 = 20.0;
pub const EMPTY_BLOCK_WIDTH: f32 = 150.0;
pub const RECORD_BAR_WIDTH: f32 = 14.0;

/// Garante que a largura configurada para colunas recolhidas fique dentro de `[36, 64]` px.
#[must_use]
pub fn clamp_collapsed_block_width(width: f32) -> f32 {
    if width.is_finite() {
        width.clamp(COLLAPSED_BLOCK_MIN_WIDTH, COLLAPSED_BLOCK_MAX_WIDTH)
    } else {
        COLLAPSED_BLOCK_WIDTH
    }
}

/// Divide a largura da coluna recolhida entre a pista do rótulo vertical (esquerda, ~20 px em 44 px)
/// e a pista das pílulas de contagem (direita, ~24 px em 44 px).
///
/// A divisão no layout garante que o pintor desenhe o nome vertical fixo na pista
/// esquerda enquanto apenas as pílulas acompanham a rolagem vertical (`docs/02-interface-e-interacao.md`).
#[must_use]
pub fn collapsed_block_lane_widths(total_width: f32) -> (f32, f32) {
    let w = clamp_collapsed_block_width(total_width);
    let label_w = (w * (20.0 / 44.0)).round().clamp(16.0, 28.0);
    let pill_w = (w - label_w).max(16.0);
    (label_w, pill_w)
}

#[derive(Clone, Debug)]
pub enum LeafKind {
    Scalar {
        field_id: FieldId,
        field_name: String,
        scalar_kind: ScalarKind,
    },
    CollapsedBlock {
        collection_field: FieldId,
        child_type: TypeId,
        title: String,
    },
    CollapsedGroupMarker {
        group_id: ColumnGroupId,
        type_id: TypeId,
        hidden_fields: Vec<FieldId>,
        has_active_filter: bool,
    },
    EmptyTypePlaceholder {
        type_id: TypeId,
    },
    SiblingChart {
        chart_id: ChartId,
        type_id: TypeId,
        title: String,
    },
}

#[derive(Clone, Debug)]
pub struct LeafColumn {
    pub owner_type: TypeId,
    pub collection_field: Option<FieldId>,
    pub depth: usize,
    pub x: f32,
    pub width: f32,
    pub kind: LeafKind,
}

impl LeafColumn {
    #[must_use]
    pub fn field_id(&self) -> Option<FieldId> {
        match self.kind {
            LeafKind::Scalar { field_id, .. } => Some(field_id),
            LeafKind::CollapsedBlock {
                collection_field, ..
            } => Some(collection_field),
            LeafKind::CollapsedGroupMarker { .. }
            | LeafKind::EmptyTypePlaceholder { .. }
            | LeafKind::SiblingChart { .. } => None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct BlockHeaderSpan {
    pub type_id: TypeId,
    pub parent_type: Option<TypeId>,
    pub collection_field: Option<FieldId>,
    pub title: String,
    pub depth: usize,
    pub x: f32,
    pub width: f32,
    pub subtree_end_x: f32,
    pub collapsed: bool,
    pub has_record_bar: bool,
}

#[derive(Clone, Debug)]
pub struct ColumnGroupSpan {
    pub group_id: ColumnGroupId,
    pub type_id: TypeId,
    pub depth: usize,
    pub x: f32,
    pub width: f32,
    pub collapsed: bool,
    pub summary_on_left: bool,
    pub hidden_count: usize,
    pub has_active_filter: bool,
}

#[derive(Clone, Debug, Default)]
pub struct ColumnLayout {
    pub leaves: Vec<LeafColumn>,
    pub blocks: Vec<BlockHeaderSpan>,
    pub block_by_type: HashMap<TypeId, usize>,
    pub column_groups: Vec<ColumnGroupSpan>,
    pub max_group_depth: usize,
    pub total_width: f32,
}

impl ColumnLayout {
    #[must_use]
    pub fn build(schema: &Schema, view: &ViewState) -> Self {
        Self::build_with_collapsed_width(schema, view, COLLAPSED_BLOCK_WIDTH)
    }

    #[must_use]
    pub fn build_with_collapsed_width(
        schema: &Schema,
        view: &ViewState,
        collapsed_block_width: f32,
    ) -> Self {
        let mut out = Self::default();
        let mut cursor_x = 0.0f32;
        out.append_type(
            schema,
            view,
            schema.root_type,
            None,
            None,
            1,
            &mut cursor_x,
            clamp_collapsed_block_width(collapsed_block_width),
        );
        out.total_width = cursor_x;
        out
    }

    #[allow(clippy::too_many_arguments)]
    fn append_type(
        &mut self,
        schema: &Schema,
        view: &ViewState,
        type_id: TypeId,
        parent_type: Option<TypeId>,
        collection_field: Option<FieldId>,
        depth: usize,
        cursor_x: &mut f32,
        collapsed_block_width: f32,
    ) {
        let Some(td) = schema.type_def(type_id) else {
            return;
        };
        let title = schema.block_path(type_id).join(" › ");

        if let Some(coll_fid) = collection_field {
            if view.collapsed_blocks.contains(&coll_fid) {
                let w = clamp_collapsed_block_width(collapsed_block_width);
                let block_idx = self.blocks.len();
                self.blocks.push(BlockHeaderSpan {
                    type_id,
                    parent_type,
                    collection_field: Some(coll_fid),
                    title: td.name.clone(),
                    depth,
                    x: *cursor_x,
                    width: w,
                    subtree_end_x: *cursor_x + w,
                    collapsed: true,
                    has_record_bar: false,
                });
                self.block_by_type.insert(type_id, block_idx);
                self.leaves.push(LeafColumn {
                    owner_type: type_id,
                    collection_field: Some(coll_fid),
                    depth,
                    x: *cursor_x,
                    width: w,
                    kind: LeafKind::CollapsedBlock {
                        collection_field: coll_fid,
                        child_type: type_id,
                        title: td.name.clone(),
                    },
                });
                *cursor_x += w;
                return;
            }
        }

        let start_x = *cursor_x;
        let has_record_bar = collection_field.is_some();
        if has_record_bar {
            *cursor_x += RECORD_BAR_WIDTH;
        }

        let groups_here = schema.groups_for_type(type_id);
        let hidden_fields = view.hidden_fields_by_collapsed_groups(schema);

        // Identifica grupo recolhido mais externo cobrindo cada campo oculto.
        let mut emitted_collapsed_groups: HashSet<ColumnGroupId> = HashSet::new();
        let mut leaf_ranges_by_field: HashMap<FieldId, (f32, f32)> = HashMap::new();
        let mut marker_pos_by_group: HashMap<ColumnGroupId, (f32, f32)> = HashMap::new();

        let mut leaf_count = 0usize;
        for f in td.scalar_fields() {
            if hidden_fields.contains(&f.id) {
                // Localiza o grupo recolhido de menor profundidade (mais externo) contendo f.id.
                if let Some(outer_collapsed) = groups_here
                    .iter()
                    .copied()
                    .filter(|g| {
                        view.collapsed_column_groups.contains(&g.id) && g.fields.contains(&f.id)
                    })
                    .min_by_key(|g| schema.group_depth_of(g.id))
                {
                    if emitted_collapsed_groups.insert(outer_collapsed.id) {
                        let has_active_filter = outer_collapsed
                            .fields
                            .iter()
                            .any(|fid| view.filters.get(fid).is_some_and(|fl| !fl.is_noop()));
                        let mx = *cursor_x;
                        let mw = COLLAPSED_GROUP_MARKER_WIDTH;
                        self.leaves.push(LeafColumn {
                            owner_type: type_id,
                            collection_field,
                            depth,
                            x: mx,
                            width: mw,
                            kind: LeafKind::CollapsedGroupMarker {
                                group_id: outer_collapsed.id,
                                type_id,
                                hidden_fields: outer_collapsed.fields.clone(),
                                has_active_filter,
                            },
                        });
                        marker_pos_by_group.insert(outer_collapsed.id, (mx, mx + mw));
                        *cursor_x += mw;
                        leaf_count += 1;
                    }
                }
                continue;
            }

            let sk = f.scalar_kind().unwrap_or(ScalarKind::Text);
            let w = view
                .column_widths
                .get(&f.id)
                .copied()
                .unwrap_or_else(|| default_width_for_kind(sk, &f.name))
                .max(48.0);
            let x0 = *cursor_x;
            self.leaves.push(LeafColumn {
                owner_type: type_id,
                collection_field,
                depth,
                x: x0,
                width: w,
                kind: LeafKind::Scalar {
                    field_id: f.id,
                    field_name: f.name.clone(),
                    scalar_kind: sk,
                },
            });
            leaf_ranges_by_field.insert(f.id, (x0, x0 + w));
            *cursor_x += w;
            leaf_count += 1;
        }

        if leaf_count == 0 {
            self.leaves.push(LeafColumn {
                owner_type: type_id,
                collection_field,
                depth,
                x: *cursor_x,
                width: EMPTY_BLOCK_WIDTH,
                kind: LeafKind::EmptyTypePlaceholder { type_id },
            });
            *cursor_x += EMPTY_BLOCK_WIDTH;
        }

        // Gráficos de irmãos vinculados a este bloco (desenhados à direita do bloco).
        for chart in &schema.charts {
            if chart.enabled && chart.type_id == type_id {
                let w = chart.clamped_width_f32();
                self.leaves.push(LeafColumn {
                    owner_type: type_id,
                    collection_field,
                    depth,
                    x: *cursor_x,
                    width: w,
                    kind: LeafKind::SiblingChart {
                        chart_id: chart.id,
                        type_id,
                        title: chart.title.clone(),
                    },
                });
                *cursor_x += w;
            }
        }

        // Calcula geometria dos spans de grupos de colunas visíveis ou marcadores.
        for &g in &groups_here {
            let gdepth = schema.group_depth_of(g.id);
            let is_collapsed = view.collapsed_column_groups.contains(&g.id);
            let has_active_filter = g
                .fields
                .iter()
                .any(|fid| view.filters.get(fid).is_some_and(|fl| !fl.is_noop()));
            if is_collapsed {
                if let Some(&(mx0, mx1)) = marker_pos_by_group.get(&g.id) {
                    self.max_group_depth = self.max_group_depth.max(gdepth);
                    self.column_groups.push(ColumnGroupSpan {
                        group_id: g.id,
                        type_id,
                        depth: gdepth,
                        x: mx0,
                        width: mx1 - mx0,
                        collapsed: true,
                        summary_on_left: g.summary_on_left,
                        hidden_count: g.fields.len(),
                        has_active_filter,
                    });
                }
                continue;
            }
            let mut min_x = f32::MAX;
            let mut max_x = f32::MIN;
            for fid in &g.fields {
                if let Some(&(x0, x1)) = leaf_ranges_by_field.get(fid) {
                    min_x = min_x.min(x0);
                    max_x = max_x.max(x1);
                } else {
                    // Campo oculto por subgrupo recolhido interno: usa span do marcador.
                    for &cg in &groups_here {
                        if cg.id != g.id && cg.fields.contains(fid) {
                            if let Some(&(mx0, mx1)) = marker_pos_by_group.get(&cg.id) {
                                min_x = min_x.min(mx0);
                                max_x = max_x.max(mx1);
                            }
                        }
                    }
                }
            }
            if min_x < max_x {
                self.max_group_depth = self.max_group_depth.max(gdepth);
                self.column_groups.push(ColumnGroupSpan {
                    group_id: g.id,
                    type_id,
                    depth: gdepth,
                    x: min_x,
                    width: max_x - min_x,
                    collapsed: false,
                    summary_on_left: g.summary_on_left,
                    hidden_count: 0,
                    has_active_filter,
                });
            }
        }

        let own_width = *cursor_x - start_x;
        let block_idx = self.blocks.len();
        self.blocks.push(BlockHeaderSpan {
            type_id,
            parent_type,
            collection_field,
            title,
            depth,
            x: start_x,
            width: own_width,
            subtree_end_x: *cursor_x,
            collapsed: false,
            has_record_bar,
        });
        self.block_by_type.insert(type_id, block_idx);

        for f in td.list_fields() {
            if let Some(child_tid) = f.list_item_type() {
                self.append_type(
                    schema,
                    view,
                    child_tid,
                    Some(type_id),
                    Some(f.id),
                    depth + 1,
                    cursor_x,
                    collapsed_block_width,
                );
            }
        }
        self.blocks[block_idx].subtree_end_x = *cursor_x;
    }

    /// Retorna o intervalo de colunas folha que intersecta `[scroll_x - margin, scroll_x + viewport_w + margin]`.
    #[must_use]
    pub fn visible_range(&self, scroll_x: f32, viewport_w: f32, margin: f32) -> Range<usize> {
        if self.leaves.is_empty() {
            return 0..0;
        }
        let min_x = (scroll_x - margin).max(0.0);
        let max_x = scroll_x + viewport_w + margin;
        let start = self.leaves.partition_point(|c| c.x + c.width <= min_x);
        let end = self.leaves.partition_point(|c| c.x < max_x);
        start..end.max(start)
    }
}

fn default_width_for_kind(kind: ScalarKind, name: &str) -> f32 {
    let base: f32 = match kind {
        ScalarKind::Text => 155.0,
        ScalarKind::Number => 100.0,
        ScalarKind::Date => 105.0,
        ScalarKind::Boolean => 82.0,
    };
    let title_est = (name.chars().count() as f32 * 8.0) + 46.0;
    base.max(title_est).min(240.0)
}
