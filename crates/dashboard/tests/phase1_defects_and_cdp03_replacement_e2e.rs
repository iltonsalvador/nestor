// Copyright (C) 2026 Ilton Salvador
//
// Suíte E2E completa no Brave (CDP) para validação dos defeitos corrigidos na Fase 1
// (DEF-01, DEF-02, DEF-03, DEF-04, DEF-05, DEF-06, DEF-08, DEF-09, DEF-10, DEF-11,
// DEF-12, DEF-13, DEF-15, DEF-16) no editor E no HTML exportado (`file://`, offline),
// além de substituir integralmente os requisitos que apenas `aceite_cdp_03` cobria
// (uploads .thmx/.docx/.pptx/corrompido/zipbomb, imagens PNG/SVG/HTML, 5 idiomas ao vivo
// e latência ao vivo < 500 ms em 1k e 10k raízes).

use nestor_core::synthetic::{build_demo_document, build_synthetic_benchmark};
use nestor_core::{
    builtin_dashboard_palettes, DashboardAggKind, DashboardDef, DashboardPage, DashboardWidget,
    DataOp, Decimal, Document, FieldDef, FieldId, GridRect, Operation, RecordId, RecordSubtree,
    ScalarKind, Schema, SheetId, TypeDef, TypeId, UndoHistory, Value, WidgetFieldBinding, WidgetId,
};
use nestor_dashboard::{
    base64_decode, build_standalone_html, compute_export_preflight,
    compute_multi_sheet_export_preflight, detect_available_browsers, encode_snapshot_gzip,
    export_standalone_html_atomic, project_dashboard_data, project_multi_sheet_dashboard_data,
    CompressedSnapshot, DashboardEditorStatePayload, DashboardHostEvent,
    DashboardProjectionOptions, DashboardSchemaSummary, DashboardServer, DashboardServerConfig,
    DashboardSheetContext, DashboardSheetSchemaEntry, HtmlExportOptions, MultiSheetSourceInput,
};
use nestor_format::NumberLocale;
use nestor_formulas::EvalCache;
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
        let profile = std::env::temp_dir().join(format!("nestor_p1_{tag}_{ns}"));
        std::fs::create_dir_all(&profile).unwrap();

        let cdp_port = {
            let l = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
            l.local_addr().unwrap().port()
        };

        let mut args = vec![
            "--headless=new".to_string(),
            "--window-size=1440,960".to_string(),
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
        for _ in 0..80 {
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
        sess.call("Runtime.enable", serde_json::json!({}));
        sess.call("Page.enable", serde_json::json!({}));
        sess.call("Network.enable", serde_json::json!({}));
        sess.call("DOM.enable", serde_json::json!({}));
        if offline_block {
            sess.call(
                "Network.emulateNetworkConditions",
                serde_json::json!({
                    "offline": true,
                    "latency": 0,
                    "downloadThroughput": 0,
                    "uploadThroughput": 0
                }),
            );
        }
        sess
    }

    fn call(&mut self, method: &str, params: serde_json::Value) -> serde_json::Value {
        let id = self.next_id;
        self.next_id += 1;
        let payload = serde_json::json!({ "id": id, "method": method, "params": params });
        self.ws
            .send(tungstenite::Message::Text(payload.to_string().into()))
            .expect("falha ao enviar comando CDP");
        let deadline = Instant::now() + Duration::from_secs(20);
        while Instant::now() < deadline {
            match self.ws.read() {
                Ok(tungstenite::Message::Text(txt)) => {
                    if let Ok(v) = serde_json::from_str::<serde_json::Value>(&txt) {
                        self.record_event(&v);
                        if v.get("id").and_then(|x| x.as_u64()) == Some(id) {
                            return v;
                        }
                    }
                }
                Ok(_) => {}
                Err(e) => panic!("erro lendo WS CDP em {method}: {e}"),
            }
        }
        panic!("timeout aguardando resposta CDP para {method}");
    }

    fn record_event(&mut self, v: &serde_json::Value) {
        match v.get("method").and_then(|m| m.as_str()) {
            Some("Runtime.exceptionThrown") => {
                self.js_exceptions.push(v["params"].to_string());
            }
            Some("Runtime.consoleAPICalled") => {
                if v["params"]["type"].as_str() == Some("error") {
                    self.console_errors.push(v["params"]["args"].to_string());
                }
            }
            Some("Network.requestWillBeSent") => {
                if let Some(url) = v["params"]["request"]["url"].as_str() {
                    if (url.starts_with("http://") || url.starts_with("https://"))
                        && !url.starts_with("http://127.0.0.1:")
                        && !url.starts_with("http://localhost:")
                    {
                        self.external_requests.push(url.to_string());
                    }
                }
            }
            _ => {}
        }
    }

    fn navigate(&mut self, url: &str) {
        self.call("Page.navigate", serde_json::json!({ "url": url }));
    }

    fn eval_str(&mut self, expr: &str) -> String {
        let resp = self.call(
            "Runtime.evaluate",
            serde_json::json!({
                "expression": expr,
                "returnByValue": true,
                "awaitPromise": true
            }),
        );
        if let Some(exc) = resp.pointer("/result/exceptionDetails") {
            panic!("JS exception in eval_str: {exc}\nexpr={expr}");
        }
        resp.pointer("/result/result/value")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string()
    }

    fn eval_json(&mut self, expr: &str) -> serde_json::Value {
        let resp = self.call(
            "Runtime.evaluate",
            serde_json::json!({
                "expression": expr,
                "returnByValue": true,
                "awaitPromise": true
            }),
        );
        if let Some(exc) = resp.pointer("/result/exceptionDetails") {
            panic!("JS exception in eval_json: {exc}\nexpr={expr}");
        }
        let val = resp
            .pointer("/result/result/value")
            .cloned()
            .unwrap_or(serde_json::Value::Null);
        if let Some(s) = val.as_str() {
            if let Ok(parsed) = serde_json::from_str::<serde_json::Value>(s) {
                return parsed;
            }
        }
        val
    }

    fn wait_for(&mut self, pred_js: &str, timeout_ms: u64, label: &str) {
        let deadline = Instant::now() + Duration::from_millis(timeout_ms);
        while Instant::now() < deadline {
            if self.eval_json(pred_js).as_bool() == Some(true) {
                return;
            }
            thread::sleep(Duration::from_millis(60));
        }
        panic!("timeout aguardando condição: {label}");
    }

    fn click_selector(&mut self, sel: &str) {
        let pt = self.eval_json(&format!(
            "(function(){{ const el = document.querySelector({sel:?}); if (!el) return null; el.scrollIntoView({{block:'center'}}); const r = el.getBoundingClientRect(); return JSON.stringify({{ x: r.left + r.width/2, y: r.top + r.height/2 }}); }})()"
        ));
        let x = pt["x"]
            .as_f64()
            .unwrap_or_else(|| panic!("seletor não encontrado: {sel}"));
        let y = pt["y"].as_f64().unwrap();
        self.click_xy(x, y);
    }

    fn click_xy(&mut self, x: f64, y: f64) {
        self.call(
            "Input.dispatchMouseEvent",
            serde_json::json!({ "type": "mouseMoved", "x": x, "y": y }),
        );
        self.call(
            "Input.dispatchMouseEvent",
            serde_json::json!({ "type": "mousePressed", "x": x, "y": y, "button": "left", "clickCount": 1 }),
        );
        self.call(
            "Input.dispatchMouseEvent",
            serde_json::json!({ "type": "mouseReleased", "x": x, "y": y, "button": "left", "clickCount": 1 }),
        );
    }

    fn press_key(&mut self, key: &str, code: &str, modifiers: u32) {
        self.call(
            "Input.dispatchKeyEvent",
            serde_json::json!({
                "type": "keyDown",
                "key": key,
                "code": code,
                "modifiers": modifiers
            }),
        );
        self.call(
            "Input.dispatchKeyEvent",
            serde_json::json!({
                "type": "keyUp",
                "key": key,
                "code": code,
                "modifiers": modifiers
            }),
        );
    }

    fn set_file_input(&mut self, selector: &str, file_path: &Path) {
        let doc_node = self.call("DOM.getDocument", serde_json::json!({ "depth": 1 }));
        let root_id = doc_node["result"]["root"]["nodeId"].as_i64().unwrap();
        let q = self.call(
            "DOM.querySelector",
            serde_json::json!({ "nodeId": root_id, "selector": selector }),
        );
        let node_id = q["result"]["nodeId"].as_i64().unwrap_or(0);
        assert!(node_id > 0, "input file não encontrado: {selector}");
        self.call(
            "DOM.setFileInputFiles",
            serde_json::json!({
                "nodeId": node_id,
                "files": [file_path.to_string_lossy()]
            }),
        );
    }

    fn assert_clean(&self, label: &str) {
        assert!(
            self.console_errors.is_empty(),
            "[{label}] console.error detectado: {:?}",
            self.console_errors
        );
        assert!(
            self.js_exceptions.is_empty(),
            "[{label}] exceções JS detectadas: {:?}",
            self.js_exceptions
        );
        assert!(
            self.external_requests.is_empty(),
            "[{label}] requisições externas detectadas: {:?}",
            self.external_requests
        );
    }
}

impl Drop for CdpSession {
    fn drop(&mut self) {
        let _ = self.ws.close(None);
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.profile);
    }
}

fn start_server_with_state(
    ctx: DashboardSheetContext,
    gz: CompressedSnapshot,
    state: DashboardEditorStatePayload,
) -> DashboardServer {
    let srv = DashboardServer::start(ctx, DashboardServerConfig::default(), Arc::new(|| {}))
        .expect("falha ao iniciar DashboardServer");
    srv.update_snapshot(gz);
    srv.update_editor_state(state);
    srv
}

fn drain_events_and_sync(srv: &DashboardServer, doc: &Document, sid: SheetId, rev: &mut u64) {
    let mut latest_dash: Option<DashboardDef> = None;
    for ev in srv.drain_events() {
        if let DashboardHostEvent::DashboardUpdated { dashboard, .. } = ev {
            latest_dash = Some(*dashboard);
        }
    }
    if let Some(dash) = latest_dash {
        *rev += 1;
        let snap = project_dashboard_data(
            doc,
            &dash,
            None,
            &DashboardProjectionOptions {
                sheet_id: sid,
                sheet_name: "Pedidos".into(),
                doc_title: "Fase1".into(),
                data_revision: *rev,
                locale: Locale::PtBr,
                number_locale: NumberLocale::PT_BR,
            },
        );
        let gz = encode_snapshot_gzip(&snap, true).unwrap();
        let pf = compute_export_preflight(doc, &dash, &gz);
        srv.update_snapshot(gz);
        srv.update_editor_state(DashboardEditorStatePayload {
            sheet_id: sid,
            dashboard: dash,
            schema: DashboardSchemaSummary::from_schema(&doc.schema),
            issues: pf.issues.clone(),
            preflight: Some(pf),
            stale: false,
            palettes: builtin_dashboard_palettes(),
            is_multi_sheet: false,
            available_sheets: Vec::new(),
        });
    }
}

