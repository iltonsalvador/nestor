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

//! Benchmark fiel e determinístico (`--bench`) em modo headless com fonte embutida.
//!
//! Mede geração, construção de `ViewCache` e `LayoutEngine`, scroll de viewport,
//! filtro+sort+agregação, 100 edições completas (operação + `ViewCache` + `LayoutEngine` +
//! viewport e avaliação das células visíveis), equivalência incremental vs. reconstrução
//! do zero, fórmulas em todas as raízes (cache frio, quente e pós-edição), seleção `Ctrl+A`,
//! barra de status com erros de fórmula, gravação/leitura `.eda`, importação `.xlsx` grande
//! e repouso ocioso (`docs/04-grade-layout-e-desempenho.md`).

use crate::fonts;
use crate::render_app_panels;
use crate::state::EditorApp;
use nestor_core::synthetic::{
    build_giant_band_benchmark, build_synthetic_benchmark, OrderSchemaIds,
};
use nestor_core::{
    CellAddress, DataOp, Decimal, Document, FieldDef, FieldId, Operation, RecordId, RecordSubtree,
    ScalarKind, SchemaOp, TypeId, UndoHistory, Value,
};
use nestor_formulas::{compile_user_formula, AllRecordsScope, DependencyGraph, FormulaLocale};
use nestor_i18n::Locale;
use nestor_import_export::{
    export_document_to_xlsx, import_excel_multi_new_document, inspect_excel_sources,
    load_multi_source_previews_and_index, suggest_multi_source_relations_with_index,
    ExcelExportOptions, MultiSourceRole, MultiSourceSpec, OrphanPolicy,
};
use nestor_layout::LayoutEngine;
use nestor_store::{diagnose_eda_file, SqliteStore, Store};
use nestor_view::{
    AggKind, BlockSort, ColumnFilter, FilterCondition, FilterOp, Selection, SortDirection,
    ViewCache, ViewState,
};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

const BENCH_REPS: usize = 5;
const BENCH_SEED: u64 = 42;
const IDLE_WINDOW_SECS: f64 = 5.0;

#[derive(Copy, Clone, Debug)]
struct BenchStats {
    median: Duration,
    p95: Duration,
    worst: Duration,
    stddev: Duration,
}

impl BenchStats {
    fn from_samples(samples: &[Duration]) -> Self {
        if samples.is_empty() {
            return Self {
                median: Duration::ZERO,
                p95: Duration::ZERO,
                worst: Duration::ZERO,
                stddev: Duration::ZERO,
            };
        }
        let mut sorted = samples.to_vec();
        sorted.sort();
        let n = sorted.len();
        let median = sorted[n / 2];
        let p95_idx = ((0.95 * ((n - 1) as f64)).ceil() as usize).min(n - 1);
        let p95 = sorted[p95_idx];
        let worst = sorted[n - 1];
        let mean_ns = sorted.iter().map(|d| d.as_nanos() as f64).sum::<f64>() / (n as f64);
        let var_ns = sorted
            .iter()
            .map(|d| {
                let diff = (d.as_nanos() as f64) - mean_ns;
                diff * diff
            })
            .sum::<f64>()
            / (n as f64);
        let std_ns = var_ns.sqrt().round().max(0.0) as u64;
        Self {
            median,
            p95,
            worst,
            stddev: Duration::from_nanos(std_ns),
        }
    }

    fn fmt(&self) -> String {
        format!(
            "mediana={:?} | pior={:?} | desvio=±{:?}",
            self.median, self.worst, self.stddev
        )
    }

    fn fmt_percentiles(&self) -> String {
        format!(
            "p50={:?} | p95={:?} | pior={:?}",
            self.median, self.p95, self.worst
        )
    }
}

struct TempBenchDir {
    path: PathBuf,
}

