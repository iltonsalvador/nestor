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

use nestor_core::{FieldId, ScalarKind, Schema, TypeId};
use nestor_view::ViewState;
use std::collections::HashMap;
use std::ops::Range;

pub const DEFAULT_COLUMN_WIDTH: f32 = 130.0;
pub const COLLAPSED_BLOCK_WIDTH: f32 = 74.0;
pub const EMPTY_BLOCK_WIDTH: f32 = 150.0;
pub const RECORD_BAR_WIDTH: f32 = 14.0;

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
    EmptyTypePlaceholder {
        type_id: TypeId,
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
            LeafKind::EmptyTypePlaceholder { .. } => None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct BlockHeaderSpan {
    pub type_id: TypeId,
    pub collection_field: Option<FieldId>,
    pub title: String,
    pub depth: usize,
    pub x: f32,
    pub width: f32,
    pub collapsed: bool,
    pub has_record_bar: bool,
}

#[derive(Clone, Debug, Default)]
pub struct ColumnLayout {
    pub leaves: Vec<LeafColumn>,
    pub blocks: Vec<BlockHeaderSpan>,
    pub block_by_type: HashMap<TypeId, usize>,
    pub total_width: f32,
}

impl ColumnLayout {
    #[must_use]
    pub fn build(schema: &Schema, view: &ViewState) -> Self {
        let mut out = Self::default();
        let mut cursor_x = 0.0f32;
        out.append_type(schema, view, schema.root_type, None, 1, &mut cursor_x);
        out.total_width = cursor_x;
        out
    }

    fn append_type(
        &mut self,
        schema: &Schema,
        view: &ViewState,
        type_id: TypeId,
        collection_field: Option<FieldId>,
        depth: usize,
        cursor_x: &mut f32,
    ) {
        let Some(td) = schema.type_def(type_id) else {
            return;
        };
        let title = schema.block_path(type_id).join(" › ");

        if let Some(coll_fid) = collection_field {
            if view.collapsed_blocks.contains(&coll_fid) {
                let w = view
                    .column_widths
                    .get(&coll_fid)
                    .copied()
                    .unwrap_or(COLLAPSED_BLOCK_WIDTH)
                    .max(48.0);
                let block_idx = self.blocks.len();
                self.blocks.push(BlockHeaderSpan {
                    type_id,
                    collection_field: Some(coll_fid),
                    title: td.name.clone(),
                    depth,
                    x: *cursor_x,
                    width: w,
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
        let mut scalar_count = 0usize;
        for f in td.scalar_fields() {
            let sk = f.scalar_kind().unwrap_or(ScalarKind::Text);
            let w = view
                .column_widths
                .get(&f.id)
                .copied()
                .unwrap_or_else(|| default_width_for_kind(sk, &f.name))
                .max(48.0);
            self.leaves.push(LeafColumn {
                owner_type: type_id,
                collection_field,
                depth,
                x: *cursor_x,
                width: w,
                kind: LeafKind::Scalar {
                    field_id: f.id,
                    field_name: f.name.clone(),
                    scalar_kind: sk,
                },
            });
            *cursor_x += w;
            scalar_count += 1;
        }

        if scalar_count == 0 {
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

        let own_width = *cursor_x - start_x;
        let block_idx = self.blocks.len();
        self.blocks.push(BlockHeaderSpan {
            type_id,
            collection_field,
            title,
            depth,
            x: start_x,
            width: own_width,
            collapsed: false,
            has_record_bar,
        });
        self.block_by_type.insert(type_id, block_idx);

        for f in td.list_fields() {
            if let Some(child_tid) = f.list_item_type() {
                self.append_type(schema, view, child_tid, Some(f.id), depth + 1, cursor_x);
            }
        }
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
