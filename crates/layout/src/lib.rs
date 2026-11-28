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

//! Motor de layout, geometria hierárquica, virtualização em dois eixos e navegação visual.

pub mod columns;
pub mod fenwick;
pub mod metrics;
pub mod navigation;
pub mod viewport;

pub use columns::{BlockHeaderSpan, ColumnLayout, LeafColumn, LeafKind, RECORD_BAR_WIDTH};
pub use fenwick::FenwickTree;
pub use metrics::{LayoutMetrics, MAX_ROW_HEIGHT, MIN_ROW_HEIGHT, ROW_HEIGHT, SUBTOTAL_HEIGHT};
pub use navigation::{
    hit_test, hit_test_record_bar, move_visual, AnchorMemory, GridTarget, MoveDirection,
};
pub use viewport::{
    compute_viewport, ViewportPlan, VisibleAddSlot, VisibleBand, VisibleCell,
    VisibleCollapsedBadge, VisibleRecordBar,
};

use nestor_core::{ChangeInvalidation, Document, RecordId};
use nestor_view::{ViewCache, ViewState};

/// Fachada de layout combinando colunas, métricas incrementais e viewport.
#[derive(Clone, Debug, Default)]
pub struct LayoutEngine {
    pub columns: ColumnLayout,
    pub metrics: LayoutMetrics,
}

impl LayoutEngine {
    #[must_use]
    pub fn build(doc: &Document, view: &ViewState, cache: &ViewCache) -> Self {
        let mut engine = Self::default();
        engine.rebuild(doc, view, cache);
        engine
    }

    pub fn rebuild(&mut self, doc: &Document, view: &ViewState, cache: &ViewCache) {
        self.columns = ColumnLayout::build(&doc.schema, view);
        self.metrics.rebuild(doc, view, cache);
    }

    pub fn rebuild_columns_only(&mut self, doc: &Document, view: &ViewState) {
        self.columns = ColumnLayout::build(&doc.schema, view);
    }

    pub fn apply_invalidation(
        &mut self,
        doc: &Document,
        view: &ViewState,
        cache: &ViewCache,
        inv: &ChangeInvalidation,
    ) {
        if inv.full_rebuild || inv.schema_changed {
            self.rebuild(doc, view, cache);
            return;
        }
        if !inv.touched_collections.is_empty() {
            for (pid_opt, _) in &inv.touched_collections {
                if let Some(pid) = pid_opt {
                    self.metrics.update_record_ancestors(doc, view, cache, *pid);
                } else {
                    self.metrics.rebuild(doc, view, cache);
                    return;
                }
            }
        } else if cache.has_root_subtotals(doc, view) != self.metrics.has_root_subtotals {
            self.metrics.rebuild(doc, view, cache);
        }
    }

    #[must_use]
    pub fn total_height(&self) -> i64 {
        self.metrics.root_fenwick.total()
    }

    #[must_use]
    pub fn total_width(&self) -> f32 {
        self.columns.total_width
    }

    #[allow(clippy::too_many_arguments)]
    #[must_use]
    pub fn viewport(
        &self,
        doc: &Document,
        view: &ViewState,
        cache: &ViewCache,
        scroll_x: f32,
        scroll_y: f32,
        viewport_w: f32,
        viewport_h: f32,
    ) -> ViewportPlan {
        compute_viewport(
            doc,
            view,
            cache,
            &self.columns,
            &self.metrics,
            scroll_x,
            scroll_y,
            viewport_w,
            viewport_h,
        )
    }