impl TempBenchDir {
    fn create(prefix: &str) -> std::io::Result<Self> {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("nestor_{prefix}_{}_{seq}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        Ok(Self { path: dir })
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempBenchDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

#[derive(Copy, Clone, Debug)]
struct CalcFieldIds {
    item_tot: FieldId,
    ped_tot: FieldId,
    rank: FieldId,
    acum: FieldId,
    busca: FieldId,
}

#[derive(Copy, Clone, Debug, Default)]
struct EditStepBreakdown {
    total: Duration,
    op: Duration,
    view_cache: Duration,
    layout: Duration,
    viewport: Duration,
}

pub fn run_benchmarks() {
    println!("=== Benchmark nestor - Nested Data Editor (Pós-Onda 5 / Tarefa A) ===");
    println!(
        "Configuração: repetições={BENCH_REPS} | seed={BENCH_SEED} | fonte=embutida (Liberation Sans/Mono)"
    );

    for roots in [1_000usize, 10_000, 100_000] {
        run_scale_benchmark(roots);
    }

    // Cenário faixa gigante: 10 raízes × 10.000 filhos
    {
        let mut build_samples = Vec::with_capacity(BENCH_REPS);
        let mut vp_samples = Vec::with_capacity(BENCH_REPS);
        let mut giant_cells_avg = 0.0;
        for _ in 0..BENCH_REPS {
            let t6 = Instant::now();
            let (giant_doc, _) = build_giant_band_benchmark(10, 10_000);
            let giant_view = ViewState::new();
            let giant_cache = ViewCache::build(&giant_doc, &giant_view);
            let giant_layout = LayoutEngine::build(&giant_doc, &giant_view, &giant_cache);
            build_samples.push(t6.elapsed());

            let t7 = Instant::now();
            let mut giant_cells = 0usize;
            for i in 0..500 {
                let sy = (i as f64) * 3_500.0;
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
            vp_samples.push(t7.elapsed());
            giant_cells_avg = giant_cells as f64 / 500.0;
        }
        let bs = BenchStats::from_samples(&build_samples);
        let vs = BenchStats::from_samples(&vp_samples);
        println!(
            "[Faixa gigante 10x10k] Build: {} | 500 viewports intra-faixa: {} (média {:?}/quadro, {:.1} células/quadro)",
            bs.fmt(),
            vs.fmt(),
            vs.median / 500,
            giant_cells_avg
        );
    }

    benchmark_real_world_100k_memory();
    run_multitab_benchmarks(500);

    println!("[Memória final] {}", fmt_rss_hwm());
}

fn run_multitab_benchmarks(roots_per_sheet: usize) {
    let (base_doc, _) = build_synthetic_benchmark(roots_per_sheet, BENCH_SEED);
    let mut wb = nestor_core::Workbook::from_single_document(base_doc, "Aba 1");
    let mut views = std::collections::HashMap::new();
    views.insert(wb.active_sheet_id, ViewState::new());
    let base_entry = wb.sheets[0].clone();
    for i in 1..10usize {
        let new_sid = nestor_core::SheetId::new();
        let mut seed = [0u8; 16];
        seed[0] = i as u8;
        seed[15] = 0xA5;
        let (cloned, _) = nestor_core::clone_sheet_deterministic(
            &base_entry,
            new_sid,
            format!("Aba {}", i + 1),
            true,
            seed,
        );
        views.insert(new_sid, ViewState::new());
        wb.sheets.push(cloned);
    }
    wb.active_sheet_id = wb.sheets[0].meta.id;

    let tmp = TempBenchDir::create("multitab_v7").expect("temp bench dir");
    let path = tmp.path().join("multitab_10.eda");
    let store = SqliteStore::new();

    let t_save = Instant::now();
    store.save(&path, &wb, &views).expect("save multitab");
    let save_ms = t_save.elapsed();

    let t_load = Instant::now();
    let (loaded_wb, loaded_views) = store.load(&path).expect("load multitab");
    let load_ms = t_load.elapsed();

    let mut app = EditorApp::new_headless_bench(Locale::PtBr);
    let t_install = Instant::now();
    app.install_workbook(loaded_wb, loaded_views);
    let install_ms = t_install.elapsed();

    let s1 = app.sheets[0].meta.id;
    let s2 = app.sheets[1].meta.id;
    let t_cold = Instant::now();
    assert!(app.switch_to_sheet(s2));
    let cold_ms = t_cold.elapsed();

    let t_warm = Instant::now();
    assert!(app.switch_to_sheet(s1));
    assert!(app.switch_to_sheet(s2));
    let warm_ms = t_warm.elapsed() / 2;

    let ctx = fonts::new_embedded_only_egui_context(&app.fonts);
    let _ = run_headless_frame(&ctx, &mut app, 0.0);
    app.view.selection = None;
    app.update_quick_summary();
    let idle_frames = measure_idle_frames_5s(&mut app, &ctx);

    println!(
        "[Multi-abas 10x{roots_per_sheet} raízes] Save: {save_ms:?} | Load: {load_ms:?} | Install: {install_ms:?} | Troca fria: {cold_ms:?} | Troca quente: {warm_ms:?} | Ocioso 5s: {idle_frames} quadros"
    );
}

fn add_calc_field(
    doc: &mut Document,
    history: &mut UndoHistory,
    type_id: TypeId,
    name: &str,
    formula: &str,
    fixed_id: u128,
) -> Result<FieldId, String> {
    let mut f = FieldDef::scalar(name, ScalarKind::Number);
    f.id = FieldId::from_u128(fixed_id);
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
    .map_err(|e| format!("erro ao compilar '{formula}': {e:?}"))?;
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
        .map_err(|e| format!("erro ao adicionar campo '{name}': {e}"))?;
    Ok(fid)
}

fn install_standard_calc_fields(
    doc: &mut Document,
    history: &mut UndoHistory,
    ids: &OrderSchemaIds,
) -> Result<CalcFieldIds, String> {
    let item_tot = add_calc_field(
        doc,
        history,
        ids.item_type,
        "TotalItem",
        "=[Qtde] * [Unitário]",
        901,
    )?;
    let ped_tot = add_calc_field(
        doc,
        history,
        ids.root_type,
        "TotalPed",
        "=SOMA(Itens[TotalItem])",
        902,
    )?;
    let rank = add_calc_field(doc, history, ids.root_type, "Rank", "=NUM.REG()", 903)?;
    let acum = add_calc_field(
        doc,
        history,
        ids.root_type,
        "Acum",
        "=ACUMULADO([TotalPed])",
        904,
    )?;
    let busca = add_calc_field(
        doc,
        history,
        ids.root_type,
        "BuscaCliente",
        "=BUSCAR([Cliente]; TUDO(Pedido[Cliente]); TUDO(Pedido[TotalPed]))",
        905,
    )?;
    Ok(CalcFieldIds {
        item_tot,
        ped_tot,
        rank,
        acum,
        busca,
    })
}

fn setup_filtered_sorted_aggregated_view(ids: &OrderSchemaIds) -> ViewState {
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
    view
}

fn run_100_edits_faithful(
    doc: &mut Document,
    ids: &OrderSchemaIds,
    view: &ViewState,
    cache: &mut ViewCache,
    layout: &mut LayoutEngine,
    history: &mut UndoHistory,
) -> Result<EditStepBreakdown, String> {
    let root_count = doc.root_records.len();
    let step = (root_count / 100).max(1);
    let clients = [
        "Alfa Ltda",
        "Beta Comércio",
        "Gama Serviços",
        "Delta Indústria",
        "Ômega Logística",
    ];
    let mut bd = EditStepBreakdown::default();

    let field_meta = crate::state::FieldRenderMeta::map_from_schema(&doc.schema);
    let mut formatted_cache = crate::state::FormattedCellCache::default();
    let num_locale = nestor_format::NumberLocale::PT_BR;
    let no_cell_overrides = doc.cell_overrides.is_empty();

    for i in 0..100usize {
        let rid = doc.root_records[(i * step) % root_count];
        let op = match i % 5 {
            0 => Operation::Data(DataOp::SetCellValue {
                address: CellAddress::new(rid, ids.ped_cliente),
                value: Value::Text(clients[(i / 5) % clients.len()].to_string()),
            }),
            1 => {
                let item_id = doc
                    .record(rid)
                    .and_then(|r| r.children(ids.ped_itens).first().copied())
                    .ok_or_else(|| format!("raiz {rid:?} sem itens"))?;
                let new_qtde = if (i / 5) % 2 == 0 { 1 } else { 8 };
                Operation::Data(DataOp::SetCellValue {
                    address: CellAddress::new(item_id, ids.item_qtde),
                    value: Value::Number(Decimal::from_i64(new_qtde)),
                })
            }
            2 => {
                let item_id = doc
                    .record(rid)
                    .and_then(|r| r.children(ids.ped_itens).first().copied())
                    .ok_or_else(|| format!("raiz {rid:?} sem itens"))?;
                Operation::Data(DataOp::SetCellValue {
                    address: CellAddress::new(item_id, ids.item_unit),
                    value: Value::Number(Decimal::from_i64(100 + (i as i64) * 3)),
                })
            }
            3 => {
                let pag_id = doc
                    .record(rid)
                    .and_then(|r| r.children(ids.ped_pags).first().copied())
                    .ok_or_else(|| format!("raiz {rid:?} sem pagamentos"))?;
                Operation::Data(DataOp::SetCellValue {
                    address: CellAddress::new(pag_id, ids.pag_val),
                    value: Value::Number(Decimal::from_i64(300 + (i as i64) * 7)),
                })
            }
            _ => Operation::Data(DataOp::SetCellValue {
                address: CellAddress::new(rid, ids.ped_num),
                value: Value::Number(Decimal::from_i64(999_000 + i as i64)),
            }),
        };

        let t_op = Instant::now();
        let inv = history
            .apply(doc, op, "Edição bench")
            .map_err(|e| format!("edit {i} falhou: {e}"))?;
        let d_op = t_op.elapsed();

        let t_vc = Instant::now();
        let report = cache.apply_invalidation(doc, view, &inv);
        formatted_cache.invalidate_on_change(&inv);
        let d_vc = t_vc.elapsed();

        let t_ly = Instant::now();
        layout.apply_invalidation(doc, view, cache, &inv, &report);
        let d_ly = t_ly.elapsed();

        let t_vp = Instant::now();
        let scroll_y = layout.root_y_top(rid).unwrap_or(0) as f64;
        let plan = layout.viewport(doc, view, cache, 0.0, scroll_y, 1280.0, 600.0);
        for c in &plan.cells {
            if let Some(m) = field_meta.get(&c.address.field_id) {
                let resolved = m.resolve_cell_format(&doc.cell_formats, &c.address, c.scalar_kind);
                let has_ov = !no_cell_overrides && doc.cell_overrides.contains_key(&c.address);
                let entry = formatted_cache.get_or_format(
                    doc,
                    cache,
                    c.address,
                    &resolved,
                    m.is_calc,
                    has_ov,
                    Locale::PtBr,
                    num_locale,
                    false,
                );
                let _ = std::hint::black_box(&entry.styled.text);
            } else {
                let _ = std::hint::black_box(cache.eval_cell_locale(doc, c.address, false));
            }
        }
        let d_vp = t_vp.elapsed();

        bd.op += d_op;
        bd.view_cache += d_vc;
        bd.layout += d_ly;
        bd.viewport += d_vp;
        bd.total += d_op + d_vc + d_ly + d_vp;
    }

    Ok(bd)
}

fn verify_incremental_equivalence(
    doc: &Document,
    ids: &OrderSchemaIds,
    view: &ViewState,
    cache: &ViewCache,
    layout: &LayoutEngine,
    calc_ids: &CalcFieldIds,
) -> Result<(), String> {
    let fresh_cache = ViewCache::build(doc, view);
    let fresh_layout = LayoutEngine::build(doc, view, &fresh_cache);

    if cache.visible_roots != fresh_cache.visible_roots {
        return Err(format!(
            "visible_roots divergiu (inc={}, fresh={})",
            cache.visible_roots.len(),
            fresh_cache.visible_roots.len()
        ));
    }
    for &rid in &doc.root_records {
        for cfid in [ids.ped_itens, ids.ped_pags] {
            if cache.children_for(doc, rid, cfid) != fresh_cache.children_for(doc, rid, cfid) {
                return Err(format!(
                    "children_for divergiu para raiz {rid:?}, campo {cfid:?}"
                ));
            }
        }
    }
    if cache.hidden_counts != fresh_cache.hidden_counts {
        return Err(format!(
            "hidden_counts divergiu: {:?} vs {:?}",
            cache.hidden_counts, fresh_cache.hidden_counts
        ));
    }
    if cache.grand_totals != fresh_cache.grand_totals {
        return Err("grand_totals divergiu".to_string());
    }
    if cache.subtotals != fresh_cache.subtotals {
        return Err("subtotals divergiu".to_string());
    }
    if layout.total_height() != fresh_layout.total_height() {
        return Err(format!(
            "total_height divergiu: {} vs {}",
            layout.total_height(),
            fresh_layout.total_height()
        ));
    }
    if layout.metrics.root_heights != fresh_layout.metrics.root_heights {
        return Err("layout.metrics.root_heights divergiu".to_string());
    }

    let root_fids = [
        calc_ids.ped_tot,
        calc_ids.rank,
        calc_ids.acum,
        calc_ids.busca,
    ];
    for &rid in &doc.root_records {
        for &fid in &root_fids {
            let addr = CellAddress::new(rid, fid);
            let inc_v = cache.eval_cell(doc, addr);
            let fresh_v = fresh_cache.eval_cell(doc, addr);
            if inc_v != fresh_v {
                return Err(format!(
                    "valor calculado raiz divergiu em ({rid:?}, {fid:?}): {inc_v:?} vs {fresh_v:?}"
                ));
            }
        }
        if let Some(rec) = doc.record(rid) {
            for &iid in rec.children(ids.ped_itens) {
                let addr = CellAddress::new(iid, calc_ids.item_tot);
                let inc_v = cache.eval_cell(doc, addr);
                let fresh_v = fresh_cache.eval_cell(doc, addr);
                if inc_v != fresh_v {
                    return Err(format!(
                        "valor calculado item divergiu em ({iid:?}): {inc_v:?} vs {fresh_v:?}"
                    ));
                }
            }
        }
    }
    Ok(())
}

fn run_scale_benchmark(root_count: usize) {
    let tag = format!("[{root_count} raízes]");
    let track_rss = root_count >= 100_000;
    let rss_before_gen = fmt_rss_hwm();

    // 1. Geração sintética (5 repetições, semente fixa)
    let mut gen_samples = Vec::with_capacity(BENCH_REPS);
    let mut base_doc_opt: Option<(Document, OrderSchemaIds)> = None;
    for _ in 0..BENCH_REPS {
        let t0 = Instant::now();
        let pair = build_synthetic_benchmark(root_count, BENCH_SEED);
        gen_samples.push(t0.elapsed());
        if base_doc_opt.is_none() {
            base_doc_opt = Some(pair);
        } else {
            drop(pair);
        }
    }
    let Some((base_doc, ids)) = base_doc_opt else {
        return;
    };
    let gen_stats = BenchStats::from_samples(&gen_samples);
    println!(
        "{tag} Geração: {} | total_records={}",
        gen_stats.fmt(),
        base_doc.total_records()
    );
    if track_rss {
        println!(
            "{tag} RSS gerar: antes=({rss_before_gen}) -> após=({})",
            fmt_rss_hwm()
        );
    }

    // 2 & 3. ViewCache::build & LayoutEngine::build (visão limpa) + 1.000 quadros viewport
    let clean_view = ViewState::new();
    {
        let mut vc_samples = Vec::with_capacity(BENCH_REPS);
        let mut ly_samples = Vec::with_capacity(BENCH_REPS);
        let mut clean_cache_opt = None;
        let mut clean_layout_opt = None;
        for _ in 0..BENCH_REPS {
            let t1 = Instant::now();
            let c = ViewCache::build(&base_doc, &clean_view);
            vc_samples.push(t1.elapsed());

            let t2 = Instant::now();
            let l = LayoutEngine::build(&base_doc, &clean_view, &c);
            ly_samples.push(t2.elapsed());

            if clean_cache_opt.is_none() {
                clean_cache_opt = Some(c);
                clean_layout_opt = Some(l);
            }
        }
        let (Some(clean_cache), Some(clean_layout)) = (clean_cache_opt, clean_layout_opt) else {
            return;
        };
        let vc_stats = BenchStats::from_samples(&vc_samples);
        let ly_stats = BenchStats::from_samples(&ly_samples);
        println!(
            "{tag} ViewCache::build: {} | LayoutEngine::build: {} | total_height={}px",
            vc_stats.fmt(),
            ly_stats.fmt(),
            clean_layout.total_height()
        );

        let mut vp_samples = Vec::with_capacity(BENCH_REPS);
        let mut avg_cells = 0.0;
        let max_y = (clean_layout.total_height() - 800).max(0) as f64;
        for _ in 0..BENCH_REPS {
            let t3 = Instant::now();
            let mut total_emitted = 0usize;
            for i in 0..1_000 {
                let sy = ((i as f64) / 999.0) * max_y;
                let plan = clean_layout.viewport(
                    &base_doc,
                    &clean_view,
                    &clean_cache,
                    0.0,
                    sy,
                    1280.0,
                    600.0,
                );
                total_emitted += plan.cells.len();
            }
            vp_samples.push(t3.elapsed());
            avg_cells = total_emitted as f64 / 1_000.0;
        }
        let vp_stats = BenchStats::from_samples(&vp_samples);
        println!(
            "{tag} 1.000 quadros viewport: {} (média {:?}/quadro, {:.1} células/quadro)",
            vp_stats.fmt(),
            vp_stats.median / 1_000,
            avg_cells
        );
    }

    // 4. Filtro + Sort textual/numérico + Agregações
    let active_view = setup_filtered_sorted_aggregated_view(&ids);
    {
        let mut fsa_total_samples = Vec::with_capacity(BENCH_REPS);
        let mut fsa_vc_samples = Vec::with_capacity(BENCH_REPS);
        let mut fsa_ly_samples = Vec::with_capacity(BENCH_REPS);
        let mut visible_roots_cnt = 0usize;
        for _ in 0..BENCH_REPS {
            let mut c = ViewCache::default();
            let mut l = LayoutEngine::default();
            let t_vc = Instant::now();
            c.rebuild(&base_doc, &active_view);
            let d_vc = t_vc.elapsed();
            let t_ly = Instant::now();
            l.rebuild(&base_doc, &active_view, &c);
            let d_ly = t_ly.elapsed();
            fsa_vc_samples.push(d_vc);
            fsa_ly_samples.push(d_ly);
            fsa_total_samples.push(d_vc + d_ly);
            visible_roots_cnt = c.visible_roots.len();
        }
        let fsa_total = BenchStats::from_samples(&fsa_total_samples);
        let fsa_vc = BenchStats::from_samples(&fsa_vc_samples);
        let fsa_ly = BenchStats::from_samples(&fsa_ly_samples);
        println!(
            "{tag} Filtro + Sort + Agregações: {} (ViewCache={:?}, Layout={:?}) | raízes visíveis={}",
            fsa_total.fmt(),
            fsa_vc.median,
            fsa_ly.median,
            visible_roots_cnt
        );
    }

    // Prepara documento com colunas calculadas padrão (em escopo dedicado para liberar após o uso)
    {
        let mut calc_base_doc = base_doc.clone();
        let mut calc_base_history = UndoHistory::new();
        let calc_ids =
            match install_standard_calc_fields(&mut calc_base_doc, &mut calc_base_history, &ids) {
                Ok(c) => c,
                Err(e) => {
                    eprintln!("{tag} erro ao preparar fórmulas: {e}");
                    return;
                }
            };
        drop(calc_base_history);

        // 5. 100 edições fiéis com filtro+sort+agregação ativos + verificação de equivalência
        {
            let base_edit_cache = ViewCache::build(&calc_base_doc, &active_view);
            let base_edit_layout =
                LayoutEngine::build(&calc_base_doc, &active_view, &base_edit_cache);
            let mut edit_total_samples = Vec::with_capacity(BENCH_REPS);
            let mut edit_per_samples = Vec::with_capacity(BENCH_REPS);
            let mut edit_op_samples = Vec::with_capacity(BENCH_REPS);
            let mut edit_vc_samples = Vec::with_capacity(BENCH_REPS);
            let mut edit_ly_samples = Vec::with_capacity(BENCH_REPS);
            let mut edit_vp_samples = Vec::with_capacity(BENCH_REPS);
            let mut eq_result: Result<(), String> = Ok(());

            for rep in 0..BENCH_REPS {
                let mut doc_run = calc_base_doc.clone();
                let mut cache_run = base_edit_cache.clone();
                let mut layout_run = base_edit_layout.clone();
                let mut hist_run = UndoHistory::new();

                match run_100_edits_faithful(
                    &mut doc_run,
                    &ids,
                    &active_view,
                    &mut cache_run,
                    &mut layout_run,
                    &mut hist_run,
                ) {
                    Ok(bd) => {
                        edit_total_samples.push(bd.total);
                        edit_per_samples.push(bd.total / 100);
                        edit_op_samples.push(bd.op);
                        edit_vc_samples.push(bd.view_cache);
                        edit_ly_samples.push(bd.layout);
                        edit_vp_samples.push(bd.viewport);
                        if rep == 0 {
                            eq_result = verify_incremental_equivalence(
                                &doc_run,
                                &ids,
                                &active_view,
                                &cache_run,
                                &layout_run,
                                &calc_ids,
                            );
                        }
                    }
                    Err(e) => {
                        eprintln!("{tag} erro nas 100 edições: {e}");
                        return;
                    }
                }
            }
            let ed_tot = BenchStats::from_samples(&edit_total_samples);
            let ed_per = BenchStats::from_samples(&edit_per_samples);
            let ed_op = BenchStats::from_samples(&edit_op_samples);
            let ed_vc = BenchStats::from_samples(&edit_vc_samples);
            let ed_ly = BenchStats::from_samples(&edit_ly_samples);
            let ed_vp = BenchStats::from_samples(&edit_vp_samples);
            println!(
                "{tag} 100 edições fiéis (filtro+sort+agregação): total {} | por edição {}",
                ed_tot.fmt(),
                ed_per.fmt()
            );
            println!(
                "{tag}   etapas 100 edições (mediana): op={:?} ({:?}/ed) | view_cache={:?} ({:?}/ed) | layout={:?} ({:?}/ed) | viewport+eval={:?} ({:?}/ed)",
                ed_op.median,
                ed_op.median / 100,
                ed_vc.median,
                ed_vc.median / 100,
                ed_ly.median,
                ed_ly.median / 100,
                ed_vp.median,
                ed_vp.median / 100,
            );
            match eq_result {
                Ok(()) => println!("{tag} [Equivalência 100 edições: OK]"),
                Err(msg) => {
                    eprintln!("{tag} [Equivalência 100 edições: FALHA] {msg}");
                    std::process::exit(1);
                }
            }
        }

        // 5b. p50 / p95 / pior por tipo de edição (6 tipos) + equivalência
        benchmark_edit_types_p95(&tag, &calc_base_doc, &ids, &active_view, &calc_ids);

        // 5c. Ordenação por ACUMULADO + edição + equivalência
        benchmark_sort_by_acumulado_edit(&tag, &calc_base_doc, &ids, &calc_ids);

        // 7. Fórmulas em TODAS as raízes E ~200 visíveis: frio / quente / pós-edição
        benchmark_formulas_all_roots(&tag, &calc_base_doc, &ids, &calc_ids);
    }

    // 6. distinct_values_for_column(Cliente)
    {
        let active_cache_for_distinct = ViewCache::build(&base_doc, &active_view);
        let mut dist_samples = Vec::with_capacity(BENCH_REPS);
        let mut dist_len = 0usize;
        for _ in 0..BENCH_REPS {
            let t6 = Instant::now();
            let (vals, _) = active_cache_for_distinct.distinct_values_for_column(
                &base_doc,
                &active_view,
                ids.ped_cliente,
            );
            dist_samples.push(t6.elapsed());
            dist_len = vals.len();
        }
        let dist_stats = BenchStats::from_samples(&dist_samples);
        println!(
            "{tag} distinct_values_for_column(Cliente): {} (itens={})",
            dist_stats.fmt(),
            dist_len
        );
    }

    // 7b. Rebuild assíncrono em segundo plano: resposta da UI vs visão aplicada (10k e 100k)
    if root_count >= 10_000 {
        benchmark_async_rebuild_responsiveness(&tag, &base_doc, &active_view);
    }

    // 8. Novos cenários headless + .eda (com diagnóstico em 100k) + .xlsx + ocioso 5s
    benchmark_new_scenarios(&tag, &base_doc, &ids, track_rss);
    drop(base_doc);
    if track_rss {
        println!(
            "{tag} RSS após drop completo do cenário: ({})",
            fmt_rss_hwm()
        );
    }
}

fn eval_roots_slice_timed(
    cache: &ViewCache,
    doc: &Document,
    field_id: FieldId,
    roots: &[RecordId],
) -> (Duration, Duration) {
    let scope = AllRecordsScope;
    let mut iter = roots.iter();
    let Some(&first_rid) = iter.next() else {
        return (Duration::ZERO, Duration::ZERO);
    };
    let t0 = Instant::now();
    let _ = std::hint::black_box(cache.eval_cache.eval_cell(
        doc,
        &scope,
        CellAddress::new(first_rid, field_id),
        false,
    ));
    let first_dt = t0.elapsed();
    for &rid in iter {
        let _ = std::hint::black_box(cache.eval_cache.eval_cell(
            doc,
            &scope,
            CellAddress::new(rid, field_id),
            false,
        ));
    }
    (first_dt, t0.elapsed())
}

fn eval_all_roots_timed(
    cache: &ViewCache,
    doc: &Document,
    field_id: FieldId,
) -> (Duration, Duration) {
    eval_roots_slice_timed(cache, doc, field_id, &doc.root_records)
}

fn benchmark_formulas_all_roots(
    tag: &str,
    calc_base_doc: &Document,
    ids: &OrderSchemaIds,
    calc_ids: &CalcFieldIds,
) {
    let root_count = calc_base_doc.root_records.len();
    let clean_view = ViewState::new();
    let vis_slice_len = root_count.min(200);

    // A) SOMA+BUSCAR(TUDO) (escopo separado para liberar antes do próximo cenário)
    {
        let mut busca_cold = Vec::with_capacity(BENCH_REPS);
        let mut busca_cold_first = Vec::with_capacity(BENCH_REPS);
        let mut busca_hot = Vec::with_capacity(BENCH_REPS);
        let mut busca_post = Vec::with_capacity(BENCH_REPS);
        let mut busca_post_first = Vec::with_capacity(BENCH_REPS);
        let mut busca_vis_cold = Vec::with_capacity(BENCH_REPS);
        let mut busca_vis_hot = Vec::with_capacity(BENCH_REPS);
        let mut busca_vis_post = Vec::with_capacity(BENCH_REPS);
        let mut busca_vis_post_first = Vec::with_capacity(BENCH_REPS);

        let mut doc_b = calc_base_doc.clone();
        let mut hist_b = UndoHistory::new();
        let r0 = doc_b.root_records[0];
        let cache_b = ViewCache::build(&doc_b, &clean_view);

        for _ in 0..BENCH_REPS {
            cache_b.eval_cache.rebuild_schema(&doc_b);
            let (f_dt, a_dt) = eval_all_roots_timed(&cache_b, &doc_b, calc_ids.busca);
            busca_cold_first.push(f_dt);
            busca_cold.push(a_dt);

            let (_, h_dt) = eval_all_roots_timed(&cache_b, &doc_b, calc_ids.busca);
            busca_hot.push(h_dt);

            if let Ok(inv) = hist_b.apply(
                &mut doc_b,
                Operation::Data(DataOp::SetCellValue {
                    address: CellAddress::new(r0, ids.ped_cliente),
                    value: Value::Text("Beta Comércio".into()),
                }),
                "Bench invalidar busca",
            ) {
                let _ = cache_b.eval_cache.invalidate_on_change(&doc_b, &inv);
                let (pf_dt, pa_dt) = eval_all_roots_timed(&cache_b, &doc_b, calc_ids.busca);
                busca_post_first.push(pf_dt);
                busca_post.push(pa_dt);
                let _ = hist_b.undo(&mut doc_b);
            }

            // ~200 células visíveis
            cache_b.eval_cache.rebuild_schema(&doc_b);
            let vis_roots = &doc_b.root_records[..vis_slice_len];
            let (_, vc_dt) = eval_roots_slice_timed(&cache_b, &doc_b, calc_ids.busca, vis_roots);
            busca_vis_cold.push(vc_dt);
            let (_, vh_dt) = eval_roots_slice_timed(&cache_b, &doc_b, calc_ids.busca, vis_roots);
            busca_vis_hot.push(vh_dt);
            if let Ok(inv) = hist_b.apply(
                &mut doc_b,
                Operation::Data(DataOp::SetCellValue {
                    address: CellAddress::new(r0, ids.ped_cliente),
                    value: Value::Text("Gama Serviços".into()),
                }),
                "Bench vis busca",
            ) {
                let _ = cache_b.eval_cache.invalidate_on_change(&doc_b, &inv);
                let vis_roots = &doc_b.root_records[..vis_slice_len];
                let (vpf_dt, vp_dt) =
                    eval_roots_slice_timed(&cache_b, &doc_b, calc_ids.busca, vis_roots);
                busca_vis_post_first.push(vpf_dt);
                busca_vis_post.push(vp_dt);
                let _ = hist_b.undo(&mut doc_b);
            }
        }

        println!(
            "{tag} Fórmulas ({root_count} raízes) SOMA+BUSCAR(TUDO): frio {} (1ª {:?}) | quente {} | pós-edição {} (1ª {:?})",
            BenchStats::from_samples(&busca_cold).fmt(),
            BenchStats::from_samples(&busca_cold_first).median,
            BenchStats::from_samples(&busca_hot).fmt(),
            BenchStats::from_samples(&busca_post).fmt(),
            BenchStats::from_samples(&busca_post_first).median,
        );
        println!(
            "{tag} Fórmulas (~{vis_slice_len} visíveis) SOMA+BUSCAR(TUDO): frio {:?} | quente {:?} | pós-edição {:?} (1ª {:?})",
            BenchStats::from_samples(&busca_vis_cold).median,
            BenchStats::from_samples(&busca_vis_hot).median,
            BenchStats::from_samples(&busca_vis_post).median,
            BenchStats::from_samples(&busca_vis_post_first).median,
        );
    }

    // B) NUM.REG
    {
        let mut rank_cold = Vec::with_capacity(BENCH_REPS);
        let mut rank_cold_first = Vec::with_capacity(BENCH_REPS);
        let mut rank_hot = Vec::with_capacity(BENCH_REPS);
        let mut rank_post = Vec::with_capacity(BENCH_REPS);
        let mut rank_post_first = Vec::with_capacity(BENCH_REPS);
        let mut rank_vis_cold = Vec::with_capacity(BENCH_REPS);
        let mut rank_vis_hot = Vec::with_capacity(BENCH_REPS);
        let mut rank_vis_post = Vec::with_capacity(BENCH_REPS);
        let mut rank_vis_post_first = Vec::with_capacity(BENCH_REPS);

        let mut doc_r = calc_base_doc.clone();
        let mut hist_r = UndoHistory::new();
        let cache_r = ViewCache::build(&doc_r, &clean_view);
        let r_mid = doc_r.root_records[root_count / 2];
        let r_vis = doc_r.root_records[vis_slice_len / 2];

        for _ in 0..BENCH_REPS {
            cache_r.eval_cache.rebuild_schema(&doc_r);
            let (f_dt, a_dt) = eval_all_roots_timed(&cache_r, &doc_r, calc_ids.rank);
            rank_cold_first.push(f_dt);
            rank_cold.push(a_dt);

            let (_, h_dt) = eval_all_roots_timed(&cache_r, &doc_r, calc_ids.rank);
            rank_hot.push(h_dt);

            if let Ok(inv) = hist_r.apply(
                &mut doc_r,
                Operation::Data(DataOp::MoveRecord {
                    record_id: r_mid,
                    new_parent: None,
                    new_index: 0,
                }),
                "Bench invalidar NUM.REG",
            ) {
                let _ = cache_r.eval_cache.invalidate_on_change(&doc_r, &inv);
                let (pf_dt, pa_dt) = eval_all_roots_timed(&cache_r, &doc_r, calc_ids.rank);
                rank_post_first.push(pf_dt);
                rank_post.push(pa_dt);
                let _ = hist_r.undo(&mut doc_r);
            }

            cache_r.eval_cache.rebuild_schema(&doc_r);
            let vis_roots = &doc_r.root_records[..vis_slice_len];
            let (_, vc_dt) = eval_roots_slice_timed(&cache_r, &doc_r, calc_ids.rank, vis_roots);
            rank_vis_cold.push(vc_dt);
            let (_, vh_dt) = eval_roots_slice_timed(&cache_r, &doc_r, calc_ids.rank, vis_roots);
            rank_vis_hot.push(vh_dt);
            if let Ok(inv) = hist_r.apply(
                &mut doc_r,
                Operation::Data(DataOp::MoveRecord {
                    record_id: r_vis,
                    new_parent: None,
                    new_index: 0,
                }),
                "Bench vis NUM.REG",
            ) {
                let _ = cache_r.eval_cache.invalidate_on_change(&doc_r, &inv);
                let vis_roots = &doc_r.root_records[..vis_slice_len];
                let (vpf_dt, vp_dt) =
                    eval_roots_slice_timed(&cache_r, &doc_r, calc_ids.rank, vis_roots);
                rank_vis_post_first.push(vpf_dt);
                rank_vis_post.push(vp_dt);
                let _ = hist_r.undo(&mut doc_r);
            }
        }

        println!(
            "{tag} Fórmulas ({root_count} raízes) NUM.REG:           frio {} (1ª {:?}) | quente {} | pós-edição {} (1ª {:?})",
            BenchStats::from_samples(&rank_cold).fmt(),
            BenchStats::from_samples(&rank_cold_first).median,
            BenchStats::from_samples(&rank_hot).fmt(),
            BenchStats::from_samples(&rank_post).fmt(),
            BenchStats::from_samples(&rank_post_first).median,
        );
        println!(
            "{tag} Fórmulas (~{vis_slice_len} visíveis) NUM.REG:           frio {:?} | quente {:?} | pós-edição {:?} (1ª {:?})",
            BenchStats::from_samples(&rank_vis_cold).median,
            BenchStats::from_samples(&rank_vis_hot).median,
            BenchStats::from_samples(&rank_vis_post).median,
            BenchStats::from_samples(&rank_vis_post_first).median,
        );
    }

    // C) ACUMULADO
    {
        let mut acum_cold = Vec::with_capacity(BENCH_REPS);
        let mut acum_cold_first = Vec::with_capacity(BENCH_REPS);
        let mut acum_hot = Vec::with_capacity(BENCH_REPS);
        let mut acum_post = Vec::with_capacity(BENCH_REPS);
        let mut acum_post_first = Vec::with_capacity(BENCH_REPS);
        let mut acum_vis_cold = Vec::with_capacity(BENCH_REPS);
        let mut acum_vis_hot = Vec::with_capacity(BENCH_REPS);
        let mut acum_vis_post = Vec::with_capacity(BENCH_REPS);
        let mut acum_vis_post_first = Vec::with_capacity(BENCH_REPS);

        let mut doc_a = calc_base_doc.clone();
        let mut hist_a = UndoHistory::new();
        let cache_a = ViewCache::build(&doc_a, &clean_view);
        let mid_item = doc_a
            .record(doc_a.root_records[root_count / 2])
            .and_then(|r| r.children(ids.ped_itens).first().copied());
        let vis_item = doc_a
            .record(doc_a.root_records[vis_slice_len / 2])
            .and_then(|r| r.children(ids.ped_itens).first().copied());

        for _ in 0..BENCH_REPS {
            cache_a.eval_cache.rebuild_schema(&doc_a);
            let (f_dt, a_dt) = eval_all_roots_timed(&cache_a, &doc_a, calc_ids.acum);
            acum_cold_first.push(f_dt);
            acum_cold.push(a_dt);

            let (_, h_dt) = eval_all_roots_timed(&cache_a, &doc_a, calc_ids.acum);
            acum_hot.push(h_dt);

            if let Some(item_id) = mid_item {
                if let Ok(inv) = hist_a.apply(
                    &mut doc_a,
                    Operation::Data(DataOp::SetCellValue {
                        address: CellAddress::new(item_id, ids.item_qtde),
                        value: Value::Number(Decimal::from_i64(42)),
                    }),
                    "Bench invalidar ACUMULADO",
                ) {
                    let _ = cache_a.eval_cache.invalidate_on_change(&doc_a, &inv);
                    let (pf_dt, pa_dt) = eval_all_roots_timed(&cache_a, &doc_a, calc_ids.acum);
                    acum_post_first.push(pf_dt);
                    acum_post.push(pa_dt);
                    let _ = hist_a.undo(&mut doc_a);
                }
            }

            cache_a.eval_cache.rebuild_schema(&doc_a);
            let vis_roots = &doc_a.root_records[..vis_slice_len];
            let (_, vc_dt) = eval_roots_slice_timed(&cache_a, &doc_a, calc_ids.acum, vis_roots);
            acum_vis_cold.push(vc_dt);
            let (_, vh_dt) = eval_roots_slice_timed(&cache_a, &doc_a, calc_ids.acum, vis_roots);
            acum_vis_hot.push(vh_dt);
            if let Some(item_id) = vis_item {
                if let Ok(inv) = hist_a.apply(
                    &mut doc_a,
                    Operation::Data(DataOp::SetCellValue {
                        address: CellAddress::new(item_id, ids.item_qtde),
                        value: Value::Number(Decimal::from_i64(43)),
                    }),
                    "Bench vis ACUMULADO",
                ) {
                    let _ = cache_a.eval_cache.invalidate_on_change(&doc_a, &inv);
                    let vis_roots = &doc_a.root_records[..vis_slice_len];
                    let (vpf_dt, vp_dt) =
                        eval_roots_slice_timed(&cache_a, &doc_a, calc_ids.acum, vis_roots);
                    acum_vis_post_first.push(vpf_dt);
                    acum_vis_post.push(vp_dt);
                    let _ = hist_a.undo(&mut doc_a);
                }
            }
        }

        println!(
            "{tag} Fórmulas ({root_count} raízes) ACUMULADO:         frio {} (1ª {:?}) | quente {} | pós-edição {} (1ª {:?})",
            BenchStats::from_samples(&acum_cold).fmt(),
            BenchStats::from_samples(&acum_cold_first).median,
            BenchStats::from_samples(&acum_hot).fmt(),
            BenchStats::from_samples(&acum_post).fmt(),
            BenchStats::from_samples(&acum_post_first).median,
        );
        println!(
            "{tag} Fórmulas (~{vis_slice_len} visíveis) ACUMULADO:         frio {:?} | quente {:?} | pós-edição {:?} (1ª {:?})",
            BenchStats::from_samples(&acum_vis_cold).median,
            BenchStats::from_samples(&acum_vis_hot).median,
            BenchStats::from_samples(&acum_vis_post).median,
            BenchStats::from_samples(&acum_vis_post_first).median,
        );
    }
}

fn make_headless_app_with_doc(doc: Document) -> (EditorApp, egui::Context) {
    let mut app = EditorApp::new_headless_bench(Locale::PtBr);
    app.document = Arc::new(doc);
    app.rebuild_view_and_layout();
    app.select_first_cell();
    let ctx = fonts::new_embedded_only_egui_context(&app.fonts);
    (app, ctx)
}

fn run_headless_frame(
    ctx: &egui::Context,
    app: &mut EditorApp,
    time_secs: f64,
) -> egui::FullOutput {
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::pos2(0.0, 0.0),
            egui::vec2(1280.0, 800.0),
        )),
        time: Some(time_secs),
        ..Default::default()
    };
    ctx.run(raw, |ctx| {
        render_app_panels(ctx, app);
    })
}

fn measure_idle_frames_5s(app: &mut EditorApp, ctx: &egui::Context) -> usize {
    let async_repaints = Arc::new(AtomicUsize::new(0));
    let async_clone = Arc::clone(&async_repaints);
    ctx.set_request_repaint_callback(move |_| {
        async_clone.fetch_add(1, Ordering::Relaxed);
    });

    // 3 quadros de acomodação inicial (sem eventos)
    let mut sim_time = 0.0f64;
    let mut last_delay = Duration::MAX;
    for step in 0..3 {
        sim_time = (step as f64) * 0.016;
        let out = run_headless_frame(ctx, app, sim_time);
        last_delay = out
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .map(|v| v.repaint_delay)
            .unwrap_or(Duration::MAX);
    }

    async_repaints.store(0, Ordering::SeqCst);
    let end_time = sim_time + IDLE_WINDOW_SECS;
    let mut idle_frames = 0usize;

    // Simula o loop ocioso durante 5s simulados e 100ms reais para capturar timers de threads
    while sim_time < end_time {
        let async_pending = async_repaints.swap(0, Ordering::SeqCst) > 0;
        let remaining = end_time - sim_time;
        let delay_secs = last_delay.as_secs_f64();
        if async_pending || delay_secs < remaining {
            let advance = if async_pending {
                0.016
            } else {
                delay_secs.max(0.001)
            };
            sim_time += advance;
            if sim_time >= end_time {
                break;
            }
            let out = run_headless_frame(ctx, app, sim_time);
            last_delay = out
                .viewport_output
                .get(&egui::ViewportId::ROOT)
                .map(|v| v.repaint_delay)
                .unwrap_or(Duration::MAX);
            idle_frames += 1;
            if idle_frames >= 1_000 {
                break;
            }
        } else {
            break;
        }
    }

    std::thread::sleep(Duration::from_millis(100));
    if async_repaints.load(Ordering::SeqCst) > 0 {
        idle_frames += 1;
    }
    idle_frames
}

struct BenchEditCtx<'a> {
    doc: &'a mut Document,
    view: &'a ViewState,
    cache: &'a mut ViewCache,
    layout: &'a mut LayoutEngine,
    history: &'a mut UndoHistory,
    formatted_cache: &'a mut crate::state::FormattedCellCache,
    field_meta: &'a std::collections::HashMap<FieldId, crate::state::FieldRenderMeta>,
}