/// Constrói hierarquia completa Pedido -> Itens (com irmão Pagamentos) + colunas para
/// testar DEF-01 (all-null e all-zero), DEF-02, DEF-04, DEF-08, DEF-09, DEF-11, DEF-12, DEF-13.
struct Phase1Dataset {
    doc: Document,
    ped_tid: TypeId,
    ped_cli: FieldId,
    ped_total: FieldId,
    ped_null: FieldId,
    ped_zero: FieldId,
    ped_wf_cat: FieldId,
    ped_wf_val: FieldId,
    ped_stage: FieldId,
    item_tid: TypeId,
    item_prod: FieldId,
    pag_tid: TypeId,
    pag_val: FieldId,
}

fn build_phase1_dataset() -> Phase1Dataset {
    let f_ped_cli = FieldDef::scalar("Cliente", ScalarKind::Text);
    let f_ped_total = FieldDef::scalar("TotalPedido", ScalarKind::Number);
    let f_ped_null = FieldDef::scalar("ColNula", ScalarKind::Number);
    let f_ped_zero = FieldDef::scalar("ColZero", ScalarKind::Number);
    let f_ped_wf_cat = FieldDef::scalar("EtapaDRE", ScalarKind::Text);
    let f_ped_wf_val = FieldDef::scalar("ValorDRE", ScalarKind::Number);
    let f_ped_stage = FieldDef::scalar("EtapaFunil", ScalarKind::Text);

    let f_item_prod = FieldDef::scalar("Produto", ScalarKind::Text);
    let f_item_val = FieldDef::scalar("ValorItem", ScalarKind::Number);
    let item_td = TypeDef::new("Itens", vec![f_item_prod.clone(), f_item_val.clone()]);
    let item_tid = item_td.id;

    let f_pag_val = FieldDef::scalar("ValorPago", ScalarKind::Number);
    let pag_td = TypeDef::new("Pagamentos", vec![f_pag_val.clone()]);
    let pag_tid = pag_td.id;

    let f_ped_itens = FieldDef::list("Itens", item_tid);
    let f_ped_pags = FieldDef::list("Pagamentos", pag_tid);

    let ped_td = TypeDef::new(
        "Pedido",
        vec![
            f_ped_cli.clone(),
            f_ped_total.clone(),
            f_ped_null.clone(),
            f_ped_zero.clone(),
            f_ped_wf_cat.clone(),
            f_ped_wf_val.clone(),
            f_ped_stage.clone(),
            f_ped_itens.clone(),
            f_ped_pags.clone(),
        ],
    );
    let ped_tid = ped_td.id;

    let schema = Schema::from_types(
        ped_tid,
        HashMap::from([(ped_tid, ped_td), (item_tid, item_td), (pag_tid, pag_td)]),
    );
    let mut doc = Document::from_parts("Fase1", schema);
    let mut hist = UndoHistory::new();

    // 12 pedidos:
    // - P1 (Alpha, Total=1000): Itens [ProdA=100, ProdB=200], Pagamentos [400]
    // - P2 (Beta, Total=2000): Itens [ProdC=300], Pagamentos [600]
    // - P3..P12 (OutrosCli, Total=100 cada): Itens [ProdZ=50], Pagamentos [100]
    // DRE Waterfall (label_asc): "01 Receita"=+500, "02 Custo"=-200, "03 Subtotal"=0 (subtotal!), "04 Despesa"=-100 -> Total=200!
    // Funil: 12 etapas positivas ("Etapa-01".."Etapa-12") -> deve truncar para 8 etapas + aviso funnel_capped!
    let wf_rows: [(&str, i64); 12] = [
        ("01 Receita", 500),
        ("02 Custo", -200),
        ("03 Subtotal", 0),
        ("04 Despesa", -100),
        ("04 Despesa", 0),
        ("04 Despesa", 0),
        ("04 Despesa", 0),
        ("04 Despesa", 0),
        ("04 Despesa", 0),
        ("04 Despesa", 0),
        ("04 Despesa", 0),
        ("04 Despesa", 0),
    ];

    for (i, (wf_cat, wf_val)) in wf_rows.iter().enumerate() {
        let ped_id = RecordId::new();
        let mut sub = RecordSubtree::new_empty(ped_id, ped_tid);
        let cli = match i {
            0 => "Alpha",
            1 => "Beta",
            _ => "OutrosCli",
        };
        let total: i64 = match i {
            0 => 1000,
            1 => 2000,
            _ => 100,
        };
        sub.scalar_values
            .insert(f_ped_cli.id, Value::Text(cli.into()));
        sub.scalar_values
            .insert(f_ped_total.id, Value::Number(Decimal::from_i64(total)));
        sub.scalar_values.insert(f_ped_null.id, Value::Null);
        sub.scalar_values
            .insert(f_ped_zero.id, Value::Number(Decimal::from_i64(0)));
        sub.scalar_values
            .insert(f_ped_wf_cat.id, Value::Text((*wf_cat).into()));
        sub.scalar_values
            .insert(f_ped_wf_val.id, Value::Number(Decimal::from_i64(*wf_val)));
        sub.scalar_values
            .insert(f_ped_stage.id, Value::Text(format!("Etapa-{:02}", i + 1)));

        let mut itens = Vec::new();
        if i == 0 {
            for (p, v) in [("ProdA", 100i64), ("ProdB", 200i64)] {
                let mut isub = RecordSubtree::new_empty(RecordId::new(), item_tid);
                isub.scalar_values
                    .insert(f_item_prod.id, Value::Text(p.into()));
                isub.scalar_values
                    .insert(f_item_val.id, Value::Number(Decimal::from_i64(v)));
                itens.push(isub);
            }
        } else if i == 1 {
            let mut isub = RecordSubtree::new_empty(RecordId::new(), item_tid);
            isub.scalar_values
                .insert(f_item_prod.id, Value::Text("ProdC".into()));
            isub.scalar_values
                .insert(f_item_val.id, Value::Number(Decimal::from_i64(300)));
            itens.push(isub);
        } else {
            let mut isub = RecordSubtree::new_empty(RecordId::new(), item_tid);
            isub.scalar_values
                .insert(f_item_prod.id, Value::Text("ProdZ".into()));
            isub.scalar_values
                .insert(f_item_val.id, Value::Number(Decimal::from_i64(50)));
            itens.push(isub);
        }
        sub.children.insert(f_ped_itens.id, itens);

        let pag_v: i64 = match i {
            0 => 400,
            1 => 600,
            _ => 100,
        };
        let mut psub = RecordSubtree::new_empty(RecordId::new(), pag_tid);
        psub.scalar_values
            .insert(f_pag_val.id, Value::Number(Decimal::from_i64(pag_v)));
        sub.children.insert(f_ped_pags.id, vec![psub]);

        hist.apply(
            &mut doc,
            Operation::Data(DataOp::InsertRecord {
                index: i,
                record: sub,
            }),
            "row",
        )
        .unwrap();
    }

    Phase1Dataset {
        doc,
        ped_tid,
        ped_cli: f_ped_cli.id,
        ped_total: f_ped_total.id,
        ped_null: f_ped_null.id,
        ped_zero: f_ped_zero.id,
        ped_wf_cat: f_ped_wf_cat.id,
        ped_wf_val: f_ped_wf_val.id,
        ped_stage: f_ped_stage.id,
        item_tid,
        item_prod: f_item_prod.id,
        pag_tid,
        pag_val: f_pag_val.id,
    }
}

fn build_zip_bytes(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut cursor = std::io::Cursor::new(Vec::new());
    {
        let mut zw = zip::ZipWriter::new(&mut cursor);
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        for (name, data) in entries {
            zw.start_file(*name, opts).unwrap();
            zw.write_all(data).unwrap();
        }
        zw.finish().unwrap();
    }
    cursor.into_inner()
}

fn office_theme_xml(name: &str, accent1: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" name="{name}">
  <a:themeElements>
    <a:clrScheme name="{name}">
      <a:dk1><a:srgbClr val="112233"/></a:dk1>
      <a:lt1><a:srgbClr val="FFFFFF"/></a:lt1>
      <a:dk2><a:srgbClr val="334455"/></a:dk2>
      <a:lt2><a:srgbClr val="F2F4F8"/></a:lt2>
      <a:accent1><a:srgbClr val="{accent1}"/></a:accent1>
      <a:accent2><a:srgbClr val="D55E00"/></a:accent2>
      <a:accent3><a:srgbClr val="007A59"/></a:accent3>
      <a:accent4><a:srgbClr val="A6529A"/></a:accent4>
      <a:accent5><a:srgbClr val="9A6B00"/></a:accent5>
      <a:accent6><a:srgbClr val="2B7FA8"/></a:accent6>
      <a:hlink><a:srgbClr val="0563C1"/></a:hlink>
      <a:folHlink><a:srgbClr val="954F72"/></a:folHlink>
    </a:clrScheme>
  </a:themeElements>
</a:theme>"#
    )
}

fn make_minimal_png_1x1() -> Vec<u8> {
    base64_decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==").unwrap()
}

