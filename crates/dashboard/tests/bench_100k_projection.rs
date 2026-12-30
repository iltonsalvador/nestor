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

//! Medição de memória (VmRSS/VmHWM) e travamento na thread de UI ao editar durante
//! projeção do dashboard com 100.000 registros raiz (`Onda 2`, Requisito 1).
//!
//! Executar em modo release para números realistas:
//! `cargo test --release -p nestor-dashboard --test bench_100k_projection -- --ignored --nocapture`

use nestor_core::synthetic::build_synthetic_benchmark;
use nestor_core::{
    CellAddress, DashboardAggKind, DashboardDef, DashboardWidget, DataOp, GridRect, Operation,
    SheetId, Value, WidgetId,
};
use nestor_dashboard::{encode_snapshot_gzip, project_dashboard_data, DashboardProjectionOptions};
use nestor_format::NumberLocale;
use nestor_i18n::Locale;
use std::sync::{Arc, Barrier};
use std::thread;
use std::time::Instant;

fn read_linux_rss_and_hwm_mib() -> (f64, f64) {
    let raw = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let mut rss_kib = 0.0;
    let mut hwm_kib = 0.0;
    for line in raw.lines() {
        if let Some(rest) = line.strip_prefix("VmRSS:") {
            rss_kib = rest
                .split_whitespace()
                .next()
                .and_then(|s| s.parse::<f64>().ok())
                .unwrap_or(0.0);
        } else if let Some(rest) = line.strip_prefix("VmHWM:") {
            hwm_kib = rest
                .split_whitespace()
                .next()
                .and_then(|s| s.parse::<f64>().ok())
                .unwrap_or(0.0);
        }
    }
    (rss_kib / 1024.0, hwm_kib / 1024.0)
}