fn run_single_edit_step(
    ctx: &mut BenchEditCtx<'_>,
    focus_root: RecordId,
    op: Operation,
) -> Result<Duration, String> {
    let t0 = Instant::now();
    let inv = ctx
        .history
        .apply(ctx.doc, op, "Bench tipo edição")
        .map_err(|e| format!("falha ao aplicar edição: {e}"))?;
    let report = ctx.cache.apply_invalidation(ctx.doc, ctx.view, &inv);
    ctx.formatted_cache.invalidate_on_change(&inv);
    ctx.layout
        .apply_invalidation(ctx.doc, ctx.view, ctx.cache, &inv, &report);
    let scroll_y = ctx.layout.root_y_top(focus_root).unwrap_or(0) as f64;
    let plan = ctx
        .layout
        .viewport(ctx.doc, ctx.view, ctx.cache, 0.0, scroll_y, 1280.0, 600.0);
    let num_locale = nestor_format::NumberLocale::PT_BR;
    let no_ov = ctx.doc.cell_overrides.is_empty();
    for c in &plan.cells {
        if let Some(m) = ctx.field_meta.get(&c.address.field_id) {
            let resolved = m.resolve_cell_format(&ctx.doc.cell_formats, &c.address, c.scalar_kind);
            let has_ov = !no_ov && ctx.doc.cell_overrides.contains_key(&c.address);
            let e = ctx.formatted_cache.get_or_format(
                ctx.doc,
                ctx.cache,
                c.address,
                &resolved,
                m.is_calc,
                has_ov,
                Locale::PtBr,
                num_locale,
                false,
            );
            let _ = std::hint::black_box(&e.styled.text);
        }
    }
    Ok(t0.elapsed())
}

