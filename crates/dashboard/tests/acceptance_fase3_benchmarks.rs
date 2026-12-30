//! Fase 3 — Benchmarks de Desempenho em `--release` (5 repetições, mediana e pior caso):
//! - D41 / §11: Projeção 100k raízes (mono-aba) e 2 abas de 100k raízes: maior fatia UI (<= 5 ms D41 / <= 15 ms §11), RSS, Arc::strong_count.
//! - D24: Exportação 10k raízes: HTML < 1 MiB, geração < 1 s, abertura no Brave < 1 s.
//! - D18/D19/D34: Virtualização e rolagem com >= 10k linhas na Tabela Aninhada, Gantt e 10.000 grupos na Pivot.
//! - §6.2: Brave com 100k raízes (5 repetições): abertura, máscara/agregação após filtro (< 5 ms), troca de página, rolagem (FPS) e memória.

use nestor_core::synthetic::build_synthetic_benchmark;
use nestor_core::{
    CellAddress, DashboardAggKind, DashboardDef, DashboardPage, DashboardWidget, DataOp, Decimal,
    Document, FieldDef, GridRect, NaiveDate, Operation, RecordId, RecordSubtree, ScalarKind,
    SchemaOp, SheetId, UndoHistory, Value, WidgetId,
};
use nestor_dashboard::{
    detect_available_browsers, encode_snapshot_gzip, export_standalone_html_atomic,
    project_dashboard_data, DashboardProjectionOptions, HtmlExportOptions, MultiSheetPlanEntry,
    MultiSheetSlicedProjector, ProjectionStepResult, SlicedDashboardProjector,
};
use nestor_format::NumberLocale;
use nestor_i18n::Locale;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

fn read_linux_rss_hwm_mib(pid: u32) -> (f64, f64) {
    let path = format!("/proc/{pid}/status");
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let mut rss_kb = 0f64;
    let mut hwm_kb = 0f64;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("VmRSS:") {
            rss_kb = rest
                .split_whitespace()
                .next()
                .and_then(|s| s.parse().ok())
                .unwrap_or(0.0);
        } else if let Some(rest) = line.strip_prefix("VmHWM:") {
            hwm_kb = rest
                .split_whitespace()
                .next()
                .and_then(|s| s.parse().ok())
                .unwrap_or(0.0);
        }
    }
    (rss_kb / 1024.0, hwm_kb / 1024.0)
}

fn median_and_max(mut vals: Vec<f64>) -> (f64, f64) {
    vals.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let med = vals[vals.len() / 2];
    let max = *vals.last().unwrap_or(&0.0);
    (med, max)
}

struct BenchCdp {
    child: Child,
    profile: PathBuf,
    ws: tungstenite::WebSocket<tungstenite::stream::MaybeTlsStream<TcpStream>>,
    next_id: u64,
}