#[test]
#[ignore = "benchmark pesado de 100k raízes; executar com --release -- --ignored --nocapture"]
fn measure_100k_projection_and_concurrent_edit_cow_clone() {
    for &roots in &[1_000usize, 10_000, 100_000] {
        let (doc, ids) = build_synthetic_benchmark(roots, 42);
        let dash = DashboardDef {
            widgets: vec![
                DashboardWidget::kpi(
                    WidgetId::from_u128(1),
                    Some("Total Pagamentos".into()),
                    GridRect::new(0, 0, 4, 2),
                    ids.pag_type,
                    Some(ids.pag_val),
                    DashboardAggKind::Sum,
                ),
                DashboardWidget::nested_table(
                    WidgetId::from_u128(2),
                    Some("Tabela".into()),
                    GridRect::new(0, 2, 12, 6),
                    ids.root_type,
                    vec![
                        (ids.root_type, vec![ids.ped_cliente, ids.ped_data], true),
                        (ids.item_type, vec![ids.item_prod, ids.item_qtde], false),
                    ],
                    true,
                ),
            ],
            ..DashboardDef::new_empty()
        };
        let opts = DashboardProjectionOptions {
            sheet_id: SheetId::new(),
            sheet_name: "Pedidos".into(),
            doc_title: "Bench".into(),
            data_revision: 1,
            locale: Locale::PtBr,
            number_locale: NumberLocale::PT_BR,
        };
        let t0 = Instant::now();
        let snap = project_dashboard_data(&doc, &dash, None, &opts);
        let proj_ms = t0.elapsed().as_secs_f64() * 1000.0;
        let t1 = Instant::now();
        let gz_fast = encode_snapshot_gzip(&snap, true).unwrap();
        let gz_fast_ms = t1.elapsed().as_secs_f64() * 1000.0;
        let t2 = Instant::now();
        let gz_def = encode_snapshot_gzip(&snap, false).unwrap();
        let gz_def_ms = t2.elapsed().as_secs_f64() * 1000.0;
        println!(
            "[{roots} raízes | total_recs={}] proj={proj_ms:.1} ms | json={:.2} MiB | gzip(fast)={:.2} MiB ({gz_fast_ms:.1} ms) | gzip(default)={:.2} MiB ({gz_def_ms:.1} ms) | string_pool={}",
            doc.total_records(),
            gz_fast.json_bytes as f64 / (1024.0 * 1024.0),
            gz_fast.gzip_bytes.len() as f64 / (1024.0 * 1024.0),
            gz_def.gzip_bytes.len() as f64 / (1024.0 * 1024.0),
            snap.string_pool.len()
        );
    }

    // --- Cenário crítico: 100.000 raízes em Arc<Document>, edição durante projeção em 2º plano ---
    let (doc_raw, ids) = build_synthetic_benchmark(100_000, 42);
    let total_records = doc_raw.total_records();
    let r0 = doc_raw.root_records[0];
    let mut doc_arc = Arc::new(doc_raw);
    let (rss_base, hwm_base) = read_linux_rss_and_hwm_mib();

    // 1) Edição de célula com Arc::strong_count == 1 (sem projeção concorrente)
    let mut hist = nestor_core::UndoHistory::new();
    let t_solo = Instant::now();
    let op1 = Operation::Data(DataOp::SetCellValue {
        address: CellAddress::new(r0, ids.ped_cliente),
        value: Value::Text("Cliente-Solo".into()),
    });
    hist.apply(Arc::make_mut(&mut doc_arc), op1, "Solo")
        .unwrap();
    let solo_edit_us = t_solo.elapsed().as_secs_f64() * 1_000_000.0;
    let (rss_after_solo, _) = read_linux_rss_and_hwm_mib();

    // 2) Edição de célula ENQUANTO thread de fundo segura Arc::clone(&doc_arc) projetando!
    let dash = DashboardDef {
        widgets: vec![DashboardWidget::kpi(
            WidgetId::from_u128(99),
            Some("Total Pagamentos".into()),
            GridRect::new(0, 0, 4, 2),
            ids.pag_type,
            Some(ids.pag_val),
            DashboardAggKind::Sum,
        )],
        ..DashboardDef::new_empty()
    };
    let opts = DashboardProjectionOptions {
        sheet_id: SheetId::new(),
        sheet_name: "Pedidos".into(),
        doc_title: "Bench100k".into(),
        data_revision: 2,
        locale: Locale::PtBr,
        number_locale: NumberLocale::PT_BR,
    };

    let started = Arc::new(Barrier::new(2));
    let allow_finish = Arc::new(Barrier::new(2));
    let bg_doc = Arc::clone(&doc_arc);
    let bg_dash = dash.clone();
    let bg_opts = opts.clone();
    let started_bg = Arc::clone(&started);
    let allow_bg = Arc::clone(&allow_finish);

    let handle = thread::spawn(move || {
        started_bg.wait();
        let t_bg = Instant::now();
        let snap = project_dashboard_data(&bg_doc, &bg_dash, None, &bg_opts);
        let gz = encode_snapshot_gzip(&snap, true).unwrap();
        let dt_ms = t_bg.elapsed().as_secs_f64() * 1000.0;
        // Mantém `bg_doc` vivo até a thread de UI concluir a medição do CoW clone.
        allow_bg.wait();
        (dt_ms, gz.gzip_bytes.len())
    });

    started.wait();
    assert_eq!(Arc::strong_count(&doc_arc), 2);
    let t_cow = Instant::now();
    let op2 = Operation::Data(DataOp::SetCellValue {
        address: CellAddress::new(r0, ids.ped_cliente),
        value: Value::Text("Cliente-Durante-Projecao".into()),
    });
    hist.apply(Arc::make_mut(&mut doc_arc), op2, "DuranteProj")
        .unwrap();
    let cow_edit_ms = t_cow.elapsed().as_secs_f64() * 1000.0;
    let (rss_during_cow, hwm_during_cow) = read_linux_rss_and_hwm_mib();

    allow_finish.wait();
    let (bg_proj_ms, bg_gz_bytes) = handle.join().unwrap();
    let (rss_after_join, hwm_final) = read_linux_rss_and_hwm_mib();

    println!("=== MEDIÇÃO 100k RAÍZES (total_records={total_records}) ===");
    println!("Base (strong_count=1):        VmRSS={rss_base:.1} MiB | VmHWM={hwm_base:.1} MiB");
    println!(
        "Edição solo (strong_count=1): tempo={solo_edit_us:.1} µs | VmRSS={rss_after_solo:.1} MiB"
    );
    println!(
        "Edição DURANTE projeção (Arc::make_mut com strong_count=2): tempo_UI={cow_edit_ms:.1} ms | VmRSS={rss_during_cow:.1} MiB (+{:.1} MiB!) | VmHWM={hwm_during_cow:.1} MiB",
        rss_during_cow - rss_after_solo
    );
    println!(
        "Após concluir projeção em 2º plano ({bg_proj_ms:.1} ms, gzip={:.2} MiB): VmRSS={rss_after_join:.1} MiB | VmHWM={hwm_final:.1} MiB",
        bg_gz_bytes as f64 / (1024.0 * 1024.0)
    );
}