#[test]
#[ignore = "requer Brave no Linux (Fase 1: DEF-01, 02, 04, 08, 09, 11, 12, 13 no editor e HTML exportado)"]
fn phase1_01_def01_def02_def04_def08_def09_def11_def12_def13_editor_and_html() {
    let ds = build_phase1_dataset();
    let sid = SheetId::new();

    let w_kpi_null = WidgetId::from_u128(0x101);
    let w_kpi_zero = WidgetId::from_u128(0x102);
    let w_kpi_ped = WidgetId::from_u128(0x103);
    let w_kpi_pag = WidgetId::from_u128(0x104);
    let w_flt_page = WidgetId::from_u128(0x105);
    let w_flt_global = WidgetId::from_u128(0x106);
    let w_flt_child = WidgetId::from_u128(0x107);
    let w_nt = WidgetId::from_u128(0x108);
    let w_gauge = WidgetId::from_u128(0x109);
    let w_bullet = WidgetId::from_u128(0x10a);
    let w_wf = WidgetId::from_u128(0x10b);
    let w_funnel = WidgetId::from_u128(0x10c);
    let w_kpi_p2 = WidgetId::from_u128(0x10d);

    let mut kpi_null = DashboardWidget::kpi(
        w_kpi_null,
        Some("KPI Nulo".into()),
        GridRect::new(0, 0, 3, 2),
        ds.ped_tid,
        Some(ds.ped_null),
        DashboardAggKind::Sum,
    );
    kpi_null.page_id = Some("p1".into());

    let mut kpi_zero = DashboardWidget::kpi(
        w_kpi_zero,
        Some("KPI Zero".into()),
        GridRect::new(3, 0, 3, 2),
        ds.ped_tid,
        Some(ds.ped_zero),
        DashboardAggKind::Sum,
    );
    kpi_zero.page_id = Some("p1".into());

    let mut kpi_ped = DashboardWidget::kpi(
        w_kpi_ped,
        Some("KPI Pedido".into()),
        GridRect::new(6, 0, 3, 2),
        ds.ped_tid,
        Some(ds.ped_total),
        DashboardAggKind::Sum,
    );
    kpi_ped.page_id = Some("p1".into());

    let mut kpi_pag = DashboardWidget::kpi(
        w_kpi_pag,
        Some("KPI Pagamentos".into()),
        GridRect::new(9, 0, 3, 2),
        ds.pag_tid,
        Some(ds.pag_val),
        DashboardAggKind::Sum,
    );
    kpi_pag.page_id = Some("p1".into());

    let flt_page = DashboardWidget {
        id: w_flt_page,
        widget_type: "filter_list".into(),
        title: Some("Filtro Pagina".into()),
        layout: GridRect::new(0, 2, 4, 3),
        page_id: Some("p1".into()),
        bindings: vec![
            WidgetFieldBinding::field("field", ds.ped_tid, ds.ped_cli, vec![]),
            WidgetFieldBinding::block("base_block", ds.ped_tid),
        ],
        config: serde_json::json!({ "scope": "page" }),
    };

    let flt_global = DashboardWidget {
        id: w_flt_global,
        widget_type: "filter_list".into(),
        title: Some("Filtro Global".into()),
        layout: GridRect::new(4, 2, 4, 3),
        page_id: Some("p1".into()),
        bindings: vec![
            WidgetFieldBinding::field("field", ds.ped_tid, ds.ped_cli, vec![]),
            WidgetFieldBinding::block("base_block", ds.ped_tid),
        ],
        config: serde_json::json!({ "scope": "global" }),
    };

    let flt_child = DashboardWidget {
        id: w_flt_child,
        widget_type: "filter_list".into(),
        title: Some("Filtro Produto Filho".into()),
        layout: GridRect::new(8, 2, 4, 3),
        page_id: Some("p1".into()),
        bindings: vec![
            WidgetFieldBinding::field("field", ds.item_tid, ds.item_prod, vec![]),
            WidgetFieldBinding::block("base_block", ds.item_tid),
        ],
        config: serde_json::json!({ "scope": "page", "hide_parents_without_matches": false }),
    };

    let mut nt = DashboardWidget::nested_table(
        w_nt,
        Some("Tabela Condicional".into()),
        GridRect::new(0, 5, 6, 4),
        ds.ped_tid,
        vec![(ds.ped_tid, vec![ds.ped_cli, ds.ped_total], false)],
        false,
    );
    nt.page_id = Some("p1".into());
    nt.config["conditional_rules"] = serde_json::json!([
        { "kind": "data_bar", "color_role": "accent" },
        { "kind": "threshold", "op": "gte", "value": 1000, "color_role": "positive" }
    ]);

    let gauge = DashboardWidget {
        id: w_gauge,
        widget_type: "gauge_bullet".into(),
        title: Some("Medidor Gauge".into()),
        layout: GridRect::new(6, 5, 3, 4),
        page_id: Some("p1".into()),
        bindings: vec![
            WidgetFieldBinding::field("value", ds.ped_tid, ds.ped_total, vec![ScalarKind::Number]),
            WidgetFieldBinding::block("base_block", ds.ped_tid),
        ],
        config: serde_json::json!({ "variant": "gauge", "agg": "sum", "target_value": 5000 }),
    };

    let bullet = DashboardWidget {
        id: w_bullet,
        widget_type: "gauge_bullet".into(),
        title: Some("Medidor Bullet".into()),
        layout: GridRect::new(9, 5, 3, 4),
        page_id: Some("p1".into()),
        bindings: vec![
            WidgetFieldBinding::field("value", ds.ped_tid, ds.ped_total, vec![ScalarKind::Number]),
            WidgetFieldBinding::block("base_block", ds.ped_tid),
        ],
        config: serde_json::json!({ "variant": "bullet", "agg": "sum", "target_value": 5000 }),
    };

    let wf = DashboardWidget {
        id: w_wf,
        widget_type: "waterfall".into(),
        title: Some("Cascata DRE".into()),
        layout: GridRect::new(0, 9, 6, 4),
        page_id: Some("p1".into()),
        bindings: vec![
            WidgetFieldBinding::field("category", ds.ped_tid, ds.ped_wf_cat, vec![]),
            WidgetFieldBinding::field("value", ds.ped_tid, ds.ped_wf_val, vec![ScalarKind::Number]),
            WidgetFieldBinding::block("base_block", ds.ped_tid),
        ],
        config: serde_json::json!({
            "agg": "sum",
            "show_total": true,
            "subtotal_categories": "03 Subtotal"
        }),
    };

    let funnel = DashboardWidget {
        id: w_funnel,
        widget_type: "funnel".into(),
        title: Some("Funil 12 Etapas".into()),
        layout: GridRect::new(6, 9, 6, 4),
        page_id: Some("p1".into()),
        bindings: vec![
            WidgetFieldBinding::field("category", ds.ped_tid, ds.ped_stage, vec![]),
            WidgetFieldBinding::field("value", ds.ped_tid, ds.ped_total, vec![ScalarKind::Number]),
            WidgetFieldBinding::block("base_block", ds.ped_tid),
        ],
        config: serde_json::json!({ "agg": "sum" }),
    };

    let mut kpi_p2 = DashboardWidget::kpi(
        w_kpi_p2,
        Some("KPI Pagina 2".into()),
        GridRect::new(0, 0, 4, 2),
        ds.ped_tid,
        Some(ds.ped_total),
        DashboardAggKind::Sum,
    );
    kpi_p2.page_id = Some("p2".into());

    let dash = DashboardDef {
        title: Some("Fase 1 Regressao".into()),
        pages: vec![
            DashboardPage {
                id: "p1".into(),
                name: "Pagina 1".into(),
            },
            DashboardPage {
                id: "p2".into(),
                name: "Pagina 2".into(),
            },
        ],
        widgets: vec![
            kpi_null, kpi_zero, kpi_ped, kpi_pag, flt_page, flt_global, flt_child, nt, gauge,
            bullet, wf, funnel, kpi_p2,
        ],
        ..DashboardDef::new_empty()
    };

    let snap = project_dashboard_data(
        &ds.doc,
        &dash,
        None,
        &DashboardProjectionOptions {
            sheet_id: sid,
            sheet_name: "Pedidos".into(),
            doc_title: "Fase1".into(),
            data_revision: 1,
            locale: Locale::PtBr,
            number_locale: NumberLocale::PT_BR,
        },
    );
    let gz = encode_snapshot_gzip(&snap, false).unwrap();
    let pf = compute_export_preflight(&ds.doc, &dash, &gz);

    let ns = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let html_path = std::env::temp_dir().join(format!("nestor_phase1_01_{ns}.html"));
    export_standalone_html_atomic(&html_path, &dash, &snap, &gz, &HtmlExportOptions::default())
        .unwrap();

    // Versão com hide_parents_without_matches = true para validar DEF-13 no HTML offline
    let mut dash_hide = dash.clone();
    dash_hide
        .widgets
        .iter_mut()
        .find(|w| w.id == w_flt_child)
        .unwrap()
        .config["hide_parents_without_matches"] = serde_json::json!(true);
    let html_hide_path = std::env::temp_dir().join(format!("nestor_phase1_01_hide_{ns}.html"));
    export_standalone_html_atomic(
        &html_hide_path,
        &dash_hide,
        &snap,
        &gz,
        &HtmlExportOptions::default(),
    )
    .unwrap();

    let srv = start_server_with_state(
        DashboardSheetContext {
            sheet_id: sid,
            sheet_name: "Pedidos".into(),
            doc_title: "Fase1".into(),
            data_revision: 1,
            record_count: ds.doc.root_records.len(),
            dark_mode: false,
            locale: "pt-BR".into(),
        },
        gz,
        DashboardEditorStatePayload {
            sheet_id: sid,
            dashboard: dash,
            schema: DashboardSchemaSummary::from_schema(&ds.doc.schema),
            issues: pf.issues.clone(),
            preflight: Some(pf),
            stale: false,
            palettes: builtin_dashboard_palettes(),
            is_multi_sheet: false,
            available_sheets: Vec::new(),
        },
    );

    let mut rev = 1u64;
    let url_editor = srv.bootstrap_url();
    let url_html = format!("file://{}", html_path.display());

    for (mode, url, offline) in [
        ("editor", url_editor, false),
        ("html", url_html.as_str(), true),
    ] {
        let mut cdp = CdpSession::launch("about:blank", mode, offline);
        cdp.navigate(url);
        cdp.wait_for(
            "document.querySelectorAll('.ndv-widget').length >= 12 && document.querySelectorAll('.ndv-echarts-host canvas').length >= 3",
            10_000,
            &format!("[{mode}] render inicial 12 widgets P1"),
        );

        // DEF-01: KPI all-null = "—", KPI all-zero = "0", KPI Pedido = "4.000", KPI Pag = "2.000"
        let kpis = cdp.eval_json(&format!(
            "JSON.stringify({{ nullV: (document.querySelector('[data-widget-id=\"{w_kpi_null}\"] .ndv-kpi-value')||{{}}).textContent||'', zeroV: (document.querySelector('[data-widget-id=\"{w_kpi_zero}\"] .ndv-kpi-value')||{{}}).textContent||'', pedV: (document.querySelector('[data-widget-id=\"{w_kpi_ped}\"] .ndv-kpi-value')||{{}}).textContent||'', pagV: (document.querySelector('[data-widget-id=\"{w_kpi_pag}\"] .ndv-kpi-value')||{{}}).textContent||'' }})"
        ));
        assert_eq!(
            kpis["nullV"].as_str(),
            Some("—"),
            "[{mode}] DEF-01: soma de coluna 100% Null deve ser — (obtido: {kpis})"
        );
        assert_eq!(
            kpis["zeroV"].as_str(),
            Some("0"),
            "[{mode}] DEF-01: soma de coluna com zeros reais deve ser 0"
        );
        assert_eq!(kpis["pedV"].as_str(), Some("4.000"));
        assert_eq!(kpis["pagV"].as_str(), Some("2.000"));

        // DEF-04: Tabela Aninhada aplica formatação condicional (data_bar + threshold)
        let nt_cond = cdp.eval_json(&format!(
            "JSON.stringify({{ applied: document.querySelectorAll('[data-widget-id=\"{w_nt}\"] [data-cond-applied=\"true\"]').length, bars: document.querySelectorAll('[data-widget-id=\"{w_nt}\"] .ndv-cond-bar').length }})"
        ));
        assert!(
            nt_cond["applied"].as_u64().unwrap_or(0) >= 2
                && nt_cond["bars"].as_u64().unwrap_or(0) >= 2,
            "[{mode}] DEF-04: Tabela Aninhada deve renderizar células com formatação condicional e barra de dados: {nt_cond}"
        );

        // DEF-08: Botão hachuras presente e ativa aria.decal.show no ECharts (editor e HTML!)
        let has_decal_btn =
            cdp.eval_json("Boolean(document.querySelector('[data-action=\"toggle-decal\"]'))");
        assert_eq!(
            has_decal_btn.as_bool(),
            Some(true),
            "[{mode}] DEF-08: botão [data-action='toggle-decal'] deve existir"
        );
        cdp.click_selector("[data-action=\"toggle-decal\"]");
        thread::sleep(Duration::from_millis(200));
        let decal_st = cdp.eval_json(
            "(function(){ const hosts = Array.from(document.querySelectorAll('.ndv-echarts-host')); return JSON.stringify({ attr: document.documentElement.getAttribute('data-decal'), count: hosts.length, allOn: hosts.every(h => { const ch = window.nestorECharts.getInstanceByDom(h); const o = ch && ch.getOption(); const a = o && o.aria ? (Array.isArray(o.aria)?o.aria[0]:o.aria) : null; return Boolean(a && a.decal && a.decal.show); }) }); })()"
        );
        assert_eq!(decal_st["attr"].as_str(), Some("on"));
        assert_eq!(
            decal_st["allOn"].as_bool(),
            Some(true),
            "[{mode}] DEF-08: hachuras devem estar ativas em todos os gráficos ECharts: {decal_st}"
        );

        // DEF-09: Gauge tem botão PNG + getDataURL válido; Bullet SVG NÃO tem botão PNG
        let gb_st = cdp.eval_json(&format!(
            "(function(){{ const g = document.querySelector('[data-widget-id=\"{w_gauge}\"]'); const b = document.querySelector('[data-widget-id=\"{w_bullet}\"]'); const ch = g && g._nestorChart; const pngOk = Boolean(ch && ch.getDataURL({{type:'png'}}).startsWith('data:image/png;base64,')); return JSON.stringify({{ gaugePngBtn: Boolean(g && g.querySelector('[data-action=\"png\"]')), bulletPngBtn: Boolean(b && b.querySelector('[data-action=\"png\"]')), pngOk }}); }})()"
        ));
        assert_eq!(
            gb_st["gaugePngBtn"].as_bool(),
            Some(true),
            "[{mode}] DEF-09: Gauge deve exibir botão PNG: {gb_st}"
        );
        assert_eq!(
            gb_st["pngOk"].as_bool(),
            Some(true),
            "[{mode}] DEF-09: Gauge deve exportar PNG válido"
        );
        assert_eq!(
            gb_st["bulletPngBtn"].as_bool(),
            Some(false),
            "[{mode}] DEF-09: Bullet SVG não deve exibir botão PNG de ECharts"
        );

        // DEF-11: Cascata com conectores (markLine) e subtotal intermediário sem dupla contagem (500 - 200 = 300; - 100 = 200)
        let wf_st = cdp.eval_json(&format!(
            "(function(){{ const h = document.querySelector('[data-widget-id=\"{w_wf}\"] .ndv-echarts-host'); const ch = window.nestorECharts.getInstanceByDom(h); const o = ch.getOption(); const sBase = o.series[0].data; const sDelta = o.series[1].data; const ml = o.series[1].markLine && o.series[1].markLine.data ? o.series[1].markLine.data.length : 0; const cats = o.xAxis[0].data; return JSON.stringify({{ cats, base: sBase, vals: sDelta.map(d => d.value), isSub: sDelta.map(d => Boolean(d.isSubtotal)), isTot: sDelta.map(d => Boolean(d.isTotal)), connectors: ml }}); }})()"
        ));
        assert_eq!(
            wf_st["cats"].as_array().map(Vec::len),
            Some(5),
            "[{mode}] DEF-11: Cascata deve ter 4 categorias + Total = 5 passos: {wf_st}"
        );
        assert_eq!(
            wf_st["connectors"].as_u64(),
            Some(4),
            "[{mode}] DEF-11: Cascata de 5 passos deve ter 4 linhas conectoras tracejadas: {wf_st}"
        );
        assert_eq!(
            wf_st["isSub"][2].as_bool(),
            Some(true),
            "[{mode}] DEF-11: passo '03 Subtotal' deve ser marcado como subtotal: {wf_st}"
        );
        assert_eq!(
            wf_st["vals"][2].as_f64(),
            Some(300.0),
            "[{mode}] DEF-11: subtotal intermediário deve valer 300 (500 - 200): {wf_st}"
        );
        assert_eq!(
            wf_st["vals"][4].as_f64(),
            Some(200.0),
            "[{mode}] DEF-11: Total final deve valer 200 (sem dupla contagem do subtotal!): {wf_st}"
        );

        // DEF-12: Funil com 12 etapas trunca no padrão 8 + exibe aviso funnel_capped
        let fn_st = cdp.eval_json(&format!(
            "(function(){{ const card = document.querySelector('[data-widget-id=\"{w_funnel}\"]'); const h = card.querySelector('.ndv-echarts-host'); const ch = window.nestorECharts.getInstanceByDom(h); const cnt = ch.getOption().series[0].data.length; const warn = Boolean(card.querySelector('[data-chart-warn=\"funnel_capped\"]')); return JSON.stringify({{ cnt, warn }}); }})()"
        ));
        assert_eq!(
            fn_st["cnt"].as_u64(),
            Some(8),
            "[{mode}] DEF-12: Funil deve limitar por padrão a 8 etapas: {fn_st}"
        );
        assert_eq!(
            fn_st["warn"].as_bool(),
            Some(true),
            "[{mode}] DEF-12: Funil truncado deve exibir badge [data-chart-warn='funnel_capped']"
        );

        // DEF-02: Filtro scope="page" na Página 1 NÃO pode vazar para Página 2!
        cdp.eval_json(&format!(
            "(function(){{ const card = document.querySelector('[data-widget-id=\"{w_flt_page}\"]'); const row = Array.from(card.querySelectorAll('.ndv-filter-item')).find(el => el.textContent.includes('Alpha')); row.querySelector('input').click(); return true; }})()"
        ));
        thread::sleep(Duration::from_millis(160));
        let kpi_p1_filtered = cdp.eval_str(&format!(
            "(document.querySelector('[data-widget-id=\"{w_kpi_ped}\"] .ndv-kpi-value')||{{}}).textContent||''"
        ));
        assert_eq!(
            kpi_p1_filtered.as_str(),
            "1.000",
            "[{mode}] DEF-02: filtro de página Alpha deve filtrar P1 para 1.000"
        );
        cdp.click_selector(".ndv-page-tab[data-page-id=\"p2\"]");
        thread::sleep(Duration::from_millis(160));
        let p2_page_scope = cdp.eval_json(&format!(
            "JSON.stringify({{ kpi: (document.querySelector('[data-widget-id=\"{w_kpi_p2}\"] .ndv-kpi-value')||{{}}).textContent||'', chips: document.querySelectorAll('.ndv-crumb-chip').length }})"
        ));
        assert_eq!(
            p2_page_scope["kpi"].as_str(),
            Some("4.000"),
            "[{mode}] DEF-02: filtro scope='page' da P1 NÃO pode vazar para P2: {p2_page_scope}"
        );
        assert_eq!(
            p2_page_scope["chips"].as_u64(),
            Some(0),
            "[{mode}] DEF-02: chip de filtro local da P1 não deve aparecer na P2"
        );

        // Voltar para P1, limpar filtro local e aplicar filtro scope="global" -> DEVE propagar para P2!
        cdp.click_selector(".ndv-page-tab[data-page-id=\"p1\"]");
        thread::sleep(Duration::from_millis(120));
        cdp.click_selector(".ndv-crumb-clear");
        thread::sleep(Duration::from_millis(120));
        cdp.eval_json(&format!(
            "(function(){{ const card = document.querySelector('[data-widget-id=\"{w_flt_global}\"]'); const row = Array.from(card.querySelectorAll('.ndv-filter-item')).find(el => el.textContent.includes('Beta')); row.querySelector('input').click(); return true; }})()"
        ));
        thread::sleep(Duration::from_millis(160));
        cdp.click_selector(".ndv-page-tab[data-page-id=\"p2\"]");
        thread::sleep(Duration::from_millis(160));
        let p2_global_scope = cdp.eval_json(&format!(
            "JSON.stringify({{ kpi: (document.querySelector('[data-widget-id=\"{w_kpi_p2}\"] .ndv-kpi-value')||{{}}).textContent||'', chips: document.querySelectorAll('.ndv-crumb-chip').length }})"
        ));
        assert_eq!(
            p2_global_scope["kpi"].as_str(),
            Some("2.000"),
            "[{mode}] DEF-02: filtro scope='global' da P1 DEVE filtrar P2 para 2.000: {p2_global_scope}"
        );
        assert_eq!(p2_global_scope["chips"].as_u64(), Some(1));

        // DEF-13: Ocultar pais sem filhos correspondentes
        cdp.click_selector(".ndv-page-tab[data-page-id=\"p1\"]");
        thread::sleep(Duration::from_millis(120));
        cdp.click_selector(".ndv-crumb-clear");
        thread::sleep(Duration::from_millis(120));
        cdp.eval_json(&format!(
            "(function(){{ const card = document.querySelector('[data-widget-id=\"{w_flt_child}\"]'); const row = Array.from(card.querySelectorAll('.ndv-filter-item')).find(el => el.textContent.includes('ProdA')); row.querySelector('input').click(); return true; }})()"
        ));
        thread::sleep(Duration::from_millis(160));
        let before_hide = cdp.eval_json(&format!(
            "JSON.stringify({{ ped: (document.querySelector('[data-widget-id=\"{w_kpi_ped}\"] .ndv-kpi-value')||{{}}).textContent||'', pag: (document.querySelector('[data-widget-id=\"{w_kpi_pag}\"] .ndv-kpi-value')||{{}}).textContent||'' }})"
        ));
        assert_eq!(
            before_hide["ped"].as_str(),
            Some("4.000"),
            "[{mode}] DEF-13: com opção desligada, pai Pedido permanece 4.000"
        );
        assert_eq!(before_hide["pag"].as_str(), Some("2.000"));

        if mode == "editor" {
            cdp.click_selector(&format!(
                "[data-widget-id=\"{w_flt_child}\"] .ndv-widget-head"
            ));
            thread::sleep(Duration::from_millis(120));
            cdp.click_selector("#prop-hide-parents-without-matches");
            thread::sleep(Duration::from_millis(180));
            drain_events_and_sync(&srv, &ds.doc, sid, &mut rev);
            thread::sleep(Duration::from_millis(120));
            let after_hide = cdp.eval_json(&format!(
                "JSON.stringify({{ ped: (document.querySelector('[data-widget-id=\"{w_kpi_ped}\"] .ndv-kpi-value')||{{}}).textContent||'', pag: (document.querySelector('[data-widget-id=\"{w_kpi_pag}\"] .ndv-kpi-value')||{{}}).textContent||'' }})"
            ));
            assert_eq!(
                after_hide["ped"].as_str(),
                Some("1.000"),
                "[editor] DEF-13: com opção ligada, só P1 sobrevive (1.000, sem duplicar/ratear): {after_hide}"
            );
            assert_eq!(
                after_hide["pag"].as_str(),
                Some("400"),
                "[editor] DEF-13: irmão Pagamentos segue pais sobreviventes (400): {after_hide}"
            );
        } else {
            cdp.navigate(&format!("file://{}", html_hide_path.display()));
            cdp.wait_for(
                "document.querySelectorAll('.ndv-widget').length >= 12",
                10_000,
                "[html] carregamento hide_parents",
            );
            cdp.eval_json(&format!(
                "(function(){{ const card = document.querySelector('[data-widget-id=\"{w_flt_child}\"]'); const row = Array.from(card.querySelectorAll('.ndv-filter-item')).find(el => el.textContent.includes('ProdA')); row.querySelector('input').click(); return true; }})()"
            ));
            thread::sleep(Duration::from_millis(180));
            let after_hide = cdp.eval_json(&format!(
                "JSON.stringify({{ ped: (document.querySelector('[data-widget-id=\"{w_kpi_ped}\"] .ndv-kpi-value')||{{}}).textContent||'', pag: (document.querySelector('[data-widget-id=\"{w_kpi_pag}\"] .ndv-kpi-value')||{{}}).textContent||'' }})"
            ));
            assert_eq!(
                after_hide["ped"].as_str(),
                Some("1.000"),
                "[html] DEF-13: no HTML offline, só P1 sobrevive (1.000): {after_hide}"
            );
            assert_eq!(
                after_hide["pag"].as_str(),
                Some("400"),
                "[html] DEF-13: no HTML offline, irmão Pagamentos segue P1 (400): {after_hide}"
            );
        }

        cdp.assert_clean(mode);
    }

    srv.shutdown();
    let _ = std::fs::remove_file(&html_path);
    let _ = std::fs::remove_file(&html_hide_path);
}