impl BenchCdp {
    fn launch(tag: &str) -> Self {
        let brave_path = detect_available_browsers()
            .into_iter()
            .find(|b| b.id == "brave")
            .map(|b| b.executable)
            .expect("Brave instalado");
        let ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let profile = std::env::temp_dir().join(format!("nestor_bench_{tag}_{ns}"));
        std::fs::create_dir_all(&profile).unwrap();
        let cdp_port = {
            let l = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
            l.local_addr().unwrap().port()
        };
        let child = Command::new(&brave_path)
            .args([
                "--headless=new",
                "--window-size=1360,900",
                "--enable-precise-memory-info",
                &format!("--remote-debugging-port={cdp_port}"),
                &format!("--user-data-dir={}", profile.display()),
                "--host-resolver-rules=MAP * ~NOTFOUND",
                "--no-first-run",
                "--no-default-browser-check",
                "--disable-sync",
                "--disable-extensions",
                "--password-store=basic",
                "about:blank",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn Brave");

        let cdp_addr: SocketAddr = ([127, 0, 0, 1], cdp_port).into();
        let mut ws_url = None;
        for _ in 0..60 {
            if let Ok(mut s) = TcpStream::connect(cdp_addr) {
                let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
                let req = format!("GET /json/list HTTP/1.1\r\nHost: 127.0.0.1:{cdp_port}\r\nConnection: close\r\n\r\n");
                if s.write_all(req.as_bytes()).is_ok() {
                    let mut raw = String::new();
                    let _ = s.read_to_string(&mut raw);
                    if let Some(body) = raw.split("\r\n\r\n").nth(1) {
                        if let Ok(arr) = serde_json::from_str::<serde_json::Value>(body) {
                            if let Some(list) = arr.as_array() {
                                for it in list {
                                    if it.get("type").and_then(|v| v.as_str()) == Some("page") {
                                        ws_url = it
                                            .get("webSocketDebuggerUrl")
                                            .and_then(|v| v.as_str())
                                            .map(str::to_string);
                                        break;
                                    }
                                }
                            }
                        }
                    }
                }
            }
            if ws_url.is_some() {
                break;
            }
            thread::sleep(Duration::from_millis(80));
        }
        let (ws, _) = tungstenite::connect(ws_url.expect("cdp ws")).expect("connect cdp");
        let mut s = Self {
            child,
            profile,
            ws,
            next_id: 1,
        };
        s.call("Page.enable", serde_json::json!({}));
        s.call("Runtime.enable", serde_json::json!({}));
        s
    }

    fn call(&mut self, method: &str, params: serde_json::Value) -> serde_json::Value {
        let id = self.next_id;
        self.next_id += 1;
        self.ws
            .send(tungstenite::Message::Text(
                serde_json::json!({ "id": id, "method": method, "params": params })
                    .to_string()
                    .into(),
            ))
            .unwrap();
        loop {
            let msg = self.ws.read().unwrap().into_text().unwrap();
            let v: serde_json::Value = serde_json::from_str(&msg).unwrap();
            if v.get("id").and_then(|x| x.as_u64()) == Some(id) {
                return v;
            }
        }
    }

    fn eval(&mut self, expr: &str) -> serde_json::Value {
        let r = self.call(
            "Runtime.evaluate",
            serde_json::json!({ "expression": expr, "returnByValue": true, "awaitPromise": true }),
        );
        let val = &r["result"]["result"]["value"];
        if let Some(s) = val.as_str() {
            serde_json::from_str(s).unwrap_or_else(|_| serde_json::Value::String(s.to_string()))
        } else {
            val.clone()
        }
    }
}

impl Drop for BenchCdp {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.profile);
    }
}