#[test]
#[ignore = "benchmark de fatia máxima com colunas calculadas e fórmulas entre abas; executar com --release -- --ignored --nocapture"]
fn measure_max_slice_with_calculated_and_cross_sheet_formulas() {
    use nestor_core::{Decimal, Document, FieldDef, Record, RecordId, ScalarKind, SchemaOp};
    use nestor_dashboard::{ProjectionStepResult, SlicedDashboardProjector, SnapshotCompressor};
    use nestor_formulas::{
        compile_user_formula_in_workbook, EvalCache, ExternalSheetData, FormulaLocale,
        SheetSchemaRef, WorkbookDependencyGraph, WorkbookFormulaContext,
    };
    use std::collections::HashMap;
    use std::time::Duration;

    for &roots in &[10_000usize, 100_000] {
        let (mut doc, ids) = build_synthetic_benchmark(roots, 42);
        let mut hist = nestor_core::UndoHistory::new();

        // 1) Coluna calculada local em Itens: Subtotal = Qtde * Unitario
        let mut f_sub = FieldDef::scalar("Subtotal", ScalarKind::Number);
        f_sub.formula = Some(format!("=@F({})*@F({})", ids.item_qtde.0, ids.item_unit.0));
        let f_sub_id = f_sub.id;
        hist.apply(
            &mut doc,
            Operation::Schema(SchemaOp::AddField {
                type_id: ids.item_type,
                field: f_sub,
                index: 3,
            }),
            "Add Subtotal",
        )
        .unwrap();

        // 2) Aba externa `Precos` (origem de fórmula entre abas) com catálogo de produtos
        let mut doc_prices = Document::new_empty_with_root("Precos", "Tabela");
        let p_tid = doc_prices.schema.root_type;
        let f_prod = FieldDef::scalar("Produto", ScalarKind::Text);
        let f_prod_id = f_prod.id;
        let f_preco = FieldDef::scalar("Preco", ScalarKind::Number);
        let f_preco_id = f_preco.id;
        let mut hist_p = nestor_core::UndoHistory::new();
        hist_p
            .apply(
                &mut doc_prices,
                Operation::Schema(SchemaOp::AddField {
                    type_id: p_tid,
                    field: f_prod,
                    index: 0,
                }),
                "p",
            )
            .unwrap();
        hist_p
            .apply(
                &mut doc_prices,
                Operation::Schema(SchemaOp::AddField {
                    type_id: p_tid,
                    field: f_preco,
                    index: 1,
                }),
                "v",
            )
            .unwrap();

        // Popula 2.000 produtos na aba externa (inclui nomes gerados pelo benchmark sintético).
        for i in 0..2_000usize {
            let rid = RecordId::new();
            let mut rec = Record::new(rid, p_tid, None);
            rec.set_scalar(f_prod_id, Value::Text(format!("Item #{i}")));
            rec.set_scalar(
                f_preco_id,
                Value::Number(Decimal::from_i64(((i % 50) + 1) as i64 * 10)),
            );
            assert!(doc_prices.insert_loaded_record(rec, i));
            doc_prices.root_records.push(rid);
        }

        let sid_prices = SheetId::new();
        let sid_orders = SheetId::new();
        let wb_ctx = WorkbookFormulaContext {
            active_sheet_id: Some(sid_orders),
            sheets: vec![
                SheetSchemaRef {
                    id: sid_prices,
                    name: "Precos",
                    schema: &doc_prices.schema,
                },
                SheetSchemaRef {
                    id: sid_orders,
                    name: "Pedidos",
                    schema: &doc.schema,
                },
            ],
        };
        let wb_dag = WorkbookDependencyGraph::from_context(&wb_ctx);
        let compiled = compile_user_formula_in_workbook(
            "=BUSCAR([Produto]; TUDO(Precos!Tabela[Produto]); TUDO(Precos!Tabela[Preco]))",
            sid_orders,
            ids.item_type,
            None,
            &wb_ctx,
            &wb_dag,
            FormulaLocale::PtBr,
        )
        .unwrap();

        let mut f_cross = FieldDef::scalar("PrecoCatalogo", ScalarKind::Number);
        f_cross.formula = Some(compiled.canonical);
        let f_cross_id = f_cross.id;
        hist.apply(
            &mut doc,
            Operation::Schema(SchemaOp::AddField {
                type_id: ids.item_type,
                field: f_cross,
                index: 4,
            }),
            "Add PrecoCatalogo",
        )
        .unwrap();

        let eval_cache = EvalCache::new(&doc);
        let mut ext = HashMap::new();
        ext.insert(
            sid_prices,
            ExternalSheetData {
                doc: Arc::new(doc_prices),
                data_revision: 1,
            },
        );
        eval_cache.set_cross_sheets(Arc::new(ext));

        let dash = DashboardDef {
            widgets: vec![
                DashboardWidget::kpi(
                    WidgetId::from_u128(1),
                    Some("Subtotal Calc".into()),
                    GridRect::new(0, 0, 6, 2),
                    ids.item_type,
                    Some(f_sub_id),
                    DashboardAggKind::Sum,
                ),
                DashboardWidget::kpi(
                    WidgetId::from_u128(2),
                    Some("Preço Catálogo (Cross-sheet)".into()),
                    GridRect::new(6, 0, 6, 2),
                    ids.item_type,
                    Some(f_cross_id),
                    DashboardAggKind::Sum,
                ),
            ],
            ..DashboardDef::new_empty()
        };

        let opts = DashboardProjectionOptions {
            sheet_id: sid_orders,
            sheet_name: "Pedidos".into(),
            doc_title: "BenchSlices".into(),
            data_revision: 1,
            locale: Locale::PtBr,
            number_locale: NumberLocale::PT_BR,
        };

        let doc_arc = Arc::new(doc);
        let budget = Duration::from_millis(5);
        for phase_label in ["cache-frio (1ª avaliação)", "cache-quente"] {
            let (rss_before, _) = read_linux_rss_and_hwm_mib();
            let mut projector = SlicedDashboardProjector::new(&doc_arc, &dash, None, opts.clone());
            let mut slice_ms: Vec<f64> = Vec::new();
            let t_total = Instant::now();
            let snapshot = loop {
                assert_eq!(Arc::strong_count(&doc_arc), 1);
                let ts = Instant::now();
                let res = projector.step(&doc_arc, None, &eval_cache, budget);
                slice_ms.push(ts.elapsed().as_secs_f64() * 1000.0);
                if let ProjectionStepResult::Finished(snap) = res {
                    break *snap;
                }
            };
            let total_extract_ms = t_total.elapsed().as_secs_f64() * 1000.0;

            // Compressão em thread separada sem segurar Arc<Document>
            let t_gz = Instant::now();
            let compressor = SnapshotCompressor::spawn(Arc::new(|| {}));
            compressor.submit(1, snapshot, true);
            assert_eq!(Arc::strong_count(&doc_arc), 1);
            let gz_out = loop {
                let items = compressor.drain_ready();
                if !items.is_empty() {
                    break items.into_iter().last().unwrap();
                }
                thread::sleep(Duration::from_millis(1));
            };
            let gz_ms = t_gz.elapsed().as_secs_f64() * 1000.0;
            let (rss_after, hwm_now) = read_linux_rss_and_hwm_mib();

            slice_ms.sort_by(|a, b| a.partial_cmp(b).unwrap());
            let n = slice_ms.len();
            let avg = slice_ms.iter().sum::<f64>() / (n as f64);
            let p95 = slice_ms[((n - 1) * 95) / 100];
            let p99 = slice_ms[((n - 1) * 99) / 100];
            let max_s = *slice_ms.last().unwrap();
            println!(
                "[{roots} raízes ({} recs) | {phase_label} | budget=5ms] fatias={n} | avg={avg:.2} ms | p95={p95:.2} ms | p99={p99:.2} ms | MAX={max_s:.2} ms | extração={total_extract_ms:.1} ms | gzip_bg={gz_ms:.1} ms ({:.2} MiB) | VmRSS={rss_before:.1}->{rss_after:.1} MiB | VmHWM={hwm_now:.1} MiB | strong_count=1",
                doc_arc.total_records(),
                gz_out.compressed.gzip_bytes.len() as f64 / (1024.0 * 1024.0)
            );
        }
    }
}

