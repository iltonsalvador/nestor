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
//!
//! Transforma `Document` + `ViewCache` em coordenadas 2D (`ColumnLayout` e `LayoutMetrics`)
//! e gera apenas os elementos visíveis no `ViewportPlan` (`docs/04-grade-layout-e-desempenho.md`).

pub mod columns;
pub mod fenwick;
pub mod metrics;
pub mod navigation;
pub mod viewport;

pub use columns::{
    clamp_collapsed_block_width, collapsed_block_lane_widths, BlockHeaderSpan, ColumnLayout,
    LeafColumn, LeafKind, COLLAPSED_BLOCK_MAX_WIDTH, COLLAPSED_BLOCK_MIN_WIDTH,
    COLLAPSED_BLOCK_WIDTH, RECORD_BAR_WIDTH,
};
pub use fenwick::FenwickTree;
pub use metrics::{LayoutMetrics, MAX_ROW_HEIGHT, MIN_ROW_HEIGHT, ROW_HEIGHT, SUBTOTAL_HEIGHT};
pub use navigation::{
    hit_test, hit_test_record_bar, move_visual, AnchorMemory, GridTarget, MoveDirection,
};
pub use viewport::{
    compute_cell_bounds, compute_viewport, CellBounds, ViewportPlan, VisibleAddSlot, VisibleBand,
    VisibleCell, VisibleChartCell, VisibleCollapsedBadge, VisibleRecordBar,
};

use nestor_core::{ChangeInvalidation, Document, RecordId};
use nestor_view::{ViewCache, ViewChangeReport, ViewState};

/// Fachada de layout combinando colunas, métricas incrementais e viewport.
#[derive(Clone, Debug)]
pub struct LayoutEngine {
    pub columns: ColumnLayout,
    pub metrics: LayoutMetrics,
    pub collapsed_block_width: f32,
}

impl Default for LayoutEngine {
    fn default() -> Self {
        Self {
            columns: ColumnLayout::default(),
            metrics: LayoutMetrics::default(),
            collapsed_block_width: COLLAPSED_BLOCK_WIDTH,
        }
    }
}

impl LayoutEngine {
    #[must_use]
    pub fn build(doc: &Document, view: &ViewState, cache: &ViewCache) -> Self {
        Self::build_with_collapsed_width(doc, view, cache, COLLAPSED_BLOCK_WIDTH)
    }

    #[must_use]
    pub fn build_with_collapsed_width(
        doc: &Document,
        view: &ViewState,
        cache: &ViewCache,
        collapsed_block_width: f32,
    ) -> Self {
        let mut engine = Self {
            collapsed_block_width: clamp_collapsed_block_width(collapsed_block_width),
            ..Self::default()
        };
        engine.rebuild(doc, view, cache);
        engine
    }

    #[must_use]
    pub fn build_with_collapsed_width_and_cancel(
        doc: &Document,
        view: &ViewState,
        cache: &ViewCache,
        collapsed_block_width: f32,
        cancel: &std::sync::atomic::AtomicBool,
    ) -> Option<Self> {
        Self::build_with_options_and_cancel(
            doc,
            view,
            cache,
            collapsed_block_width,
            ROW_HEIGHT,
            SUBTOTAL_HEIGHT,
            cancel,
        )
    }

    #[must_use]
    pub fn build_with_options_and_cancel(
        doc: &Document,
        view: &ViewState,
        cache: &ViewCache,
        collapsed_block_width: f32,
        default_row_height: i64,
        subtotal_height: i64,
        cancel: &std::sync::atomic::AtomicBool,
    ) -> Option<Self> {
        let mut engine = Self {
            collapsed_block_width: clamp_collapsed_block_width(collapsed_block_width),
            ..Self::default()
        };
        engine.metrics.default_row_height =
            default_row_height.clamp(MIN_ROW_HEIGHT, MAX_ROW_HEIGHT);
        engine.metrics.subtotal_height = subtotal_height.clamp(MIN_ROW_HEIGHT, MAX_ROW_HEIGHT);
        engine
            .rebuild_with_cancel(doc, view, cache, cancel)
            .then_some(engine)
    }

    #[must_use]
    pub fn default_row_height(&self) -> i64 {
        self.metrics.default_row_height
    }

    #[must_use]
    pub fn subtotal_height(&self) -> i64 {
        self.metrics.subtotal_height
    }

    /// Atualiza as alturas padrão derivadas das métricas da fonte ativa e reconstrói o layout quando mudar (`[D10]`).
    pub fn set_font_row_heights(
        &mut self,
        doc: &Document,
        view: &ViewState,
        cache: &ViewCache,
        row_height: i64,
        subtotal_height: i64,
    ) -> bool {
        let clamped_row = row_height.clamp(MIN_ROW_HEIGHT, MAX_ROW_HEIGHT);
        let clamped_sub = subtotal_height.clamp(MIN_ROW_HEIGHT, MAX_ROW_HEIGHT);
        if self.metrics.default_row_height == clamped_row
            && self.metrics.subtotal_height == clamped_sub
        {
            return false;
        }
        self.metrics.default_row_height = clamped_row;
        self.metrics.subtotal_height = clamped_sub;
        self.metrics.rebuild(doc, view, cache);
        true
    }

    pub fn set_collapsed_block_width(
        &mut self,
        doc: &Document,
        view: &ViewState,
        collapsed_block_width: f32,
    ) {
        self.collapsed_block_width = clamp_collapsed_block_width(collapsed_block_width);
        self.rebuild_columns_only(doc, view);
    }

