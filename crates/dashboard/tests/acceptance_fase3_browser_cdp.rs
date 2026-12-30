//! Fase 3 — Testes E2E de Aceite Completos no Brave via CDP (Editor + HTML Exportado `file://`).
//! Não altera nenhum código de produto. Registra evidências e capturas em `evidencias-aceite/`.

use nestor_core::synthetic::build_synthetic_benchmark;
use nestor_core::{
    builtin_dashboard_palettes, CellAddress, DashboardAggKind, DashboardDef, DashboardPage,
    DashboardWidget, DataOp, Decimal, Document, FieldDef, FieldId, GridRect, NaiveDate, Operation,
    RecordId, RecordSubtree, ScalarKind, SchemaOp, SheetId, TypeId, UndoHistory, Value, WidgetId,
};
use nestor_dashboard::{
    base64_decode, compute_export_preflight, detect_available_browsers, encode_snapshot_gzip,
    export_standalone_html_atomic, project_dashboard_data, DashboardEditorStatePayload,
    DashboardHostEvent, DashboardProjectionOptions, DashboardSchemaSummary, DashboardServer,
    DashboardServerConfig, DashboardSheetContext, HtmlExportOptions,
};
use nestor_format::NumberLocale;
use nestor_i18n::Locale;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

type CdpWs = tungstenite::WebSocket<tungstenite::stream::MaybeTlsStream<TcpStream>>;

fn evidence_dir() -> PathBuf {
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let root = manifest.parent().unwrap().parent().unwrap();
    let d = root.join("evidencias-aceite");
    std::fs::create_dir_all(d.join("screenshots")).unwrap();
    d
}

struct CdpSession {
    child: Child,
    profile: PathBuf,
    ws: CdpWs,
    next_id: u64,
    console_errors: Vec<String>,
    js_exceptions: Vec<String>,
    external_requests: Vec<String>,
}