#[test]
#[ignore = "mede o maior travamento de UI sob edições repetidas em 100k raízes; executar com --release -- --ignored --nocapture"]
fn measure_max_stall_under_repeated_edits_100k() {
    use nestor_core::{Decimal, Document, FieldDef, Record, RecordId, ScalarKind, SchemaOp};
    use nestor_dashboard::{ProjectionStepResult, SlicedDashboardProjector, SnapshotCompressor};
    use nestor_formulas::{
        compile_user_formula_in_workbook, EvalCache, ExternalSheetData, FormulaLocale,
        SheetSchemaRef, WorkbookDependencyGraph, WorkbookFormulaContext,
    };
    use std::collections::HashMap;
    use std::time::Duration;

    let (mut doc, ids) = build_synthetic_benchmark(100_000, 42);
    let mut hist = nestor_core::UndoHistory::new();

    // Coluna calculada local + coluna com fórmula entre abas (cenário mais pesado)
    let mut f_sub = FieldDef::scalar("Subtotal", ScalarKind::Number);
    f_sub.formula = Some(format!("=@F({})*@F({})", ids.item_qtde.0, ids.item_unit.0));
    let f_sub_id = f_sub.id;
    hist.apply(
        &mut doc,
        Operation::Schema(SchemaOp::AddField {
            type_id: ids.item_type,
            field: f_sub,
            index: 3,
        }),
        "Add Subtotal",
    )
    .unwrap();

    let mut doc_prices = Document::new_empty_with_root("Precos", "Tabela");
    let p_tid = doc_prices.schema.root_type;
    let f_prod = FieldDef::scalar("Produto", ScalarKind::Text);
    let f_prod_id = f_prod.id;
    let f_preco = FieldDef::scalar("Preco", ScalarKind::Number);
    let f_preco_id = f_preco.id;
    let mut hist_p = nestor_core::UndoHistory::new();
    hist_p
        .apply(
            &mut doc_prices,
            Operation::Schema(SchemaOp::AddField {
                type_id: p_tid,
                field: f_prod,
                index: 0,
            }),
            "p",
        )
        .unwrap();
    hist_p
        .apply(
            &mut doc_prices,
            Operation::Schema(SchemaOp::AddField {
                type_id: p_tid,
                field: f_preco,
                index: 1,
            }),
            "v",
        )
        .unwrap();
    for i in 0..2_000usize {
        let rid = RecordId::new();
        let mut rec = Record::new(rid, p_tid, None);
        rec.set_scalar(f_prod_id, Value::Text(format!("Item #{i}")));
        rec.set_scalar(
            f_preco_id,
            Value::Number(Decimal::from_i64(((i % 50) + 1) as i64 * 10)),
        );
        assert!(doc_prices.insert_loaded_record(rec, i));
        doc_prices.root_records.push(rid);
    }

    let sid_prices = SheetId::new();
    let sid_orders = SheetId::new();
    let wb_ctx = WorkbookFormulaContext {
        active_sheet_id: Some(sid_orders),
        sheets: vec![
            SheetSchemaRef {
                id: sid_prices,
                name: "Precos",
                schema: &doc_prices.schema,
            },
            SheetSchemaRef {
                id: sid_orders,
                name: "Pedidos",
                schema: &doc.schema,
            },
        ],
    };
    let wb_dag = WorkbookDependencyGraph::from_context(&wb_ctx);
    let compiled = compile_user_formula_in_workbook(
        "=BUSCAR([Produto]; TUDO(Precos!Tabela[Produto]); TUDO(Precos!Tabela[Preco]))",
        sid_orders,
        ids.item_type,
        None,
        &wb_ctx,
        &wb_dag,
        FormulaLocale::PtBr,
    )
    .unwrap();
    let mut f_cross = FieldDef::scalar("PrecoCatalogo", ScalarKind::Number);
    f_cross.formula = Some(compiled.canonical);
    let f_cross_id = f_cross.id;
    hist.apply(
        &mut doc,
        Operation::Schema(SchemaOp::AddField {
            type_id: ids.item_type,
            field: f_cross,
            index: 4,
        }),
        "Add PrecoCatalogo",
    )
    .unwrap();

    let eval_cache = EvalCache::new(&doc);
    let mut ext = HashMap::new();
    ext.insert(
        sid_prices,
        ExternalSheetData {
            doc: Arc::new(doc_prices),
            data_revision: 1,
        },
    );
    eval_cache.set_cross_sheets(Arc::new(ext));

    let dash = DashboardDef {
        widgets: vec![
            DashboardWidget::kpi(
                WidgetId::from_u128(1),
                Some("Subtotal".into()),
                GridRect::new(0, 0, 6, 2),
                ids.item_type,
                Some(f_sub_id),
                DashboardAggKind::Sum,
            ),
            DashboardWidget::kpi(
                WidgetId::from_u128(2),
                Some("Preço Catálogo".into()),
                GridRect::new(6, 0, 6, 2),
                ids.item_type,
                Some(f_cross_id),
                DashboardAggKind::Sum,
            ),
        ],
        ..DashboardDef::new_empty()
    };

    let opts = DashboardProjectionOptions {
        sheet_id: sid_orders,
        sheet_name: "Pedidos".into(),
        doc_title: "BenchRepeatedEdits".into(),
        data_revision: 1,
        locale: Locale::PtBr,
        number_locale: NumberLocale::PT_BR,
    };

    let mut doc_arc = Arc::new(doc);
    let total_records = doc_arc.total_records();
    let r0 = doc_arc.root_records[0];
    let first_item = doc_arc.record(r0).unwrap().children(ids.ped_itens)[0];
    let budget = Duration::from_millis(5);
    let compressor = SnapshotCompressor::spawn(Arc::new(|| {}));

    // Aquece 1ª projeção inicial (simula dashboard já aberto antes do usuário começar a digitar).
    {
        let mut proj0 = SlicedDashboardProjector::new(&doc_arc, &dash, None, opts.clone());
        loop {
            if let ProjectionStepResult::Finished(snap) =
                proj0.step(&doc_arc, None, &eval_cache, budget)
            {
                compressor.submit(1, *snap, true);
                break;
            }
        }
        while compressor.drain_ready().is_empty() {
            thread::sleep(Duration::from_millis(1));
        }
    }

    let (rss_start, _) = read_linux_rss_and_hwm_mib();

    // --- Cenário A: Digitação contínua rápida (80 edições consecutivas abaixo do debounce de 200ms) ---
    // Sob edição contínua, mantém stale=true, não dispara fatias nem passe único; conclui na 1ª pausa.
    let mut rapid_edit_ms = Vec::with_capacity(80);
    for i in 0..80i64 {
        assert_eq!(Arc::strong_count(&doc_arc), 1);
        let t = Instant::now();
        let inv = hist
            .apply(
                Arc::make_mut(&mut doc_arc),
                Operation::Data(DataOp::SetCellValue {
                    address: CellAddress::new(first_item, ids.item_qtde),
                    value: Value::Number(Decimal::from_i64(1 + (i % 20))),
                }),
                "rapid",
            )
            .unwrap();
        let _ = eval_cache.invalidate_on_change(&doc_arc, &inv);
        rapid_edit_ms.push(t.elapsed().as_secs_f64() * 1000.0);
    }
    // Primeira pausa após rajada -> conclui extração fatiada + gzip em 2º plano.
    let mut pause_slices_a = Vec::new();
    let mut proj_a = SlicedDashboardProjector::new(&doc_arc, &dash, None, opts.clone());
    let snap_a = loop {
        assert_eq!(Arc::strong_count(&doc_arc), 1);
        let ts = Instant::now();
        let res = proj_a.step(&doc_arc, None, &eval_cache, budget);
        pause_slices_a.push(ts.elapsed().as_secs_f64() * 1000.0);
        if let ProjectionStepResult::Finished(s) = res {
            break *s;
        }
    };
    compressor.submit(2, snap_a, true);
    while compressor.drain_ready().is_empty() {
        thread::sleep(Duration::from_millis(1));
    }

    // --- Cenário B: Edições repetidas a cada ~3 fatias (interrompendo e invalidando extração ativa 12x) ---
    // Simula usuário que pausa 200ms, extração começa a fatiar, e nova edição interrompe repetidamente
    // por > 3 segundos (sem jamais escalar para passe único bloqueante!), concluindo na pausa final.
    let mut interrupted_frame_ms = Vec::new();
    for round in 0..12i64 {
        // Inicia nova extração e roda 3 fatias (~15ms) antes de ser interrompida pela próxima edição.
        let mut proj_b = SlicedDashboardProjector::new(&doc_arc, &dash, None, opts.clone());
        for _ in 0..3 {
            assert_eq!(Arc::strong_count(&doc_arc), 1);
            let ts = Instant::now();
            let res = proj_b.step(&doc_arc, None, &eval_cache, budget);
            interrupted_frame_ms.push(ts.elapsed().as_secs_f64() * 1000.0);
            if matches!(res, ProjectionStepResult::Finished(_)) {
                break;
            }
        }
        // Nova edição invalida `proj_b` imediatamente (descarta sem clonar Document).
        drop(proj_b);
        assert_eq!(Arc::strong_count(&doc_arc), 1);
        let te = Instant::now();
        let inv = hist
            .apply(
                Arc::make_mut(&mut doc_arc),
                Operation::Data(DataOp::SetCellValue {
                    address: CellAddress::new(first_item, ids.item_qtde),
                    value: Value::Number(Decimal::from_i64(30 + round)),
                }),
                "interrupt",
            )
            .unwrap();
        let _ = eval_cache.invalidate_on_change(&doc_arc, &inv);
        interrupted_frame_ms.push(te.elapsed().as_secs_f64() * 1000.0);
    }
    // Pausa final: conclui extração cooperativa e comprime em 2º plano.
    let mut final_pause_slices = Vec::new();
    let mut proj_final = SlicedDashboardProjector::new(&doc_arc, &dash, None, opts);
    let snap_final = loop {
        assert_eq!(Arc::strong_count(&doc_arc), 1);
        let ts = Instant::now();
        let res = proj_final.step(&doc_arc, None, &eval_cache, budget);
        final_pause_slices.push(ts.elapsed().as_secs_f64() * 1000.0);
        if let ProjectionStepResult::Finished(s) = res {
            break *s;
        }
    };
    compressor.submit(3, snap_final, true);
    while compressor.drain_ready().is_empty() {
        thread::sleep(Duration::from_millis(1));
    }

    let (rss_end, hwm_end) = read_linux_rss_and_hwm_mib();
    let max_of = |v: &[f64]| v.iter().copied().fold(0.0_f64, f64::max);
    let avg_of = |v: &[f64]| v.iter().sum::<f64>() / (v.len().max(1) as f64);

    println!(
        "=== MAIOR TRAVAMENTO SOB EDIÇÕES REPETIDAS EM 100k RAÍZES ({total_records} recs) ==="
    );
    println!(
        "Cenário A (80 edições contínuas < debounce): edit_avg={:.3} ms | edit_MAX={:.3} ms | 1ª pausa: fatias={} avg={:.2} ms MAX={:.2} ms",
        avg_of(&rapid_edit_ms),
        max_of(&rapid_edit_ms),
        pause_slices_a.len(),
        avg_of(&pause_slices_a),
        max_of(&pause_slices_a),
    );
    println!(
        "Cenário B (12 interrupções no meio da extração fatiada): frame_avg={:.2} ms | frame_MAX={:.2} ms | pausa final: fatias={} avg={:.2} ms MAX={:.2} ms",
        avg_of(&interrupted_frame_ms),
        max_of(&interrupted_frame_ms),
        final_pause_slices.len(),
        avg_of(&final_pause_slices),
        max_of(&final_pause_slices),
    );
    println!(
        "Memória (strong_count sempre 1): VmRSS={rss_start:.1}->{rss_end:.1} MiB (+{:.1} MiB) | VmHWM={hwm_end:.1} MiB",
        rss_end - rss_start
    );
}