fn benchmark_edit_types_p95(
    tag: &str,
    base_doc: &Document,
    ids: &OrderSchemaIds,
    active_view: &ViewState,
    calc_ids: &CalcFieldIds,
) {
    let base_cache = ViewCache::build(base_doc, active_view);
    let base_layout = LayoutEngine::build(base_doc, active_view, &base_cache);
    let field_meta = crate::state::FieldRenderMeta::map_from_schema(&base_doc.schema);
    let clients = [
        "Alfa Ltda",
        "Beta Comércio",
        "Gama Serviços",
        "Delta Indústria",
        "Ômega Logística",
    ];
    let ops_count = 20usize.min(base_doc.root_records.len());
    let step = (base_doc.root_records.len() / ops_count.max(1)).max(1);

    for kind in [
        "coluna_comum",
        "coluna_sort",
        "mudanca_filtro",
        "coluna_totais",
        "inserir",
        "excluir",
    ] {
        let mut doc = base_doc.clone();
        let mut cache = base_cache.clone();
        let mut layout = base_layout.clone();
        let mut hist = UndoHistory::new();
        let mut fcache = crate::state::FormattedCellCache::default();
        // Aquecimento somente-leitura para popular índices de BUSCAR/viewport antes de medir op #0..19.
        let warm_scroll = layout.root_y_top(doc.root_records[0]).unwrap_or(0) as f64;
        let warm_plan = layout.viewport(&doc, active_view, &cache, 0.0, warm_scroll, 1280.0, 600.0);
        let warm_locale = nestor_format::NumberLocale::PT_BR;
        let no_ov = doc.cell_overrides.is_empty();
        for c in &warm_plan.cells {
            if let Some(m) = field_meta.get(&c.address.field_id) {
                let resolved = m.resolve_cell_format(&doc.cell_formats, &c.address, c.scalar_kind);
                let has_ov = !no_ov && doc.cell_overrides.contains_key(&c.address);
                let e = fcache.get_or_format(
                    &doc,
                    &cache,
                    c.address,
                    &resolved,
                    m.is_calc,
                    has_ov,
                    Locale::PtBr,
                    warm_locale,
                    false,
                );
                let _ = std::hint::black_box(&e.styled.text);
            }
        }
        let mut samples = Vec::with_capacity(ops_count);

        for k in 0..ops_count {
            let rid = match kind {
                "excluir" => {
                    let tail = doc.root_records.len().saturating_sub(1);
                    doc.root_records[tail]
                }
                _ => doc.root_records[(k * step) % doc.root_records.len()],
            };
            let focus = doc.root_records[0];
            let op = match kind {
                "coluna_comum" => Operation::Data(DataOp::SetCellValue {
                    address: CellAddress::new(rid, ids.ped_num),
                    value: Value::Number(Decimal::from_i64(2_000_000 + k as i64)),
                }),
                "coluna_sort" => Operation::Data(DataOp::SetCellValue {
                    address: CellAddress::new(rid, ids.ped_cliente),
                    value: Value::Text(clients[(k + 2) % clients.len()].to_string()),
                }),
                "mudanca_filtro" => {
                    let item_id = doc
                        .record(rid)
                        .and_then(|r| r.children(ids.ped_itens).first().copied())
                        .expect("item para mudanca_filtro");
                    let next_q = if k % 2 == 0 { 1 } else { 9 };
                    Operation::Data(DataOp::SetCellValue {
                        address: CellAddress::new(item_id, ids.item_qtde),
                        value: Value::Number(Decimal::from_i64(next_q)),
                    })
                }
                "coluna_totais" => {
                    let pag_id = doc
                        .record(rid)
                        .and_then(|r| r.children(ids.ped_pags).first().copied())
                        .expect("pag para coluna_totais");
                    Operation::Data(DataOp::SetCellValue {
                        address: CellAddress::new(pag_id, ids.pag_val),
                        value: Value::Number(Decimal::from_i64(500 + (k as i64) * 11)),
                    })
                }
                "inserir" => {
                    let new_root = RecordId::new();
                    let mut sub = RecordSubtree::new_empty(new_root, ids.root_type);
                    sub.scalar_values.insert(
                        ids.ped_num,
                        Value::Number(Decimal::from_i64(5_000_000 + k as i64)),
                    );
                    sub.scalar_values.insert(
                        ids.ped_cliente,
                        Value::Text(clients[k % clients.len()].to_string()),
                    );
                    let new_item = RecordId::new();
                    let mut item_sub = RecordSubtree::new_empty(new_item, ids.item_type);
                    item_sub
                        .scalar_values
                        .insert(ids.item_qtde, Value::Number(Decimal::from_i64(8)));
                    item_sub
                        .scalar_values
                        .insert(ids.item_unit, Value::Number(Decimal::from_i64(50)));
                    sub.children
                        .entry(ids.ped_itens)
                        .or_default()
                        .push(item_sub);
                    let new_pag = RecordId::new();
                    let mut pag_sub = RecordSubtree::new_empty(new_pag, ids.pag_type);
                    pag_sub
                        .scalar_values
                        .insert(ids.pag_val, Value::Number(Decimal::from_i64(400)));
                    sub.children.entry(ids.ped_pags).or_default().push(pag_sub);
                    Operation::Data(DataOp::InsertRecord {
                        record: sub,
                        index: doc.root_records.len(),
                    })
                }
                _ => Operation::Data(DataOp::DeleteRecord { record_id: rid }),
            };

            let mut bctx = BenchEditCtx {
                doc: &mut doc,
                view: active_view,
                cache: &mut cache,
                layout: &mut layout,
                history: &mut hist,
                formatted_cache: &mut fcache,
                field_meta: &field_meta,
            };
            match run_single_edit_step(&mut bctx, focus, op) {
                Ok(dt) => samples.push(dt),
                Err(e) => {
                    eprintln!("{tag} erro em p95 '{kind}': {e}");
                    return;
                }
            }
        }

        if let Err(msg) =
            verify_incremental_equivalence(&doc, ids, active_view, &cache, &layout, calc_ids)
        {
            eprintln!("{tag} [Equivalência '{kind}': FALHA] {msg}");
            std::process::exit(1);
        }
        println!(
            "{tag} Edição '{kind}' ({ops_count} ops): {} | [Equivalência: OK]",
            BenchStats::from_samples(&samples).fmt_percentiles()
        );
    }
}

