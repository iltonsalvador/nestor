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

//! Benchmark headless de M0/M3 (100.000 raízes e faixa gigante com 10.000 filhos).
//!
//! Executado via `--bench` sem inicializar janela gráfica, permitindo validar metas
//! de tempo de construção de `ViewCache`, `LayoutEngine` e `ViewportPlan` em CI/terminal
//! (`docs/04-grade-layout-e-desempenho.md`).

use nestor_core::synthetic::{build_giant_band_benchmark, build_synthetic_benchmark};
use nestor_core::{
    CellAddress, DataOp, Decimal, FieldDef, FieldId, Operation, ScalarKind, SchemaOp, UndoHistory,
    Value,
};
use nestor_formulas::{compile_user_formula, AllRecordsScope, DependencyGraph, FormulaLocale};
use nestor_layout::LayoutEngine;
use nestor_view::{
    AggKind, BlockSort, ColumnFilter, FilterCondition, FilterOp, SortDirection, ViewCache,
    ViewState,
};
use std::time::Instant;

pub fn run_benchmarks() {
    println!("=== Benchmark nestor - Nested Data Editor (M0/M3/P01) ===");

    for roots in [1_000usize, 10_000, 100_000] {
        run_scale_benchmark(roots);
    }

    // Cenário faixa gigante: 10 raízes × 10.000 filhos
    let t6 = Instant::now();
    let (giant_doc, _) = build_giant_band_benchmark(10, 10_000);
    let giant_view = ViewState::new();
    let giant_cache = ViewCache::build(&giant_doc, &giant_view);
    let giant_layout = LayoutEngine::build(&giant_doc, &giant_view, &giant_cache);
    let dt_giant_build = t6.elapsed();

    let t7 = Instant::now();
    let mut giant_cells = 0usize;
    for i in 0..500 {
        let sy = (i as f32) * 3_500.0;
        let plan = giant_layout.viewport(
            &giant_doc,
            &giant_view,
            &giant_cache,
            0.0,
            sy,
            1280.0,
            600.0,
        );
        giant_cells += plan.cells.len();
    }
    println!(
        "[Faixa gigante 10x10k] Build={:?} | 500 viewports intra-faixa={:?} (média {:?}/quadro, {:.1} células/quadro)",
        dt_giant_build,
        t7.elapsed(),
        t7.elapsed() / 500,
        giant_cells as f64 / 500.0
    );

    if let Some(rss_kb) = read_rss_kb() {
        println!("[Memória] RSS atual: {:.1} MiB", rss_kb as f64 / 1024.0);
    }
}

fn add_calc_field(
    doc: &mut nestor_core::Document,
    history: &mut UndoHistory,
    type_id: nestor_core::TypeId,
    name: &str,
    formula: &str,
) -> FieldId {
    let mut f = FieldDef::scalar(name, ScalarKind::Number);
    let fid = f.id;
    let dag = DependencyGraph::from_schema(&doc.schema);
    let comp = compile_user_formula(
        formula,
        type_id,
        Some(fid),
        &doc.schema,
        &dag,
        FormulaLocale::PtBr,
    )
    .expect("valid benchmark formula");
    f.formula = Some(comp.canonical);
    let idx = doc
        .schema
        .type_def(type_id)
        .map(|t| t.fields.len())
        .unwrap_or(0);
    history
        .apply(
            doc,
            Operation::Schema(SchemaOp::AddField {
                type_id,
                index: idx,
                field: f,
            }),
            "Bench calc field",
        )
        .expect("add calc field");
    fid
}