#[test]
#[ignore = "mede o maior travamento com 100 mil raízes e duas abas em SheetKind::Dashboard; executar com --release -- --ignored --nocapture"]
fn measure_max_stall_100k_roots_two_tabs() {
    use nestor_core::Decimal;
    use nestor_dashboard::{
        MultiSheetPlanEntry, MultiSheetSlicedProjector, ProjectionStepResult, SnapshotCompressor,
    };
    use nestor_formulas::EvalCache;
    use std::time::Duration;

    // 100 mil raízes no total divididas em 2 abas (50 mil raízes na Aba 1 + 50 mil raízes na Aba 2)
    // E também mede 100 mil raízes na Aba 1 + 100 mil raízes na Aba 2 (pior caso: 200 mil raízes / ~1,5M registros).
    for (label, roots_per_tab) in [
        ("100k raízes totais (50k + 50k em 2 abas)", 50_000usize),
        ("100k raízes por aba (100k + 100k em 2 abas)", 100_000usize),
    ] {
        let (doc1, ids1) = build_synthetic_benchmark(roots_per_tab, 11);
        let (doc2, ids2) = build_synthetic_benchmark(roots_per_tab, 22);
        let total_records = doc1.total_records() + doc2.total_records();
        let sid1 = SheetId::new();
        let sid2 = SheetId::new();
        let sid_dash = SheetId::new();

        let dash = DashboardDef {
            title: Some("Bench Multi-Abas".into()),
            widgets: vec![
                DashboardWidget::kpi(
                    WidgetId::from_u128(1),
                    Some("Pagamentos Aba 1".into()),
                    GridRect::new(0, 0, 6, 2),
                    ids1.pag_type,
                    Some(ids1.pag_val),
                    DashboardAggKind::Sum,
                )
                .with_sheet(sid1),
                DashboardWidget::bar_chart(
                    WidgetId::from_u128(2),
                    Some("Itens Aba 1".into()),
                    GridRect::new(0, 2, 6, 4),
                    ids1.item_type,
                    ids1.item_prod,
                    Some(ids1.item_qtde),
                    DashboardAggKind::Sum,
                )
                .with_sheet(sid1),
                DashboardWidget::kpi(
                    WidgetId::from_u128(3),
                    Some("Pagamentos Aba 2".into()),
                    GridRect::new(6, 0, 6, 2),
                    ids2.pag_type,
                    Some(ids2.pag_val),
                    DashboardAggKind::Sum,
                )
                .with_sheet(sid2),
                DashboardWidget::bar_chart(
                    WidgetId::from_u128(4),
                    Some("Itens Aba 2".into()),
                    GridRect::new(6, 2, 6, 4),
                    ids2.item_type,
                    ids2.item_prod,
                    Some(ids2.item_qtde),
                    DashboardAggKind::Sum,
                )
                .with_sheet(sid2),
            ],
            ..DashboardDef::new_empty()
        };

        let mut doc1_arc = Arc::new(doc1);
        let doc2_arc = Arc::new(doc2);
        let ec1 = EvalCache::new(&doc1_arc);
        let ec2 = EvalCache::new(&doc2_arc);

        let owner_opts = DashboardProjectionOptions {
            sheet_id: sid_dash,
            sheet_name: "Dashboard Multi".into(),
            doc_title: "Bench2Tabs".into(),
            data_revision: 1,
            locale: Locale::PtBr,
            number_locale: NumberLocale::PT_BR,
        };
        let plan = vec![
            MultiSheetPlanEntry {
                sheet_id: sid1,
                sheet_name: "Aba 1".into(),
                data_revision: 1,
            },
            MultiSheetPlanEntry {
                sheet_id: sid2,
                sheet_name: "Aba 2".into(),
                data_revision: 1,
            },
        ];

        let budget = Duration::from_millis(5);
        let (rss_start, _) = read_linux_rss_and_hwm_mib();

        // Intercalando edições na Aba 1 no meio da extração multi-abas!
        let mut interrupted_frame_ms = Vec::new();
        let r0 = doc1_arc.root_records[0];
        let p0 = doc1_arc.record(r0).unwrap().children(ids1.ped_pags)[0];
        let mut hist = nestor_core::UndoHistory::new();
        for round in 0..8i64 {
            let mut proj = MultiSheetSlicedProjector::new(owner_opts.clone(), false, plan.clone());
            for _ in 0..3 {
                let ts = Instant::now();
                let cur = proj.current_sheet_id().unwrap();
                if cur == sid1 {
                    let _ = proj.step_current_sheet(&dash, &doc1_arc, None, &ec1, budget);
                } else {
                    let _ = proj.step_current_sheet(&dash, &doc2_arc, None, &ec2, budget);
                }
                interrupted_frame_ms.push(ts.elapsed().as_secs_f64() * 1000.0);
            }
            assert_eq!(Arc::strong_count(&doc1_arc), 1);
            assert_eq!(Arc::strong_count(&doc2_arc), 1);
            let te = Instant::now();
            hist.apply(
                Arc::make_mut(&mut doc1_arc),
                Operation::Data(DataOp::SetCellValue {
                    address: CellAddress::new(p0, ids1.pag_val),
                    value: Value::Number(Decimal::from_i64(500 + round)),
                }),
                "edit",
            )
            .unwrap();
            interrupted_frame_ms.push(te.elapsed().as_secs_f64() * 1000.0);
        }

        // Extração completa cooperativa das 2 abas na primeira pausa
        let mut proj = MultiSheetSlicedProjector::new(owner_opts, false, plan);
        let mut slice_ms = Vec::new();
        let t_total = Instant::now();
        let snap = loop {
            assert_eq!(Arc::strong_count(&doc1_arc), 1);
            assert_eq!(Arc::strong_count(&doc2_arc), 1);
            let cur = proj.current_sheet_id().unwrap();
            let ts = Instant::now();
            let res = if cur == sid1 {
                proj.step_current_sheet(&dash, &doc1_arc, None, &ec1, budget)
            } else {
                proj.step_current_sheet(&dash, &doc2_arc, None, &ec2, budget)
            };
            slice_ms.push(ts.elapsed().as_secs_f64() * 1000.0);
            if let ProjectionStepResult::Finished(s) = res {
                break *s;
            }
        };
        let extract_ms = t_total.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(snap.sheets.len(), 2);

        let t_gz = Instant::now();
        let compressor = SnapshotCompressor::spawn(Arc::new(|| {}));
        compressor.submit(1, snap, true);
        let gz_out = loop {
            let ready = compressor.drain_ready();
            if !ready.is_empty() {
                break ready.into_iter().last().unwrap();
            }
            thread::sleep(Duration::from_millis(1));
        };
        let gz_ms = t_gz.elapsed().as_secs_f64() * 1000.0;
        let (rss_end, hwm_end) = read_linux_rss_and_hwm_mib();

        let max_of = |v: &[f64]| v.iter().copied().fold(0.0_f64, f64::max);
        let avg_of = |v: &[f64]| v.iter().sum::<f64>() / (v.len().max(1) as f64);
        println!(
            "=== BENCH 2 ABAS: {label} ({total_records} recs) ===\n\
             Interrompido: frame_avg={:.2} ms | frame_MAX={:.2} ms\n\
             Pausa (extração 2 abas): fatias={} | slice_avg={:.2} ms | slice_MAX={:.2} ms | total={extract_ms:.1} ms | gzip_bg={gz_ms:.1} ms ({:.2} MiB)\n\
             Memória (strong_count sempre 1): VmRSS={rss_start:.1}->{rss_end:.1} MiB (+{:.1} MiB) | VmHWM={hwm_end:.1} MiB",
            avg_of(&interrupted_frame_ms),
            max_of(&interrupted_frame_ms),
            slice_ms.len(),
            avg_of(&slice_ms),
            max_of(&slice_ms),
            gz_out.compressed.gzip_bytes.len() as f64 / (1024.0 * 1024.0),
            rss_end - rss_start
        );
    }
}