fn benchmark_sort_by_acumulado_edit(
    tag: &str,
    base_doc: &Document,
    ids: &OrderSchemaIds,
    calc_ids: &CalcFieldIds,
) {
    let mut view = ViewState::new();
    view.sorts.insert(
        ids.root_type,
        BlockSort {
            field_id: calc_ids.acum,
            direction: SortDirection::Desc,
        },
    );
    let mut doc = base_doc.clone();
    let mut cache = ViewCache::build(&doc, &view);
    let mut layout = LayoutEngine::build(&doc, &view, &cache);
    let mut hist = UndoHistory::new();
    let mut fcache = crate::state::FormattedCellCache::default();
    let field_meta = crate::state::FieldRenderMeta::map_from_schema(&doc.schema);

    let r0 = doc.root_records[0];
    let item0 = doc
        .record(r0)
        .and_then(|r| r.children(ids.ped_itens).first().copied())
        .expect("item0 para sort ACUMULADO");

    let mut bctx = BenchEditCtx {
        doc: &mut doc,
        view: &view,
        cache: &mut cache,
        layout: &mut layout,
        history: &mut hist,
        formatted_cache: &mut fcache,
        field_meta: &field_meta,
    };
    let dt = run_single_edit_step(
        &mut bctx,
        r0,
        Operation::Data(DataOp::SetCellValue {
            address: CellAddress::new(item0, ids.item_qtde),
            value: Value::Number(Decimal::from_i64(250)),
        }),
    )
    .expect("sort por ACUMULADO + edição");

    if let Err(msg) = verify_incremental_equivalence(&doc, ids, &view, &cache, &layout, calc_ids) {
        eprintln!("{tag} [Equivalência sort ACUMULADO: FALHA] {msg}");
        std::process::exit(1);
    }
    println!("{tag} Ordenar por ACUMULADO + editar: {dt:?} | [Equivalência: OK]");
}