fn run_scale_benchmark(root_count: usize) {
    let tag = format!("[{root_count} raízes]");
    let t0 = Instant::now();
    let (mut doc, ids) = build_synthetic_benchmark(root_count, 42);
    let dt_gen = t0.elapsed();
    println!(
        "{tag} Geração: {:?} | total_records={}",
        dt_gen,
        doc.total_records()
    );

    let mut view = ViewState::new();
    let t1 = Instant::now();
    let mut cache = ViewCache::build(&doc, &view);
    let dt_view = t1.elapsed();

    let t2 = Instant::now();
    let mut layout = LayoutEngine::build(&doc, &view, &cache);
    let dt_layout = t2.elapsed();
    println!(
        "{tag} ViewCache::build={:?} | LayoutEngine::build={:?} | total_height={}px",
        dt_view,
        dt_layout,
        layout.total_height()
    );

    let t3 = Instant::now();
    let mut total_emitted = 0usize;
    let max_y = (layout.total_height() - 800).max(0) as f32;
    for i in 0..1_000 {
        let sy = ((i as f32) / 999.0) * max_y;
        let plan = layout.viewport(&doc, &view, &cache, 0.0, sy, 1280.0, 600.0);
        total_emitted += plan.cells.len();
    }
    let dt_scroll = t3.elapsed();
    println!(
        "{tag} 1.000 quadros viewport: {:?} (média {:?}/quadro, {:.1} células/quadro)",
        dt_scroll,
        dt_scroll / 1_000,
        total_emitted as f64 / 1_000.0
    );

    // Filtros, ordenação textual + numérica e agregações ativos (M3)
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
    view.sorts.insert(
        ids.item_type,
        BlockSort {
            field_id: ids.item_unit,
            direction: SortDirection::Desc,
        },
    );
    view.aggregations
        .insert(ids.item_qtde, vec![AggKind::Sum, AggKind::Avg]);
    view.aggregations.insert(ids.pag_val, vec![AggKind::Sum]);

    let t4 = Instant::now();
    cache.rebuild(&doc, &view);
    layout.rebuild(&doc, &view, &cache);
    println!(
        "{tag} Filtro + Sort textual/numérico + Agregações: {:?} | raízes visíveis={}",
        t4.elapsed(),
        cache.visible_roots.len()
    );

    // 100 edições DEPOIS de ativar filtro, ordenação e agregações (P01)
    let mut history = UndoHistory::new();
    let step = (root_count / 100).max(1);
    let t5 = Instant::now();
    for i in 0..100 {
        let rid = doc.root_records[(i * step) % doc.root_records.len()];
        let inv = history
            .apply(
                &mut doc,
                Operation::Data(DataOp::SetCellValue {
                    address: CellAddress::new(rid, ids.ped_num),
                    value: Value::Number(Decimal::from_i64(999_000 + i as i64)),
                }),
                "Edição bench",
            )
            .expect("edit ok");
        let report = cache.apply_invalidation(&doc, &view, &inv);
        layout.apply_invalidation(&doc, &view, &cache, &inv, &report);
    }
    println!(
        "{tag} 100 edições com filtro+sort+agregação ativos: {:?} (média {:?}/edição)",
        t5.elapsed(),
        t5.elapsed() / 100
    );

    let t6 = Instant::now();
    let (distinct_vals, _) = cache.distinct_values_for_column(&doc, &view, ids.ped_cliente);
    println!(
        "{tag} distinct_values_for_column(Cliente): {:?} (itens={})",
        t6.elapsed(),
        distinct_vals.len()
    );

    // Fórmulas: SOMA, BUSCAR(TUDO), NUM.REG, ACUMULADO
    let _f_item_tot = add_calc_field(
        &mut doc,
        &mut history,
        ids.item_type,
        "TotalItem",
        "=[Qtde] * [Unitário]",
    );
    let _f_ped_tot = add_calc_field(
        &mut doc,
        &mut history,
        ids.root_type,
        "TotalPed",
        "=SOMA(Itens[TotalItem])",
    );
    let f_rank = add_calc_field(&mut doc, &mut history, ids.root_type, "Rank", "=NUM.REG()");
    let f_acum = add_calc_field(
        &mut doc,
        &mut history,
        ids.root_type,
        "Acum",
        "=ACUMULADO([TotalPed])",
    );
    let f_busca = add_calc_field(
        &mut doc,
        &mut history,
        ids.root_type,
        "BuscaCliente",
        "=BUSCAR([Cliente]; TUDO(Pedido[Cliente]); TUDO(Pedido[TotalPed]))",
    );

    cache.rebuild(&doc, &view);
    let eval_limit = root_count.min(200);
    let scope = AllRecordsScope;
    let tf_busca = Instant::now();
    for &rid in doc.root_records.iter().take(eval_limit) {
        let _ = cache
            .eval_cache
            .eval_cell(&doc, &scope, CellAddress::new(rid, f_busca), false);
    }
    let dt_busca = tf_busca.elapsed();
    let tf_rank = Instant::now();
    for &rid in doc.root_records.iter().take(eval_limit) {
        let _ = cache
            .eval_cache
            .eval_cell(&doc, &scope, CellAddress::new(rid, f_rank), false);
    }
    let dt_rank = tf_rank.elapsed();
    let tf_acum = Instant::now();
    for &rid in doc.root_records.iter().take(eval_limit) {
        let _ = cache
            .eval_cache
            .eval_cell(&doc, &scope, CellAddress::new(rid, f_acum), false);
    }
    let dt_acum = tf_acum.elapsed();
    println!(
        "{tag} Fórmulas ({eval_limit} raízes): SOMA+BUSCAR(TUDO)={dt_busca:?} | NUM.REG={dt_rank:?} | ACUMULADO={dt_acum:?}"
    );
}

#[cfg(target_os = "linux")]
fn read_rss_kb() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("VmRSS:") {
            let num = rest.split_whitespace().next()?;
            return num.parse().ok();
        }
    }
    None
}

#[cfg(target_os = "windows")]
fn read_rss_kb() -> Option<u64> {
    use std::mem::MaybeUninit;
    use windows_sys::Win32::System::ProcessStatus::{
        K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    unsafe {
        let mut pmc: MaybeUninit<PROCESS_MEMORY_COUNTERS> = MaybeUninit::uninit();
        let handle = GetCurrentProcess();
        if K32GetProcessMemoryInfo(
            handle,
            pmc.as_mut_ptr(),
            std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
        ) != 0
        {
            let pmc = pmc.assume_init();
            return Some((pmc.WorkingSetSize / 1024) as u64);
        }
    }
    None
}

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
fn read_rss_kb() -> Option<u64> {
    None
}