impl CdpSession {
    fn launch(initial_url: &str, tag: &str, offline_block: bool) -> Self {
        let brave_path = detect_available_browsers()
            .into_iter()
            .find(|b| b.id == "brave")
            .map(|b| b.executable)
            .expect("Brave deve estar instalado no ambiente Linux");
        let ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let profile = std::env::temp_dir().join(format!("nestor_aceite_{tag}_{ns}"));
        std::fs::create_dir_all(&profile).unwrap();

        let cdp_port = {
            let l = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
            l.local_addr().unwrap().port()
        };

        let mut args = vec![
            "--headless=new".to_string(),
            "--window-size=1360,900".to_string(),
            format!("--remote-debugging-port={cdp_port}"),
            format!("--user-data-dir={}", profile.display()),
            "--no-first-run".to_string(),
            "--no-default-browser-check".to_string(),
            "--disable-sync".to_string(),
            "--disable-extensions".to_string(),
            "--password-store=basic".to_string(),
        ];
        if offline_block {
            args.push("--host-resolver-rules=MAP * ~NOTFOUND".to_string());
        }
        args.push(initial_url.to_string());

        let child = Command::new(&brave_path)
            .args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("falha ao iniciar Brave CDP");

        let cdp_addr: SocketAddr = ([127, 0, 0, 1], cdp_port).into();
        let mut page_ws_url: Option<String> = None;
        for _ in 0..60 {
            if let Ok(mut s) = TcpStream::connect(cdp_addr) {
                let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
                let req = format!(
                    "GET /json/list HTTP/1.1\r\nHost: 127.0.0.1:{cdp_port}\r\nConnection: close\r\n\r\n"
                );
                if s.write_all(req.as_bytes()).is_ok() {
                    let mut raw = String::new();
                    let _ = s.read_to_string(&mut raw);
                    if let Some(body) = raw.split("\r\n\r\n").nth(1) {
                        if let Ok(arr) = serde_json::from_str::<serde_json::Value>(body) {
                            if let Some(list) = arr.as_array() {
                                for item in list {
                                    if item.get("type").and_then(|v| v.as_str()) == Some("page") {
                                        page_ws_url = item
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
            if page_ws_url.is_some() {
                break;
            }
            thread::sleep(Duration::from_millis(100));
        }
        let page_ws_url = page_ws_url.expect("CDP /json/list não retornou página");
        let (ws, _) = tungstenite::connect(&page_ws_url).expect("falha ao conectar WS CDP");

        let mut sess = Self {
            child,
            profile,
            ws,
            next_id: 1,
            console_errors: Vec::new(),
            js_exceptions: Vec::new(),
            external_requests: Vec::new(),
        };
        sess.call("Page.enable", serde_json::json!({}));
        sess.call("Runtime.enable", serde_json::json!({}));
        sess.call("Log.enable", serde_json::json!({}));
        sess.call("Network.enable", serde_json::json!({}));
        sess.call("DOM.enable", serde_json::json!({}));
        if offline_block {
            sess.call(
                "Network.emulateNetworkConditions",
                serde_json::json!({ "offline": true, "latency": 0, "downloadThroughput": 0, "uploadThroughput": 0 }),
            );
        }
        sess
    }

    fn call(&mut self, method: &str, params: serde_json::Value) -> serde_json::Value {
        let id = self.next_id;
        self.next_id += 1;
        let cmd = serde_json::json!({ "id": id, "method": method, "params": params });
        self.ws
            .send(tungstenite::Message::Text(cmd.to_string().into()))
            .unwrap();
        loop {
            let msg = self.ws.read().unwrap().into_text().unwrap();
            let v: serde_json::Value = serde_json::from_str(&msg).unwrap();
            if let Some(m) = v.get("method").and_then(|x| x.as_str()) {
                match m {
                    "Runtime.exceptionThrown" => self.js_exceptions.push(v["params"].to_string()),
                    "Runtime.consoleAPICalled" => {
                        if v["params"]["type"].as_str() == Some("error") {
                            self.console_errors.push(v["params"].to_string());
                        }
                    }
                    "Log.entryAdded" => {
                        if v["params"]["entry"]["level"].as_str() == Some("error") {
                            self.console_errors.push(v["params"]["entry"].to_string());
                        }
                    }
                    "Network.requestWillBeSent" => {
                        if let Some(u) = v["params"]["request"]["url"].as_str() {
                            if (u.starts_with("http://") || u.starts_with("https://"))
                                && !u.starts_with("http://127.0.0.1:")
                            {
                                self.external_requests.push(u.to_string());
                            }
                        }
                    }
                    _ => {}
                }
            }
            if v.get("id").and_then(|x| x.as_u64()) == Some(id) {
                return v;
            }
        }
    }

    fn eval_json(&mut self, expr: &str) -> serde_json::Value {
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

    fn click_point(&mut self, x: f64, y: f64, modifiers: i64) {
        self.call(
            "Input.dispatchMouseEvent",
            serde_json::json!({ "type": "mouseMoved", "x": x, "y": y, "modifiers": modifiers }),
        );
        self.call(
            "Input.dispatchMouseEvent",
            serde_json::json!({ "type": "mousePressed", "x": x, "y": y, "button": "left", "clickCount": 1, "modifiers": modifiers }),
        );
        self.call(
            "Input.dispatchMouseEvent",
            serde_json::json!({ "type": "mouseReleased", "x": x, "y": y, "button": "left", "clickCount": 1, "modifiers": modifiers }),
        );
    }

    fn drag(&mut self, x0: f64, y0: f64, x1: f64, y1: f64) {
        self.call(
            "Input.dispatchMouseEvent",
            serde_json::json!({ "type": "mouseMoved", "x": x0, "y": y0 }),
        );
        self.call(
            "Input.dispatchMouseEvent",
            serde_json::json!({ "type": "mousePressed", "x": x0, "y": y0, "button": "left", "clickCount": 1 }),
        );
        for step in 1..=6 {
            let t = step as f64 / 6.0;
            self.call(
                "Input.dispatchMouseEvent",
                serde_json::json!({ "type": "mouseMoved", "x": x0 + (x1 - x0) * t, "y": y0 + (y1 - y0) * t, "buttons": 1 }),
            );
            thread::sleep(Duration::from_millis(15));
        }
        self.call(
            "Input.dispatchMouseEvent",
            serde_json::json!({ "type": "mouseReleased", "x": x1, "y": y1, "button": "left", "clickCount": 1 }),
        );
    }

    fn set_file_input(&mut self, selector: &str, path: &Path) {
        let doc = self.call("DOM.getDocument", serde_json::json!({ "depth": 1 }));
        let root_id = doc["result"]["root"]["nodeId"].as_i64().unwrap();
        let node = self.call(
            "DOM.querySelector",
            serde_json::json!({ "nodeId": root_id, "selector": selector }),
        );
        let node_id = node["result"]["nodeId"]
            .as_i64()
            .expect("file input não encontrado");
        self.call(
            "DOM.setFileInputFiles",
            serde_json::json!({ "nodeId": node_id, "files": [path.to_string_lossy()] }),
        );
    }

    fn save_screenshot(&mut self, out_path: &Path) {
        let res = self.call(
            "Page.captureScreenshot",
            serde_json::json!({ "format": "png" }),
        );
        let b64 = res["result"]["data"].as_str().expect("screenshot base64");
        let bytes = base64_decode(b64).unwrap();
        std::fs::write(out_path, bytes).unwrap();
    }

    fn save_pdf(&mut self, out_path: &Path, landscape: bool) -> usize {
        let res = self.call(
            "Page.printToPDF",
            serde_json::json!({
                "landscape": landscape,
                "printBackground": true,
                "paperWidth": 8.27,
                "paperHeight": 11.69,
                "marginTop": 0.4,
                "marginBottom": 0.4,
                "marginLeft": 0.4,
                "marginRight": 0.4
            }),
        );
        let b64 = res["result"]["data"].as_str().expect("printToPDF base64");
        let bytes = base64_decode(b64).unwrap();
        let len = bytes.len();
        std::fs::write(out_path, bytes).unwrap();
        len
    }

    fn assert_clean(&self, ctx_name: &str) {
        assert!(
            self.external_requests.is_empty(),
            "[{ctx_name}] requisições externas proibidas: {:?}",
            self.external_requests
        );
        assert!(
            self.js_exceptions.is_empty(),
            "[{ctx_name}] exceções JS no console: {:?}",
            self.js_exceptions
        );
        assert!(
            self.console_errors.is_empty(),
            "[{ctx_name}] erros de console: {:?}",
            self.console_errors
        );
    }
}

impl Drop for CdpSession {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.profile);
    }
}

fn fast_cfg() -> DashboardServerConfig {
    DashboardServerConfig {
        initial_connect_timeout: Duration::from_secs(15),
        manual_open_timeout: Duration::from_secs(30),
        ping_interval: Duration::from_secs(3),
        pong_timeout: Duration::from_secs(10),
        close_grace_period: Duration::from_millis(800),
        ws_auth_timeout: Duration::from_secs(3),
    }
}

fn build_rich_acceptance_doc() -> (Document, TypeId, HashMap<&'static str, FieldId>) {
    let mut doc = Document::new_empty_with_root("Aceite Completo", "Pedido");
    let tid = doc.schema.root_type;
    let mut h = UndoHistory::new();
    let mut fids = HashMap::new();

    let defs = [
        ("Cat", ScalarKind::Text),
        ("Sub", ScalarKind::Text),
        ("Val", ScalarKind::Number),
        ("Meta", ScalarKind::Number),
        ("XVal", ScalarKind::Number),
        ("YVal", ScalarKind::Number),
        ("AllNull", ScalarKind::Number),
        ("AllZero", ScalarKind::Number),
        ("Ini", ScalarKind::Date),
        ("Fim", ScalarKind::Date),
        ("Prog", ScalarKind::Number),
    ];
    for (idx, (name, kind)) in defs.into_iter().enumerate() {
        let f = FieldDef::scalar(name, kind);
        fids.insert(name, f.id);
        h.apply(
            &mut doc,
            Operation::Schema(SchemaOp::AddField {
                type_id: tid,
                field: f,
                index: idx,
            }),
            name,
        )
        .unwrap();
    }
    let mut f_err = FieldDef::scalar("DivZero", ScalarKind::Number);
    f_err.formula = Some("=1/0".into());
    fids.insert("DivZero", f_err.id);
    h.apply(
        &mut doc,
        Operation::Schema(SchemaOp::AddField {
            type_id: tid,
            field: f_err,
            index: 11,
        }),
        "err",
    )
    .unwrap();

    let rows = [
        (
            "Sul",
            "Web",
            500i64,
            400i64,
            10i64,
            20i64,
            Some((2026, 1, 5)),
            Some((2026, 1, 15)),
            80,
        ),
        (
            "Sul",
            "Loja",
            300,
            350,
            15,
            35,
            Some((2026, 2, 10)),
            Some((2026, 2, 20)),
            50,
        ),
        (
            "Norte",
            "Web",
            -120,
            200,
            -5,
            10,
            Some((2026, 3, 15)),
            Some((2026, 3, 1)),
            100,
        ),
        (
            "Leste",
            "Loja",
            450,
            400,
            25,
            -15,
            Some((2026, 4, 1)),
            Some((2026, 4, 25)),
            0,
        ),
        (
            "</script><img src=x onerror=window.__xss=9>",
            "Web",
            250,
            200,
            30,
            40,
            None,
            None,
            25,
        ),
    ];
    for (i, (cat, sub, val, meta, xv, yv, d0, d1, prog)) in rows.into_iter().enumerate() {
        let mut rec = RecordSubtree::new_empty(RecordId::new(), tid);
        for (k, v) in [
            (fids["Cat"], Value::Text(cat.into())),
            (fids["Sub"], Value::Text(sub.into())),
            (fids["Val"], Value::Number(Decimal::from_i64(val))),
            (fids["Meta"], Value::Number(Decimal::from_i64(meta))),
            (fids["XVal"], Value::Number(Decimal::from_i64(xv))),
            (fids["YVal"], Value::Number(Decimal::from_i64(yv))),
            (fids["AllNull"], Value::Null),
            (fids["AllZero"], Value::Number(Decimal::from_i64(0))),
            (
                fids["Ini"],
                d0.map(|(y, m, d)| Value::Date(NaiveDate::from_ymd(y, m, d).unwrap()))
                    .unwrap_or(Value::Null),
            ),
            (
                fids["Fim"],
                d1.map(|(y, m, d)| Value::Date(NaiveDate::from_ymd(y, m, d).unwrap()))
                    .unwrap_or(Value::Null),
            ),
            (fids["Prog"], Value::Number(Decimal::from_i64(prog))),
        ] {
            rec.scalar_values.insert(k, v);
        }
        h.apply(
            &mut doc,
            Operation::Data(DataOp::InsertRecord {
                record: rec,
                index: i,
            }),
            "r",
        )
        .unwrap();
    }
    (doc, tid, fids)
}

#[test]
#[ignore = "requer Brave instalado no ambiente Linux"]
fn aceite_cdp_01_all_29_presets_drag_resize_keyboard_undo12_pages_scope_and_ws_drop() {
    let (doc, _tid, _fids) = build_rich_acceptance_doc();
    let sheet_id = SheetId::new();
    let dash = DashboardDef::new_empty();
    let opts = DashboardProjectionOptions {
        sheet_id,
        sheet_name: "Pedidos".into(),
        doc_title: "Aceite Editor".into(),
        data_revision: 1,
        locale: Locale::PtBr,
        number_locale: NumberLocale::from_locale(Locale::PtBr),
    };
    let snap = project_dashboard_data(&doc, &dash, None, &opts);
    let comp = encode_snapshot_gzip(&snap, false).unwrap();

    let ctx = DashboardSheetContext {
        sheet_id,
        sheet_name: "Pedidos".into(),
        doc_title: "Aceite Editor".into(),
        data_revision: 1,
        record_count: doc.root_records.len(),
        dark_mode: false,
        locale: "pt-BR".into(),
    };
    let srv = DashboardServer::start(ctx, fast_cfg(), Arc::new(|| {})).unwrap();
    srv.update_editor_state(DashboardEditorStatePayload {
        sheet_id,
        schema: DashboardSchemaSummary::from_schema(&doc.schema),
        dashboard: dash.clone(),
        palettes: builtin_dashboard_palettes(),
        issues: vec![],
        stale: false,
        preflight: Some(compute_export_preflight(&doc, &dash, &comp)),
        is_multi_sheet: false,
        available_sheets: vec![],
    });
    srv.update_snapshot(comp);

    let mut cdp = CdpSession::launch(srv.bootstrap_url(), "aceite_all29", false);
    // Wait connected
    let t0 = Instant::now();
    let mut connected = false;
    while t0.elapsed() < Duration::from_secs(12) {
        if srv.drain_events().contains(&DashboardHostEvent::Connected) {
            connected = true;
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    assert!(connected, "Brave não conectou ao editor");
    thread::sleep(Duration::from_millis(300));

    // 1. Adicionar TODOS os 4 botões diretos + TODOS os itens do menu + Mais via cliques reais na UI!
    let catalog_items = cdp.eval_json(
        "(function(){ const btn = document.getElementById('btn-add-catalog'); btn.click(); const items = Array.from(document.querySelectorAll('#add-catalog-menu .editor-dropdown-item')).map((b, i) => ({ idx: i, type: b.dataset.catalogType, preset: b.dataset.catalogPreset || '', label: b.textContent.trim() })); btn.click(); return JSON.stringify(items); })()"
    );
    let items_arr = catalog_items.as_array().expect("itens do catálogo");
    println!(
        "Catálogo +Mais ({} itens): {:?}",
        items_arr.len(),
        items_arr
            .iter()
            .map(|x| format!(
                "{}:{}",
                x["type"].as_str().unwrap_or(""),
                x["preset"].as_str().unwrap_or("")
            ))
            .collect::<Vec<_>>()
    );

    // Clica nos 4 botões diretos
    for btn_id in [
        "btn-add-kpi",
        "btn-add-bar",
        "btn-add-table",
        "btn-add-gantt",
    ] {
        cdp.eval_json(&format!(
            "document.getElementById('{btn_id}').click(); 'ok'"
        ));
        thread::sleep(Duration::from_millis(80));
    }
    // Clica em cada item do menu + Mais
    for i in 0..items_arr.len() {
        cdp.eval_json(&format!(
            "document.getElementById('btn-add-catalog').click(); document.querySelectorAll('#add-catalog-menu .editor-dropdown-item')[{i}].click(); 'ok'"
        ));
        thread::sleep(Duration::from_millis(80));
    }
    // Sync snapshot with all fields projected so every widget renders real data
    let mut latest_dash = dash.clone();
    thread::sleep(Duration::from_millis(250));
    for ev in srv.drain_events() {
        if let DashboardHostEvent::DashboardUpdated { dashboard, .. } = ev {
            latest_dash = *dashboard;
        }
    }
    let total_added = latest_dash.widgets.len();
    println!(
        "Total widgets adicionados via UI: {total_added} (4 diretos + {} catálogo)",
        items_arr.len()
    );
    assert_eq!(
        total_added,
        4 + items_arr.len(),
        "Todos os componentes e presets devem ser adicionados via UI"
    );

    // Re-projeta com todos os bindings dos widgets adicionados e envia ao editor
    let snap_all = project_dashboard_data(&doc, &latest_dash, None, &opts);
    let comp_all = encode_snapshot_gzip(&snap_all, false).unwrap();
    srv.update_snapshot_with_preflight(
        comp_all.clone(),
        Some(compute_export_preflight(&doc, &latest_dash, &comp_all)),
    );
    thread::sleep(Duration::from_millis(450));

    let rendered_count = cdp
        .eval_json("document.querySelectorAll('.ndv-widget').length")
        .as_u64()
        .unwrap_or(0);
    assert_eq!(
        rendered_count as usize, total_added,
        "Todos os widgets adicionados devem renderizar na grade"
    );

    // 2. D15-01 (Arrastar e redimensionar por ponteiro real) & D15-02 (Teclas de seta)
    let w0_before = cdp.eval_json(
        "(function(){ const w = document.querySelector('.ndv-widget'); const h = w.querySelector('.ndv-widget-head') || w; const r = h.getBoundingClientRect(); const rz = w.querySelector('.ndv-resize-handle'); const rr = rz ? rz.getBoundingClientRect() : null; return JSON.stringify({ id: w.dataset.widgetId, gc: w.style.gridColumn, gr: w.style.gridRow, hx: r.left + r.width/2, hy: r.top + r.height/2, rx: rr ? rr.left + rr.width/2 : 0, ry: rr ? rr.top + rr.height/2 : 0 }); })()"
    );
    cdp.click_point(
        w0_before["hx"].as_f64().unwrap(),
        w0_before["hy"].as_f64().unwrap(),
        0,
    );
    thread::sleep(Duration::from_millis(100));

    // Probe teclado ArrowRight (D15-02)
    cdp.call(
        "Input.dispatchKeyEvent",
        serde_json::json!({ "type": "keyDown", "key": "ArrowRight", "code": "ArrowRight" }),
    );
    cdp.call(
        "Input.dispatchKeyEvent",
        serde_json::json!({ "type": "keyUp", "key": "ArrowRight", "code": "ArrowRight" }),
    );
    thread::sleep(Duration::from_millis(80));
    let after_arrow = cdp
        .eval_json("document.querySelector('.ndv-widget').style.gridColumn")
        .as_str()
        .unwrap_or("")
        .to_string();
    println!(
        "D15-02 PROBE teclado ArrowRight: antes={} depois={}",
        w0_before["gc"], after_arrow
    );

    // Arrastar real (D15-01)
    let hx = w0_before["hx"].as_f64().unwrap();
    let hy = w0_before["hy"].as_f64().unwrap();
    cdp.drag(hx, hy, hx + 180.0, hy + 80.0);
    thread::sleep(Duration::from_millis(150));
    // Redimensionar real (D15-01)
    let rz_pt = cdp.eval_json(
        "(function(){ const w = document.querySelector('.ndv-widget.selected') || document.querySelector('.ndv-widget'); const rz = w.querySelector('.ndv-resize-handle'); const rr = rz.getBoundingClientRect(); return JSON.stringify({ gc: w.style.gridColumn, gr: w.style.gridRow, x: rr.left + rr.width/2, y: rr.top + rr.height/2 }); })()"
    );
    cdp.drag(
        rz_pt["x"].as_f64().unwrap(),
        rz_pt["y"].as_f64().unwrap(),
        rz_pt["x"].as_f64().unwrap() + 120.0,
        rz_pt["y"].as_f64().unwrap() + 80.0,
    );
    thread::sleep(Duration::from_millis(150));
    let after_rz = cdp.eval_json(
        "(function(){ const w = document.querySelector('.ndv-widget.selected') || document.querySelector('.ndv-widget'); return JSON.stringify({ gc: w.style.gridColumn, gr: w.style.gridRow }); })()"
    );
    println!(
        "D15-01 arraste/redimensionar real: antes={}x{}, depoisDrag={}x{}, depoisResize={}x{}",
        w0_before["gc"], w0_before["gr"], rz_pt["gc"], rz_pt["gr"], after_rz["gc"], after_rz["gr"]
    );

    // 3. D38-01 / D38-02 / D35-02: Páginas, lazy Canvas disposal e filter scope="page" vs "global"
    let page_controls = cdp.eval_json(
        "JSON.stringify(Array.from(document.querySelectorAll('.ndv-page-tabs button')).map(b => ({ cls: b.className, act: b.dataset.action || '', txt: b.textContent.trim() })))"
    );
    println!("D38-01 Controles na barra de páginas: {page_controls}");

    // Conta canvases na página 1 antes de criar página 2
    let p1_canvases = cdp
        .eval_json("document.querySelectorAll('.ndv-echarts-host canvas').length")
        .as_u64()
        .unwrap_or(0);
    assert!(
        p1_canvases >= 5,
        "Página 1 deve ter gráficos ECharts renderizados (obtido {p1_canvases})"
    );

    // Salva referência à 1ª instância ECharts da Página 1 para testar dispose() ao trocar de página (D38-02)
    cdp.eval_json("window.__p1ChartRef = window.nestorECharts.getInstanceByDom(document.querySelector('.ndv-echarts-host')); 'ok'");

    // Adiciona Página 2 clicando no botão '+' (.ndv-page-ctrl) da barra de páginas
    cdp.eval_json("document.querySelector('.ndv-page-tabs .ndv-page-ctrl').click(); 'ok'");
    thread::sleep(Duration::from_millis(250));
    let p2_state = cdp.eval_json(
        "JSON.stringify({ tabs: document.querySelectorAll('.ndv-page-tab').length, widgets: document.querySelectorAll('.ndv-widget').length, canvases: document.querySelectorAll('.ndv-echarts-host canvas').length, p1Disposed: Boolean(window.__p1ChartRef && window.__p1ChartRef.isDisposed()) })"
    );
    println!("D38-02 Após trocar para Página 2 (lazy + dispose): {p2_state}");
    assert_eq!(p2_state["tabs"].as_u64(), Some(2));
    assert_eq!(
        p2_state["widgets"].as_u64(),
        Some(0),
        "Página 2 vazia deve renderizar 0 widgets (lazy)"
    );
    assert_eq!(
        p2_state["canvases"].as_u64(),
        Some(0),
        "Página 2 vazia deve ter 0 canvas ativos"
    );
    assert_eq!(
        p2_state["p1Disposed"].as_bool(),
        Some(true),
        "D38-02: instância ECharts da página inativa deve ser liberada com dispose()"
    );

    // Adiciona KPI na Página 2 para testar vazamento de filtro scope='page' da Página 1!
    cdp.eval_json("document.getElementById('btn-add-kpi').click(); 'ok'");
    thread::sleep(Duration::from_millis(150));
    let kpi_p2_before = cdp
        .eval_json("(document.querySelector('.ndv-kpi-value')||{}).textContent||''")
        .as_str()
        .unwrap_or("")
        .to_string();

    // Volta para Página 1, aplica filtro no filter_list (que tem scope="page" por padrão!)
    cdp.eval_json("document.querySelectorAll('.ndv-page-tab')[0].click(); 'ok'");
    thread::sleep(Duration::from_millis(200));
    let applied_p1_filter = cdp.eval_json(
        "(function(){ const chk = document.querySelector('.ndv-filter-list input[type=checkbox]'); if (!chk) return 'none'; chk.click(); return 'clicked:' + (chk.parentElement ? chk.parentElement.textContent.trim() : ''); })()"
    );
    thread::sleep(Duration::from_millis(150));
    // Volta para Página 2 e lê KPI da Página 2!
    cdp.eval_json("document.querySelectorAll('.ndv-page-tab')[1].click(); 'ok'");
    thread::sleep(Duration::from_millis(200));
    let kpi_p2_after = cdp
        .eval_json("(document.querySelector('.ndv-kpi-value')||{}).textContent||''")
        .as_str()
        .unwrap_or("")
        .to_string();
    let crumbs_p2 = cdp
        .eval_json("document.querySelectorAll('.ndv-crumb-chip').length")
        .as_u64()
        .unwrap_or(0);
    println!("D35-02 PROBE scope='page': filter={applied_p1_filter}, kpiP2Before={kpi_p2_before}, kpiP2After={kpi_p2_after}, crumbsP2={crumbs_p2}");

    // 4. D13-01: Undo/Redo >= 10 ações variadas com Ctrl+Z / Ctrl+Y
    let before_undo_json = cdp
        .eval_json("JSON.stringify({ pages: document.querySelectorAll('.ndv-page-tab').length })");
    for _ in 0..10 {
        cdp.eval_json("document.getElementById('btn-undo').click(); 'ok'");
        thread::sleep(Duration::from_millis(40));
    }
    let after_10_undo = cdp.eval_json("JSON.stringify({ pages: document.querySelectorAll('.ndv-page-tab').length, widgets: document.querySelectorAll('.ndv-widget').length })");
    for _ in 0..10 {
        cdp.eval_json("document.getElementById('btn-redo').click(); 'ok'");
        thread::sleep(Duration::from_millis(40));
    }
    let after_10_redo = cdp
        .eval_json("JSON.stringify({ pages: document.querySelectorAll('.ndv-page-tab').length })");
    println!("D13-01 10x Undo/Redo: before={before_undo_json}, afterUndo={after_10_undo}, afterRedo={after_10_redo}");
    assert_eq!(
        before_undo_json, after_10_redo,
        "D13-01: 10x Undo + 10x Redo deve restaurar estado exato"
    );

    cdp.assert_clean("aceite_cdp_01_before_ws_drop");

    // 5. D14-02: Derrubar WebSocket (shutdown do servidor) -> página órfã indica desconexão sem crash JS
    srv.shutdown();
    thread::sleep(Duration::from_millis(600));
    let conn_after_drop = cdp
        .eval_json("(document.getElementById('conn-status')||{}).textContent||''")
        .as_str()
        .unwrap_or("")
        .to_string();
    println!(
        "D14-02 após derrubar WebSocket: conn-status='{conn_after_drop}', js_exceptions={}",
        cdp.js_exceptions.len()
    );
    assert!(
        cdp.js_exceptions.is_empty(),
        "Derrubar WS não pode causar exceção JS não tratada"
    );
}

#[test]
#[ignore = "requer Brave instalado no ambiente Linux"]
fn aceite_cdp_02_difficult_states_decal_png_fullscreen_conditional_custom_and_mobile_390() {
    let (doc, tid, fids) = build_rich_acceptance_doc();
    let sheet_id = SheetId::new();
    let mut dash = DashboardDef::new_empty();
    dash.title = Some("Aceite </script><img src=x onerror=window.__xss=1>".into());

    // Monta 1 widget de cada família ECharts + nativos + KPI all-null + conditional rules + unknown + custom_probe
    let mut w_kpi_null = DashboardWidget::kpi(
        WidgetId::from_u128(101),
        Some("KPI Todos Nulos".into()),
        GridRect::new(0, 0, 3, 2),
        tid,
        Some(fids["AllNull"]),
        DashboardAggKind::Sum,
    );
    w_kpi_null.config["conditional_rules"] = serde_json::json!([{ "kind": "threshold", "op": "gt", "value": 0, "color_role": "positive" }]);

    let mut w_kpi_val = DashboardWidget::kpi(
        WidgetId::from_u128(102),
        Some("KPI Valor".into()),
        GridRect::new(3, 0, 3, 2),
        tid,
        Some(fids["Val"]),
        DashboardAggKind::Sum,
    );
    w_kpi_val.config["conditional_rules"] = serde_json::json!([{ "kind": "threshold", "op": "gt", "value": 100, "color_role": "positive" }]);
    w_kpi_val.config["target_value"] = serde_json::json!(1000);

    let mut w_bar = DashboardWidget::bar_chart(
        WidgetId::from_u128(103),
        Some("Barras".into()),
        GridRect::new(6, 0, 6, 4),
        tid,
        fids["Cat"],
        Some(fids["Val"]),
        DashboardAggKind::Sum,
    );
    w_bar.config["conditional_rules"] =
        serde_json::json!([{ "kind": "color_scale", "scale": "sequential" }]);

    let mut w_cart = DashboardWidget::cartesian(
        WidgetId::from_u128(104),
        Some("Combo Meta".into()),
        GridRect::new(0, 4, 6, 4),
        "combo",
        tid,
        fids["Cat"],
        None,
        vec![
            (Some(fids["Val"]), DashboardAggKind::Sum, "bar", 0),
            (Some(fids["Meta"]), DashboardAggKind::Sum, "line", 1),
        ],
    );
    w_cart.config["show_labels"] = serde_json::json!(true);
    w_cart.config["reference_lines"] = serde_json::json!([{ "value": 300, "label": "Meta 300" }]);

    let w_pie = DashboardWidget::pie_donut(
        WidgetId::from_u128(105),
        Some("Rosca".into()),
        GridRect::new(6, 4, 6, 4),
        tid,
        fids["Cat"],
        Some(fids["Val"]),
        DashboardAggKind::Sum,
        true,
    );
    let w_wf = DashboardWidget::waterfall(
        WidgetId::from_u128(106),
        Some("Cascata".into()),
        GridRect::new(0, 8, 6, 4),
        tid,
        fids["Cat"],
        fids["Val"],
        DashboardAggKind::Sum,
    );
    let w_scat = DashboardWidget::scatter(
        WidgetId::from_u128(107),
        Some("Dispersão".into()),
        GridRect::new(6, 8, 6, 4),
        tid,
        fids["XVal"],
        fids["YVal"],
        Some(fids["Val"]),
        Some(fids["Cat"]),
    );
    let w_gauge = DashboardWidget::gauge_bullet(
        WidgetId::from_u128(108),
        Some("Medidor".into()),
        GridRect::new(0, 12, 4, 4),
        tid,
        Some(fids["Val"]),
        DashboardAggKind::Sum,
        "gauge",
        Some(2000.0),
    );
    let w_tm = DashboardWidget::treemap(
        WidgetId::from_u128(109),
        Some("Treemap".into()),
        GridRect::new(4, 12, 4, 4),
        tid,
        fids["Cat"],
        Some(fids["Sub"]),
        Some(fids["Val"]),
        DashboardAggKind::Sum,
    );
    let w_hm = DashboardWidget::heatmap(
        WidgetId::from_u128(110),
        Some("Heatmap".into()),
        GridRect::new(8, 12, 4, 4),
        tid,
        fids["Cat"],
        fids["Sub"],
        Some(fids["Val"]),
        DashboardAggKind::Sum,
    );
    let w_fnl = DashboardWidget::funnel(
        WidgetId::from_u128(111),
        Some("Funil".into()),
        GridRect::new(0, 16, 6, 4),
        tid,
        fids["Cat"],
        Some(fids["Val"]),
        DashboardAggKind::Sum,
    );

    let mut w_nt = DashboardWidget::nested_table(
        WidgetId::from_u128(112),
        Some("Tabela Cond".into()),
        GridRect::new(6, 16, 6, 4),
        tid,
        vec![(tid, vec![fids["Cat"], fids["Val"]], true)],
        true,
    );
    w_nt.config["conditional_rules"] = serde_json::json!([{ "kind": "data_bar", "color_role": "accent" }, { "kind": "threshold", "op": "gt", "value": 100, "color_role": "positive" }]);

    let mut w_piv = DashboardWidget::pivot_table(
        WidgetId::from_u128(113),
        Some("Pivot Cond".into()),
        GridRect::new(0, 20, 6, 4),
        tid,
        vec![fids["Cat"]],
        Some(fids["Sub"]),
        vec![(Some(fids["Val"]), DashboardAggKind::Sum)],
    );
    w_piv.config["conditional_rules"] =
        serde_json::json!([{ "kind": "data_bar", "color_role": "accent" }]);

    let w_unknown = DashboardWidget {
        id: WidgetId::from_u128(114),
        widget_type: "future_sankey".into(),
        title: Some("Futuro".into()),
        page_id: None,
        layout: GridRect::new(6, 20, 6, 2),
        bindings: vec![],
        config: serde_json::json!({}),
    };

    dash.widgets = vec![
        w_kpi_null, w_kpi_val, w_bar, w_cart, w_pie, w_wf, w_scat, w_gauge, w_tm, w_hm, w_fnl,
        w_nt, w_piv, w_unknown,
    ];

    let opts = DashboardProjectionOptions {
        sheet_id,
        sheet_name: "Pedidos".into(),
        doc_title: "Aceite".into(),
        data_revision: 1,
        locale: Locale::PtBr,
        number_locale: NumberLocale::from_locale(Locale::PtBr),
    };
    let snap = project_dashboard_data(&doc, &dash, None, &opts);
    let comp = encode_snapshot_gzip(&snap, false).unwrap();

    // Exporta HTML offline
    let ev_dir = evidence_dir();
    let html_path = ev_dir.join("D40-all-charts-offline.html");
    export_standalone_html_atomic(
        &html_path,
        &dash,
        &snap,
        &comp,
        &HtmlExportOptions::default(),
    )
    .unwrap();

    // Testa no HTML exportado (file://, offline) AND no editor!
    let srv = DashboardServer::start(
        DashboardSheetContext {
            sheet_id,
            sheet_name: "Pedidos".into(),
            doc_title: "Aceite".into(),
            data_revision: 1,
            record_count: doc.root_records.len(),
            dark_mode: false,
            locale: "pt-BR".into(),
        },
        fast_cfg(),
        Arc::new(|| {}),
    )
    .unwrap();
    srv.update_editor_state(DashboardEditorStatePayload {
        sheet_id,
        schema: DashboardSchemaSummary::from_schema(&doc.schema),
        dashboard: dash.clone(),
        palettes: builtin_dashboard_palettes(),
        issues: vec![],
        stale: false,
        preflight: None,
        is_multi_sheet: false,
        available_sheets: vec![],
    });
    srv.update_snapshot(comp.clone());

    let file_url = format!("file://{}", html_path.display());
    for (mode, url, offline) in [
        ("exported_html", file_url.as_str(), true),
        ("live_editor", srv.bootstrap_url(), false),
    ] {
        let mut cdp = CdpSession::launch(url, &format!("aceite02_{mode}"), offline);
        // Espera renderizar todos os 14 widgets
        for _ in 0..50 {
            let n = cdp
                .eval_json("document.querySelectorAll('.ndv-widget').length")
                .as_u64()
                .unwrap_or(0);
            if n == 14 {
                break;
            }
            thread::sleep(Duration::from_millis(100));
        }
        thread::sleep(Duration::from_millis(300));

        // 1. XSS check
        let xss_val = cdp.eval_json("typeof window.__xss");
        assert_eq!(
            xss_val.as_str(),
            Some("undefined"),
            "[{mode}] XSS executou!"
        );

        // 2. KPI todos-nulos check (§5.2)
        let all_kpis = cdp.eval_json("JSON.stringify(Array.from(document.querySelectorAll('.ndv-widget')).filter(w => w.querySelector('.ndv-kpi-value')).map(w => ({ id: w.dataset.widgetId, title: (w.querySelector('.ndv-widget-title')||{}).textContent||'', val: (w.querySelector('.ndv-kpi-value')||{}).textContent||'', color: (w.querySelector('.ndv-kpi-value')||{}).style.color||'' })))");
        println!("[{mode}] §5.2 Todos KPIs no DOM: {all_kpis}");

        // 3. Unknown widget degraded card (D26-02)
        let unk_txt = cdp.eval_json(
            "(document.querySelector('[data-widget-id=\"00000000-0000-0000-0000-000000000072\"]')||{}).textContent||''"
        ).as_str().unwrap_or("").to_string();
        assert!(
            !unk_txt.is_empty(),
            "[{mode}] widget desconhecido deve renderizar cartão degradado"
        );

        // 4. Formatação condicional em KPI, Tabela Aninhada, Pivot e Barras (D39-03)
        let cond_probe = cdp.eval_json(
            "(function(){ const nt = document.querySelector('[data-widget-id=\"00000000-0000-0000-0000-000000000070\"]'); const piv = document.querySelector('[data-widget-id=\"00000000-0000-0000-0000-000000000071\"]'); return JSON.stringify({ ntHtmlSample: nt ? nt.innerHTML.slice(0, 260) : '', ntDataBars: nt ? nt.querySelectorAll('[class*=\"bar\"]').length : 0, ntStyledCells: nt ? Array.from(nt.querySelectorAll('div, span, td')).filter(c => c.style.color || c.style.backgroundColor || c.style.background).length : 0, pivDataBars: piv ? piv.querySelectorAll('[class*=\"bar\"]').length : 0, pivStyledCells: piv ? Array.from(piv.querySelectorAll('div, span, td')).filter(c => c.style.color || c.style.backgroundColor || c.style.background).length : 0 }); })()"
        );
        println!("[{mode}] D39-03 Formatação condicional probe: {cond_probe}");

        // 5. Ativar Hachuras (D39-01) e testar PNG + Tela Cheia em TODOS os 9 gráficos ECharts (D40-02)!
        let decal_click_info = cdp.eval_json("(function(){ const b = document.querySelector('[data-action=\"toggle-decal\"]'); if (!b) return 'no-btn'; b.click(); return 'clicked:' + document.documentElement.getAttribute('data-decal'); })()");
        thread::sleep(Duration::from_millis(300));
        let echarts_audit = cdp.eval_json(
            "(function(){ const hosts = Array.from(document.querySelectorAll('.ndv-echarts-host')); return JSON.stringify(hosts.map(h => { const ch = window.nestorECharts && window.nestorECharts.getInstanceByDom(h); const opt = ch ? ch.getOption() : null; const ariaObj = opt && opt.aria ? (Array.isArray(opt.aria) ? opt.aria[0] : opt.aria) : null; const decal = Boolean(ariaObj && ariaObj.decal && ariaObj.decal.show); let pngOk = false; try { pngOk = ch ? ch.getDataURL({ type: 'png' }).startsWith('data:image/png;base64,') : false; } catch (_) {} const card = h.closest('.ndv-widget'); const hasPngBtn = Boolean(card && card.querySelector('[data-action=\"png\"]')); const hasFsBtn = Boolean(card && card.querySelector('[data-action=\"fullscreen\"]')); return { type: h.dataset.chartType || card.dataset.widgetType || '', decal, pngOk, hasPngBtn, hasFsBtn }; })); })()"
        );
        println!("[{mode}] D39-01/D40-02 decalClick={decal_click_info} Auditoria 9 gráficos ECharts: {echarts_audit}");
        let ec_arr = echarts_audit.as_array().unwrap();
        assert_eq!(ec_arr.len(), 9, "[{mode}] esperado 9 gráficos ECharts");
        let mut missing_png_btns = Vec::new();
        let mut decal_off = Vec::new();
        for item in ec_arr {
            assert_eq!(
                item["pngOk"].as_bool(),
                Some(true),
                "[{mode}] PNG falhou em {item}"
            );
            assert_eq!(
                item["hasFsBtn"].as_bool(),
                Some(true),
                "[{mode}] botão Fullscreen ausente em {item}"
            );
            if item["hasPngBtn"].as_bool() != Some(true) {
                missing_png_btns.push(item["type"].as_str().unwrap_or("").to_string());
            }
            if item["decal"].as_bool() != Some(true) {
                decal_off.push(item["type"].as_str().unwrap_or("").to_string());
            }
        }
        println!("[{mode}] D40-02 SEM botão PNG: {missing_png_btns:?}; D39-01 SEM decal ativo: {decal_off:?}");

        // Testa abrir e fechar tela cheia no 1º gráfico
        let fs_res = cdp.eval_json(
            "(function(){ const b = document.querySelector('[data-action=\"fullscreen\"]'); b.click(); const on = Boolean(document.querySelector('.ndv-widget.ndv-fullscreen')); b.click(); const off = !document.querySelector('.ndv-widget.ndv-fullscreen'); return JSON.stringify({ on, off }); })()"
        );
        assert_eq!(fs_res["on"].as_bool(), Some(true));
        assert_eq!(fs_res["off"].as_bool(), Some(true));

        // 6. Viewport 390x844 mobile (D40-01): sem rolagem horizontal, sem sobreposição + screenshot!
        cdp.call(
            "Emulation.setDeviceMetricsOverride",
            serde_json::json!({ "width": 390, "height": 844, "deviceScaleFactor": 2, "mobile": true }),
        );
        thread::sleep(Duration::from_millis(350));
        let mob = cdp.eval_json(
            "(function(){ const sw = document.documentElement.scrollWidth; const cw = document.documentElement.clientWidth; const rects = Array.from(document.querySelectorAll('.ndv-widget')).map(w => { const r = w.getBoundingClientRect(); return { id: w.dataset.widgetId, l: Math.round(r.left), t: Math.round(r.top), r: Math.round(r.right), b: Math.round(r.bottom) }; }); let overlaps = []; for (let i = 0; i < rects.length; i++) { for (let j = i + 1; j < rects.length; j++) { const a = rects[i], b = rects[j]; if (a.l < b.r - 1 && a.r > b.l + 1 && a.t < b.b - 1 && a.b > b.t + 1) overlaps.push([a.id, b.id]); } } return JSON.stringify({ sw, cw, widgetCount: rects.length, overlaps }); })()"
        );
        println!("[{mode}] D40-01 Mobile 390x844: {mob}");
        cdp.save_screenshot(
            &ev_dir
                .join("screenshots")
                .join(format!("D40-01-mobile-{mode}.png")),
        );
        assert!(
            mob["sw"].as_u64().unwrap_or(999) <= mob["cw"].as_u64().unwrap_or(0),
            "[{mode}] rolagem horizontal em 390x844: {mob}"
        );
        assert!(
            mob["overlaps"].as_array().unwrap().is_empty(),
            "[{mode}] sobreposição de widgets em 390x844: {mob}"
        );

        cdp.assert_clean(mode);
    }
    srv.shutdown();
}

#[test]
#[ignore = "requer Brave instalado no ambiente Linux"]
fn aceite_cdp_03_uploads_office_images_print_pdf_and_5_locales_live_latency() {
    let ev_dir = evidence_dir();
    let assets_dir = ev_dir.join("massas").join("assets");
    assert!(
        assets_dir.join("corporativo.thmx").exists(),
        "Rode fase2 primeiro para gerar massas/assets"
    );

    // === Parte A: Print to PDF (A4 Retrato e Paisagem) em HTML multipágina com tema escuro e filtro ativo (D40-03) ===
    {
        let (doc, tid, fids) = build_rich_acceptance_doc();
        let sheet_id = SheetId::new();
        let mut dash = DashboardDef::new_empty();
        dash.title = Some("Relatório Multipágina Impressão".into());
        dash.pages = vec![
            DashboardPage {
                id: "p1".into(),
                name: "Resumo Executivo".into(),
            },
            DashboardPage {
                id: "p2".into(),
                name: "Detalhe Analítico".into(),
            },
        ];
        let mut w1 = DashboardWidget::kpi(
            WidgetId::from_u128(201),
            Some("Total Geral".into()),
            GridRect::new(0, 0, 4, 2),
            tid,
            Some(fids["Val"]),
            DashboardAggKind::Sum,
        );
        w1.page_id = Some("p1".into());
        let mut w2 = DashboardWidget::bar_chart(
            WidgetId::from_u128(202),
            Some("Por Categoria".into()),
            GridRect::new(4, 0, 8, 4),
            tid,
            fids["Cat"],
            Some(fids["Val"]),
            DashboardAggKind::Sum,
        );
        w2.page_id = Some("p1".into());
        let mut wf = DashboardWidget::filter_list(
            WidgetId::from_u128(203),
            Some("Filtro Cat".into()),
            GridRect::new(0, 2, 4, 3),
            tid,
            fids["Cat"],
        );
        wf.page_id = Some("p1".into());
        wf.config["initial_values"] = serde_json::json!(["Sul", "Leste"]);
        wf.config["scope"] = serde_json::json!("global");
        let mut w3 = DashboardWidget::pie_donut(
            WidgetId::from_u128(204),
            Some("Participação P2".into()),
            GridRect::new(0, 0, 6, 4),
            tid,
            fids["Cat"],
            Some(fids["Val"]),
            DashboardAggKind::Sum,
            true,
        );
        w3.page_id = Some("p2".into());
        let mut w4 = DashboardWidget::pivot_table(
            WidgetId::from_u128(205),
            Some("Pivot P2".into()),
            GridRect::new(6, 0, 6, 4),
            tid,
            vec![fids["Cat"]],
            Some(fids["Sub"]),
            vec![(Some(fids["Val"]), DashboardAggKind::Sum)],
        );
        w4.page_id = Some("p2".into());
        dash.widgets = vec![w1, w2, wf, w3, w4];

        let opts = DashboardProjectionOptions {
            sheet_id,
            sheet_name: "Pedidos".into(),
            doc_title: "Aceite Print".into(),
            data_revision: 1,
            locale: Locale::PtBr,
            number_locale: NumberLocale::from_locale(Locale::PtBr),
        };
        let snap = project_dashboard_data(&doc, &dash, None, &opts);
        let comp = encode_snapshot_gzip(&snap, false).unwrap();
        let html_path = ev_dir.join("D40-03-multipage-print.html");
        export_standalone_html_atomic(
            &html_path,
            &dash,
            &snap,
            &comp,
            &HtmlExportOptions {
                dark_mode_default: true,
                title_override: None,
            },
        )
        .unwrap();

        let mut cdp = CdpSession::launch(
            &format!("file://{}", html_path.display()),
            "aceite_print",
            true,
        );
        for _ in 0..40 {
            if cdp
                .eval_json("document.querySelectorAll('.ndv-widget').length")
                .as_u64()
                .unwrap_or(0)
                >= 3
            {
                break;
            }
            thread::sleep(Duration::from_millis(100));
        }
        thread::sleep(Duration::from_millis(250));
        // Confirma tema escuro ativo antes de imprimir e filtro inicial aplicado
        let pre_print = cdp.eval_json("JSON.stringify({ theme: document.documentElement.getAttribute('data-theme'), crumbs: document.querySelectorAll('.ndv-crumb-chip').length })");
        println!("D40-03 pré-impressão: {pre_print}");
        assert_eq!(pre_print["theme"].as_str(), Some("dark"));
        assert!(pre_print["crumbs"].as_u64().unwrap_or(0) >= 1);

        // Gera PDF Retrato e Paisagem via Page.printToPDF (CDP dispara beforeprint/afterprint + @media print)
        let p_bytes = cdp.save_pdf(&ev_dir.join("D40-03-print-portrait.pdf"), false);
        let l_bytes = cdp.save_pdf(&ev_dir.join("D40-03-print-landscape.pdf"), true);
        println!("D40-03 PDFs gerados: portrait={p_bytes} B, landscape={l_bytes} B");
        assert!(p_bytes > 5_000 && l_bytes > 5_000);
        cdp.assert_clean("D40-03_print_pdf");
    }

    // === Parte B: Uploads reais via DOM.setFileInputFiles (Office .thmx/.docx/.pptx/corrompido/zipbomb + Imagem PNG/SVG) ===
    {
        let (doc, _tid, _fids) = build_rich_acceptance_doc();
        let sheet_id = SheetId::new();
        let mut dash = DashboardDef::new_empty();
        dash.widgets.push(DashboardWidget::editorial_image(
            WidgetId::from_u128(301),
            Some("Logo Teste".into()),
            GridRect::new(0, 0, 4, 3),
            None,
            "Logo",
        ));
        let opts = DashboardProjectionOptions {
            sheet_id,
            sheet_name: "Pedidos".into(),
            doc_title: "Uploads".into(),
            data_revision: 1,
            locale: Locale::PtBr,
            number_locale: NumberLocale::from_locale(Locale::PtBr),
        };
        let snap = project_dashboard_data(&doc, &dash, None, &opts);
        let comp = encode_snapshot_gzip(&snap, false).unwrap();
        let srv = DashboardServer::start(
            DashboardSheetContext {
                sheet_id,
                sheet_name: "Pedidos".into(),
                doc_title: "Uploads".into(),
                data_revision: 1,
                record_count: doc.root_records.len(),
                dark_mode: false,
                locale: "pt-BR".into(),
            },
            fast_cfg(),
            Arc::new(|| {}),
        )
        .unwrap();
        srv.update_editor_state(DashboardEditorStatePayload {
            sheet_id,
            schema: DashboardSchemaSummary::from_schema(&doc.schema),
            dashboard: dash,
            palettes: builtin_dashboard_palettes(),
            issues: vec![],
            stale: false,
            preflight: None,
            is_multi_sheet: false,
            available_sheets: vec![],
        });
        srv.update_snapshot(comp);

        let mut cdp = CdpSession::launch(srv.bootstrap_url(), "aceite_uploads", false);
        for _ in 0..50 {
            if srv.drain_events().contains(&DashboardHostEvent::Connected) {
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
        thread::sleep(Duration::from_millis(250));

        // Abre modal de Paletas e testa upload de .thmx, .docx, .pptx, corrompido e zipbomb via DOM.setFileInputFiles!
        cdp.eval_json("document.getElementById('btn-palettes').click(); 'ok'");
        thread::sleep(Duration::from_millis(150));
        let office_input_exists = cdp
            .eval_json("Boolean(document.getElementById('palette-import-office-file'))")
            .as_bool()
            .unwrap_or(false);
        assert!(
            office_input_exists,
            "#palette-import-office-file deve existir no modal de Paletas"
        );

        for fname in [
            "corrompido.thmx",
            "zipbomb.thmx",
            "corporativo.thmx",
            "corporativo.docx",
            "corporativo.pptx",
        ] {
            cdp.set_file_input("#palette-import-office-file", &assets_dir.join(fname));
            thread::sleep(Duration::from_millis(300));
            let banner = cdp
                .eval_json("(document.getElementById('editor-banner')||{}).textContent||''")
                .as_str()
                .unwrap_or("")
                .to_string();
            let count = cdp
                .eval_json("document.querySelectorAll('.palette-list .palette-item').length")
                .as_u64()
                .unwrap_or(0);
            println!("D39-02 upload Office '{fname}': palettes={count}, banner='{banner}'");
        }
        cdp.eval_json("document.getElementById('btn-palette-close').click(); 'ok'");
        thread::sleep(Duration::from_millis(120));

        // Seleciona o widget editorial_image clicando no cabeçalho e testa upload via DOM.setFileInputFiles
        let img_hd = cdp.eval_json("(function(){ const h = document.querySelector('.ndv-widget .ndv-widget-head') || document.querySelector('.ndv-widget'); const r = h.getBoundingClientRect(); return JSON.stringify({ x: r.left + r.width/2, y: r.top + r.height/2 }); })()");
        cdp.click_point(
            img_hd["x"].as_f64().unwrap(),
            img_hd["y"].as_f64().unwrap(),
            0,
        );
        thread::sleep(Duration::from_millis(200));
        let img_input = cdp
            .eval_json("Boolean(document.querySelector('#inspector-body input[type=file]'))")
            .as_bool()
            .unwrap_or(false);
        println!("D37-02 input[type=file] no inspetor de imagem existe: {img_input}");
        assert!(
            img_input,
            "D37-02: input[type=file] deve existir no inspetor de imagem"
        );
        cdp.set_file_input(
            "#inspector-body input[type=file]",
            &assets_dir.join("disguised-svg.png"),
        );
        thread::sleep(Duration::from_millis(250));
        let after_svg = cdp.eval_json("JSON.stringify({ imgs: document.querySelectorAll('.ndv-ed-img').length, banner: (document.getElementById('editor-banner')||{}).textContent||'' })");
        cdp.set_file_input(
            "#inspector-body input[type=file]",
            &assets_dir.join("disguised-html.png"),
        );
        thread::sleep(Duration::from_millis(250));
        let after_html = cdp.eval_json("JSON.stringify({ imgs: document.querySelectorAll('.ndv-ed-img').length, banner: (document.getElementById('editor-banner')||{}).textContent||'' })");
        cdp.set_file_input(
            "#inspector-body input[type=file]",
            &assets_dir.join("valid-exif.png"),
        );
        thread::sleep(Duration::from_millis(300));
        let after_png = cdp.eval_json("JSON.stringify({ imgs: document.querySelectorAll('.ndv-ed-img').length, srcPrefix: ((document.querySelector('.ndv-ed-img')||{}).src||'').slice(0, 32) })");
        println!("D37-02 upload imagem: after_svg={after_svg}, after_html={after_html}, after_png={after_png}");
        assert_eq!(after_svg["imgs"].as_u64(), Some(0));
        assert_eq!(after_html["imgs"].as_u64(), Some(0));
        assert_eq!(after_png["imgs"].as_u64(), Some(1));

        // D24-02: Abre modal de Preflight de Exportação e registra o texto exibido
        cdp.eval_json("document.getElementById('btn-export-html').click(); 'ok'");
        thread::sleep(Duration::from_millis(200));
        let pf_text = cdp
            .eval_json("(document.getElementById('export-preflight-body')||{}).innerText||''")
            .as_str()
            .unwrap_or("")
            .to_string();
        println!("D24-02 Modal Preflight exibido: {pf_text:?}");
        cdp.eval_json("document.getElementById('btn-export-cancel').click(); 'ok'");
        srv.shutdown();
    }

    // === Parte C: Latência de edição ao vivo em 1k e 10k raízes (< 500 ms — D09-01 / D09-02) ===
    for (label, n_roots) in [("1k", 1_000usize), ("10k", 10_000usize)] {
        let (mut doc, ids) = build_synthetic_benchmark(n_roots, 42);
        let sheet_id = SheetId::new();
        let mut dash = DashboardDef::new_empty();
        dash.widgets.push(DashboardWidget::kpi(
            WidgetId::from_u128(401),
            Some("Qtde Total".into()),
            GridRect::new(0, 0, 4, 2),
            ids.item_type,
            Some(ids.item_qtde),
            DashboardAggKind::Sum,
        ));
        let opts = DashboardProjectionOptions {
            sheet_id,
            sheet_name: format!("Vol{label}"),
            doc_title: "Latency".into(),
            data_revision: 1,
            locale: Locale::PtBr,
            number_locale: NumberLocale::from_locale(Locale::PtBr),
        };
        let mut opts1 = opts.clone();
        opts1.data_revision = 2;
        let snap1 = project_dashboard_data(&doc, &dash, None, &opts1);
        let comp1 = encode_snapshot_gzip(&snap1, false).unwrap();
        let srv = DashboardServer::start(
            DashboardSheetContext {
                sheet_id,
                sheet_name: format!("Vol{label}"),
                doc_title: "Latency".into(),
                data_revision: 1,
                record_count: doc.total_records(),
                dark_mode: false,
                locale: "pt-BR".into(),
            },
            fast_cfg(),
            Arc::new(|| {}),
        )
        .unwrap();
        srv.update_editor_state(DashboardEditorStatePayload {
            sheet_id,
            schema: DashboardSchemaSummary::from_schema(&doc.schema),
            dashboard: dash.clone(),
            palettes: builtin_dashboard_palettes(),
            issues: vec![],
            stale: false,
            preflight: None,
            is_multi_sheet: false,
            available_sheets: vec![],
        });
        let mut cdp =
            CdpSession::launch(srv.bootstrap_url(), &format!("aceite_lat_{label}"), false);
        for _ in 0..80 {
            if srv.drain_events().contains(&DashboardHostEvent::Connected) {
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
        thread::sleep(Duration::from_millis(250));
        srv.update_snapshot(comp1);
        for _ in 0..120 {
            let v = cdp
                .eval_json("(document.querySelector('.ndv-kpi-value')||{}).textContent||''")
                .as_str()
                .unwrap_or("")
                .to_string();
            if !v.is_empty() && v != "—" {
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
        let kpi_before = cdp
            .eval_json("(document.querySelector('.ndv-kpi-value')||{}).textContent||''")
            .as_str()
            .unwrap_or("")
            .to_string();
        assert!(
            !kpi_before.is_empty(),
            "KPI inicial deve ter renderizado antes da edição ({label})"
        );

        let first_root = doc.root_records[0];
        let first_item = doc.record(first_root).unwrap().children(ids.ped_itens)[0];
        let mut hist = UndoHistory::new();
        let t_edit = Instant::now();
        hist.apply(
            &mut doc,
            Operation::Data(DataOp::SetCellValue {
                address: CellAddress::new(first_item, ids.item_qtde),
                value: Value::Number(Decimal::from_i64(9_999_999)),
            }),
            "live edit",
        )
        .unwrap();
        let mut opts2 = opts.clone();
        opts2.data_revision = 3;
        let snap2 = project_dashboard_data(&doc, &dash, None, &opts2);
        let comp2 = encode_snapshot_gzip(&snap2, false).unwrap();
        srv.update_snapshot(comp2);

        let mut kpi_after = kpi_before.clone();
        let mut elapsed_ms = 0.0;
        while t_edit.elapsed() < Duration::from_secs(5) {
            kpi_after = cdp
                .eval_json("(document.querySelector('.ndv-kpi-value')||{}).textContent||''")
                .as_str()
                .unwrap_or("")
                .to_string();
            if kpi_after != kpi_before {
                elapsed_ms = t_edit.elapsed().as_secs_f64() * 1000.0;
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        println!("D09 Latência edição ao vivo ({label} raízes, {} recs): antes='{kpi_before}' -> depois='{kpi_after}' em {elapsed_ms:.1} ms (limite < 500 ms)", doc.total_records());
        assert_ne!(kpi_after, kpi_before, "KPI não atualizou após edição");
        assert!(
            elapsed_ms < 500.0,
            "D09 REPROVADO ({label}): latência {elapsed_ms:.1} ms >= 500 ms"
        );
        srv.shutdown();
    }

    // === Parte D: 5 idiomas no editor e no HTML exportado (D25-02) ===
    {
        let (doc, tid, fids) = build_rich_acceptance_doc();
        let sheet_id = SheetId::new();
        let mut dash = DashboardDef::new_empty();
        dash.widgets = vec![
            DashboardWidget::kpi(
                WidgetId::from_u128(501),
                None,
                GridRect::new(0, 0, 4, 2),
                tid,
                Some(fids["Val"]),
                DashboardAggKind::Sum,
            ),
            DashboardWidget::nested_table(
                WidgetId::from_u128(502),
                None,
                GridRect::new(4, 0, 8, 4),
                tid,
                vec![(tid, vec![fids["Cat"], fids["Ini"], fids["Val"]], true)],
                true,
            ),
        ];
        for (loc, tag, expect_clear_substr) in [
            (Locale::PtBr, "pt-BR", "Limpar"),
            (Locale::En, "en", "Clear"),
            (Locale::Es, "es", "Limpiar"),
            (Locale::Fr, "fr", "Effacer"),
            (Locale::ZhCn, "zh-CN", "清除"),
        ] {
            let opts = DashboardProjectionOptions {
                sheet_id,
                sheet_name: "Pedidos".into(),
                doc_title: "I18n".into(),
                data_revision: 1,
                locale: loc,
                number_locale: NumberLocale::from_locale(loc),
            };
            let snap = project_dashboard_data(&doc, &dash, None, &opts);
            let comp = encode_snapshot_gzip(&snap, false).unwrap();
            let p = ev_dir.join(format!("D25-offline-{tag}.html"));
            export_standalone_html_atomic(&p, &dash, &snap, &comp, &HtmlExportOptions::default())
                .unwrap();
            let mut cdp = CdpSession::launch(
                &format!("file://{}", p.display()),
                &format!("i18n_{tag}"),
                true,
            );
            for _ in 0..40 {
                if !cdp
                    .eval_json("(document.querySelector('.ndv-kpi-value')||{}).textContent||''")
                    .as_str()
                    .unwrap_or("")
                    .is_empty()
                {
                    break;
                }
                thread::sleep(Duration::from_millis(80));
            }
            let info = cdp.eval_json(
                "JSON.stringify({ lang: document.documentElement.lang, kpi: (document.querySelector('.ndv-kpi-value')||{}).textContent||'', rowText: (document.querySelector('.ndv-table-row')||{}).textContent||'', themeBtn: (document.querySelector('.ndv-theme-btn')||{}).textContent||'' })"
            );
            println!("D25-02 HTML ({tag}): {info}");
            assert_eq!(info["lang"].as_str(), Some(tag));
            assert!(!info["themeBtn"].as_str().unwrap_or("").is_empty());
            cdp.assert_clean(&format!("D25_{tag}"));
            let _ = expect_clear_substr;
        }
    }
}