fn benchmark_async_rebuild_responsiveness(tag: &str, base_doc: &Document, active_view: &ViewState) {
    let (mut app, ctx) = make_headless_app_with_doc(base_doc.clone());
    app.view = active_view.clone();

    let t_ui_start = Instant::now();
    app.rebuild_view_and_layout_responsive(Some(&ctx));
    let ui_dt = t_ui_start.elapsed();

    while app.has_background_tasks() {
        app.poll_background_tasks();
        if app.has_background_tasks() {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    let applied_dt = t_ui_start.elapsed();

    let fresh_vc = ViewCache::build(&app.document, &app.view);
    let fresh_ly = LayoutEngine::build(&app.document, &app.view, &fresh_vc);
    assert_eq!(app.view_cache.visible_roots, fresh_vc.visible_roots);
    assert_eq!(app.layout.total_height(), fresh_ly.total_height());
    println!(
        "{tag} Rebuild 2º plano: resposta_UI={ui_dt:?} | visão_aplicada={applied_dt:?} | raízes={} [OK]",
        app.view_cache.visible_roots.len()
    );
}

fn resolve_synthetic_view_for_schema(schema: &nestor_core::Schema) -> ViewState {
    let find_field = |tid: TypeId, name: &str, fallback: FieldId| -> FieldId {
        schema
            .types
            .get(&tid)
            .and_then(|t| t.fields.iter().find(|f| f.name == name).map(|f| f.id))
            .unwrap_or(fallback)
    };
    let root_type = schema.root_type;
    let item_type = schema
        .types
        .values()
        .find(|t| t.name == "Itens")
        .map(|t| t.id)
        .unwrap_or_else(|| TypeId::from_u128(20));
    let pag_type = schema
        .types
        .values()
        .find(|t| t.name == "Pagamentos")
        .map(|t| t.id)
        .unwrap_or_else(|| TypeId::from_u128(30));

    let ped_cliente = find_field(root_type, "Cliente", FieldId::from_u128(502));
    let item_qtde = find_field(item_type, "Qtde", FieldId::from_u128(202));
    let item_unit = find_field(item_type, "Unitário", FieldId::from_u128(203));
    let pag_val = find_field(pag_type, "Valor", FieldId::from_u128(303));

    let mut view = ViewState::new();
    view.filters.insert(
        item_qtde,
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
        root_type,
        BlockSort {
            field_id: ped_cliente,
            direction: SortDirection::Asc,
        },
    );
    view.sorts.insert(
        item_type,
        BlockSort {
            field_id: item_unit,
            direction: SortDirection::Desc,
        },
    );
    view.aggregations
        .insert(item_qtde, vec![AggKind::Sum, AggKind::Avg]);
    view.aggregations.insert(pag_val, vec![AggKind::Sum]);
    view
}

pub fn run_real_world_100k_memory_isolated(eda_path: &std::path::Path) {
    let mem_before_open = fmt_rss_hwm();
    {
        let (mut app, ctx) = {
            let store = SqliteStore::new();
            let (loaded_wb, loaded_views) = match store.load(eda_path) {
                Ok(p) => p,
                Err(e) => {
                    eprintln!("[100000 raízes] erro ao abrir .eda caso real: {e}");
                    return;
                }
            };
            let mut app = EditorApp::new_headless_bench(Locale::PtBr);
            app.install_workbook(loaded_wb, loaded_views);
            let ctx = fonts::new_embedded_only_egui_context(&app.fonts);
            (app, ctx)
        };
        let mem_opened = fmt_rss_hwm();

        app.view = resolve_synthetic_view_for_schema(&app.document.schema);
        app.rebuild_view_and_layout();
        for f in 0..5 {
            let _ = run_headless_frame(&ctx, &mut app, (f as f64) * 0.016);
        }
        let mem_steady = fmt_rss_hwm();

        let rss_pre_bg = read_rss_kb().unwrap_or(0);
        app.spawn_background_view_rebuild(Some(&ctx));
        let mut rss_peak_bg = rss_pre_bg;
        while app.has_background_tasks() {
            if let Some(cur) = read_rss_kb() {
                rss_peak_bg = rss_peak_bg.max(cur);
            }
            app.poll_background_tasks();
            if app.has_background_tasks() {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        let rss_post_bg = read_rss_kb().unwrap_or(0);
        println!(
            "[100000 raízes] Caso real (processo limpo, 1 .eda aberto + filtro+sort+agg + 5 quadros): pré=({mem_before_open}) | aberto=({mem_opened}) | regime=({mem_steady})"
        );
        println!(
            "[100000 raízes] Snapshot rebuild 2º plano (Arc<Document>): antes={:.1} MiB | durante_pico={:.1} MiB (+{:.1} MiB) | após={:.1} MiB",
            rss_pre_bg as f64 / 1024.0,
            rss_peak_bg as f64 / 1024.0,
            rss_peak_bg.saturating_sub(rss_pre_bg) as f64 / 1024.0,
            rss_post_bg as f64 / 1024.0
        );
        drop(ctx);
        drop(app);
    }
    println!(
        "[100000 raízes] Caso real após drop(app): ({})",
        fmt_rss_hwm()
    );

    // 20 ciclos abrir/fechar .eda de 100k em processo limpo para confirmar ausência de vazamento
    let store = SqliteStore::new();
    let mut cycle_rss = Vec::with_capacity(20);
    for c in 0..20usize {
        if let Ok((wb, views)) = store.load(eda_path) {
            if let Some(sheet) = wb.active_sheet() {
                let view = views.get(&sheet.meta.id).cloned().unwrap_or_default();
                let vc = ViewCache::build(&sheet.doc, &view);
                let _ = std::hint::black_box(vc.visible_roots.len());
                drop(vc);
            }
            drop(wb);
        }
        if let Some(r) = read_rss_kb() {
            cycle_rss.push((c + 1, r));
        }
    }
    if let (Some(&(_, first)), Some(&(_, last))) = (cycle_rss.first(), cycle_rss.last()) {
        let milestones: Vec<String> = cycle_rss
            .iter()
            .filter(|(idx, _)| matches!(idx, 1 | 5 | 10 | 15 | 20))
            .map(|(idx, kb)| format!("c{idx}={:.1}MiB", *kb as f64 / 1024.0))
            .collect();
        let delta_mib = (last as f64 - first as f64) / 1024.0;
        println!(
            "[100000 raízes] 20 ciclos abrir/fechar .eda (processo limpo): {} | delta(c20-c1)={:+.1} MiB | ({})",
            milestones.join(" "),
            delta_mib,
            fmt_rss_hwm()
        );
    }
}

fn benchmark_real_world_100k_memory() {
    let Ok(tmp) = TempBenchDir::create("real_100k_mem") else {
        return;
    };
    let eda_path = tmp.path().join("real_100k.eda");
    {
        let (doc, _) = build_synthetic_benchmark(100_000, BENCH_SEED);
        let wb = nestor_core::Workbook::from_single_document(doc, "Pedidos");
        let mut views = std::collections::HashMap::new();
        views.insert(wb.active_sheet_id, ViewState::new());
        if let Err(e) = SqliteStore::new().save(&eda_path, &wb, &views) {
            eprintln!("[100000 raízes] erro ao salvar .eda caso real: {e}");
            return;
        }
        drop(wb);
    };

    if let Ok(exe) = std::env::current_exe() {
        match std::process::Command::new(exe)
            .arg("--bench-real-100k-mem")
            .arg(&eda_path)
            .status()
        {
            Ok(st) if st.success() => return,
            Ok(st) => {
                eprintln!(
                    "[100000 raízes] subprocesso --bench-real-100k-mem retornou {st}; fallback no mesmo processo"
                );
            }
            Err(e) => {
                eprintln!(
                    "[100000 raízes] falha ao iniciar subprocesso --bench-real-100k-mem: {e}; fallback no mesmo processo"
                );
            }
        }
    }
    run_real_world_100k_memory_isolated(&eda_path);
}

fn benchmark_new_scenarios(tag: &str, base_doc: &Document, ids: &OrderSchemaIds, track_rss: bool) {
    // 1. Quadro com todas as células selecionadas (Ctrl+A)
    {
        let (mut app_ctrl_a, ctx_ctrl_a) = make_headless_app_with_doc(base_doc.clone());
        let t_sel = Instant::now();
        app_ctrl_a.select_all_smart();
        app_ctrl_a.select_all_smart();
        let dt_sel = t_sel.elapsed();
        let sel_count = match &app_ctrl_a.view.selection {
            Some(Selection::AllVisible) => app_ctrl_a.view_cache.visible_roots.len(),
            Some(Selection::Records(r)) => r.len(),
            _ => 0,
        };
        let _ = run_headless_frame(&ctx_ctrl_a, &mut app_ctrl_a, 0.0);
        let _ = run_headless_frame(&ctx_ctrl_a, &mut app_ctrl_a, 0.016);

        let mut ctrl_a_samples = Vec::with_capacity(BENCH_REPS);
        let mut t_sim = 0.032;
        for _ in 0..BENCH_REPS {
            let t0 = Instant::now();
            for _ in 0..10 {
                t_sim += 0.016;
                let _ =
                    std::hint::black_box(run_headless_frame(&ctx_ctrl_a, &mut app_ctrl_a, t_sim));
            }
            ctrl_a_samples.push(t0.elapsed() / 10);
        }
        println!(
            "{tag} Quadro Ctrl+A (raízes={sel_count}, ativação={dt_sel:?}): {}",
            BenchStats::from_samples(&ctrl_a_samples).fmt()
        );
    }

    // 2. Quadro com barra de status ativa e fórmulas com erro
    {
        let mut err_doc = base_doc.clone();
        let mut err_hist = UndoHistory::new();
        let _f_err = add_calc_field(
            &mut err_doc,
            &mut err_hist,
            ids.item_type,
            "RazaoErro",
            "=10 / ([Qtde] - 5)",
            906,
        );
        drop(err_hist);
        let (mut app_err, ctx_err) = make_headless_app_with_doc(err_doc);
        let _ = run_headless_frame(&ctx_err, &mut app_err, 0.0);
        let err_cnt = app_err.cached_formula_errors.len();

        let mut err_dirty_samples = Vec::with_capacity(BENCH_REPS);
        let mut err_steady_samples = Vec::with_capacity(BENCH_REPS);
        let mut t_err = 0.016;
        for _ in 0..BENCH_REPS {
            app_err.formula_errors_dirty = true;
            t_err += 0.016;
            let td = Instant::now();
            let _ = std::hint::black_box(run_headless_frame(&ctx_err, &mut app_err, t_err));
            err_dirty_samples.push(td.elapsed());

            let ts = Instant::now();
            for _ in 0..10 {
                t_err += 0.016;
                let _ = std::hint::black_box(run_headless_frame(&ctx_err, &mut app_err, t_err));
            }
            err_steady_samples.push(ts.elapsed() / 10);
        }
        println!(
            "{tag} Quadro barra de status + erros (erros={err_cnt}): 1º pós-edição {} | regime {}",
            BenchStats::from_samples(&err_dirty_samples).fmt(),
            BenchStats::from_samples(&err_steady_samples).fmt()
        );
    }

    // 3. Abrir e salvar .eda (arquivo temporário) + diagnóstico dbstat em 100k
    if let Ok(tmp) = TempBenchDir::create("eda_bench") {
        let eda_path = tmp.path().join("bench.eda");
        let store = SqliteStore::new();
        let clean_view = ViewState::new();
        let mut save_samples = Vec::with_capacity(BENCH_REPS);
        let mut load_samples = Vec::with_capacity(BENCH_REPS);
        let mut open_total_samples = Vec::with_capacity(BENCH_REPS);
        let mut file_bytes = 0u64;
        let rss_before_save = fmt_rss_hwm();
        let mut rss_after_save = String::new();
        let mut rss_after_open = String::new();

        let base_wb = nestor_core::Workbook::from_single_document(base_doc.clone(), "Pedidos");
        let mut clean_views = std::collections::HashMap::new();
        clean_views.insert(base_wb.active_sheet_id, clean_view);
        for rep in 0..BENCH_REPS {
            let ts = Instant::now();
            if let Err(e) = store.save(&eda_path, &base_wb, &clean_views) {
                eprintln!("{tag} erro ao salvar .eda: {e}");
                break;
            }
            save_samples.push(ts.elapsed());
            file_bytes = std::fs::metadata(&eda_path).map(|m| m.len()).unwrap_or(0);
            if rep == 0 && track_rss {
                rss_after_save = fmt_rss_hwm();
            }

            let tl = Instant::now();
            match store.load(&eda_path) {
                Ok((loaded_wb, loaded_views)) => {
                    let dt_load = tl.elapsed();
                    load_samples.push(dt_load);
                    if let Some(sheet) = loaded_wb.active_sheet() {
                        let loaded_view = loaded_views
                            .get(&sheet.meta.id)
                            .cloned()
                            .unwrap_or_default();
                        let vc = ViewCache::build(&sheet.doc, &loaded_view);
                        let _ly = LayoutEngine::build(&sheet.doc, &loaded_view, &vc);
                        open_total_samples.push(tl.elapsed());
                        if rep == 0 && track_rss {
                            rss_after_open = fmt_rss_hwm();
                        }
                        drop(_ly);
                        drop(vc);
                    }
                    drop(loaded_wb);
                }
                Err(e) => {
                    eprintln!("{tag} erro ao abrir .eda: {e}");
                    break;
                }
            }
        }
        if !save_samples.is_empty() && !load_samples.is_empty() {
            println!(
                "{tag} Arquivo .eda ({:.2} MiB): salvar {} | abrir(store) {} | abrir(total) {}",
                file_bytes as f64 / (1024.0 * 1024.0),
                BenchStats::from_samples(&save_samples).fmt(),
                BenchStats::from_samples(&load_samples).fmt(),
                BenchStats::from_samples(&open_total_samples).fmt(),
            );
            if track_rss {
                println!(
                    "{tag} RSS .eda: pré-salvar=({rss_before_save}) | após-salvar=({rss_after_save}) | durante-abrir=({rss_after_open}) | após-drop=({})",
                    fmt_rss_hwm()
                );
                if let Ok(diag) = diagnose_eda_file(&eda_path, tmp.path()) {
                    let mib = |b: u64| b as f64 / (1024.0 * 1024.0);
                    println!(
                        "{tag} Diagnóstico .eda: arquivo={:.2} MiB | page_size={} | pages={} | freelist={} | registros={} ({:.1} B/reg) | células={} ({:.1} B/cél)",
                        mib(diag.file_bytes),
                        diag.page_size,
                        diag.page_count,
                        diag.freelist_count,
                        diag.record_count,
                        diag.file_bytes as f64 / diag.record_count.max(1) as f64,
                        diag.cell_count,
                        diag.file_bytes as f64 / diag.cell_count.max(1) as f64,
                    );
                    for obj in &diag.objects {
                        println!(
                            "{tag}   dbstat {}: pgsize={:.2} MiB ({} pgs) | payload={:.2} MiB | unused={:.2} MiB",
                            obj.name,
                            mib(obj.pgsize_bytes),
                            obj.page_count,
                            mib(obj.payload_bytes),
                            mib(obj.unused_bytes),
                        );
                    }
                    println!(
                        "{tag}   reduções sem mudar formato v5: vacuum_4k={:.2?} MiB | page_8k={:.2?} MiB | page_16k={:.2?} MiB | sem_idx_records_parent={:.2?} MiB",
                        diag.vacuum_4k_bytes.map(mib),
                        diag.vacuum_8k_bytes.map(mib),
                        diag.vacuum_16k_bytes.map(mib),
                        diag.no_parent_idx_bytes.map(mib),
                    );
                    println!(
                        "{tag}   reduções exigindo v6 (simulado): WITHOUT_ROWID={:.2?} MiB | int_ids_compacto={:.2?} MiB",
                        diag.v6_without_rowid_bytes.map(mib),
                        diag.v6_compact_int_ids_bytes.map(mib),
                    );
                }
            }
        }
    }

    // 4. Importar .xlsx grande (gerado no próprio benchmark)
    if let Ok(tmp) = TempBenchDir::create("xlsx_bench") {
        let xlsx_path = tmp.path().join("bench.xlsx");
        let cancel = AtomicBool::new(false);
        let mut sel_blocks = HashSet::new();
        sel_blocks.insert(ids.root_type);
        sel_blocks.insert(ids.item_type);
        sel_blocks.insert(ids.lote_type);
        sel_blocks.insert(ids.pag_type);
        let exp_opts = ExcelExportOptions {
            selected_blocks: Some(sel_blocks),
            exclude_calculated_fields: true,
            low_memory: true,
            ..ExcelExportOptions::default()
        };
        let t_exp = Instant::now();
        let rss_before_imp = fmt_rss_hwm();
        match export_document_to_xlsx(
            base_doc,
            &ViewState::new(),
            None,
            &xlsx_path,
            &exp_opts,
            &|_, _| {},
            &cancel,
        ) {
            Ok(_) => {
                let dt_exp = t_exp.elapsed();
                let xlsx_bytes = std::fs::metadata(&xlsx_path).map(|m| m.len()).unwrap_or(0);
                let mut imp_samples = Vec::with_capacity(BENCH_REPS);
                let mut imp_rows = 0usize;
                for _ in 0..BENCH_REPS {
                    let ti = Instant::now();
                    match run_xlsx_multi_import(&xlsx_path, &cancel) {
                        Ok(roots) => {
                            imp_samples.push(ti.elapsed());
                            imp_rows = roots;
                        }
                        Err(e) => {
                            eprintln!("{tag} erro ao importar .xlsx: {e}");
                            break;
                        }
                    }
                }
                if !imp_samples.is_empty() {
                    println!(
                        "{tag} Importar .xlsx ({:.2} MiB, geração={dt_exp:?}, raízes={imp_rows}): {}",
                        xlsx_bytes as f64 / (1024.0 * 1024.0),
                        BenchStats::from_samples(&imp_samples).fmt(),
                    );
                    if track_rss {
                        println!(
                            "{tag} RSS .xlsx: pré=({rss_before_imp}) | pós-drop=({})",
                            fmt_rss_hwm()
                        );
                    }
                }
            }
            Err(e) => {
                eprintln!("{tag} erro ao gerar .xlsx de benchmark: {e}");
            }
        }
    }

    // 5. CPU com janela ociosa (quadros desenhados em 5s parado)
    {
        let mut idle_counts = Vec::with_capacity(BENCH_REPS);
        for _ in 0..BENCH_REPS {
            let (mut app_idle, ctx_idle) = make_headless_app_with_doc(base_doc.clone());
            idle_counts.push(measure_idle_frames_5s(&mut app_idle, &ctx_idle));
        }
        let max_idle = idle_counts.iter().copied().max().unwrap_or(0);
        println!(
            "{tag} Janela ociosa (5s parado): quadros={idle_counts:?} (pior={max_idle}, meta=0)"
        );
    }
}

fn run_xlsx_multi_import(path: &Path, cancel: &AtomicBool) -> Result<usize, String> {
    let sources = inspect_excel_sources(path).map_err(|e| e.to_string())?;
    let table_sources: Vec<_> = sources
        .into_iter()
        .filter(|s| s.source.table_name.is_some())
        .collect();
    let refs: Vec<_> = table_sources.iter().map(|s| s.source.clone()).collect();
    let (previews, link_idx) =
        load_multi_source_previews_and_index(path, &refs, true, None, "Coluna")
            .map_err(|e| e.to_string())?;

    let ped_idx = table_sources
        .iter()
        .position(|s| s.source.table_name.as_deref() == Some("tbPedido"))
        .ok_or_else(|| "tabela tbPedido ausente".to_string())?;
    let itens_idx = table_sources
        .iter()
        .position(|s| s.source.table_name.as_deref() == Some("tbItens"))
        .ok_or_else(|| "tabela tbItens ausente".to_string())?;

    let mut specs: Vec<MultiSourceSpec> = table_sources
        .iter()
        .zip(previews)
        .enumerate()
        .map(|(idx, (s, prev))| {
            let tname = s.source.table_name.as_deref().unwrap_or("");
            let clean_name = tname.strip_prefix("tb").unwrap_or(tname).to_string();
            let role = if idx == ped_idx {
                MultiSourceRole::Root
            } else if tname == "tbLotes" {
                MultiSourceRole::ChildOfImported {
                    parent_source_idx: itens_idx,
                }
            } else {
                MultiSourceRole::ChildOfImported {
                    parent_source_idx: ped_idx,
                }
            };
            MultiSourceSpec {
                source: s.source.clone(),
                block_name: clean_name,
                has_header: true,
                header_row_1based: None,
                role,
                columns: prev.columns,
                existing_target_type: None,
                append_columns: Vec::new(),
                link_source_col_idx: None,
                parent_key_col_idx: None,
                keep_unmatched_link_as_data: false,
                orphan_policy: OrphanPolicy::Ignore,
            }
        })
        .collect();

    suggest_multi_source_relations_with_index(&link_idx, &mut specs);
    let rep =
        import_excel_multi_new_document(path, "BenchXlsx", &specs, "R$", false, &|_, _| {}, cancel)
            .map_err(|e| e.to_string())?;
    Ok(rep.document.root_records.len())
}

#[cfg(target_os = "linux")]
fn read_rss_and_hwm_kb() -> Option<(u64, u64)> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let mut rss = None;
    let mut hwm = None;
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("VmRSS:") {
            if let Some(num) = rest.split_whitespace().next() {
                rss = num.parse().ok();
            }
        } else if let Some(rest) = line.strip_prefix("VmHWM:") {
            if let Some(num) = rest.split_whitespace().next() {
                hwm = num.parse().ok();
            }
        }
    }
    rss.map(|r| (r, hwm.unwrap_or(r)))
}

#[cfg(target_os = "windows")]
fn read_rss_and_hwm_kb() -> Option<(u64, u64)> {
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
            return Some((
                (pmc.WorkingSetSize / 1024) as u64,
                (pmc.PeakWorkingSetSize / 1024) as u64,
            ));
        }
    }
    None
}

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
fn read_rss_and_hwm_kb() -> Option<(u64, u64)> {
    None
}