    pub fn rebuild(&mut self, doc: &Document, view: &ViewState, cache: &ViewCache) {
        self.columns =
            ColumnLayout::build_with_collapsed_width(&doc.schema, view, self.collapsed_block_width);
        self.metrics.rebuild(doc, view, cache);
    }

    pub fn rebuild_with_cancel(
        &mut self,
        doc: &Document,
        view: &ViewState,
        cache: &ViewCache,
        cancel: &std::sync::atomic::AtomicBool,
    ) -> bool {
        self.columns =
            ColumnLayout::build_with_collapsed_width(&doc.schema, view, self.collapsed_block_width);
        self.metrics.rebuild_with_cancel(doc, view, cache, cancel)
    }

    pub fn rebuild_columns_only(&mut self, doc: &Document, view: &ViewState) {
        self.columns =
            ColumnLayout::build_with_collapsed_width(&doc.schema, view, self.collapsed_block_width);
    }

    pub fn apply_invalidation(
        &mut self,
        doc: &Document,
        view: &ViewState,
        cache: &ViewCache,
        inv: &ChangeInvalidation,
        report: &ViewChangeReport,
    ) {
        if inv.full_rebuild
            || inv.schema_changed
            || inv.touched_collections.len() > 256
            || report.affected_roots.len() > 256
        {
            self.rebuild(doc, view, cache);
            return;
        }
        if report.roots_changed
            || cache.has_root_subtotals(doc, view) != self.metrics.has_root_subtotals
        {
            if report.roots_changed
                && cache.has_root_subtotals(doc, view) == self.metrics.has_root_subtotals
                && !report.membership_changed_roots.is_empty()
                && report.membership_changed_roots.len() <= 64
            {
                self.metrics.update_roots_membership_fast(
                    doc,
                    view,
                    cache,
                    &report.membership_changed_roots,
                    &report.affected_roots,
                );
                if !inv.touched_collections.is_empty() {
                    for (pid_opt, _) in &inv.touched_collections {
                        if let Some(pid) = pid_opt {
                            let already = doc.root_ancestor(*pid).is_some_and(|r| {
                                report.affected_roots.contains(&r)
                                    || report.membership_changed_roots.contains(&r)
                            });
                            if !already {
                                self.metrics.update_record_ancestors(doc, view, cache, *pid);
                            }
                        }
                    }
                }
            } else {
                self.metrics.rebuild(doc, view, cache);
            }
            return;
        }
        for &root_id in &report.affected_roots {
            self.metrics.rebuild_root_subtree(doc, view, cache, root_id);
        }
        if report.roots_reordered_only {
            self.metrics.reorder_roots_fast(cache);
        }
        if !inv.touched_collections.is_empty() {
            for (pid_opt, _) in &inv.touched_collections {
                if let Some(pid) = pid_opt {
                    let already = doc
                        .root_ancestor(*pid)
                        .is_some_and(|r| report.affected_roots.contains(&r));
                    if !already {
                        self.metrics.update_record_ancestors(doc, view, cache, *pid);
                    }
                } else {
                    self.metrics.rebuild(doc, view, cache);
                    return;
                }
            }
        }
        if !inv.touched_fields.is_empty() {
            let _ = self.metrics.sync_font_heights_on_change(doc, view, cache);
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
        scroll_y: f64,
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

    #[must_use]
    pub fn cell_bounds(
        &self,
        doc: &Document,
        view: &ViewState,
        cache: &ViewCache,
        addr: nestor_core::CellAddress,
    ) -> Option<CellBounds> {
        compute_cell_bounds(doc, view, cache, &self.columns, &self.metrics, addr)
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
            hit_test_record_bar(&plan, bar_mid_x, bar_body_y.into())
                .map(|(b, edge)| (b.record_id, edge)),
            Some((first_item_bar.record_id, false))
        );
        assert_eq!(
            hit_test_record_bar(&plan, bar_mid_x, bar_edge_y.into())
                .map(|(b, edge)| (b.record_id, edge)),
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

    #[test]
    fn collapsed_block_width_lanes_and_keyboard_navigation() {
        let (doc, ids) = build_demo_document();
        let mut view = ViewState::new();
        view.collapsed_blocks.insert(ids.ped_itens);
        view.collapsed_blocks.insert(ids.ped_anexos);
        view.aggregations
            .insert(ids.pag_val, vec![nestor_view::AggKind::Sum]);

        let cache = ViewCache::build(&doc, &view);
        let mut engine = LayoutEngine::build(&doc, &view, &cache);

        let itens_b = &engine.columns.blocks[engine.columns.block_by_type[&ids.item_type]];
        assert!(itens_b.collapsed);
        assert!((itens_b.width - COLLAPSED_BLOCK_WIDTH).abs() < 0.01);
        assert_eq!(collapsed_block_lane_widths(44.0), (20.0, 24.0));
        assert_eq!(collapsed_block_lane_widths(36.0), (16.0, 20.0));
        assert_eq!(collapsed_block_lane_widths(64.0), (28.0, 36.0));
        assert_eq!(clamp_collapsed_block_width(12.0), COLLAPSED_BLOCK_MIN_WIDTH);
        assert_eq!(clamp_collapsed_block_width(99.0), COLLAPSED_BLOCK_MAX_WIDTH);

        let old_total_w = engine.total_width();
        let old_anexos_x = engine.columns.blocks[engine.columns.block_by_type[&ids.anexo_type]].x;
        engine.set_collapsed_block_width(&doc, &view, 56.0);
        let new_itens_w = engine.columns.blocks[engine.columns.block_by_type[&ids.item_type]].width;
        let new_anexos_x = engine.columns.blocks[engine.columns.block_by_type[&ids.anexo_type]].x;
        assert!((new_itens_w - 56.0).abs() < 0.01);
        assert!((new_anexos_x - (old_anexos_x + 12.0)).abs() < 0.01);
        assert!((engine.total_width() - (old_total_w + 24.0)).abs() < 0.01);

        let plan = engine.viewport(&doc, &view, &cache, 0.0, 0.0, 2000.0, 800.0);
        let p501_items_badge = plan
            .collapsed_badges
            .iter()
            .find(|b| b.parent_id == doc.root_records[0] && b.collection_field == ids.ped_itens)
            .expect("collapsed badge for Pedido 501 Itens");
        assert!(p501_items_badge.count > 0);
        assert!(!plan.bands[0].subtotal_y.is_none());

        // Arrow navigation skips across collapsed blocks to the next visible cell and back.
        let last_root_fid = doc
            .schema
            .type_def(ids.root_type)
            .unwrap()
            .scalar_fields()
            .last()
            .unwrap()
            .id;
        let mut anchor = AnchorMemory::default();
        let start = GridTarget::Cell(CellAddress::new(doc.root_records[0], last_root_fid));
        let (target, _, _) = move_visual(
            &doc,
            &view,
            &cache,
            &engine.columns,
            &engine.metrics,
            Some(&start),
            MoveDirection::Right,
            &mut anchor,
            600.0,
        )
        .expect("move right across collapsed block to next expanded block");
        assert!(matches!(
            target,
            GridTarget::Cell(addr) if doc.record(addr.record_id).unwrap().type_id == ids.pag_type
        ));

        let (back, _, _) = move_visual(
            &doc,
            &view,
            &cache,
            &engine.columns,
            &engine.metrics,
            Some(&target),
            MoveDirection::Left,
            &mut anchor,
            600.0,
        )
        .expect("move left back across collapsed block");
        assert_eq!(back, start);
    }

    #[test]
    fn layout_syncs_after_filter_visibility_change() {
        use nestor_core::{DataOp, Decimal, Operation, UndoHistory, Value};
        use nestor_view::{ColumnFilter, FilterCondition, FilterOp};

        let (mut doc, ids) = build_demo_document();
        let mut view = ViewState::new();
        // Apenas pedidos >= 502 visíveis inicialmente (501 oculto).
        view.filters.insert(
            ids.ped_num,
            ColumnFilter {
                condition: Some(FilterCondition {
                    op: FilterOp::Ge,
                    operand: "502".into(),
                }),
                show_empty_parents: true,
                ..Default::default()
            },
        );
        let mut cache = ViewCache::build(&doc, &view);
        let mut engine = LayoutEngine::build(&doc, &view, &cache);
        let mut history = UndoHistory::new();

        // Editar Pedido 501 para 999 faz uma nova raiz entrar em visible_roots.
        let hidden_root = doc.root_records[0];
        let inv = history
            .apply(
                &mut doc,
                Operation::Data(DataOp::SetCellValue {
                    address: CellAddress::new(hidden_root, ids.ped_num),
                    value: Value::Number(Decimal::from_i64(999)),
                }),
                "Re-enter filter",
            )
            .unwrap();
        let report = cache.apply_invalidation(&doc, &view, &inv);
        engine.apply_invalidation(&doc, &view, &cache, &inv, &report);

        let expected = LayoutEngine::build(&doc, &view, &cache);
        let plan = engine.viewport(&doc, &view, &cache, 0.0, 0.0, 2000.0, 5000.0);
        assert_eq!(plan.bands.len(), cache.visible_roots.len());
        assert_eq!(engine.total_height(), expected.total_height());
    }

    #[test]
    fn layout_syncs_after_child_filter_and_root_sort_change() {
        use nestor_core::{DataOp, Decimal, Operation, UndoHistory, Value};
        use nestor_view::{BlockSort, ColumnFilter, FilterCondition, FilterOp, SortDirection};

        let (mut doc, ids) = build_demo_document();
        let mut view = ViewState::new();
        view.sorts.insert(
            ids.root_type,
            BlockSort {
                field_id: ids.ped_cliente,
                direction: SortDirection::Asc,
            },
        );
        view.filters.insert(
            ids.item_qtde,
            ColumnFilter {
                condition: Some(FilterCondition {
                    op: FilterOp::Ge,
                    operand: "2".into(),
                }),
                show_empty_parents: true,
                ..Default::default()
            },
        );
        let mut cache = ViewCache::build(&doc, &view);
        let mut engine = LayoutEngine::build(&doc, &view, &cache);
        let mut history = UndoHistory::new();

        // 1. Reordena faixas raiz com alturas diferentes alterando Cliente da raiz mais alta.
        let first_root = cache.visible_roots[0];
        let inv1 = history
            .apply(
                &mut doc,
                Operation::Data(DataOp::SetCellValue {
                    address: CellAddress::new(first_root, ids.ped_cliente),
                    value: Value::Text("ZZZ Último Cliente".into()),
                }),
                "Sort root reorder",
            )
            .unwrap();
        let report1 = cache.apply_invalidation(&doc, &view, &inv1);
        engine.apply_invalidation(&doc, &view, &cache, &inv1, &report1);

        let expected1 = LayoutEngine::build(&doc, &view, &cache);
        let plan1 = engine.viewport(&doc, &view, &cache, 0.0, 0.0, 2000.0, 5000.0);
        assert_eq!(engine.metrics.root_heights, expected1.metrics.root_heights);
        assert_eq!(plan1.bands.len(), expected1.metrics.root_heights.len());

        // 2. Edita Qtde de um item para sair do filtro sem mudar visible_roots, mudando altura da faixa.
        let target_item = doc
            .record(first_root)
            .unwrap()
            .children(ids.ped_itens)
            .iter()
            .copied()
            .find(|&cid| {
                cache
                    .children_for(&doc, first_root, ids.ped_itens)
                    .contains(&cid)
            })
            .unwrap();
        let inv2 = history
            .apply(
                &mut doc,
                Operation::Data(DataOp::SetCellValue {
                    address: CellAddress::new(target_item, ids.item_qtde),
                    value: Value::Number(Decimal::from_i64(0)),
                }),
                "Child exits filter",
            )
            .unwrap();
        let report2 = cache.apply_invalidation(&doc, &view, &inv2);
        engine.apply_invalidation(&doc, &view, &cache, &inv2, &report2);

        let expected2 = LayoutEngine::build(&doc, &view, &cache);
        assert_eq!(engine.total_height(), expected2.total_height());
        assert_eq!(engine.metrics.root_heights, expected2.metrics.root_heights);
    }

    #[test]
    fn cell_bounds_matches_viewport_plan_on_visible_and_offscreen_cells_d01() {
        let (doc, ids) = build_giant_band_benchmark(100, 12);
        let mut view = ViewState::default();
        let mut cache = ViewCache::default();
        cache.rebuild(&doc, &view);
        let engine = LayoutEngine::build(&doc, &view, &cache);

        let r0 = doc.root_records[0];
        let r90 = doc.root_records[90];
        let child90_5 = doc.record(r90).unwrap().children(ids.ped_itens)[5];

        let r90_y = engine.root_y_top(r90).unwrap() as f64;
        let plan_end = engine.viewport(&doc, &view, &cache, 0.0, r90_y, 2000.0, 600.0);
        let expected_r90 = plan_end
            .cells
            .iter()
            .find(|c| c.address == CellAddress::new(r90, ids.ped_cliente))
            .unwrap();
        let b_r90 = engine
            .cell_bounds(&doc, &view, &cache, CellAddress::new(r90, ids.ped_cliente))
            .expect("cell_bounds deve localizar raiz distante");
        assert!((b_r90.x - expected_r90.x).abs() < 0.01);
        assert!((b_r90.width - expected_r90.width).abs() < 0.01);
        assert_eq!(b_r90.y_top, expected_r90.y_top);
        assert_eq!(b_r90.height, expected_r90.height);

        let expected_c90 = plan_end
            .cells
            .iter()
            .find(|c| c.address == CellAddress::new(child90_5, ids.item_prod))
            .unwrap();
        let b_c90 = engine
            .cell_bounds(
                &doc,
                &view,
                &cache,
                CellAddress::new(child90_5, ids.item_prod),
            )
            .expect("cell_bounds deve localizar filho dentro de coleção com prefix_sums");
        assert!((b_c90.x - expected_c90.x).abs() < 0.01);
        assert_eq!(b_c90.y_top, expected_c90.y_top);
        assert_eq!(b_c90.height, expected_c90.height);

        let r0_first_child = doc.record(r0).unwrap().children(ids.ped_itens)[0];
        view.collapsed_blocks.insert(ids.ped_itens);
        let mut collapsed_cache = ViewCache::default();
        collapsed_cache.rebuild(&doc, &view);
        let collapsed_engine = LayoutEngine::build(&doc, &view, &collapsed_cache);
        assert!(collapsed_engine
            .cell_bounds(
                &doc,
                &view,
                &collapsed_cache,
                CellAddress::new(r0_first_child, ids.item_prod),
            )
            .is_none());
    }

    #[test]
    fn shallow_update_record_ancestors_matches_full_rebuild_d06() {
        let (doc, ids) = build_giant_band_benchmark(5, 32);
        let mut view = ViewState::default();
        let mut cache = ViewCache::default();
        cache.rebuild(&doc, &view);
        let mut engine = LayoutEngine::build(&doc, &view, &cache);

        let r2 = doc.root_records[2];
        let child17 = doc.record(r2).unwrap().children(ids.ped_itens)[17];
        view.row_heights.insert(child17, 72);
        engine
            .metrics
            .update_record_ancestors(&doc, &view, &cache, child17);

        let expected = LayoutEngine::build(&doc, &view, &cache);
        assert_eq!(engine.total_height(), expected.total_height());
        assert_eq!(engine.metrics.root_heights, expected.metrics.root_heights);
        assert_eq!(
            engine.metrics.collection_prefix_sums(r2, ids.ped_itens),
            expected.metrics.collection_prefix_sums(r2, ids.ped_itens)
        );
    }

    #[test]
    fn navigation_from_deep_child_in_giant_band_preserves_intra_band_position_l04() {
        let (doc, ids) = build_giant_band_benchmark(1, 1_000);
        let view = ViewState::new();
        let cache = ViewCache::build(&doc, &view);
        let engine = LayoutEngine::build(&doc, &view, &cache);

        let root_id = doc.root_records[0];
        let children = cache.children_for(&doc, root_id, ids.ped_itens);
        let child500 = children[500];
        let child501 = children[501];

        let cur = GridTarget::Cell(CellAddress::new(child500, ids.item_prod));
        let mut anchor = AnchorMemory::default();
        let (next, y_top, _) = move_visual(
            &doc,
            &view,
            &cache,
            &engine.columns,
            &engine.metrics,
            Some(&cur),
            MoveDirection::Down,
            &mut anchor,
            480.0,
        )
        .expect("mover Down a partir do filho 500 deve encontrar filho 501");

        assert_eq!(
            next,
            GridTarget::Cell(CellAddress::new(child501, ids.item_prod))
        );
        assert_eq!(y_top, 501 * ROW_HEIGHT);
    }

    #[test]
    fn ctrl_arrows_jump_contiguous_blocks_in_rows_and_columns_l04() {
        let (mut doc, ids) = build_giant_band_benchmark(8, 1);
        let r0 = doc.root_records[0];
        let r2 = doc.root_records[2];
        let r5 = doc.root_records[5];
        let r7 = doc.root_records[7];
        // Limpa r3 e r4 na coluna `ped_cliente` criando dois blocos contíguos: [0..=2] e [5..=7]
        for rid in [doc.root_records[3], doc.root_records[4]] {
            doc.record_mut(rid)
                .unwrap()
                .scalar_values
                .insert(ids.ped_cliente, nestor_core::Value::Null);
        }
        // Também preenche a 1a célula e a 3a na linha 0 para testar salto horizontal
        let ped_fids: Vec<_> = doc
            .schema
            .type_def(ids.root_type)
            .unwrap()
            .scalar_fields()
            .map(|f| f.id)
            .collect();
        assert!(ped_fids.len() >= 2);
        let first_f = ped_fids[0];
        let last_f = *ped_fids.last().unwrap();
        doc.record_mut(r0)
            .unwrap()
            .scalar_values
            .insert(first_f, nestor_core::Value::Text("A".into()));
        doc.record_mut(r0)
            .unwrap()
            .scalar_values
            .insert(last_f, nestor_core::Value::Text("Z".into()));

        let view = ViewState::new();
        let cache = ViewCache::build(&doc, &view);
        let engine = LayoutEngine::build(&doc, &view, &cache);
        let mut anchor = AnchorMemory::default();

        // JumpDown de r0 -> fim do 1o bloco (r2)
        let (t1, _, _) = move_visual(
            &doc,
            &view,
            &cache,
            &engine.columns,
            &engine.metrics,
            Some(&GridTarget::Cell(CellAddress::new(r0, ids.ped_cliente))),
            MoveDirection::JumpDown,
            &mut anchor,
            480.0,
        )
        .unwrap();
        assert_eq!(t1, GridTarget::Cell(CellAddress::new(r2, ids.ped_cliente)));

        // Próximo JumpDown atravessa o vão vazio r3..=r4 e pousa no início do 2o bloco (r5)
        let (t2, _, _) = move_visual(
            &doc,
            &view,
            &cache,
            &engine.columns,
            &engine.metrics,
            Some(&t1),
            MoveDirection::JumpDown,
            &mut anchor,
            480.0,
        )
        .unwrap();
        assert_eq!(t2, GridTarget::Cell(CellAddress::new(r5, ids.ped_cliente)));

        // JumpDown seguinte vai até o fim do 2o bloco (r7)
        let (t3, _, _) = move_visual(
            &doc,
            &view,
            &cache,
            &engine.columns,
            &engine.metrics,
            Some(&t2),
            MoveDirection::JumpDown,
            &mut anchor,
            480.0,
        )
        .unwrap();
        assert_eq!(t3, GridTarget::Cell(CellAddress::new(r7, ids.ped_cliente)));

        // JumpUp retorna ao início do 2o bloco (r5)
        let (t4, _, _) = move_visual(
            &doc,
            &view,
            &cache,
            &engine.columns,
            &engine.metrics,
            Some(&t3),
            MoveDirection::JumpUp,
            &mut anchor,
            480.0,
        )
        .unwrap();
        assert_eq!(t4, GridTarget::Cell(CellAddress::new(r5, ids.ped_cliente)));

        // JumpRight a partir de first_f -> deve avançar horizontalmente pela linha visual
        let (hr, _, _) = move_visual(
            &doc,
            &view,
            &cache,
            &engine.columns,
            &engine.metrics,
            Some(&GridTarget::Cell(CellAddress::new(r0, first_f))),
            MoveDirection::JumpRight,
            &mut anchor,
            480.0,
        )
        .unwrap();
        assert_ne!(hr, GridTarget::Cell(CellAddress::new(r0, first_f)));
        let (hl, _, _) = move_visual(
            &doc,
            &view,
            &cache,
            &engine.columns,
            &engine.metrics,
            Some(&hr),
            MoveDirection::JumpLeft,
            &mut anchor,
            480.0,
        )
        .unwrap();
        assert_ne!(hl, hr);
    }

    #[test]
    fn viewport_and_hit_test_preserve_subpixel_f64_beyond_16m_rows_l04() {
        let (doc, _) = build_giant_band_benchmark(1, 700_000);
        let view = ViewState::new();
        let cache = ViewCache::build(&doc, &view);
        let engine = LayoutEngine::build(&doc, &view, &cache);

        // Acima de 2^24 = 16_777_216 px (onde f32 colapsaria 16_777_217.0 -> 16_777_216.0).
        let exact_y: f64 = 16_777_217.0;
        let plan = engine.viewport(&doc, &view, &cache, 0.0, exact_y, 1000.0, 200.0);
        assert!(!plan.cells.is_empty());
        let hit = hit_test(
            &plan,
            plan.cells[0].x + 4.0,
            (plan.cells[0].y_top as f64) + 1.0,
        );
        assert_eq!(hit, Some(GridTarget::Cell(plan.cells[0].address)));
    }

    #[test]
    fn incremental_layout_matches_full_rebuild_a02() {
        use nestor_core::synthetic::build_synthetic_benchmark;
        use nestor_core::{
            DataOp, Decimal, Operation, RecordId, RecordSubtree, UndoHistory, Value,
        };
        use nestor_view::{
            AggKind, BlockSort, ColumnFilter, FilterCondition, FilterOp, SortDirection,
        };

        let (mut doc, ids) = build_synthetic_benchmark(60, 42);
        let mut history = UndoHistory::new();
        let mut view = ViewState::new();
        view.filters.insert(
            ids.item_qtde,
            ColumnFilter {
                condition: Some(FilterCondition {
                    op: FilterOp::Ge,
                    operand: "5".into(),
                }),
                show_empty_parents: false,
                ..Default::default()
            },
        );
        view.sorts.insert(
            ids.root_type,
            BlockSort {
                field_id: ids.ped_cliente,
                direction: SortDirection::Asc,
            },
        );
        view.aggregations.insert(ids.item_qtde, vec![AggKind::Sum]);

        let mut cache = ViewCache::build(&doc, &view);
        let mut layout = LayoutEngine::build(&doc, &view, &cache);
        let clients = [
            "Alfa Ltda",
            "Beta Comércio",
            "Gama Serviços",
            "Delta Indústria",
            "Ômega Logística",
        ];

        for i in 0..50usize {
            let rid = doc.root_records[(i * 5) % doc.root_records.len()];
            let op = match i % 3 {
                0 => Operation::Data(DataOp::SetCellValue {
                    address: CellAddress::new(rid, ids.ped_cliente),
                    value: Value::Text(clients[i % clients.len()].to_string()),
                }),
                1 => {
                    let item_id = doc.record(rid).unwrap().children(ids.ped_itens)[0];
                    let q = if i % 2 == 0 { 1 } else { 8 };
                    Operation::Data(DataOp::SetCellValue {
                        address: CellAddress::new(item_id, ids.item_qtde),
                        value: Value::Number(Decimal::from_i64(q)),
                    })
                }
                _ => {
                    let mut sub = RecordSubtree::new_empty(
                        RecordId::from_u128(9_500_000 + i as u128),
                        ids.item_type,
                    );
                    sub.scalar_values
                        .insert(ids.item_qtde, Value::Number(Decimal::from_i64(7)));
                    sub.scalar_values
                        .insert(ids.item_unit, Value::Number(Decimal::from_i64(99)));
                    Operation::Data(DataOp::InsertChildRecord {
                        parent_id: rid,
                        collection_field: ids.ped_itens,
                        record: sub,
                        index: 0,
                    })
                }
            };
            let inv = history.apply(&mut doc, op, "Layout A02").unwrap();
            let report = cache.apply_invalidation(&doc, &view, &inv);
            layout.apply_invalidation(&doc, &view, &cache, &inv, &report);
        }

        let fresh_cache = ViewCache::build(&doc, &view);
        let fresh_layout = LayoutEngine::build(&doc, &view, &fresh_cache);
        assert_eq!(layout.total_height(), fresh_layout.total_height());
        assert_eq!(
            layout.metrics.root_heights,
            fresh_layout.metrics.root_heights
        );
    }

    #[test]
    fn optimized_layout_metrics_matches_reference_on_nested_and_custom_heights_c01() {
        use nestor_core::synthetic::build_synthetic_benchmark;
        use nestor_core::{DataOp, Decimal, Operation, UndoHistory, Value};
        use nestor_view::{
            AggKind, BlockSort, ColumnFilter, FilterCondition, FilterOp, SortDirection,
        };

        fn ref_height(
            doc: &Document,
            view: &ViewState,
            cache: &ViewCache,
            rid: RecordId,
            is_root: bool,
            has_root_subtotals: bool,
        ) -> i64 {
            let rec = doc.record(rid).unwrap();
            let base_h = view
                .row_heights
                .get(&rid)
                .copied()
                .map(|h| h.clamp(MIN_ROW_HEIGHT, MAX_ROW_HEIGHT))
                .unwrap_or(ROW_HEIGHT);
            let td = doc.schema.type_def(rec.type_id).unwrap();
            let list_fields: Vec<_> = td.list_fields().collect();
            let content_h = if list_fields.is_empty() {
                base_h
            } else {
                let mut max_h = base_h;
                for lf in list_fields {
                    if view.collapsed_blocks.contains(&lf.id) {
                        max_h = max_h.max(base_h);
                        continue;
                    }
                    let children = cache.children_for(doc, rid, lf.id);
                    if children.is_empty() {
                        max_h = max_h.max(ROW_HEIGHT);
                        continue;
                    }
                    let sum: i64 = children
                        .iter()
                        .map(|&cid| ref_height(doc, view, cache, cid, false, has_root_subtotals))
                        .sum();
                    max_h = max_h.max(sum);
                }
                max_h
            };
            if is_root && has_root_subtotals {
                content_h + SUBTOTAL_HEIGHT
            } else {
                content_h
            }
        }

        // 1. Documento sintético com filtros, ordenação, subtotais, altura customizada e bloco recolhido
        let (mut doc, ids) = build_synthetic_benchmark(40, 42);
        let mut view = ViewState::new();
        view.collapsed_blocks.insert(ids.ped_anexos);
        view.aggregations.insert(ids.item_qtde, vec![AggKind::Sum]);
        view.filters.insert(
            ids.item_qtde,
            ColumnFilter {
                condition: Some(FilterCondition {
                    op: FilterOp::Ge,
                    operand: "3".into(),
                }),
                show_empty_parents: false,
                ..Default::default()
            },
        );
        view.sorts.insert(
            ids.root_type,
            BlockSort {
                field_id: ids.ped_cliente,
                direction: SortDirection::Asc,
            },
        );

        let r0 = doc.root_records[0];
        let first_item = doc.record(r0).unwrap().children(ids.ped_itens)[0];
        let first_lote = doc.record(first_item).unwrap().children(ids.item_lotes)[0];
        view.row_heights.insert(first_lote, 44);
        view.row_heights.insert(doc.root_records[3], 36);

        let mut cache = ViewCache::build(&doc, &view);
        let mut engine = LayoutEngine::build(&doc, &view, &cache);
        let has_sub = cache.has_root_subtotals(&doc, &view);

        let expected_heights: Vec<i64> = cache
            .visible_roots
            .iter()
            .map(|&rid| ref_height(&doc, &view, &cache, rid, true, has_sub))
            .collect();
        assert_eq!(engine.metrics.root_heights, expected_heights);
        assert_eq!(engine.total_height(), expected_heights.iter().sum::<i64>());

        // 2. Faixa gigante (>16 filhos) em bloco folha com e sem row_heights customizadas
        let (giant_doc, gids) = build_giant_band_benchmark(2, 25);
        let mut gview = ViewState::new();
        let gcache = ViewCache::build(&giant_doc, &gview);
        let gengine = LayoutEngine::build(&giant_doc, &gview, &gcache);
        let g0 = giant_doc.root_records[0];
        let g0_prefixes = gengine
            .metrics
            .collection_prefix_sums(g0, gids.ped_itens)
            .expect("prefixos > 16 filhos");
        assert_eq!(g0_prefixes.len(), 26);
        assert_eq!(g0_prefixes[25], 25 * ROW_HEIGHT);

        let g0_item5 = giant_doc.record(g0).unwrap().children(gids.ped_itens)[5];
        gview.row_heights.insert(g0_item5, 50);
        let gengine2 = LayoutEngine::build(&giant_doc, &gview, &gcache);
        let g0_p2 = gengine2
            .metrics
            .collection_prefix_sums(g0, gids.ped_itens)
            .unwrap();
        assert_eq!(g0_p2[5], 5 * ROW_HEIGHT);
        assert_eq!(g0_p2[6], 5 * ROW_HEIGHT + 50);
        assert_eq!(g0_p2[25], 24 * ROW_HEIGHT + 50);

        // 3. Edição incremental em item com row_height e subtotais
        let mut hist = UndoHistory::new();
        let inv = hist
            .apply(
                &mut doc,
                Operation::Data(DataOp::SetCellValue {
                    address: CellAddress::new(first_item, ids.item_qtde),
                    value: Value::Number(Decimal::from_i64(1)),
                }),
                "hide item",
            )
            .unwrap();
        let rep = cache.apply_invalidation(&doc, &view, &inv);
        engine.apply_invalidation(&doc, &view, &cache, &inv, &rep);

        let fresh = LayoutEngine::build(&doc, &view, &cache);
        assert_eq!(engine.total_height(), fresh.total_height());
        assert_eq!(engine.metrics.root_heights, fresh.metrics.root_heights);
    }

    #[test]
    fn font_row_height_change_rebuilds_layout_without_overlap_d10() {
        let (doc, ids) = build_demo_document();
        let mut view = ViewState::new();
        view.aggregations
            .insert(ids.item_qtde, vec![nestor_view::AggKind::Sum]);
        let cache = ViewCache::build(&doc, &view);
        let mut engine = LayoutEngine::build(&doc, &view, &cache);

        let base_total = engine.total_height();
        assert_eq!(engine.default_row_height(), ROW_HEIGHT);
        assert_eq!(engine.subtotal_height(), SUBTOTAL_HEIGHT);
        assert!(!engine.set_font_row_heights(&doc, &view, &cache, ROW_HEIGHT, SUBTOTAL_HEIGHT));

        // Simula fonte alta / CJK que exige 34 px por linha.
        assert!(engine.set_font_row_heights(&doc, &view, &cache, 34, 34));
        assert_eq!(engine.default_row_height(), 34);
        assert!(engine.total_height() > base_total);

        let plan = engine.viewport(&doc, &view, &cache, 0.0, 0.0, 2000.0, 1200.0);
        for band in &plan.bands {
            assert!(band.height >= 34);
            if let Some(sub_y) = band.subtotal_y {
                assert!(sub_y >= band.y_top + band.body_height);
            }
        }
        // Irmãos na mesma coluna não devem se sobrepor em Y.
        let mut item_ys: Vec<(i64, i64)> = plan
            .cells
            .iter()
            .filter(|c| c.address.field_id == ids.item_prod)
            .map(|c| (c.y_top, c.y_top + c.height))
            .collect();
        item_ys.sort_by_key(|p| p.0);
        for pair in item_ys.windows(2) {
            assert!(
                pair[0].1 <= pair[1].0,
                "sobreposição vertical após mudança de altura de fonte: {:?} vs {:?}",
                pair[0],
                pair[1]
            );
        }
        for c in &plan.cells {
            assert!(c.height >= 34);
        }

        // Voltar para (24, 24) restaura o total exato.
        assert!(engine.set_font_row_heights(&doc, &view, &cache, ROW_HEIGHT, SUBTOTAL_HEIGHT));
        assert_eq!(engine.total_height(), base_total);
    }

    #[test]
    fn incremental_roots_changed_matches_full_rebuild_e04() {
        use nestor_core::synthetic::build_synthetic_benchmark;
        use nestor_core::{DataOp, Operation, RecordSubtree, UndoHistory, Value};
        use nestor_view::{ColumnFilter, FilterCondition, FilterOp};

        let (mut doc, ids) = build_synthetic_benchmark(60, 42);
        let mut view = ViewState::new();
        view.filters.insert(
            ids.item_qtde,
            ColumnFilter {
                condition: Some(FilterCondition {
                    op: FilterOp::Ge,
                    operand: "5".into(),
                }),
                show_empty_parents: false,
                ..Default::default()
            },
        );
        view.aggregations
            .insert(ids.item_qtde, vec![nestor_view::AggKind::Sum]);
        let r0 = doc.root_records[0];
        let r1 = doc.root_records[1];
        view.row_heights.insert(r0, 36);

        let mut cache = ViewCache::build(&doc, &view);
        let mut engine = LayoutEngine::build(&doc, &view, &cache);
        let mut hist = UndoHistory::new();

        // 1. Faz um item sair e voltar do filtro para alternar roots_changed incrementalmente.
        let r1_items: Vec<RecordId> = doc.record(r1).unwrap().children(ids.ped_itens).to_vec();
        let mut ops = Vec::new();
        for it in &r1_items {
            ops.push(Operation::Data(DataOp::SetCellValue {
                address: CellAddress::new(*it, ids.item_qtde),
                value: Value::Number(nestor_core::Decimal::from_i64(1)),
            }));
        }
        let inv_hide = hist
            .apply(&mut doc, Operation::Batch(ops), "hide r1")
            .unwrap();
        let rep_hide = cache.apply_invalidation(&doc, &view, &inv_hide);
        assert!(rep_hide.roots_changed);
        assert_eq!(rep_hide.membership_changed_roots, vec![r1]);
        engine.apply_invalidation(&doc, &view, &cache, &inv_hide, &rep_hide);

        let fresh_hide = LayoutEngine::build(&doc, &view, &cache);
        assert_eq!(engine.total_height(), fresh_hide.total_height());
        assert_eq!(engine.metrics.root_heights, fresh_hide.metrics.root_heights);
        assert_eq!(engine.metrics.root_index, fresh_hide.metrics.root_index);

        // 2. Restaura via undo -> r1 volta a visible_roots com membership_changed_roots.
        let inv_undo = hist.undo(&mut doc).unwrap().unwrap();
        let rep_undo = cache.apply_invalidation(&doc, &view, &inv_undo);
        assert!(rep_undo.roots_changed);
        assert_eq!(rep_undo.membership_changed_roots, vec![r1]);
        engine.apply_invalidation(&doc, &view, &cache, &inv_undo, &rep_undo);

        let fresh_undo = LayoutEngine::build(&doc, &view, &cache);
        assert_eq!(engine.total_height(), fresh_undo.total_height());
        assert_eq!(engine.metrics.root_heights, fresh_undo.metrics.root_heights);
        assert_eq!(engine.metrics.root_index, fresh_undo.metrics.root_index);

        // 3. Insere nova raiz com item visível e depois exclui.
        let new_root = RecordId::new();
        let mut sub = RecordSubtree::new_empty(new_root, ids.root_type);
        let new_item = RecordId::new();
        let mut item_sub = RecordSubtree::new_empty(new_item, ids.item_type);
        item_sub.scalar_values.insert(
            ids.item_qtde,
            Value::Number(nestor_core::Decimal::from_i64(10)),
        );
        sub.children
            .entry(ids.ped_itens)
            .or_default()
            .push(item_sub);
        let inv_ins = hist
            .apply(
                &mut doc,
                Operation::Data(DataOp::InsertRecord {
                    record: sub,
                    index: 2,
                }),
                "ins root",
            )
            .unwrap();
        let rep_ins = cache.apply_invalidation(&doc, &view, &inv_ins);
        assert!(rep_ins.roots_changed);
        assert_eq!(rep_ins.membership_changed_roots, vec![new_root]);
        engine.apply_invalidation(&doc, &view, &cache, &inv_ins, &rep_ins);

        let fresh_ins = LayoutEngine::build(&doc, &view, &cache);
        assert_eq!(engine.total_height(), fresh_ins.total_height());
        assert_eq!(engine.metrics.root_heights, fresh_ins.metrics.root_heights);
        assert_eq!(engine.metrics.root_index, fresh_ins.metrics.root_index);
        let vp_inc = engine.viewport(&doc, &view, &cache, 0.0, 0.0, 1400.0, 600.0);
        let vp_fresh = fresh_ins.viewport(&doc, &view, &cache, 0.0, 0.0, 1400.0, 600.0);
        assert_eq!(vp_inc.cells.len(), vp_fresh.cells.len());
        assert_eq!(vp_inc.bands.len(), vp_fresh.bands.len());

        let inv_del = hist
            .apply(
                &mut doc,
                Operation::Data(DataOp::DeleteRecord {
                    record_id: new_root,
                }),
                "del root",
            )
            .unwrap();
        let rep_del = cache.apply_invalidation(&doc, &view, &inv_del);
        assert!(rep_del.roots_changed);
        assert_eq!(rep_del.membership_changed_roots, vec![new_root]);
        engine.apply_invalidation(&doc, &view, &cache, &inv_del, &rep_del);

        let fresh_del = LayoutEngine::build(&doc, &view, &cache);
        assert_eq!(engine.total_height(), fresh_del.total_height());
        assert_eq!(engine.metrics.root_heights, fresh_del.metrics.root_heights);
        assert_eq!(engine.metrics.root_index, fresh_del.metrics.root_index);
    }
}
