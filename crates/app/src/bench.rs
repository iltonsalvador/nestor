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
use nestor_core::{CellAddress, DataOp, Decimal, Operation, UndoHistory, Value};
use nestor_layout::LayoutEngine;
use nestor_view::{
    AggKind, BlockSort, ColumnFilter, FilterCondition, FilterOp, SortDirection, ViewCache,
    ViewState,
};
use std::time::Instant;

pub fn run_benchmarks() {
    println!("=== Benchmark nestor - Nested Data Editor (M0/M3) ===");

    // 1. Cenário 100.000 raízes em 3 níveis
    let t0 = Instant::now();
    let (mut doc, ids) = build_synthetic_benchmark(100_000, 42);
    let dt_gen = t0.elapsed();
    println!(
        "[100k raízes] Geração: {:?} | total_records={}",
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
        "[100k raízes] ViewCache::build={:?} | LayoutEngine::build={:?} | total_height={}px",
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
        "[100k raízes] 1.000 quadros de viewport (scroll X/Y): {:?} (média {:?}/quadro, {:.1} células/quadro)",
        dt_scroll,
        dt_scroll / 1_000,
        total_emitted as f64 / 1_000.0
    );

    // 100 edições pontuais com invalidação incremental
    let mut history = UndoHistory::new();
    let t4 = Instant::now();
    for i in 0..100 {
        let rid = doc.root_records[i * 900];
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
        cache.apply_invalidation(&doc, &view, &inv);
        layout.apply_invalidation(&doc, &view, &cache, &inv);
    }
    println!(
        "[100k raízes] 100 edições com invalidação incremental: {:?} (média {:?}/edição)",
        t4.elapsed(),
        t4.elapsed() / 100
    );

    // Filtros, ordenação e agregações ativos (M3)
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
        ids.item_type,
        BlockSort {
            field_id: ids.item_unit,
            direction: SortDirection::Desc,
        },
    );
    view.aggregations
        .insert(ids.item_qtde, vec![AggKind::Sum, AggKind::Avg]);
    view.aggregations.insert(ids.pag_val, vec![AggKind::Sum]);

    let t5 = Instant::now();
    cache.rebuild(&doc, &view);
    layout.rebuild(&doc, &view, &cache);
    println!(
        "[100k raízes + M3] Filtro + Ordem + Agregações: {:?} | raízes visíveis={}",
        t5.elapsed(),
        cache.visible_roots.len()
    );

    // 2. Cenário faixa gigante: 10 raízes × 10.000 filhos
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