fn read_rss_kb() -> Option<u64> {
    read_rss_and_hwm_kb().map(|(r, _)| r)
}

fn fmt_rss_hwm() -> String {
    match read_rss_and_hwm_kb() {
        Some((r, h)) => format!(
            "RSS={:.1} MiB, pico={:.1} MiB",
            r as f64 / 1024.0,
            h as f64 / 1024.0
        ),
        None => "indisponível".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn faithful_100_edits_pipeline_and_equivalence_holds_a01() {
        let (mut doc, ids) = build_synthetic_benchmark(250, BENCH_SEED);
        let mut history = UndoHistory::new();
        let calc_ids = install_standard_calc_fields(&mut doc, &mut history, &ids).unwrap();
        let view = setup_filtered_sorted_aggregated_view(&ids);
        let mut cache = ViewCache::build(&doc, &view);
        let mut layout = LayoutEngine::build(&doc, &view, &cache);

        let bd =
            run_100_edits_faithful(&mut doc, &ids, &view, &mut cache, &mut layout, &mut history)
                .unwrap();
        assert!(bd.total > Duration::ZERO);
        assert!(bd.viewport > Duration::ZERO);

        verify_incremental_equivalence(&doc, &ids, &view, &cache, &layout, &calc_ids).unwrap();
    }

    #[test]
    fn headless_bench_uses_embedded_fonts_and_zero_idle_frames_a01() {
        let (mut doc, ids) = build_synthetic_benchmark(60, BENCH_SEED);
        let mut history = UndoHistory::new();
        let _f_err = add_calc_field(
            &mut doc,
            &mut history,
            ids.item_type,
            "RazaoErro",
            "=10 / ([Qtde] - 5)",
            906,
        )
        .unwrap();

        let (mut app, ctx) = make_headless_app_with_doc(doc);
        let _ = run_headless_frame(&ctx, &mut app, 0.0);

        // Verifica isolamento de fontes: apenas as duas fontes SIL OFL embutidas.
        let mut has_cjk_fallback = false;
        let mut font_count = 0usize;
        ctx.fonts(|f| {
            let guard = f.lock();
            let defs = guard.fonts.definitions();
            font_count = defs.font_data.len();
            has_cjk_fallback = defs.font_data.contains_key("system_cjk_fallback");
            assert!(defs.font_data.contains_key("liberation_sans"));
            assert!(defs.font_data.contains_key("liberation_mono"));
        });
        assert_eq!(font_count, 2);
        assert!(!has_cjk_fallback);

        // Ctrl+A e barra de status com erros renderizam sem panic.
        app.select_all_smart();
        app.select_all_smart();
        assert!(
            matches!(
                &app.view.selection,
                Some(Selection::AllVisible) if !app.view_cache.visible_roots.is_empty()
            ) || matches!(
                &app.view.selection,
                Some(Selection::Records(r)) if !r.is_empty()
            )
        );
        let _ = run_headless_frame(&ctx, &mut app, 0.016);
        assert!(!app.cached_formula_errors.is_empty());

        // Limpa seleção para testar janela ociosa sem seleção pesada e confirma 0 quadros em 5s.
        app.view.selection = None;
        app.update_quick_summary();
        let idle_frames = measure_idle_frames_5s(&mut app, &ctx);
        assert_eq!(
            idle_frames, 0,
            "janela ociosa deve desenhar 0 quadros em 5s, desenhou {idle_frames}"
        );
    }

    #[test]
    fn e06_new_benchmark_scenarios_smoke_and_equivalence() {
        let (mut doc, ids) = build_synthetic_benchmark(60, BENCH_SEED);
        let mut history = UndoHistory::new();
        let calc_ids = install_standard_calc_fields(&mut doc, &mut history, &ids).unwrap();
        let active_view = setup_filtered_sorted_aggregated_view(&ids);

        benchmark_edit_types_p95("[smoke]", &doc, &ids, &active_view, &calc_ids);
        benchmark_sort_by_acumulado_edit("[smoke]", &doc, &ids, &calc_ids);

        // Testa também diagnose_eda_file em arquivo temporário pequeno.
        let tmp = TempBenchDir::create("smoke_diag").unwrap();
        let p = tmp.path().join("smoke.eda");
        let wb = nestor_core::Workbook::from_single_document(doc, "Pedidos");
        let mut views = std::collections::HashMap::new();
        views.insert(wb.active_sheet_id, active_view);
        SqliteStore::new().save(&p, &wb, &views).unwrap();
        let diag = diagnose_eda_file(&p, tmp.path()).unwrap();
        assert!(diag.file_bytes > 0);
        assert!(diag.record_count >= 60);
        assert!(diag.cell_count > 0);
        assert!(diag.v6_without_rowid_bytes.is_some());
        assert!(diag.v6_compact_int_ids_bytes.is_some());

        // T34: smoke do benchmark multi-abas (10 abas com 15 raízes cada)
        run_multitab_benchmarks(15);
    }
}