#[test]
#[ignore = "benchmark --release 5 repetições (D41 / §11)"]
fn bench_aceite_01_projection_100k_and_2x100k_5_reps() {
    // 1) 100k raízes mono-aba (5 repetições)
    let (doc_raw, ids) = build_synthetic_benchmark(100_000, 42);
    let doc = Arc::new(doc_raw);
    let mut dash = DashboardDef::new_empty();
    dash.widgets = vec![
        DashboardWidget::kpi(
            WidgetId::from_u128(1),
            Some("Total".into()),
            GridRect::new(0, 0, 4, 2),
            ids.item_type,
            Some(ids.item_qtde),
            DashboardAggKind::Sum,
        ),
        DashboardWidget::bar_chart(
            WidgetId::from_u128(2),
            Some("Por Produto".into()),
            GridRect::new(4, 0, 8, 4),
            ids.item_type,
            ids.item_prod,
            Some(ids.item_qtde),
            DashboardAggKind::Sum,
        ),
        DashboardWidget::nested_table(
            WidgetId::from_u128(3),
            Some("Pedidos".into()),
            GridRect::new(0, 4, 12, 5),
            ids.root_type,
            vec![
                (ids.root_type, vec![ids.ped_cliente], false),
                (ids.item_type, vec![ids.item_prod, ids.item_qtde], false),
            ],
            true,
        ),
    ];
    let opts = DashboardProjectionOptions {
        sheet_id: SheetId::new(),
        sheet_name: "Pedidos100k".into(),
        doc_title: "Bench".into(),
        data_revision: 1,
        locale: Locale::PtBr,
        number_locale: NumberLocale::from_locale(Locale::PtBr),
    };

    let ec = nestor_formulas::EvalCache::default();
    let mut mono_max_slices = Vec::new();
    let mut mono_totals = Vec::new();
    let mut strong_counts_ok = true;
    for rep in 0..5 {
        let mut proj = SlicedDashboardProjector::new(&doc, &dash, None, opts.clone());
        let mut max_slice_ms = 0.0f64;
        let t_all = Instant::now();
        loop {
            if Arc::strong_count(&doc) != 1 {
                strong_counts_ok = false;
            }
            let ts = Instant::now();
            match proj.step(&doc, None, &ec, Duration::from_millis(5)) {
                ProjectionStepResult::InProgress => {
                    let ms = ts.elapsed().as_secs_f64() * 1000.0;
                    if ms > max_slice_ms {
                        max_slice_ms = ms;
                    }
                }
                ProjectionStepResult::Finished(_snap) => {
                    let ms = ts.elapsed().as_secs_f64() * 1000.0;
                    if ms > max_slice_ms {
                        max_slice_ms = ms;
                    }
                    break;
                }
            }
        }
        let tot_ms = t_all.elapsed().as_secs_f64() * 1000.0;
        println!(
            "MONO-100K rep {}: max_slice={:.2} ms, total={:.1} ms, strong_count={}",
            rep + 1,
            max_slice_ms,
            tot_ms,
            Arc::strong_count(&doc)
        );
        mono_max_slices.push(max_slice_ms);
        mono_totals.push(tot_ms);
    }
    let (mono_med, mono_worst) = median_and_max(mono_max_slices);
    let (rss1, hwm1) = read_linux_rss_hwm_mib(std::process::id());
    println!("=== RESUMO MONO-100K ({} recs) ===", doc.total_records());
    println!("max_slice_ms: mediana={mono_med:.2} ms, pior={mono_worst:.2} ms (limite D41 <= 5 ms; meta §11 <= 15 ms)");
    println!(
        "RSS={rss1:.1} MiB, HWM={hwm1:.1} MiB, Arc::strong_count sempre 1 = {strong_counts_ok}"
    );
    assert!(strong_counts_ok);

    // 2) 2 abas de 100k raízes (~1.5M recs, 5 repetições)
    let (doc2_raw, ids2) = build_synthetic_benchmark(100_000, 99);
    let doc2 = Arc::new(doc2_raw);
    let s1 = SheetId::new();
    let s2 = SheetId::new();
    let mut dash2 = DashboardDef::new_empty();
    dash2.widgets = vec![
        DashboardWidget::kpi(
            WidgetId::from_u128(11),
            Some("Aba1".into()),
            GridRect::new(0, 0, 6, 2),
            ids.item_type,
            Some(ids.item_qtde),
            DashboardAggKind::Sum,
        )
        .with_sheet(s1),
        DashboardWidget::kpi(
            WidgetId::from_u128(12),
            Some("Aba2".into()),
            GridRect::new(6, 0, 6, 2),
            ids2.item_type,
            Some(ids2.item_qtde),
            DashboardAggKind::Sum,
        )
        .with_sheet(s2),
    ];
    let ms_opts = DashboardProjectionOptions {
        sheet_id: SheetId::new(),
        sheet_name: "Multi200k".into(),
        doc_title: "Bench2".into(),
        data_revision: 1,
        locale: Locale::PtBr,
        number_locale: NumberLocale::from_locale(Locale::PtBr),
    };
    let ec1 = nestor_formulas::EvalCache::default();
    let ec2 = nestor_formulas::EvalCache::default();
    let mut two_max_slices = Vec::new();
    for rep in 0..5 {
        let entries = vec![
            MultiSheetPlanEntry {
                sheet_id: s1,
                sheet_name: "Aba1".into(),
                data_revision: 1,
            },
            MultiSheetPlanEntry {
                sheet_id: s2,
                sheet_name: "Aba2".into(),
                data_revision: 1,
            },
        ];
        let mut proj = MultiSheetSlicedProjector::new(ms_opts.clone(), false, entries);
        let mut max_slice_ms = 0.0f64;
        let t_all = Instant::now();
        loop {
            if Arc::strong_count(&doc) != 1 || Arc::strong_count(&doc2) != 1 {
                strong_counts_ok = false;
            }
            let cur_sid = proj.current_sheet_id().unwrap_or(s1);
            let (cur_doc, cur_ec) = if cur_sid == s1 {
                (&*doc, &ec1)
            } else {
                (&*doc2, &ec2)
            };
            let ts = Instant::now();
            match proj.step_current_sheet(&dash2, cur_doc, None, cur_ec, Duration::from_millis(5)) {
                ProjectionStepResult::InProgress => {
                    let ms = ts.elapsed().as_secs_f64() * 1000.0;
                    if ms > max_slice_ms {
                        max_slice_ms = ms;
                    }
                }
                ProjectionStepResult::Finished(_snap) => {
                    let ms = ts.elapsed().as_secs_f64() * 1000.0;
                    if ms > max_slice_ms {
                        max_slice_ms = ms;
                    }
                    break;
                }
            }
        }
        let tot_ms = t_all.elapsed().as_secs_f64() * 1000.0;
        println!(
            "2x100K rep {}: max_slice={:.2} ms, total={:.1} ms",
            rep + 1,
            max_slice_ms,
            tot_ms
        );
        two_max_slices.push(max_slice_ms);
    }
    let (two_med, two_worst) = median_and_max(two_max_slices);
    let (rss2, hwm2) = read_linux_rss_hwm_mib(std::process::id());
    println!(
        "=== RESUMO 2x100K ({} recs) ===",
        doc.total_records() + doc2.total_records()
    );
    println!("max_slice_ms: mediana={two_med:.2} ms, pior={two_worst:.2} ms (limite D41 <= 5 ms; meta §11 <= 15 ms)");
    println!(
        "RSS={rss2:.1} MiB, HWM={hwm2:.1} MiB, Arc::strong_count sempre 1 = {strong_counts_ok}"
    );
}

