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

//! Módulo de gráficos embutidos na grade (`0.4.0`):
//! - **Minigráfico de preenchimento** (barra proporcional por célula via `ConditionalRuleKind::DataBar`,
//!   com exceção por célula);
//! - **Gráfico de irmãos: linha do tempo / Gantt**, desenhado à direita do bloco em uma pista
//!   virtualizada (`LeafKind::SiblingChart`), sem eixo de datas e com escala comum entre todas
//!   as irmãs do mesmo pai.

mod color_ui;
mod gantt_render;
mod panel_ui;

pub use gantt_render::{draw_chart_column_header, draw_visible_chart_cells};
pub use panel_ui::{draw_charts_ribbon_popover, draw_charts_side_panel};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::EditorApp;
    use crate::theme::Palette;
    use nestor_core::{
        BlockChartDef, CellAddress, DataOp, Decimal, FieldDef, FormatOp, GanttChartConfig,
        NaiveDate, Operation, RecordId, RecordSubtree, ScalarKind, Schema, TypeDef, Value,
    };
    use std::collections::HashMap;

    #[test]
    fn headless_gantt_lane_renders_with_filter_sort_collapse_and_side_panel() {
        let f_proj = FieldDef::scalar("Projeto", ScalarKind::Text);
        let f_task = FieldDef::scalar("Tarefa", ScalarKind::Text);
        let f_start = FieldDef::scalar("Início", ScalarKind::Date);
        let f_end = FieldDef::scalar("Fim", ScalarKind::Date);
        let f_done = FieldDef::scalar("Realizado", ScalarKind::Number);

        let task_td = TypeDef::new(
            "Tarefas",
            vec![
                f_task.clone(),
                f_start.clone(),
                f_end.clone(),
                f_done.clone(),
            ],
        );
        let task_tid = task_td.id;
        let f_list = FieldDef::list("Tarefas", task_tid);
        let proj_td = TypeDef::new("Projetos", vec![f_proj.clone(), f_list.clone()]);
        let proj_tid = proj_td.id;

        let mut types = HashMap::new();
        types.insert(proj_tid, proj_td);
        types.insert(task_tid, task_td);
        let doc =
            nestor_core::Document::from_parts("GanttTest", Schema::from_types(proj_tid, types));

        let mut app = EditorApp::new_headless_bench(nestor_i18n::Locale::PtBr);
        app.document = std::sync::Arc::new(doc);
        app.rebuild_view_and_layout();
        let p0 = RecordId::new();
        app.apply_op(
            Operation::Data(DataOp::InsertRecord {
                record: RecordSubtree::new_empty(p0, proj_tid),
                index: 0,
            }),
            "p0",
        );
        for (idx, (name, d1, d2, pct)) in [
            ("Planejar", 1, 10, 100),
            ("Executar", 5, 20, 40),
            ("Validar", 15, 25, 0),
        ]
        .into_iter()
        .enumerate()
        {
            let tid = RecordId::new();
            app.apply_op(
                Operation::Data(DataOp::InsertChildRecord {
                    parent_id: p0,
                    collection_field: f_list.id,
                    record: RecordSubtree::new_empty(tid, task_tid),
                    index: idx,
                }),
                "task",
            );
            for (fid, val) in [
                (f_task.id, Value::Text(name.into())),
                (
                    f_start.id,
                    Value::Date(NaiveDate::from_ymd(2026, 3, d1).unwrap()),
                ),
                (
                    f_end.id,
                    Value::Date(NaiveDate::from_ymd(2026, 3, d2).unwrap()),
                ),
                (f_done.id, Value::Number(Decimal::from_i64(pct))),
            ] {
                app.apply_op(
                    Operation::Data(DataOp::SetCellValue {
                        address: CellAddress::new(tid, fid),
                        value: val,
                    }),
                    "val",
                );
            }
        }

        let gantt = BlockChartDef::new_gantt(
            task_tid,
            "Gantt",
            GanttChartConfig {
                task_field: Some(f_task.id),
                start_field: f_start.id,
                end_field: f_end.id,
                progress_field: Some(f_done.id),
                scale_scope: nestor_core::GanttScaleScope::WithinParent,
                done_color: None,
                remaining_color: None,
                zero_color: None,
            },
        );
        let gid = gantt.id;
        app.apply_op(
            Operation::Format(FormatOp::SetCharts {
                charts: vec![gantt],
            }),
            "gantt",
        );

        let plan = app.layout.viewport(
            &app.document,
            &app.view,
            &app.view_cache,
            0.0,
            0.0,
            1600.0,
            800.0,
        );
        assert_eq!(plan.chart_cells.len(), 3);

        // Recolher bloco oculta as células do gráfico
        app.view.collapsed_blocks.insert(f_list.id);
        app.rebuild_view_and_layout();
        let plan_collapsed = app.layout.viewport(
            &app.document,
            &app.view,
            &app.view_cache,
            0.0,
            0.0,
            1600.0,
            800.0,
        );
        assert!(plan_collapsed.chart_cells.is_empty());

        // Expandir novamente + renderizar painel e grade headless
        app.view.collapsed_blocks.remove(&f_list.id);
        app.rebuild_view_and_layout();
        app.open_charts_panel(Some(task_tid), Some(gid));

        let ctx = crate::fonts::new_embedded_only_egui_context(&app.fonts);
        let pal = Palette::from_dark_with_fonts(false, app.fonts);
        let _ = ctx.run(egui::RawInput::default(), |c| {
            draw_charts_side_panel(c, &mut app, &pal);
            egui::CentralPanel::default().show(c, |ui| {
                crate::grid_widget::draw_grid(ui, &mut app, &pal);
            });
        });
        assert!(app.show_charts_panel);

        // Undo remove o gráfico e limpa a pista do layout
        app.undo();
        assert!(app.document.schema.charts.is_empty());
        let plan_after_undo = app.layout.viewport(
            &app.document,
            &app.view,
            &app.view_cache,
            0.0,
            0.0,
            1600.0,
            800.0,
        );
        assert!(plan_after_undo.chart_cells.is_empty());
    }

    #[test]
    fn gantt_auto_updates_on_value_edit_cell_percent_and_whole_block_scope() {
        use nestor_core::{ColorRgba, Format, GanttScaleScope, NumberFormat};
        use nestor_view::{evaluate_gantt_row, GanttBarState};

        let f_proj = FieldDef::scalar("Projeto", ScalarKind::Text);
        let f_start = FieldDef::scalar("Início", ScalarKind::Date);
        let f_end = FieldDef::scalar("Fim", ScalarKind::Date);
        let f_done = FieldDef::scalar("Avanço", ScalarKind::Number); // formato Geral na coluna

        let task_td = TypeDef::new(
            "Lotes",
            vec![f_start.clone(), f_end.clone(), f_done.clone()],
        );
        let task_tid = task_td.id;
        let f_list = FieldDef::list("Lotes", task_tid);
        let proj_td = TypeDef::new("Itens", vec![f_proj.clone(), f_list.clone()]);
        let proj_tid = proj_td.id;

        let mut types = HashMap::new();
        types.insert(proj_tid, proj_td);
        types.insert(task_tid, task_td);
        let doc =
            nestor_core::Document::from_parts("GanttAuto", Schema::from_types(proj_tid, types));

        let mut app = EditorApp::new_headless_bench(nestor_i18n::Locale::PtBr);
        app.document = std::sync::Arc::new(doc);
        app.rebuild_view_and_layout();

        // Dois pais diferentes, cada um com 1 filho único (como L-401 e L-501 na imagem)
        let p0 = RecordId::new();
        let p1 = RecordId::new();
        for (idx, pid) in [p0, p1].into_iter().enumerate() {
            app.apply_op(
                Operation::Data(DataOp::InsertRecord {
                    record: RecordSubtree::new_empty(pid, proj_tid),
                    index: idx,
                }),
                "parent",
            );
        }
        let c0 = RecordId::new();
        let c1 = RecordId::new();
        for (pid, cid, d1, d2) in [
            (
                p0,
                c0,
                NaiveDate::from_ymd(2026, 8, 1).unwrap(),
                NaiveDate::from_ymd(2026, 11, 1).unwrap(),
            ),
            (
                p1,
                c1,
                NaiveDate::from_ymd(2026, 8, 1).unwrap(),
                NaiveDate::from_ymd(2026, 11, 1).unwrap(),
            ),
        ] {
            app.apply_op(
                Operation::Data(DataOp::InsertChildRecord {
                    parent_id: pid,
                    collection_field: f_list.id,
                    record: RecordSubtree::new_empty(cid, task_tid),
                    index: 0,
                }),
                "child",
            );
            app.apply_op(
                Operation::Data(DataOp::SetCellValue {
                    address: CellAddress::new(cid, f_start.id),
                    value: Value::Date(d1),
                }),
                "s",
            );
            app.apply_op(
                Operation::Data(DataOp::SetCellValue {
                    address: CellAddress::new(cid, f_end.id),
                    value: Value::Date(d2),
                }),
                "e",
            );
        }

        // Override percentual só na célula c0 (0.5 -> 50%)
        let c0_done = CellAddress::new(c0, f_done.id);
        app.apply_op(
            Operation::Format(FormatOp::SetCellFormat {
                address: c0_done,
                format: Format {
                    number_format: Some(NumberFormat::Percent { decimals: 0 }),
                    ..Format::default()
                },
            }),
            "pct cell",
        );
        app.apply_op(
            Operation::Data(DataOp::SetCellValue {
                address: c0_done,
                value: Value::Number(Decimal::parse_canonical("0.5").unwrap()),
            }),
            "50%",
        );

        let gantt = BlockChartDef::new_gantt(
            task_tid,
            "Gantt",
            GanttChartConfig {
                task_field: None,
                start_field: f_start.id,
                end_field: f_end.id,
                progress_field: Some(f_done.id),
                scale_scope: GanttScaleScope::WholeBlock,
                done_color: Some(ColorRgba::new(22, 163, 74, 255)),
                remaining_color: Some(ColorRgba::new(245, 158, 11, 255)),
                zero_color: Some(ColorRgba::new(100, 116, 139, 255)),
            },
        );
        app.apply_op(
            Operation::Format(FormatOp::SetCharts {
                charts: vec![gantt.clone()],
            }),
            "gantt",
        );

        // Antes da edição: ambos 01/08..01/11 -> c0 começa em 0.0 e tem progresso 50% (respeitando override % da célula!)
        let b0_before = evaluate_gantt_row(
            &app.document,
            &app.view_cache,
            &gantt,
            c0,
            Some((p0, f_list.id)),
            false,
        );
        assert!(matches!(
            b0_before.state,
            GanttBarState::Normal {
                start_ratio,
                end_ratio,
                progress_ratio,
                is_zero: false,
            } if start_ratio.abs() < 1e-4 && (end_ratio - 1.0).abs() < 1e-4 && (progress_ratio - 0.5).abs() < 1e-4
        ));

        // Agora altera Início de c1 para 01/05/2026 -> cache de escala limpa automaticamente e c0 desloca para ~0.5!
        app.apply_op(
            Operation::Data(DataOp::SetCellValue {
                address: CellAddress::new(c1, f_start.id),
                value: Value::Date(NaiveDate::from_ymd(2026, 5, 1).unwrap()),
            }),
            "move c1 start",
        );
        let b0_after = evaluate_gantt_row(
            &app.document,
            &app.view_cache,
            &gantt,
            c0,
            Some((p0, f_list.id)),
            false,
        );
        match b0_after.state {
            GanttBarState::Normal { start_ratio, .. } => {
                assert!(
                    start_ratio > 0.45 && start_ratio < 0.55,
                    "esperava deslocamento imediato de c0 para ~0.5, obteve {start_ratio}"
                );
            }
            other => panic!("esperava barra normal, obteve {other:?}"),
        }

        // Undo restaura imediatamente a escala anterior
        app.undo();
        let b0_undone = evaluate_gantt_row(
            &app.document,
            &app.view_cache,
            &gantt,
            c0,
            Some((p0, f_list.id)),
            false,
        );
        match b0_undone.state {
            GanttBarState::Normal { start_ratio, .. } => assert!(start_ratio.abs() < 1e-4),
            other => panic!("esperava barra normal após undo, obteve {other:?}"),
        }
    }
}