#[test]
#[ignore = "requer Brave no Linux (Fase 1: DEF-05, DEF-10, DEF-15, DEF-16 no editor)"]
fn phase1_02_def05_def10_def15_def16_editor_interactions() {
    let build_sheet = |name: &str, v_name: &str, include_secret: bool| {
        let f_reg = FieldDef::scalar("Regiao", ScalarKind::Text);
        let f_val = FieldDef::scalar(v_name, ScalarKind::Number);
        let mut fields = vec![f_reg.clone(), f_val.clone()];
        let sec_id = if include_secret {
            let f_s = FieldDef::scalar("SEGREDO_INTERNO", ScalarKind::Text);
            let id = f_s.id;
            fields.push(f_s);
            Some(id)
        } else {
            None
        };
        let td = TypeDef::new(name, fields);
        let tid = td.id;
        let schema = Schema::from_types(tid, HashMap::from([(tid, td)]));
        let mut doc = Document::from_parts(name, schema);
        let mut hist = UndoHistory::new();
        for (i, (r, v)) in [("Norte", 100i64), ("Sul", 250i64)].iter().enumerate() {
            let mut sub = RecordSubtree::new_empty(RecordId::new(), tid);
            sub.scalar_values.insert(f_reg.id, Value::Text((*r).into()));
            sub.scalar_values
                .insert(f_val.id, Value::Number(Decimal::from_i64(*v)));
            if let Some(sid) = sec_id {
                sub.scalar_values
                    .insert(sid, Value::Text(format!("CONFIDENCIAL_{i}")));
            }
            hist.apply(
                &mut doc,
                Operation::Data(DataOp::InsertRecord {
                    index: i,
                    record: sub,
                }),
                "r",
            )
            .unwrap();
        }
        (doc, tid, f_reg.id, f_val.id)
    };

    let (doc_a, tid_a, reg_a, val_a) = build_sheet("Vendas", "Receita", true);
    let (doc_b, tid_b, reg_b, val_b) = build_sheet("Custos", "Despesa", false);
    let sid_a = SheetId::new();
    let sid_b = SheetId::new();
    let sid_dash = SheetId::new();

    let w_bar_a = WidgetId::from_u128(0x201);
    let w_kpi_b = WidgetId::from_u128(0x202);
    let mut bar_a = DashboardWidget::bar_chart(
        w_bar_a,
        Some("Vendas Regiao".into()),
        GridRect::new(0, 0, 5, 4),
        tid_a,
        reg_a,
        Some(val_a),
        DashboardAggKind::Sum,
    )
    .with_sheet(sid_a);
    bar_a.page_id = Some("p1".into());
    let mut kpi_b = DashboardWidget::kpi(
        w_kpi_b,
        Some("Total Custos".into()),
        GridRect::new(6, 0, 4, 2),
        tid_b,
        Some(val_b),
        DashboardAggKind::Sum,
    )
    .with_sheet(sid_b);
    kpi_b.page_id = Some("p1".into());

    let dash = DashboardDef {
        title: Some("Multi Fase 1".into()),
        pages: vec![DashboardPage {
            id: "p1".into(),
            name: "Resumo".into(),
        }],
        widgets: vec![bar_a, kpi_b],
        ..DashboardDef::new_empty()
    };

    let ec_a = EvalCache::new(&doc_a);
    let ec_b = EvalCache::new(&doc_b);
    let sources = [
        MultiSheetSourceInput {
            sheet_id: sid_a,
            sheet_name: "Vendas".into(),
            data_revision: 1,
            doc: &doc_a,
            view_cache: None,
            eval_cache: &ec_a,
        },
        MultiSheetSourceInput {
            sheet_id: sid_b,
            sheet_name: "Custos".into(),
            data_revision: 1,
            doc: &doc_b,
            view_cache: None,
            eval_cache: &ec_b,
        },
    ];
    let opts = DashboardProjectionOptions {
        sheet_id: sid_dash,
        sheet_name: "Painel".into(),
        doc_title: "Multi".into(),
        data_revision: 1,
        locale: Locale::PtBr,
        number_locale: NumberLocale::PT_BR,
    };
    let snap = project_multi_sheet_dashboard_data(&dash, &sources, &opts);
    let gz = encode_snapshot_gzip(&snap, false).unwrap();
    let schemas = HashMap::from([(sid_a, &doc_a.schema), (sid_b, &doc_b.schema)]);
    let pf = compute_multi_sheet_export_preflight(sid_dash, &schemas, &dash, &gz);

    let srv = start_server_with_state(
        DashboardSheetContext {
            sheet_id: sid_dash,
            sheet_name: "Painel".into(),
            doc_title: "Multi".into(),
            data_revision: 1,
            record_count: doc_a.root_records.len() + doc_b.root_records.len(),
            dark_mode: false,
            locale: "pt-BR".into(),
        },
        gz,
        DashboardEditorStatePayload {
            sheet_id: sid_dash,
            dashboard: dash,
            schema: DashboardSchemaSummary::from_schema(&doc_a.schema),
            issues: pf.issues.clone(),
            preflight: Some(pf),
            stale: false,
            palettes: builtin_dashboard_palettes(),
            is_multi_sheet: true,
            available_sheets: vec![
                DashboardSheetSchemaEntry {
                    sheet_id: sid_a,
                    sheet_name: "Vendas".into(),
                    schema: DashboardSchemaSummary::from_schema(&doc_a.schema),
                },
                DashboardSheetSchemaEntry {
                    sheet_id: sid_b,
                    sheet_name: "Custos".into(),
                    schema: DashboardSchemaSummary::from_schema(&doc_b.schema),
                },
            ],
        },
    );

    let mut cdp = CdpSession::launch("about:blank", "p1_02", false);
    cdp.navigate(srv.bootstrap_url());
    cdp.wait_for(
        "document.querySelectorAll('.ndv-widget').length === 2 && Boolean(document.getElementById('btn-add-sheet-link'))",
        10_000,
        "editor multi-abas pronto",
    );

    // 1) DEF-05: Tentar vincular Vendas.Regiao (text) com Custos.Despesa (number) -> DEVE REJEITAR!
    let incompat_from = format!("{sid_a}::{tid_a}::{reg_a}");
    let incompat_to = format!("{sid_b}::{tid_b}::{val_b}");
    cdp.eval_json(&format!(
        "(function(){{ const sels = document.querySelectorAll('#inspector-body select'); const fromS = sels[sels.length - 2]; const toS = sels[sels.length - 1]; fromS.value = {incompat_from:?}; fromS.dispatchEvent(new Event('change')); toS.value = {incompat_to:?}; toS.dispatchEvent(new Event('change')); return true; }})()"
    ));
    cdp.click_selector("#btn-add-sheet-link");
    thread::sleep(Duration::from_millis(160));
    let reject_st = cdp.eval_json(
        "JSON.stringify({ errVisible: !document.getElementById('sheet-link-error').classList.contains('hidden'), errTxt: document.getElementById('sheet-link-error').textContent, bannerTxt: document.getElementById('editor-banner').textContent })"
    );
    assert_eq!(
        reject_st["errVisible"].as_bool(),
        Some(true),
        "DEF-05: vínculo incompatível text↔number deve exibir erro e ser rejeitado: {reject_st}"
    );
    assert!(
        !reject_st["errTxt"].as_str().unwrap_or("").is_empty(),
        "DEF-05: mensagem de erro deve ser preenchida"
    );

    // Vincular Vendas.Regiao (text) ↔ Custos.Regiao (text) -> DEVE ACEITAR!
    let compat_to = format!("{sid_b}::{tid_b}::{reg_b}");
    cdp.eval_json(&format!(
        "(function(){{ const sels = document.querySelectorAll('#inspector-body select'); const toS = sels[sels.length - 1]; toS.value = {compat_to:?}; toS.dispatchEvent(new Event('change')); return true; }})()"
    ));
    cdp.click_selector("#btn-add-sheet-link");
    thread::sleep(Duration::from_millis(200));
    let events_after_link: Vec<_> = srv.drain_events();
    let updated_dash = events_after_link
        .into_iter()
        .rev()
        .find_map(|e| match e {
            DashboardHostEvent::DashboardUpdated { dashboard, .. } => Some(*dashboard),
            _ => None,
        })
        .expect("DEF-05: vínculo compatível text↔text deve emitir DashboardUpdated");
    assert_eq!(
        updated_dash.sheet_links.len(),
        1,
        "DEF-05: deve existir exatamente 1 vínculo válido"
    );

    // 2) DEF-16: Abrir modal de Preflight e verificar campos incluídos (sem SEGREDO_INTERNO!) + breakdown de tamanho
    cdp.click_selector("#btn-export-html");
    cdp.wait_for(
        "!document.getElementById('export-modal').classList.contains('hidden')",
        5_000,
        "modal preflight aberto",
    );
    let pf_dom = cdp.eval_json(
        "JSON.stringify({ fieldsTxt: (document.querySelector('.preflight-fields')||{}).textContent||'', bdTxt: (document.querySelector('.preflight-breakdown')||{}).textContent||'', allTxt: document.getElementById('export-preflight-body').textContent })"
    );
    let f_txt = pf_dom["fieldsTxt"].as_str().unwrap_or("");
    let b_txt = pf_dom["bdTxt"].as_str().unwrap_or("");
    assert!(
        f_txt.contains("Vendas.Regiao")
            && f_txt.contains("Vendas.Receita")
            && f_txt.contains("Custos.Despesa"),
        "DEF-16: preflight deve listar os campos incluídos por aba: {pf_dom}"
    );
    assert!(
        !f_txt.contains("SEGREDO_INTERNO"),
        "DEF-16: campo não escolhido nunca deve aparecer no preflight: {pf_dom}"
    );
    assert!(
        b_txt.contains("KiB") && b_txt.contains("ECharts") && b_txt.contains("gzip"),
        "DEF-16: preflight deve exibir detalhamento de tamanho por parte: {pf_dom}"
    );
    cdp.click_selector("#btn-export-cancel");
    thread::sleep(Duration::from_millis(100));

    // 3) DEF-10: Duplicar página (clona widgets com novos IDs), reordenar (◀ / ▶) e Undo/Redo!
    cdp.click_selector("#btn-duplicate-page");
    thread::sleep(Duration::from_millis(200));
    let dup_st = cdp.eval_json(
        "JSON.stringify({ tabs: Array.from(document.querySelectorAll('.ndv-page-tab')).map(t => t.textContent.trim()), widgets: Array.from(document.querySelectorAll('.ndv-widget')).map(w => w.dataset.widgetId) })"
    );
    assert_eq!(
        dup_st["tabs"].as_array().map(Vec::len),
        Some(2),
        "DEF-10: duplicar página deve criar 2ª aba: {dup_st}"
    );
    assert_eq!(
        dup_st["widgets"].as_array().map(Vec::len),
        Some(2),
        "DEF-10: página duplicada deve conter cópias dos 2 widgets: {dup_st}"
    );
    let cloned_ids: Vec<String> = dup_st["widgets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect();
    assert!(
        !cloned_ids.contains(&w_bar_a.to_string()) && !cloned_ids.contains(&w_kpi_b.to_string()),
        "DEF-10: widgets clonados devem receber novos UUIDs: {cloned_ids:?}"
    );

    cdp.click_selector("#btn-page-left");
    thread::sleep(Duration::from_millis(180));
    let reordered_tabs = cdp.eval_json(
        "JSON.stringify(Array.from(document.querySelectorAll('.ndv-page-tab')).map(t => t.textContent.trim()))"
    );
    assert!(
        reordered_tabs[0].as_str().unwrap_or("").contains("cópia"),
        "DEF-10: mover página à esquerda deve colocar a cópia em 1º lugar: {reordered_tabs}"
    );

    cdp.click_selector("#btn-undo");
    thread::sleep(Duration::from_millis(140));
    let after_undo_reorder = cdp.eval_json(
        "JSON.stringify(Array.from(document.querySelectorAll('.ndv-page-tab')).map(t => t.textContent.trim()))"
    );
    assert_eq!(
        after_undo_reorder[0].as_str(),
        Some("Resumo"),
        "DEF-10: Undo deve restaurar ordem original: {after_undo_reorder}"
    );
    cdp.click_selector("#btn-undo");
    thread::sleep(Duration::from_millis(140));
    let after_undo_dup = cdp.eval_json("document.querySelectorAll('.ndv-page-tab').length");
    assert_eq!(
        after_undo_dup.as_u64(),
        Some(1),
        "DEF-10: segundo Undo deve remover página duplicada"
    );

    // 4) DEF-15: Ajuste fino por teclado na grade (ArrowRight, ArrowDown, Shift+ArrowRight, Shift+ArrowDown + Undo!)
    cdp.click_selector(&format!("[data-widget-id=\"{w_kpi_b}\"] .ndv-widget-head"));
    thread::sleep(Duration::from_millis(120));
    cdp.eval_json("if (document.activeElement) document.activeElement.blur(); true");
    let before_kb = cdp.eval_json(&format!(
        "(function(){{ const c = document.querySelector('[data-widget-id=\"{w_kpi_b}\"]'); return JSON.stringify({{ col: c.style.gridColumn, row: c.style.gridRow }}); }})()"
    ));
    assert_eq!(before_kb["col"].as_str(), Some("7 / span 4"));
    assert_eq!(before_kb["row"].as_str(), Some("1 / span 2"));

    cdp.press_key("ArrowRight", "ArrowRight", 0);
    thread::sleep(Duration::from_millis(100));
    cdp.press_key("ArrowDown", "ArrowDown", 0);
    thread::sleep(Duration::from_millis(100));
    cdp.press_key("ArrowRight", "ArrowRight", 8);
    thread::sleep(Duration::from_millis(100));
    cdp.press_key("ArrowDown", "ArrowDown", 8);
    thread::sleep(Duration::from_millis(150));

    let after_kb = cdp.eval_json(&format!(
        "(function(){{ const c = document.querySelector('[data-widget-id=\"{w_kpi_b}\"]'); return JSON.stringify({{ col: c.style.gridColumn, row: c.style.gridRow }}); }})()"
    ));
    assert_eq!(
        after_kb["col"].as_str(),
        Some("8 / span 5"),
        "DEF-15: ArrowRight + Shift+ArrowRight deve mover x=7 e redimensionar w=5: {after_kb}"
    );
    assert_eq!(
        after_kb["row"].as_str(),
        Some("2 / span 3"),
        "DEF-15: ArrowDown + Shift+ArrowDown deve mover y=1 e redimensionar h=3: {after_kb}"
    );

    cdp.click_selector("#btn-undo");
    thread::sleep(Duration::from_millis(120));
    let after_kb_undo = cdp.eval_json(&format!(
        "(document.querySelector('[data-widget-id=\"{w_kpi_b}\"]')||{{}}).style?.gridRow||''"
    ));
    assert_eq!(
        after_kb_undo.as_str(),
        Some("2 / span 2"),
        "DEF-15: Undo deve reverter redimensionamento por teclado"
    );

    cdp.assert_clean("phase1_02");
    srv.shutdown();
}

#[test]
#[ignore = "requer Brave no Linux (Fase 1: DEF-03 impressão a partir do tema escuro + DEF-06 tamanho < 1 MiB 10k e <= 320 KB vazio)"]
fn phase1_03_def03_print_pdf_from_dark_mode_and_def06_sizes() {
    // --- PARTE A: DEF-06 Tamanhos (HTML vazio <= 320 KB, HTML 10k raízes < 1 MiB, abertura < 1 s) ---
    let (demo_doc, demo_ids) = build_demo_document();
    let empty_dash = DashboardDef {
        title: Some("Vazio Sem Graficos".into()),
        widgets: vec![
            DashboardWidget::kpi(
                WidgetId::from_u128(0x301),
                Some("Total".into()),
                GridRect::new(0, 0, 4, 2),
                demo_ids.item_type,
                Some(demo_ids.item_qtde),
                DashboardAggKind::Sum,
            ),
            DashboardWidget::nested_table(
                WidgetId::from_u128(0x302),
                Some("Tabela".into()),
                GridRect::new(4, 0, 8, 4),
                demo_ids.root_type,
                vec![(demo_ids.root_type, vec![demo_ids.ped_cliente], false)],
                false,
            ),
        ],
        ..DashboardDef::new_empty()
    };
    let empty_doc = Document::from_parts("Vazio", demo_doc.schema.clone());
    let empty_snap = project_dashboard_data(
        &empty_doc,
        &empty_dash,
        None,
        &DashboardProjectionOptions {
            sheet_id: SheetId::new(),
            sheet_name: "Pedidos".into(),
            doc_title: "Vazio".into(),
            data_revision: 1,
            locale: Locale::PtBr,
            number_locale: NumberLocale::PT_BR,
        },
    );
    let empty_gz = encode_snapshot_gzip(&empty_snap, false).unwrap();
    let empty_html = build_standalone_html(
        &empty_dash,
        &empty_snap,
        &empty_gz,
        &HtmlExportOptions::default(),
    )
    .unwrap();
    println!(
        "DEF-06 HTML sem gráficos e sem dados: {} B ({:.1} KB)",
        empty_html.len(),
        empty_html.len() as f64 / 1024.0
    );
    assert!(
        empty_html.len() <= 320 * 1024,
        "DEF-06: HTML sem gráficos/dados deve ser <= 320 KB (obtido: {} B)",
        empty_html.len()
    );
    assert!(!empty_html.contains("nestor-echarts-vendor"));

    // 10k raízes com KPI + Barras ECharts + Tabela Aninhada
    let (doc_10k, ids_10k) = build_synthetic_benchmark(10_000, 42);
    let dash_10k = DashboardDef {
        title: Some("Benchmark 10k DEF-06".into()),
        widgets: vec![
            DashboardWidget::kpi(
                WidgetId::from_u128(0x311),
                Some("Total Qtde".into()),
                GridRect::new(0, 0, 4, 2),
                ids_10k.item_type,
                Some(ids_10k.item_qtde),
                DashboardAggKind::Sum,
            ),
            DashboardWidget::bar_chart(
                WidgetId::from_u128(0x312),
                Some("Por Cliente".into()),
                GridRect::new(4, 0, 8, 4),
                ids_10k.root_type,
                ids_10k.ped_cliente,
                None,
                DashboardAggKind::Count,
            ),
            DashboardWidget::nested_table(
                WidgetId::from_u128(0x313),
                Some("Pedidos".into()),
                GridRect::new(0, 4, 12, 6),
                ids_10k.root_type,
                vec![
                    (ids_10k.root_type, vec![ids_10k.ped_cliente], false),
                    (
                        ids_10k.item_type,
                        vec![ids_10k.item_prod, ids_10k.item_qtde],
                        false,
                    ),
                ],
                false,
            ),
        ],
        ..DashboardDef::new_empty()
    };
    let t_gen = Instant::now();
    let snap_10k = project_dashboard_data(
        &doc_10k,
        &dash_10k,
        None,
        &DashboardProjectionOptions {
            sheet_id: SheetId::new(),
            sheet_name: "Pedidos".into(),
            doc_title: "10k".into(),
            data_revision: 1,
            locale: Locale::PtBr,
            number_locale: NumberLocale::PT_BR,
        },
    );
    let gz_10k = encode_snapshot_gzip(&snap_10k, false).unwrap();
    let ns = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let html_10k_path = std::env::temp_dir().join(format!("nestor_def06_10k_{ns}.html"));
    let bytes_10k = export_standalone_html_atomic(
        &html_10k_path,
        &dash_10k,
        &snap_10k,
        &gz_10k,
        &HtmlExportOptions::default(),
    )
    .unwrap();
    let gen_ms = t_gen.elapsed().as_secs_f64() * 1000.0;
    println!(
        "DEF-06 HTML 10k raízes (~{} registros): {} B ({:.3} MiB), geração {:.1} ms",
        gz_10k.total_rows,
        bytes_10k,
        bytes_10k as f64 / (1024.0 * 1024.0),
        gen_ms
    );
    assert!(
        bytes_10k < 1024 * 1024,
        "DEF-06: HTML 10k raízes deve ser < 1 MiB (obtido: {} B / {:.3} MiB)",
        bytes_10k,
        bytes_10k as f64 / (1024.0 * 1024.0)
    );
    assert!(
        gen_ms < 1000.0,
        "DEF-06: geração 10k deve ser < 1000 ms (obtido: {gen_ms:.1} ms)"
    );

    let mut cdp_10k = CdpSession::launch("about:blank", "def06_10k", true);
    let t_open = Instant::now();
    cdp_10k.navigate(&format!("file://{}", html_10k_path.display()));
    cdp_10k.wait_for(
        "Boolean(window.nestorECharts) && document.querySelectorAll('.ndv-echarts-host canvas').length >= 1 && Boolean(document.querySelector('.ndv-kpi-value'))",
        5_000,
        "HTML 10k com ECharts gzip+base64 descomprimido offline",
    );
    let open_ms = t_open.elapsed().as_secs_f64() * 1000.0;
    println!("DEF-06 HTML 10k abertura offline no Brave: {open_ms:.1} ms");
    assert!(
        open_ms < 1000.0,
        "DEF-06: abertura offline 10k deve ser < 1000 ms (obtido: {open_ms:.1} ms)"
    );
    cdp_10k.assert_clean("def06_10k");
    drop(cdp_10k);
    let _ = std::fs::remove_file(&html_10k_path);

    // --- PARTE B: DEF-03 Impressão PDF A4 Retrato & Paisagem a partir de data-theme="dark" ---
    let ds = build_phase1_dataset();
    let w_piv = WidgetId::from_u128(0x321);
    let w_flt = WidgetId::from_u128(0x322);
    let w_pie = WidgetId::from_u128(0x323);
    let w_kpi = WidgetId::from_u128(0x324);

    let piv = DashboardWidget {
        id: w_piv,
        widget_type: "pivot_table".into(),
        title: Some("Pivot Clientes".into()),
        layout: GridRect::new(0, 0, 7, 5),
        page_id: Some("p1".into()),
        bindings: vec![
            WidgetFieldBinding::field("row_dim", ds.ped_tid, ds.ped_cli, vec![]),
            WidgetFieldBinding::field("value", ds.ped_tid, ds.ped_total, vec![ScalarKind::Number]),
            WidgetFieldBinding::block("base_block", ds.ped_tid),
        ],
        config: serde_json::json!({ "show_row_totals": true, "show_col_totals": true }),
    };
    let flt = DashboardWidget {
        id: w_flt,
        widget_type: "filter_list".into(),
        title: Some("Filtro Cliente".into()),
        layout: GridRect::new(7, 0, 5, 5),
        page_id: Some("p1".into()),
        bindings: vec![
            WidgetFieldBinding::field("field", ds.ped_tid, ds.ped_cli, vec![]),
            WidgetFieldBinding::block("base_block", ds.ped_tid),
        ],
        config: serde_json::json!({ "scope": "global", "initial_values": ["Alpha", "Beta"] }),
    };
    let pie = DashboardWidget {
        id: w_pie,
        widget_type: "pie_donut".into(),
        title: Some("Rosca por Cliente".into()),
        layout: GridRect::new(0, 0, 7, 5),
        page_id: Some("p2".into()),
        bindings: vec![
            WidgetFieldBinding::field("category", ds.ped_tid, ds.ped_cli, vec![]),
            WidgetFieldBinding::field("value", ds.ped_tid, ds.ped_total, vec![ScalarKind::Number]),
            WidgetFieldBinding::block("base_block", ds.ped_tid),
        ],
        config: serde_json::json!({ "agg": "sum", "donut": true }),
    };
    let mut kpi = DashboardWidget::kpi(
        w_kpi,
        Some("Total Filtrado".into()),
        GridRect::new(7, 0, 5, 3),
        ds.ped_tid,
        Some(ds.ped_total),
        DashboardAggKind::Sum,
    );
    kpi.page_id = Some("p2".into());

    let dash_print = DashboardDef {
        title: Some("Impressao Tema Escuro DEF-03".into()),
        pages: vec![
            DashboardPage {
                id: "p1".into(),
                name: "Pagina 1 - Tabela e Filtro".into(),
            },
            DashboardPage {
                id: "p2".into(),
                name: "Pagina 2 - Rosca e KPI".into(),
            },
        ],
        widgets: vec![piv, flt, pie, kpi],
        ..DashboardDef::new_empty()
    };

    let snap_p = project_dashboard_data(
        &ds.doc,
        &dash_print,
        None,
        &DashboardProjectionOptions {
            sheet_id: SheetId::new(),
            sheet_name: "Pedidos".into(),
            doc_title: "DEF03".into(),
            data_revision: 1,
            locale: Locale::PtBr,
            number_locale: NumberLocale::PT_BR,
        },
    );
    let gz_p = encode_snapshot_gzip(&snap_p, false).unwrap();

    let ev_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("evidencias-aceite");
    let _ = std::fs::create_dir_all(&ev_dir);
    let html_dark_path = ev_dir.join("D40-03-def03-dark-export.html");
    export_standalone_html_atomic(
        &html_dark_path,
        &dash_print,
        &snap_p,
        &gz_p,
        &HtmlExportOptions {
            dark_mode_default: true,
            title_override: None,
        },
    )
    .unwrap();

    let mut cdp_p = CdpSession::launch("about:blank", "def03_print", true);
    cdp_p.navigate(&format!("file://{}", html_dark_path.display()));
    cdp_p.wait_for(
        "Boolean(document.documentElement) && document.documentElement.getAttribute('data-theme') === 'dark' && document.querySelectorAll('.ndv-pivot-row').length >= 2",
        10_000,
        "HTML escuro pronto para impressão",
    );

    for (suffix, landscape) in [("portrait", false), ("landscape", true)] {
        let pdf_resp = cdp_p.call(
            "Page.printToPDF",
            serde_json::json!({
                "landscape": landscape,
                "printBackground": true,
                "paperWidth": 8.27,
                "paperHeight": 11.69,
                "preferCSSPageSize": false
            }),
        );
        let b64 = pdf_resp["result"]["data"]
            .as_str()
            .expect("Page.printToPDF deve retornar base64");
        let pdf_bytes = base64_decode(b64).unwrap();
        assert!(pdf_bytes.starts_with(b"%PDF-"), "PDF válido esperado");
        let pdf_path = ev_dir.join(format!("D40-03-def03-dark-{suffix}.pdf"));
        std::fs::write(&pdf_path, &pdf_bytes).unwrap();
        println!(
            "DEF-03 PDF {suffix} salvo em {} ({} B)",
            pdf_path.display(),
            pdf_bytes.len()
        );
    }

    let theme_after = cdp_p.eval_json("document.documentElement.getAttribute('data-theme')");
    assert_eq!(
        theme_after.as_str(),
        Some("dark"),
        "DEF-03: afterprint deve restaurar data-theme='dark'"
    );
    cdp_p.assert_clean("def03_print");
}

#[test]
#[ignore = "requer Brave no Linux (Substituição de aceite_cdp_03: uploads Office/imagem, 5 idiomas ao vivo, latência 1k/10k < 500 ms)"]
fn phase1_04_cdp03_replacement_uploads_5_locales_and_live_latency() {
    let ns = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let tmp_dir = std::env::temp_dir().join(format!("nestor_cdp03_rep_{ns}"));
    std::fs::create_dir_all(&tmp_dir).unwrap();

    let thmx_path = tmp_dir.join("valid.thmx");
    let docx_path = tmp_dir.join("valid.docx");
    let pptx_path = tmp_dir.join("valid.pptx");
    let corrupt_path = tmp_dir.join("corrupt.thmx");
    let bomb_path = tmp_dir.join("zipbomb.thmx");
    let png_path = tmp_dir.join("valid.png");
    let svg_path = tmp_dir.join("fake.svg.png");
    let html_fake_path = tmp_dir.join("fake.html.png");

    std::fs::write(
        &thmx_path,
        build_zip_bytes(&[(
            "theme/theme/theme1.xml",
            office_theme_xml("Tema THMX", "117733").as_bytes(),
        )]),
    )
    .unwrap();
    std::fs::write(
        &docx_path,
        build_zip_bytes(&[(
            "word/theme/theme1.xml",
            office_theme_xml("Tema DOCX", "332288").as_bytes(),
        )]),
    )
    .unwrap();
    std::fs::write(
        &pptx_path,
        build_zip_bytes(&[(
            "ppt/theme/theme1.xml",
            office_theme_xml("Tema PPTX", "CC6677").as_bytes(),
        )]),
    )
    .unwrap();
    std::fs::write(&corrupt_path, b"not a zip file at all").unwrap();
    let bomb_payload = vec![b'A'; 6 * 1024 * 1024];
    std::fs::write(
        &bomb_path,
        build_zip_bytes(&[("theme/theme/theme1.xml", &bomb_payload)]),
    )
    .unwrap();
    std::fs::write(&png_path, make_minimal_png_1x1()).unwrap();
    std::fs::write(
        &svg_path,
        b"<svg xmlns='http://www.w3.org/2000/svg'><script>window.__xss=1</script></svg>",
    )
    .unwrap();
    std::fs::write(
        &html_fake_path,
        b"<!doctype html><html><body><script>window.__xss=2</script></body></html>",
    )
    .unwrap();

    // 1) Uploads Office (.thmx/.docx/.pptx/corrupt/zipbomb) + Imagens (PNG/SVG/HTML) no editor real
    let (doc, ids) = build_demo_document();
    let sid = SheetId::new();
    let w_img = WidgetId::from_u128(0x401);
    let img_widget = DashboardWidget {
        id: w_img,
        widget_type: "editorial_image".into(),
        title: Some("Logo".into()),
        layout: GridRect::new(0, 0, 4, 3),
        page_id: None,
        bindings: Vec::new(),
        config: serde_json::json!({ "alt": "Logo", "object_fit": "contain" }),
    };
    let dash = DashboardDef {
        title: Some("Uploads Test".into()),
        widgets: vec![img_widget],
        ..DashboardDef::new_empty()
    };
    let snap = project_dashboard_data(
        &doc,
        &dash,
        None,
        &DashboardProjectionOptions {
            sheet_id: sid,
            sheet_name: "Pedidos".into(),
            doc_title: "Uploads".into(),
            data_revision: 1,
            locale: Locale::PtBr,
            number_locale: NumberLocale::PT_BR,
        },
    );
    let gz = encode_snapshot_gzip(&snap, true).unwrap();
    let pf = compute_export_preflight(&doc, &dash, &gz);
    let srv = start_server_with_state(
        DashboardSheetContext {
            sheet_id: sid,
            sheet_name: "Pedidos".into(),
            doc_title: "Uploads".into(),
            data_revision: 1,
            record_count: doc.root_records.len(),
            dark_mode: false,
            locale: "pt-BR".into(),
        },
        gz,
        DashboardEditorStatePayload {
            sheet_id: sid,
            dashboard: dash,
            schema: DashboardSchemaSummary::from_schema(&doc.schema),
            issues: pf.issues.clone(),
            preflight: Some(pf),
            stale: false,
            palettes: builtin_dashboard_palettes(),
            is_multi_sheet: false,
            available_sheets: Vec::new(),
        },
    );

    let mut cdp = CdpSession::launch("about:blank", "cdp03_uploads", false);
    cdp.navigate(srv.bootstrap_url());
    cdp.wait_for(
        "document.querySelectorAll('.ndv-widget').length === 1",
        10_000,
        "editor uploads pronto",
    );

    cdp.click_selector("#btn-palettes");
    cdp.wait_for(
        "!document.getElementById('palette-modal').classList.contains('hidden')",
        5_000,
        "modal paletas aberto",
    );
    for (path, expected_name) in [
        (&thmx_path, "Tema THMX"),
        (&docx_path, "Tema DOCX"),
        (&pptx_path, "Tema PPTX"),
    ] {
        cdp.set_file_input("#palette-import-office-file", path);
        cdp.wait_for(
            &format!(
                "Array.from(document.querySelectorAll('.palette-item')).some(el => el.textContent.includes({expected_name:?}))"
            ),
            5_000,
            &format!("paleta {expected_name} importada"),
        );
    }
    let count_before_bad = cdp.eval_json("document.querySelectorAll('.palette-item').length");
    for bad_path in [&corrupt_path, &bomb_path] {
        cdp.set_file_input("#palette-import-office-file", bad_path);
        thread::sleep(Duration::from_millis(250));
        let count_after = cdp.eval_json("document.querySelectorAll('.palette-item').length");
        assert_eq!(
            count_after, count_before_bad,
            "arquivo Office malicioso/corrompido não deve adicionar paleta: {:?}",
            bad_path
        );
    }
    cdp.click_selector("#btn-palette-close");
    thread::sleep(Duration::from_millis(120));

    cdp.click_selector(&format!("[data-widget-id=\"{w_img}\"] .ndv-widget-head"));
    cdp.wait_for(
        "Boolean(document.querySelector('#inspector-body input[type=\"file\"]'))",
        5_000,
        "inspetor de imagem aberto",
    );
    for bad_img in [&svg_path, &html_fake_path] {
        cdp.set_file_input("#inspector-body input[type=\"file\"]", bad_img);
        thread::sleep(Duration::from_millis(250));
        let has_img = cdp.eval_json(&format!(
            "Boolean(document.querySelector('[data-widget-id=\"{w_img}\"] img.ndv-ed-img'))"
        ));
        assert_eq!(
            has_img.as_bool(),
            Some(false),
            "SVG/HTML disfarçado deve ser rejeitado: {:?}",
            bad_img
        );
    }
    cdp.set_file_input("#inspector-body input[type=\"file\"]", &png_path);
    cdp.wait_for(
        &format!(
            "Boolean(document.querySelector('[data-widget-id=\"{w_img}\"] img.ndv-ed-img[src^=\"data:image/png;base64,\"]'))"
        ),
        5_000,
        "PNG válido renderizado",
    );
    assert_eq!(
        cdp.eval_json("typeof window.__xss").as_str(),
        Some("undefined")
    );
    cdp.assert_clean("cdp03_uploads");
    drop(cdp);
    srv.shutdown();

    // 2) 5 idiomas ao vivo no editor (pt-BR, en, es, fr, zh-CN)
    for &loc in Locale::all() {
        let dash_loc = DashboardDef {
            title: Some(format!("Painel {}", loc.code())),
            widgets: vec![DashboardWidget::kpi(
                WidgetId::from_u128(0x410),
                None,
                GridRect::new(0, 0, 4, 2),
                ids.item_type,
                Some(ids.item_qtde),
                DashboardAggKind::Sum,
            )],
            ..DashboardDef::new_empty()
        };
        let snap_loc = project_dashboard_data(
            &doc,
            &dash_loc,
            None,
            &DashboardProjectionOptions {
                sheet_id: sid,
                sheet_name: "Pedidos".into(),
                doc_title: "Locale".into(),
                data_revision: 1,
                locale: loc,
                number_locale: NumberLocale::from_locale(loc),
            },
        );
        let gz_loc = encode_snapshot_gzip(&snap_loc, true).unwrap();
        let pf_loc = compute_export_preflight(&doc, &dash_loc, &gz_loc);
        let srv_loc = start_server_with_state(
            DashboardSheetContext {
                sheet_id: sid,
                sheet_name: "Pedidos".into(),
                doc_title: "Locale".into(),
                data_revision: 1,
                record_count: doc.root_records.len(),
                dark_mode: false,
                locale: loc.code().into(),
            },
            gz_loc,
            DashboardEditorStatePayload {
                sheet_id: sid,
                dashboard: dash_loc,
                schema: DashboardSchemaSummary::from_schema(&doc.schema),
                issues: pf_loc.issues.clone(),
                preflight: Some(pf_loc),
                stale: false,
                palettes: builtin_dashboard_palettes(),
                is_multi_sheet: false,
                available_sheets: Vec::new(),
            },
        );

        let mut cdp_loc = CdpSession::launch("about:blank", &format!("loc_{}", loc.code()), false);
        cdp_loc.navigate(srv_loc.bootstrap_url());
        cdp_loc.wait_for(
            "Boolean(document.querySelector('.ndv-kpi-value'))",
            8_000,
            &format!("editor locale {}", loc.code()),
        );
        let loc_dom = cdp_loc.eval_json(
            "JSON.stringify({ lang: document.documentElement.lang, exportBtn: document.getElementById('btn-export-html').textContent, decalBtn: document.getElementById('btn-toggle-decal').textContent })"
        );
        assert_eq!(loc_dom["lang"].as_str(), Some(loc.code()));
        assert_eq!(
            loc_dom["exportBtn"].as_str(),
            Some(loc.strings().dashboard.web.btn_export_html.as_str()),
            "botão Exportar deve estar traduzido em {}",
            loc.code()
        );
        assert_eq!(
            loc_dom["decalBtn"].as_str(),
            Some(
                loc.strings()
                    .dashboard
                    .web
                    .catalog
                    .get("btn_decal_toggle")
                    .unwrap()
                    .as_str()
            ),
            "DEF-08: botão Hachuras no editor deve estar traduzido em {}",
            loc.code()
        );
        cdp_loc.assert_clean(&format!("locale_{}", loc.code()));
        drop(cdp_loc);
        srv_loc.shutdown();
    }

    // 3) Latência de edição ao vivo < 500 ms em 1k e 10k raízes!
    for n_roots in [1_000usize, 10_000usize] {
        let (mut doc_lat, ids_lat) = build_synthetic_benchmark(n_roots, 77);
        let sid_lat = SheetId::new();
        let w_kpi_lat = WidgetId::from_u128(0x420);
        let dash_lat = DashboardDef {
            title: Some(format!("Latencia {n_roots}")),
            widgets: vec![DashboardWidget::kpi(
                w_kpi_lat,
                Some("Total Qtde".into()),
                GridRect::new(0, 0, 4, 2),
                ids_lat.item_type,
                Some(ids_lat.item_qtde),
                DashboardAggKind::Sum,
            )],
            ..DashboardDef::new_empty()
        };
        let snap1 = project_dashboard_data(
            &doc_lat,
            &dash_lat,
            None,
            &DashboardProjectionOptions {
                sheet_id: sid_lat,
                sheet_name: "Pedidos".into(),
                doc_title: "Lat".into(),
                data_revision: 1,
                locale: Locale::PtBr,
                number_locale: NumberLocale::PT_BR,
            },
        );
        let gz1 = encode_snapshot_gzip(&snap1, true).unwrap();
        let pf1 = compute_export_preflight(&doc_lat, &dash_lat, &gz1);
        let srv_lat = start_server_with_state(
            DashboardSheetContext {
                sheet_id: sid_lat,
                sheet_name: "Pedidos".into(),
                doc_title: "Lat".into(),
                data_revision: 1,
                record_count: doc_lat.root_records.len(),
                dark_mode: false,
                locale: "pt-BR".into(),
            },
            gz1,
            DashboardEditorStatePayload {
                sheet_id: sid_lat,
                dashboard: dash_lat.clone(),
                schema: DashboardSchemaSummary::from_schema(&doc_lat.schema),
                issues: pf1.issues.clone(),
                preflight: Some(pf1),
                stale: false,
                palettes: builtin_dashboard_palettes(),
                is_multi_sheet: false,
                available_sheets: Vec::new(),
            },
        );

        let mut cdp_lat = CdpSession::launch("about:blank", &format!("lat_{n_roots}"), false);
        cdp_lat.navigate(srv_lat.bootstrap_url());
        cdp_lat.wait_for(
            "Boolean(document.querySelector('.ndv-kpi-value')) && document.querySelector('.ndv-kpi-value').textContent.trim().length > 0 && document.getElementById('conn-status').classList.contains('ok')",
            12_000,
            &format!("KPI inicial renderizado ({n_roots})"),
        );
        let before_val =
            cdp_lat.eval_str("document.querySelector('.ndv-kpi-value').textContent.trim()");

        let first_root = doc_lat.root_records[0];
        let first_item = doc_lat
            .record(first_root)
            .unwrap()
            .children(ids_lat.ped_itens)[0];
        let t0 = Instant::now();
        doc_lat
            .record_mut(first_item)
            .unwrap()
            .set_scalar(ids_lat.item_qtde, Value::Number(Decimal::from_i64(987_654)));
        let snap2 = project_dashboard_data(
            &doc_lat,
            &dash_lat,
            None,
            &DashboardProjectionOptions {
                sheet_id: sid_lat,
                sheet_name: "Pedidos".into(),
                doc_title: "Lat".into(),
                data_revision: 2,
                locale: Locale::PtBr,
                number_locale: NumberLocale::PT_BR,
            },
        );
        let gz2 = encode_snapshot_gzip(&snap2, true).unwrap();
        srv_lat.update_snapshot(gz2);

        cdp_lat.wait_for(
            &format!(
                "document.querySelector('.ndv-kpi-value').textContent.trim() !== {before_val:?}"
            ),
            5_000,
            &format!("atualização ao vivo ({n_roots})"),
        );
        let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
        let after_val =
            cdp_lat.eval_str("document.querySelector('.ndv-kpi-value').textContent.trim()");
        println!(
            "Latência edição ao vivo ({n_roots} raízes): {before_val} -> {after_val} em {elapsed_ms:.1} ms (limite < 500 ms)"
        );
        assert!(
            elapsed_ms < 500.0,
            "latência ao vivo em {n_roots} raízes excedeu 500 ms: {elapsed_ms:.1} ms"
        );
        cdp_lat.assert_clean(&format!("lat_{n_roots}"));
        drop(cdp_lat);
        srv_lat.shutdown();
    }

    let _ = std::fs::remove_dir_all(&tmp_dir);
}