#[test]
#[ignore = "benchmark --release 5 repetições (D24 10k raízes + D18/D19/D34 10k scroll)"]
fn bench_aceite_02_export_10k_and_virtualized_10k_scroll() {
    let (mut doc, ids) = build_synthetic_benchmark(10_000, 42);
    // Add Gantt date columns on root so we can test 10k NestedTable + 10k Gantt too
    let mut h = UndoHistory::new();
    let f_ini = FieldDef::scalar("Ini", ScalarKind::Date);
    let f_fim = FieldDef::scalar("Fim", ScalarKind::Date);
    let (id_ini, id_fim) = (f_ini.id, f_fim.id);
    h.apply(
        &mut doc,
        Operation::Schema(SchemaOp::AddField {
            type_id: ids.root_type,
            field: f_ini,
            index: 2,
        }),
        "ini",
    )
    .unwrap();
    h.apply(
        &mut doc,
        Operation::Schema(SchemaOp::AddField {
            type_id: ids.root_type,
            field: f_fim,
            index: 3,
        }),
        "fim",
    )
    .unwrap();
    let mut batch = Vec::with_capacity(20_000);
    for (i, &rid) in doc.root_records.clone().iter().enumerate() {
        let day = (1 + (i % 20)) as u8;
        batch.push(Operation::Data(DataOp::SetCellValue {
            address: CellAddress::new(rid, id_ini),
            value: Value::Date(NaiveDate::from_ymd(2026, 1, day).unwrap()),
        }));
        batch.push(Operation::Data(DataOp::SetCellValue {
            address: CellAddress::new(rid, id_fim),
            value: Value::Date(NaiveDate::from_ymd(2026, 1, day + 5).unwrap()),
        }));
    }
    h.apply(&mut doc, Operation::Batch(batch), "dates").unwrap();

    // Dashboard D24 (5 campos: ped_cliente, ped_numero, item_prod, item_qtde, item_preco)
    let mut dash_d24 = DashboardDef::new_empty();
    dash_d24.widgets = vec![
        DashboardWidget::kpi(
            WidgetId::from_u128(1),
            Some("Qtde".into()),
            GridRect::new(0, 0, 4, 2),
            ids.item_type,
            Some(ids.item_qtde),
            DashboardAggKind::Sum,
        ),
        DashboardWidget::bar_chart(
            WidgetId::from_u128(2),
            Some("Produtos".into()),
            GridRect::new(4, 0, 8, 4),
            ids.item_type,
            ids.item_prod,
            Some(ids.item_qtde),
            DashboardAggKind::Sum,
        ),
        DashboardWidget::nested_table(
            WidgetId::from_u128(3),
            Some("Pedidos".into()),
            GridRect::new(0, 4, 12, 5),
            ids.root_type,
            vec![
                (ids.root_type, vec![ids.ped_num, ids.ped_cliente], false),
                (
                    ids.item_type,
                    vec![ids.item_prod, ids.item_qtde, ids.item_unit],
                    false,
                ),
            ],
            true,
        ),
    ];
    let opts = DashboardProjectionOptions {
        sheet_id: SheetId::new(),
        sheet_name: "Pedidos10k".into(),
        doc_title: "D24".into(),
        data_revision: 1,
        locale: Locale::PtBr,
        number_locale: NumberLocale::from_locale(Locale::PtBr),
    };

    let tmp = std::env::temp_dir().join("nestor_bench_d24");
    let _ = std::fs::create_dir_all(&tmp);
    let html_path = tmp.join("d24-10k.html");

    let mut gen_ms_list = Vec::new();
    let mut html_bytes = 0usize;
    for _ in 0..5 {
        let t0 = Instant::now();
        let snap = project_dashboard_data(&doc, &dash_d24, None, &opts);
        let comp = encode_snapshot_gzip(&snap, false).unwrap();
        html_bytes = export_standalone_html_atomic(
            &html_path,
            &dash_d24,
            &snap,
            &comp,
            &HtmlExportOptions::default(),
        )
        .unwrap();
        gen_ms_list.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    let (gen_med, gen_worst) = median_and_max(gen_ms_list);

    // Medir abertura no Brave (5 repetições)
    let mut open_ms_list = Vec::new();
    let file_url = format!("file://{}", html_path.display());
    for rep in 0..5 {
        let mut cdp = BenchCdp::launch(&format!("d24_open_{rep}"));
        let t0 = Instant::now();
        cdp.call("Page.navigate", serde_json::json!({ "url": file_url }));
        loop {
            let ready = cdp.eval("Boolean(document.querySelector('.ndv-kpi-value') && document.querySelector('.ndv-kpi-value').textContent.trim().length > 0 && document.querySelectorAll('.ndv-table-row').length > 0)").as_bool().unwrap_or(false);
            if ready {
                break;
            }
            if t0.elapsed() > Duration::from_secs(15) {
                panic!("timeout abertura 10k");
            }
            thread::sleep(Duration::from_millis(15));
        }
        open_ms_list.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    let (open_med, open_worst) = median_and_max(open_ms_list);
    println!(
        "=== RESUMO D24 (10k raízes, {} recs) ===",
        doc.total_records()
    );
    println!(
        "HTML size: {} bytes ({:.2} KiB / {:.3} MiB) [limite < 1.000 MiB]",
        html_bytes,
        html_bytes as f64 / 1024.0,
        html_bytes as f64 / (1024.0 * 1024.0)
    );
    println!("Geração: mediana={gen_med:.1} ms, pior={gen_worst:.1} ms [limite < 1000 ms]");
    println!(
        "Abertura Brave: mediana={open_med:.1} ms, pior={open_worst:.1} ms [limite < 1000 ms]"
    );

    // Virtualização e rolagem (D18 NestedTable 10k + D19 Gantt 10k + D34 Pivot 10k grupos)
    let mut dash_scroll = DashboardDef::new_empty();
    dash_scroll.widgets = vec![
        DashboardWidget::nested_table(
            WidgetId::from_u128(10),
            Some("NT 10k".into()),
            GridRect::new(0, 0, 6, 6),
            ids.root_type,
            vec![(ids.root_type, vec![ids.ped_num, ids.ped_cliente], false)],
            false,
        ),
        DashboardWidget::gantt(
            WidgetId::from_u128(11),
            Some("Gantt 10k".into()),
            GridRect::new(6, 0, 6, 6),
            ids.root_type,
            Some(ids.ped_cliente),
            id_ini,
            id_fim,
            None,
            false,
        ),
    ];
    let snap_s = project_dashboard_data(&doc, &dash_scroll, None, &opts);
    let comp_s = encode_snapshot_gzip(&snap_s, false).unwrap();
    let scroll_html = tmp.join("d18_d19_10k.html");
    export_standalone_html_atomic(
        &scroll_html,
        &dash_scroll,
        &snap_s,
        &comp_s,
        &HtmlExportOptions::default(),
    )
    .unwrap();

    let mut cdp = BenchCdp::launch("scroll_10k");
    cdp.call(
        "Page.navigate",
        serde_json::json!({ "url": format!("file://{}", scroll_html.display()) }),
    );
    for _ in 0..80 {
        if cdp.eval("document.querySelectorAll('.ndv-table-row').length > 0 && document.querySelectorAll('.ndv-gantt-row').length > 0").as_bool().unwrap_or(false) { break; }
        thread::sleep(Duration::from_millis(50));
    }
    let virt_res = cdp.eval(
        "(async function(){ const ntDom = document.querySelectorAll('.ndv-table-row').length; const gtDom = document.querySelectorAll('.ndv-gantt-row').length; async function measureScroll(sel){ const el = document.querySelector(sel); if(!el) return null; let frames = 0; const t0 = performance.now(); for(let i=0;i<20;i++){ el.scrollTop = i * 400; await new Promise(r => requestAnimationFrame(r)); frames++; } const dt = performance.now() - t0; return { frames, dtMs: Math.round(dt*10)/10, fps: Math.round((frames / (dt/1000))*10)/10 }; } const ntScroll = await measureScroll('.ndv-table-scroll, .ndv-vlist-viewport'); const gtScroll = await measureScroll('.ndv-gantt-body, .ndv-gantt-scroll'); return JSON.stringify({ ntDom, gtDom, ntScroll, gtScroll }); })()"
    );
    println!("D18/D19 Virtualização & Scroll 10k: {virt_res}");

    // D34 Pivot 10.000 grupos de linha
    let mut doc_p = Document::new_empty_with_root("Pivot 10k", "Linha");
    let tid_p = doc_p.schema.root_type;
    let mut hp = UndoHistory::new();
    let fg = FieldDef::scalar("Grupo", ScalarKind::Text);
    let fc = FieldDef::scalar("Q", ScalarKind::Text);
    let fv = FieldDef::scalar("Val", ScalarKind::Number);
    let (idg, idc, idv) = (fg.id, fc.id, fv.id);
    for (idx, f) in [fg, fc, fv].into_iter().enumerate() {
        hp.apply(
            &mut doc_p,
            Operation::Schema(SchemaOp::AddField {
                type_id: tid_p,
                field: f,
                index: idx,
            }),
            "f",
        )
        .unwrap();
    }
    let mut pbatch = Vec::with_capacity(10_000);
    for i in 0..10_000usize {
        let mut sub = RecordSubtree::new_empty(RecordId::new(), tid_p);
        sub.scalar_values
            .insert(idg, Value::Text(format!("GRP-{i:05}")));
        sub.scalar_values
            .insert(idc, Value::Text(format!("Q{}", (i % 4) + 1)));
        sub.scalar_values
            .insert(idv, Value::Number(Decimal::from_i64((i % 100 + 1) as i64)));
        pbatch.push(Operation::Data(DataOp::InsertRecord {
            record: sub,
            index: i,
        }));
    }
    hp.apply(&mut doc_p, Operation::Batch(pbatch), "10k")
        .unwrap();
    let mut dash_p = DashboardDef::new_empty();
    dash_p.widgets = vec![DashboardWidget::pivot_table(
        WidgetId::from_u128(20),
        Some("Pivot 10k".into()),
        GridRect::new(0, 0, 12, 8),
        tid_p,
        vec![idg],
        Some(idc),
        vec![(Some(idv), DashboardAggKind::Sum)],
    )];
    let snap_p = project_dashboard_data(&doc_p, &dash_p, None, &opts);
    let comp_p = encode_snapshot_gzip(&snap_p, false).unwrap();
    let piv_html = tmp.join("d34_pivot_10k.html");
    export_standalone_html_atomic(
        &piv_html,
        &dash_p,
        &snap_p,
        &comp_p,
        &HtmlExportOptions::default(),
    )
    .unwrap();

    let mut cdp_p = BenchCdp::launch("pivot_10k");
    cdp_p.call(
        "Page.navigate",
        serde_json::json!({ "url": format!("file://{}", piv_html.display()) }),
    );
    for _ in 0..100 {
        if cdp_p
            .eval("document.querySelectorAll('.ndv-pivot-row').length > 0")
            .as_bool()
            .unwrap_or(false)
        {
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    let piv_res = cdp_p.eval(
        "(async function(){ const domRows = document.querySelectorAll('.ndv-pivot-row').length; const el = document.querySelector('.ndv-pivot-scroll'); let frames = 0; const t0 = performance.now(); for(let i=0;i<20;i++){ if(el) el.scrollTop = i * 600; await new Promise(r => requestAnimationFrame(r)); frames++; } const dt = performance.now() - t0; return JSON.stringify({ domRows, scrollHeight: el ? el.scrollHeight : 0, fps: Math.round((frames/(dt/1000))*10)/10 }); })()"
    );
    println!("D34-03 Pivot 10.000 grupos virtualização & scroll: {piv_res}");
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
#[ignore = "benchmark --release Brave 100k raízes (5 repetições — §6.2)"]
fn bench_aceite_03_brave_100k_roots_5_reps() {
    let (doc, ids) = build_synthetic_benchmark(100_000, 42);
    let mut dash = DashboardDef::new_empty();
    dash.pages = vec![
        DashboardPage {
            id: "p1".into(),
            name: "Principal".into(),
        },
        DashboardPage {
            id: "p2".into(),
            name: "Secundaria".into(),
        },
    ];
    let mut w1 = DashboardWidget::kpi(
        WidgetId::from_u128(1),
        Some("Qtde".into()),
        GridRect::new(0, 0, 4, 2),
        ids.item_type,
        Some(ids.item_qtde),
        DashboardAggKind::Sum,
    );
    w1.page_id = Some("p1".into());
    let mut w2 = DashboardWidget::bar_chart(
        WidgetId::from_u128(2),
        Some("Produtos".into()),
        GridRect::new(4, 0, 8, 4),
        ids.item_type,
        ids.item_prod,
        Some(ids.item_qtde),
        DashboardAggKind::Sum,
    );
    w2.page_id = Some("p1".into());
    let mut w3 = DashboardWidget::nested_table(
        WidgetId::from_u128(3),
        Some("Pedidos".into()),
        GridRect::new(0, 4, 12, 5),
        ids.root_type,
        vec![
            (ids.root_type, vec![ids.ped_num, ids.ped_cliente], false),
            (ids.item_type, vec![ids.item_prod, ids.item_qtde], false),
        ],
        true,
    );
    w3.page_id = Some("p1".into());
    let mut w4 = DashboardWidget::kpi(
        WidgetId::from_u128(4),
        Some("Pedidos P2".into()),
        GridRect::new(0, 0, 6, 2),
        ids.root_type,
        None,
        DashboardAggKind::Count,
    );
    w4.page_id = Some("p2".into());
    let mut w5 = DashboardWidget::pie_donut(
        WidgetId::from_u128(5),
        Some("Rosca P2".into()),
        GridRect::new(6, 0, 6, 4),
        ids.item_type,
        ids.item_prod,
        Some(ids.item_qtde),
        DashboardAggKind::Sum,
        true,
    );
    w5.page_id = Some("p2".into());
    dash.widgets = vec![w1, w2, w3, w4, w5];

    let opts = DashboardProjectionOptions {
        sheet_id: SheetId::new(),
        sheet_name: "Pedidos100k".into(),
        doc_title: "100k".into(),
        data_revision: 1,
        locale: Locale::PtBr,
        number_locale: NumberLocale::from_locale(Locale::PtBr),
    };
    let snap = project_dashboard_data(&doc, &dash, None, &opts);
    let comp = encode_snapshot_gzip(&snap, false).unwrap();
    let tmp = std::env::temp_dir().join("nestor_bench_100k_brave");
    let _ = std::fs::create_dir_all(&tmp);
    let html_path = tmp.join("brave-100k.html");
    let html_bytes = export_standalone_html_atomic(
        &html_path,
        &dash,
        &snap,
        &comp,
        &HtmlExportOptions::default(),
    )
    .unwrap();
    let file_url = format!("file://{}", html_path.display());

    let mut open_ms_list = Vec::new();
    let mut filter_total_ms_list = Vec::new();
    let mut page_switch_ms_list = Vec::new();
    let mut fps_list = Vec::new();
    let mut heap_mib_list = Vec::new();

    for rep in 0..5 {
        let mut cdp = BenchCdp::launch(&format!("b100k_{rep}"));
        let t0 = Instant::now();
        cdp.call("Page.navigate", serde_json::json!({ "url": file_url }));
        loop {
            let ok = cdp.eval("Boolean(document.querySelector('.ndv-kpi-value') && document.querySelector('.ndv-kpi-value').textContent.trim().length > 0 && document.querySelectorAll('.ndv-table-row').length > 0)").as_bool().unwrap_or(false);
            if ok {
                break;
            }
            if t0.elapsed() > Duration::from_secs(30) {
                panic!("timeout 100k open");
            }
            thread::sleep(Duration::from_millis(25));
        }
        let open_ms = t0.elapsed().as_secs_f64() * 1000.0;
        open_ms_list.push(open_ms);

        // Medir filtro (clique na 1ª linha da tabela -> re-agregação + re-render completa)
        let filt_ms = cdp.eval(
            "(async function(){ const t0 = performance.now(); document.querySelector('.ndv-table-row').click(); await new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r))); return performance.now() - t0; })()"
        ).as_f64().unwrap_or(-1.0);
        filter_total_ms_list.push(filt_ms);
        cdp.eval("const c = document.querySelector('.ndv-crumb-clear'); if(c) c.click(); 'ok'");
        thread::sleep(Duration::from_millis(80));

        // Troca de página P1 -> P2
        let sw_ms = cdp.eval(
            "(async function(){ const t0 = performance.now(); document.querySelectorAll('.ndv-page-tab')[1].click(); await new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r))); return performance.now() - t0; })()"
        ).as_f64().unwrap_or(-1.0);
        page_switch_ms_list.push(sw_ms);
        cdp.eval("document.querySelectorAll('.ndv-page-tab')[0].click(); 'ok'");
        thread::sleep(Duration::from_millis(120));

        // Rolagem FPS na tabela 100k
        let fps = cdp.eval(
            "(async function(){ const el = document.querySelector('.ndv-table-scroll, .ndv-vlist-viewport'); let frames = 0; const t0 = performance.now(); for(let i=0;i<20;i++){ if(el) el.scrollTop = i * 1000; await new Promise(r => requestAnimationFrame(r)); frames++; } return frames / ((performance.now() - t0)/1000); })()"
        ).as_f64().unwrap_or(0.0);
        fps_list.push(fps);

        let heap_mib = cdp
            .eval("(performance.memory ? performance.memory.usedJSHeapSize / (1024*1024) : 0)")
            .as_f64()
            .unwrap_or(0.0);
        heap_mib_list.push(heap_mib);
        println!("BRAVE-100K rep {}: open={open_ms:.1} ms, filter_rerender={filt_ms:.1} ms, page_switch={sw_ms:.1} ms, scroll_fps={fps:.1}, js_heap={heap_mib:.1} MiB", rep + 1);
    }

    let (open_med, open_worst) = median_and_max(open_ms_list);
    let (filt_med, filt_worst) = median_and_max(filter_total_ms_list);
    let (sw_med, sw_worst) = median_and_max(page_switch_ms_list);
    let (fps_med, fps_worst_high) = median_and_max(fps_list.clone());
    let fps_min = fps_list.iter().cloned().fold(f64::INFINITY, f64::min);
    let (heap_med, heap_worst) = median_and_max(heap_mib_list);

    println!(
        "=== RESUMO BRAVE 100K ({} recs, HTML={:.2} MiB) ===",
        doc.total_records(),
        html_bytes as f64 / (1024.0 * 1024.0)
    );
    println!("Abertura: mediana={open_med:.1} ms, pior={open_worst:.1} ms");
    println!("Filtro+re-render: mediana={filt_med:.1} ms, pior={filt_worst:.1} ms (§6.2 cita < 5 ms para máscara)");
    println!("Troca de página: mediana={sw_med:.1} ms, pior={sw_worst:.1} ms");
    println!("Rolagem FPS: mediana={fps_med:.1}, pior(mín)={fps_min:.1}, máx={fps_worst_high:.1}");
    println!("JS Heap: mediana={heap_med:.1} MiB, pior={heap_worst:.1} MiB");
    let _ = std::fs::remove_dir_all(&tmp);
}