    #[must_use]
    pub fn root_y_top(&self, root_id: RecordId) -> Option<i64> {
        let idx = *self.metrics.root_index.get(&root_id)?;
        Some(self.metrics.root_fenwick.prefix_sum(idx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nestor_core::synthetic::{build_demo_document, build_giant_band_benchmark};
    use nestor_core::CellAddress;

    #[test]
    fn fenwick_lower_bound_and_update() {
        let mut fw = FenwickTree::new(4);
        fw.rebuild(&[24, 48, 24, 72]);
        assert_eq!(fw.total(), 168);
        assert_eq!(fw.lower_bound(0), 0);
        assert_eq!(fw.lower_bound(23), 0);
        assert_eq!(fw.lower_bound(24), 1);
        assert_eq!(fw.lower_bound(71), 1);
        assert_eq!(fw.lower_bound(72), 2);
        assert_eq!(fw.lower_bound(167), 3);
        assert_eq!(fw.lower_bound(168), 4);

        fw.add(1, 24);
        assert_eq!(fw.total(), 192);
        assert_eq!(fw.lower_bound(95), 1);
        assert_eq!(fw.lower_bound(96), 2);
    }

    #[test]
    fn giant_band_intra_band_virtualization_clips_children() {
        let (doc, _) = build_giant_band_benchmark(1, 10_000);
        let view = ViewState::new();
        let cache = ViewCache::build(&doc, &view);
        let engine = LayoutEngine::build(&doc, &view, &cache);

        // Janela de 480px de altura (~20 linhas) no meio da faixa gigante (y = 120_000px).
        let plan = engine.viewport(&doc, &view, &cache, 0.0, 120_000.0, 1000.0, 480.0);
        assert_eq!(plan.bands.len(), 1);
        // Nunca deve emitir os 10.000 filhos — apenas ~22 linhas * colunas visíveis.
        assert!(
            plan.cells.len() < 200,
            "células demais emitidas: {}",
            plan.cells.len()
        );
        assert!(!plan.cells.is_empty());
        // Pai deve manter texto ancorado no topo visível da faixa.
        let root_cell = plan
            .cells
            .iter()
            .find(|c| c.depth == 1)
            .expect("célula raiz presente");
        assert!(root_cell.sticky_text_y >= 120_000);
    }

    #[test]
    fn visual_navigation_preserves_anchor_line_across_parent() {
        let (doc, ids) = build_demo_document();
        let mut view = ViewState::new();
        view.collapsed_blocks.insert(ids.ped_anexos);
        let cache = ViewCache::build(&doc, &view);
        let engine = LayoutEngine::build(&doc, &view, &cache);

        let p1 = doc.root_records[0];
        let items = cache.children_for(&doc, p1, ids.ped_itens);
        let item1 = items[0];
        let lotes = cache.children_for(&doc, item1, ids.item_lotes);
        let lote2 = lotes[1];

        // Começa em Lote 2 (`L-102`), move à esquerda até célula do Pai (Item 1) e volta à direita:
        // deve retornar ao Lote 2, não ao Lote 1, graças à linha âncora.
        let mut anchor = AnchorMemory::default();
        let start = GridTarget::Cell(CellAddress::new(lote2, ids.lote_cod));
        let (left1, _, _) = move_visual(
            &doc,
            &view,
            &cache,
            &engine.columns,
            &engine.metrics,
            Some(&start),
            MoveDirection::Left,
            &mut anchor,
            600.0,
        )
        .unwrap();
        assert_eq!(
            left1,
            GridTarget::Cell(CellAddress::new(item1, ids.item_unit))
        );

        let (back_right, _, _) = move_visual(
            &doc,
            &view,
            &cache,
            &engine.columns,
            &engine.metrics,
            Some(&left1),
            MoveDirection::Right,
            &mut anchor,
            600.0,
        )
        .unwrap();
        assert_eq!(back_right, start);
    }

    #[test]
    fn record_bars_and_custom_row_heights_work_with_fenwick() {
        let (doc, ids) = build_demo_document();
        let mut view = ViewState::new();
        view.collapsed_blocks.insert(ids.ped_anexos);
        let cache = ViewCache::build(&doc, &view);
        let mut engine = LayoutEngine::build(&doc, &view, &cache);

        // Raiz não tem barra do registro; Itens, Lotes e Pagamentos expandidos têm (14 px); Anexos recolhido não tem.
        let root_b = &engine.columns.blocks[engine.columns.block_by_type[&ids.root_type]];
        let item_b = &engine.columns.blocks[engine.columns.block_by_type[&ids.item_type]];
        let anexo_b = &engine.columns.blocks[engine.columns.block_by_type[&ids.anexo_type]];
        assert!(!root_b.has_record_bar);
        assert!(item_b.has_record_bar);
        assert!(!anexo_b.has_record_bar);

        let plan = engine.viewport(&doc, &view, &cache, 0.0, 0.0, 2000.0, 800.0);
        // Nenhuma barra emitida para registros raiz.
        assert!(!plan.record_bars.iter().any(|b| b.type_id == ids.root_type));
        // Barras emitidas para itens e lotes visíveis, começando em item_b.x.
        let first_item_bar = plan
            .record_bars
            .iter()
            .find(|b| b.type_id == ids.item_type)
            .expect("barra de item visível");
        assert!((first_item_bar.x - item_b.x).abs() < 0.01);
        assert!((first_item_bar.width - RECORD_BAR_WIDTH).abs() < 0.01);

        // Espaço "+ Adicionar em Lotes" começa no início do bloco Lotes.
        let lote_b = &engine.columns.blocks[engine.columns.block_by_type[&ids.lote_type]];
        let add_lote = plan
            .add_slots
            .iter()
            .find(|s| s.collection_field == ids.item_lotes)
            .expect("slot de lote vazio");
        assert!((add_lote.x - lote_b.x).abs() < 0.01);

        // Hit test de borda vs corpo da barra
        let bar_mid_x = first_item_bar.x + 5.0;
        let bar_body_y = (first_item_bar.y_top + 6) as f32;
        let bar_edge_y = (first_item_bar.y_top + first_item_bar.height) as f32;
        assert_eq!(
            hit_test_record_bar(&plan, bar_mid_x, bar_body_y).map(|(b, edge)| (b.record_id, edge)),
            Some((first_item_bar.record_id, false))
        );
        assert_eq!(
            hit_test_record_bar(&plan, bar_mid_x, bar_edge_y).map(|(b, edge)| (b.record_id, edge)),
            Some((first_item_bar.record_id, true))
        );

        // Alterar altura customizada do Pedido 504 (folha de itens = 1 item) e propagar via update_record_ancestors.
        let p4 = doc.root_records[3];
        let p4_item = cache.children_for(&doc, p4, ids.ped_itens)[0];
        let old_total = engine.total_height();
        view.row_heights.insert(p4_item, 42);
        engine
            .metrics
            .update_record_ancestors(&doc, &view, &cache, p4_item);
        assert_eq!(engine.total_height(), old_total + (42 - ROW_HEIGHT));
    }
}
