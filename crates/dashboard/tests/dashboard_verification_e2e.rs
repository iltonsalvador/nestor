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

//! Suíte de verificação E2E real no navegador (Brave via CDP + Firefox headless) cobrindo:
//! 1. Ciclo completo do editor (adicionar, selecionar, mover por arraste, redimensionar por arraste,
//!    configurar no inspetor, cor fixa vs função, excluir via botão/tecla Delete, Undo/Redo via
//!    botões e Ctrl+Z/Ctrl+Y, Salvar/Ctrl+S, modal de exportação, F5, fechar/reabrir, paletas
//!    claro/escuro/contraste/duplicar/excluir/JSON, integração ao vivo com edições/renomear/excluir/Ctrl+Z/excluir aba).
//! 2. Matriz completa de propagação de filtros (Barras, Tabela, Gantt × KPI, Barras, Tabela, Gantt
//!    em mesmo bloco, autoexclusão, descendentes, ancestrais, irmãos e segunda instância), no editor
//!    E no HTML exportado offline (`file://`).
//! 3. Dados difíceis (vazio, nulos, negativos, erros de fórmula, 1 categoria, 45 categorias + Outros,
//!    nomes longos/acentos/tentativa de XSS), 5 idiomas, tela estreita (`390x844`), privacidade e offline.
//! 4. Console do navegador com ZERO erros/exceções em todos os cenários.

use nestor_core::synthetic::{build_demo_document, OrderSchemaIds};
use nestor_core::{
    builtin_dashboard_palettes, CellAddress, DashboardAggKind, DashboardDef, DashboardPalette,
    DashboardWidget, DataOp, Decimal, Document, FieldDef, GridRect, NaiveDate, Operation, RecordId,
    RecordSubtree, ScalarKind, Schema, SchemaOp, SheetId, TypeDef, UndoHistory, Value, WidgetId,
};
use nestor_dashboard::{
    build_standalone_html, compute_export_preflight, decode_snapshot_gzip,
    detect_available_browsers, encode_snapshot_gzip, export_standalone_html_atomic,
    project_dashboard_data, DashboardEditorStatePayload, DashboardHostEvent,
    DashboardProjectionOptions, DashboardSchemaSummary, DashboardServer, DashboardServerConfig,
    DashboardSheetContext, HtmlExportOptions,
};
use nestor_format::NumberLocale;
use nestor_i18n::Locale;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

type CdpWs = tungstenite::WebSocket<tungstenite::stream::MaybeTlsStream<TcpStream>>;

struct CdpSession {
    child: Child,
    profile: PathBuf,
    ws: CdpWs,
    target_id: String,
    next_id: u64,
    console_errors: Vec<String>,
    js_exceptions: Vec<String>,
    external_requests: Vec<String>,
}

impl CdpSession {
    fn launch(initial_url: &str, tag: &str) -> Self {
        let brave_path = detect_available_browsers()
            .into_iter()
            .find(|b| b.id == "brave")
            .map(|b| b.executable)
            .expect("Brave deve estar instalado no ambiente Linux");

        let ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let profile = std::env::temp_dir().join(format!("nestor_verif_{tag}_{ns}"));
        std::fs::create_dir_all(&profile).unwrap();

        let cdp_port = {
            let l = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
            l.local_addr().unwrap().port()
        };

        let child = Command::new(&brave_path)
            .args([
                "--headless=new",
                "--window-size=1360,900",
                &format!("--remote-debugging-port={cdp_port}"),
                &format!("--user-data-dir={}", profile.display()),
                "--no-first-run",
                "--no-default-browser-check",
                "--disable-sync",
                "--disable-extensions",
                "--password-store=basic",
                initial_url,
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("falha ao iniciar Brave CDP");

        let cdp_addr: SocketAddr = ([127, 0, 0, 1], cdp_port).into();
        let mut page_ws_url: Option<String> = None;
        let mut target_id: Option<String> = None;
        for _ in 0..50 {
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
                                        target_id = item
                                            .get("id")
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
        let target_id = target_id.expect("CDP target_id ausente");
        let (ws, _) = tungstenite::connect(&page_ws_url).expect("falha ao conectar WS CDP");

        let mut sess = Self {
            child,
            profile,
            ws,
            target_id,
            next_id: 1,
            console_errors: Vec::new(),
            js_exceptions: Vec::new(),
            external_requests: Vec::new(),
        };
        sess.call("Page.enable", serde_json::json!({}));
        sess.call("Runtime.enable", serde_json::json!({}));
        sess.call("Log.enable", serde_json::json!({}));
        sess.call("Network.enable", serde_json::json!({}));
        sess
    }

    fn call(&mut self, method: &str, params: serde_json::Value) -> serde_json::Value {
        let id = self.next_id;
        self.next_id += 1;
        let cmd = serde_json::json!({ "id": id, "method": method, "params": params });
        self.ws
            .send(tungstenite::Message::Text(cmd.to_string().into()))
            .expect("falha ao enviar comando CDP");
        loop {
            let msg = self.ws.read().expect("falha ao ler resposta CDP");
            if let tungstenite::Message::Text(txt) = msg {
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(&txt) {
                    self.record_event(&v);
                    if v.get("id").and_then(|x| x.as_u64()) == Some(id) {
                        return v;
                    }
                }
            }
        }
    }

    fn record_event(&mut self, v: &serde_json::Value) {
        let Some(method) = v.get("method").and_then(|m| m.as_str()) else {
            return;
        };
        match method {
            "Runtime.exceptionThrown" => {
                self.js_exceptions.push(v["params"].to_string());
            }
            "Runtime.consoleAPICalled" => {
                let kind = v["params"]["type"].as_str().unwrap_or("");
                if kind == "error" {
                    self.console_errors.push(v["params"].to_string());
                }
            }
            "Log.entryAdded" => {
                let level = v["params"]["entry"]["level"].as_str().unwrap_or("");
                if level == "error" {
                    self.console_errors.push(v["params"]["entry"].to_string());
                }
            }
            "Network.requestWillBeSent" => {
                if let Some(req_url) = v["params"]["request"]["url"].as_str() {
                    if !req_url.starts_with("file://")
                        && !req_url.starts_with("data:")
                        && !req_url.starts_with("blob:")
                        && !req_url.starts_with("http://127.0.0.1:")
                        && !req_url.starts_with("ws://127.0.0.1:")
                    {
                        self.external_requests.push(req_url.to_string());
                    }
                }
            }
            _ => {}
        }
    }

    fn eval_json(&mut self, expr: &str) -> serde_json::Value {
        let resp = self.call(
            "Runtime.evaluate",
            serde_json::json!({
                "expression": format!("JSON.stringify((function(){{ {expr} }})())"),
                "returnByValue": true,
                "awaitPromise": true
            }),
        );
        if let Some(exc) = resp["result"].get("exceptionDetails") {
            panic!("exceção JS em eval_json: {exc}");
        }
        let s = resp["result"]["result"]["value"].as_str().unwrap_or("null");
        serde_json::from_str(s).unwrap_or(serde_json::Value::Null)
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
        thread::sleep(Duration::from_millis(120));
    }

    fn drag_xy(&mut self, x0: f64, y0: f64, x1: f64, y1: f64) {
        self.call(
            "Input.dispatchMouseEvent",
            serde_json::json!({ "type": "mouseMoved", "x": x0, "y": y0 }),
        );
        self.call(
            "Input.dispatchMouseEvent",
            serde_json::json!({ "type": "mousePressed", "x": x0, "y": y0, "button": "left", "buttons": 1, "clickCount": 1 }),
        );
        for step in 1..=6 {
            let t = f64::from(step) / 6.0;
            let mx = x0 + (x1 - x0) * t;
            let my = y0 + (y1 - y0) * t;
            self.call(
                "Input.dispatchMouseEvent",
                serde_json::json!({ "type": "mouseMoved", "x": mx, "y": my, "buttons": 1 }),
            );
            thread::sleep(Duration::from_millis(15));
        }
        self.call(
            "Input.dispatchMouseEvent",
            serde_json::json!({ "type": "mouseReleased", "x": x1, "y": y1, "button": "left", "clickCount": 1 }),
        );
        thread::sleep(Duration::from_millis(150));
    }

    fn press_key(&mut self, key: &str, code: &str, vk: i32, modifiers: i32) {
        self.call(
            "Input.dispatchKeyEvent",
            serde_json::json!({
                "type": "rawKeyDown",
                "key": key,
                "code": code,
                "windowsVirtualKeyCode": vk,
                "modifiers": modifiers
            }),
        );
        self.call(
            "Input.dispatchKeyEvent",
            serde_json::json!({
                "type": "keyUp",
                "key": key,
                "code": code,
                "windowsVirtualKeyCode": vk,
                "modifiers": modifiers
            }),
        );
        thread::sleep(Duration::from_millis(120));
    }

    fn set_viewport(&mut self, width: i32, height: i32) {
        self.call(
            "Emulation.setDeviceMetricsOverride",
            serde_json::json!({
                "width": width,
                "height": height,
                "deviceScaleFactor": 1,
                "mobile": width < 500
            }),
        );
        thread::sleep(Duration::from_millis(150));
    }

    fn go_offline(&mut self) {
        self.call(
            "Network.emulateNetworkConditions",
            serde_json::json!({
                "offline": true,
                "latency": 0,
                "downloadThroughput": 0,
                "uploadThroughput": 0
            }),
        );
    }

    fn navigate(&mut self, url: &str) {
        self.call("Page.navigate", serde_json::json!({ "url": url }));
    }

    fn reload(&mut self) {
        self.call("Page.reload", serde_json::json!({ "ignoreCache": false }));
    }

    fn close_target(&mut self) {
        let tid = self.target_id.clone();
        self.call("Target.closeTarget", serde_json::json!({ "targetId": tid }));
    }

    fn assert_clean_console(&self, label: &str) {
        assert!(
            self.js_exceptions.is_empty(),
            "[{label}] exceções JS no console: {:?}",
            self.js_exceptions
        );
        assert!(
            self.console_errors.is_empty(),
            "[{label}] erros no console do navegador: {:?}",
            self.console_errors
        );
        assert!(
            self.external_requests.is_empty(),
            "[{label}] requisições externas inesperadas: {:?}",
            self.external_requests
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
        initial_connect_timeout: Duration::from_secs(12),
        manual_open_timeout: Duration::from_secs(20),
        ping_interval: Duration::from_secs(3),
        pong_timeout: Duration::from_secs(8),
        close_grace_period: Duration::from_millis(700),
        ws_auth_timeout: Duration::from_secs(3),
    }
}

/// Constrói documento rico de 3 níveis + irmão (`Pedido -> Itens -> Lotes` + `Pagamentos`)
/// com campos de data/progresso para Gantt e cidade para 2º gráfico no mesmo bloco.
struct RichDoc {
    doc: Document,
    ids: OrderSchemaIds,
    f_cidade: nestor_core::FieldId,
    f_start: nestor_core::FieldId,
    f_end: nestor_core::FieldId,
    f_prog: nestor_core::FieldId,
}

fn build_rich_doc() -> RichDoc {
    let (mut doc, ids) = build_demo_document();
    let mut hist = UndoHistory::new();
    let f_cidade = FieldDef::scalar("Cidade", ScalarKind::Text);
    let f_cidade_id = f_cidade.id;
    let f_start = FieldDef::scalar("Inicio", ScalarKind::Date);
    let f_start_id = f_start.id;
    let f_end = FieldDef::scalar("Fim", ScalarKind::Date);
    let f_end_id = f_end.id;
    let f_prog = FieldDef::scalar("Progresso", ScalarKind::Number);
    let f_prog_id = f_prog.id;

    hist.apply(
        &mut doc,
        Operation::Schema(SchemaOp::AddField {
            type_id: ids.root_type,
            field: f_cidade,
            index: 3,
        }),
        "Add Cidade",
    )
    .unwrap();
    for (idx, f) in [(3, f_start), (4, f_end), (5, f_prog)] {
        hist.apply(
            &mut doc,
            Operation::Schema(SchemaOp::AddField {
                type_id: ids.item_type,
                field: f,
                index: idx,
            }),
            "Add Gantt Col",
        )
        .unwrap();
    }

    let cities = ["São Paulo", "Curitiba", "São Paulo", "Belo Horizonte"];
    let roots: Vec<_> = doc.root_records.clone();
    for (ri, r) in roots.iter().enumerate() {
        let _ = hist.apply(
            &mut doc,
            Operation::Data(DataOp::SetCellValue {
                address: CellAddress::new(*r, f_cidade_id),
                value: Value::Text(cities[ri % cities.len()].to_string()),
            }),
            "Cidade",
        );
        let items: Vec<_> = doc.record(*r).unwrap().children(ids.ped_itens).to_vec();
        for (ii, it) in items.iter().enumerate() {
            let s = NaiveDate::from_ymd(2026, 3, (1 + ri * 4 + ii * 2) as u8).unwrap();
            let e = NaiveDate::from_ymd(2026, 3, (4 + ri * 4 + ii * 2) as u8).unwrap();
            let p = Decimal::from_i64((25 + (ii as i64) * 35).min(100));
            for (fid, val) in [
                (f_start_id, Value::Date(s)),
                (f_end_id, Value::Date(e)),
                (f_prog_id, Value::Number(p)),
            ] {
                let _ = hist.apply(
                    &mut doc,
                    Operation::Data(DataOp::SetCellValue {
                        address: CellAddress::new(*it, fid),
                        value: val,
                    }),
                    "Gantt val",
                );
            }
        }
    }

    RichDoc {
        doc,
        ids,
        f_cidade: f_cidade_id,
        f_start: f_start_id,
        f_end: f_end_id,
        f_prog: f_prog_id,
    }
}

fn push_snapshot_to_server(
    srv: &DashboardServer,
    doc: &Document,
    dash: &DashboardDef,
    sheet_id: SheetId,
    rev: u64,
    locale: Locale,
) {
    let snap = project_dashboard_data(
        doc,
        dash,
        None,
        &DashboardProjectionOptions {
            sheet_id,
            sheet_name: "Pedidos".into(),
            doc_title: "Verificacao".into(),
            data_revision: rev,
            locale,
            number_locale: NumberLocale::from_locale(locale),
        },
    );
    let gz = encode_snapshot_gzip(&snap, true).unwrap();
    let pf = compute_export_preflight(doc, dash, &gz);
    srv.update_snapshot_with_preflight(gz, Some(pf));
}

#[test]
#[ignore = "requer Brave instalado no ambiente Linux (verificação completa E2E)"]
fn verify_editor_full_lifecycle_palettes_and_live_integration_cdp() {
    let mut rich = build_rich_doc();
    let sheet_id = SheetId::new();
    let mut cur_dash = DashboardDef::new_empty();
    let mut rev = 1u64;
    let mut user_palettes: Vec<DashboardPalette> = Vec::new();

    let ctx = DashboardSheetContext {
        sheet_id,
        sheet_name: "Pedidos".into(),
        doc_title: "Verificacao".into(),
        data_revision: rev,
        record_count: rich.doc.total_records(),
        dark_mode: false,
        locale: "pt-BR".into(),
    };
    let srv = DashboardServer::start(ctx.clone(), fast_cfg(), Arc::new(|| {})).unwrap();
    let mut all_palettes = builtin_dashboard_palettes();
    all_palettes.extend(user_palettes.iter().cloned());
    srv.update_editor_state(DashboardEditorStatePayload {
        sheet_id,
        schema: DashboardSchemaSummary::from_schema(&rich.doc.schema),
        dashboard: cur_dash.clone(),
        palettes: all_palettes,
        issues: Vec::new(),
        stale: false,
        preflight: None,
        is_multi_sheet: false,
        available_sheets: Vec::new(),
    });
    push_snapshot_to_server(&srv, &rich.doc, &cur_dash, sheet_id, rev, Locale::PtBr);

    let mut cdp = CdpSession::launch(srv.bootstrap_url(), "editor_full");

    // Aguarda conexão autenticada
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut connected = false;
    while Instant::now() < deadline {
        if srv.drain_events().contains(&DashboardHostEvent::Connected) {
            connected = true;
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    assert!(connected, "editor não conectou via WS");

    // Helper para drenar atualizações do editor e re-projetar snapshot exatamente como o Nestor faz!
    let sync_host = |srv: &DashboardServer,
                     doc: &Document,
                     cur_dash: &mut DashboardDef,
                     user_palettes: &mut Vec<DashboardPalette>,
                     rev: &mut u64|
     -> (bool, bool) {
        let mut saw_save = false;
        let mut saw_export = false;
        let mut dash_changed = false;
        for _ in 0..15 {
            for ev in srv.drain_events() {
                match ev {
                    DashboardHostEvent::DashboardUpdated { dashboard, .. } => {
                        *cur_dash = *dashboard;
                        dash_changed = true;
                    }
                    DashboardHostEvent::PalettesUpdated { palettes } => {
                        *user_palettes = palettes;
                    }
                    DashboardHostEvent::SaveRequested => saw_save = true,
                    DashboardHostEvent::ExportHtmlRequested => saw_export = true,
                    _ => {}
                }
            }
            if dash_changed || saw_save || saw_export {
                break;
            }
            thread::sleep(Duration::from_millis(40));
        }
        if dash_changed {
            *rev += 1;
            push_snapshot_to_server(srv, doc, cur_dash, sheet_id, *rev, Locale::PtBr);
            thread::sleep(Duration::from_millis(160));
        }
        (saw_save, saw_export)
    };

    // 1. Adicionar os 4 componentes clicando nos botões reais da barra
    for btn_id in [
        "#btn-add-kpi",
        "#btn-add-bar",
        "#btn-add-table",
        "#btn-add-gantt",
    ] {
        let pt = cdp.eval_json(&format!(
            "const r = document.querySelector('{btn_id}').getBoundingClientRect(); return {{ x: r.left + r.width/2, y: r.top + r.height/2 }};"
        ));
        cdp.click_xy(pt["x"].as_f64().unwrap(), pt["y"].as_f64().unwrap());
        sync_host(&srv, &rich.doc, &mut cur_dash, &mut user_palettes, &mut rev);
    }
    assert_eq!(
        cur_dash.widgets.len(),
        4,
        "4 widgets devem ter sido sincronizados sem HTTP 400"
    );
    let banner_err = cdp.eval_json(
        "const b = document.getElementById('editor-banner'); return { visible: b.classList.contains('visible'), text: b.textContent };",
    );
    assert_eq!(
        banner_err["visible"].as_bool(),
        Some(false),
        "não deve haver erro de sincronização: {banner_err}"
    );

    // 2. Selecionar KPI (outro widget) e depois clicar DIRETAMENTE em uma barra do gráfico de barras não-selecionado!
    let kpi_pt = cdp.eval_json(
        "const c = document.querySelectorAll('.ndv-widget')[0].getBoundingClientRect(); return { x: c.left + 30, y: c.top + 15 };",
    );
    cdp.click_xy(kpi_pt["x"].as_f64().unwrap(), kpi_pt["y"].as_f64().unwrap());

    let bar_pt = cdp.eval_json(
        "const h = document.querySelector('.ndv-echarts-host'); const ch = window.nestorECharts.getInstanceByDom(h); const opt = ch.getOption(); const v = opt.series[0].data[0].value; const px = ch.convertToPixel({ seriesIndex: 0 }, [0, v * 0.5]); const r = h.getBoundingClientRect(); return { x: r.left + px[0], y: r.top + px[1], barWid: h.closest('.ndv-widget').dataset.widgetId };",
    );
    let kpi_before_click =
        cdp.eval_json("return (document.querySelector('.ndv-kpi-value')||{}).textContent||'';");
    cdp.click_xy(bar_pt["x"].as_f64().unwrap(), bar_pt["y"].as_f64().unwrap());
    let after_bar_click = cdp.eval_json(
        "return { crumbs: document.querySelectorAll('.ndv-crumb-chip').length, selectedId: (document.querySelector('.ndv-widget.selected')||{}).dataset?.widgetId || '', kpi: (document.querySelector('.ndv-kpi-value')||{}).textContent||'' };",
    );
    println!(
        "Editor após 1º clique direto na barra (widget antes não selecionado): {after_bar_click}"
    );
    assert_eq!(
        after_bar_click["selectedId"].as_str(),
        bar_pt["barWid"].as_str(),
        "clicar na barra também seleciona o widget no inspetor"
    );
    assert_eq!(
        after_bar_click["crumbs"].as_u64(),
        Some(1),
        "1º clique na barra não-selecionada deve aplicar filtro imediatamente sem ser engolido pelo pointerdown"
    );
    assert_ne!(after_bar_click["kpi"], kpi_before_click);
    // Limpa filtro
    cdp.eval_json("document.querySelector('.ndv-crumb-clear').click(); return true;");

    // 3. Mover o 1º widget por ARRASTE REAL na barra de título (.ndv-widget-head)
    let drag_before = cur_dash.widgets[0].layout;
    let head_pt = cdp.eval_json(
        "const h = document.querySelectorAll('.ndv-widget')[0].querySelector('.ndv-widget-head').getBoundingClientRect(); return { x: h.left + 40, y: h.top + h.height/2 };",
    );
    cdp.drag_xy(
        head_pt["x"].as_f64().unwrap(),
        head_pt["y"].as_f64().unwrap(),
        head_pt["x"].as_f64().unwrap() + 260.0,
        head_pt["y"].as_f64().unwrap() + 140.0,
    );
    sync_host(&srv, &rich.doc, &mut cur_dash, &mut user_palettes, &mut rev);
    assert_ne!(
        cur_dash.widgets[0].layout, drag_before,
        "arrastar o cabeçalho deve alterar layout x/y"
    );

    // 4. Redimensionar o 1º widget por ARRASTE REAL na alça (.ndv-resize-handle)
    let resize_before = cur_dash.widgets[0].layout;
    let handle_pt = cdp.eval_json(
        "const h = document.querySelectorAll('.ndv-widget')[0].querySelector('.ndv-resize-handle').getBoundingClientRect(); return { x: h.left + h.width/2, y: h.top + h.height/2 };",
    );
    cdp.drag_xy(
        handle_pt["x"].as_f64().unwrap(),
        handle_pt["y"].as_f64().unwrap(),
        handle_pt["x"].as_f64().unwrap() + 160.0,
        handle_pt["y"].as_f64().unwrap() + 90.0,
    );
    sync_host(&srv, &rich.doc, &mut cur_dash, &mut user_palettes, &mut rev);
    assert_ne!(
        (cur_dash.widgets[0].layout.w, cur_dash.widgets[0].layout.h),
        (resize_before.w, resize_before.h),
        "arrastar a alça deve redimensionar w/h"
    );

    // 5. Configurar propriedades no inspetor (título + cor fixa + voltar para paleta)
    cdp.eval_json(
        "const inp = document.querySelector('#inspector-body input.prop-input'); inp.value = 'KPI Editado'; inp.dispatchEvent(new Event('change')); return true;",
    );
    sync_host(&srv, &rich.doc, &mut cur_dash, &mut user_palettes, &mut rev);
    assert_eq!(cur_dash.widgets[0].title.as_deref(), Some("KPI Editado"));

    // Cor fixa (exceção) -> depois Voltar para paleta
    cdp.eval_json(
        "const sel = document.querySelector('#inspector-body .color-binding-box select'); sel.value = 'fixed'; sel.dispatchEvent(new Event('change')); return true;",
    );
    sync_host(&srv, &rich.doc, &mut cur_dash, &mut user_palettes, &mut rev);
    cdp.eval_json(
        "const c = document.querySelector('#inspector-body .color-binding-box input[type=color]'); c.value = '#ff00aa'; c.dispatchEvent(new Event('change')); return true;",
    );
    sync_host(&srv, &rich.doc, &mut cur_dash, &mut user_palettes, &mut rev);
    assert_eq!(
        cur_dash.widgets[0].config["accent_color"]["mode"].as_str(),
        Some("fixed")
    );
    assert_eq!(
        cur_dash.widgets[0].config["accent_color"]["color"].as_str(),
        Some("#FF00AA")
    );
    // Voltar para paleta
    cdp.eval_json(
        "document.querySelector('#inspector-body .color-binding-box button').click(); return true;",
    );
    sync_host(&srv, &rich.doc, &mut cur_dash, &mut user_palettes, &mut rev);
    assert_eq!(
        cur_dash.widgets[0].config["accent_color"]["mode"].as_str(),
        Some("role")
    );

    // 6. Excluir via tecla Delete real, depois Desfazer (Ctrl+Z) e Refazer (Ctrl+Y)
    cdp.eval_json("if (document.activeElement) document.activeElement.blur(); return true;");
    cdp.press_key("Delete", "Delete", 46, 0);
    sync_host(&srv, &rich.doc, &mut cur_dash, &mut user_palettes, &mut rev);
    assert_eq!(
        cur_dash.widgets.len(),
        3,
        "tecla Delete deve excluir o widget selecionado"
    );

    // Ctrl+Z (modifiers = 2 para Control no CDP)
    cdp.press_key("z", "KeyZ", 90, 2);
    sync_host(&srv, &rich.doc, &mut cur_dash, &mut user_palettes, &mut rev);
    assert_eq!(
        cur_dash.widgets.len(),
        4,
        "Ctrl+Z deve restaurar widget excluído"
    );

    // Ctrl+Y refaz
    cdp.press_key("y", "KeyY", 89, 2);
    sync_host(&srv, &rich.doc, &mut cur_dash, &mut user_palettes, &mut rev);
    assert_eq!(cur_dash.widgets.len(), 3, "Ctrl+Y deve refazer exclusão");

    // Botão Desfazer restaura novamente os 4 widgets
    cdp.eval_json("document.getElementById('btn-undo').click(); return true;");
    sync_host(&srv, &rich.doc, &mut cur_dash, &mut user_palettes, &mut rev);
    assert_eq!(cur_dash.widgets.len(), 4);

    // 7. Paletas no navegador real: abrir modal, criar nova, editar claro/escuro com baixo contraste
    //    (verificar aviso sem bloquear), salvar na biblioteca, aplicar ao dashboard, trocar tema escuro!
    let pal_btn = cdp.eval_json(
        "const r = document.getElementById('btn-palettes').getBoundingClientRect(); return { x: r.left + r.width/2, y: r.top + r.height/2 };",
    );
    cdp.click_xy(
        pal_btn["x"].as_f64().unwrap(),
        pal_btn["y"].as_f64().unwrap(),
    );

    // Clicar em Nova paleta (1º botão de .palette-sidebar-actions)
    cdp.eval_json(
        "document.querySelectorAll('.palette-sidebar-actions button')[0].click(); return true;",
    );
    // Alterar nome e cor de texto na variante clara para #CCCCCC (baixo contraste sobre #FFFFFF!)
    // TDD (Bug #2): o próprio <input type="color"> NÃO deve ser destruído do DOM ao disparar `input`!
    let pal_check = cdp.eval_json(
        "const nameIn = document.querySelector('.palette-editor-pane input.prop-input');\
         nameIn.value = 'Minha Paleta E2E'; nameIn.dispatchEvent(new Event('input'));\
         const textColorIn = document.querySelectorAll('.palette-role-grid input[type=color]')[2];\
         textColorIn.value = '#cccccc'; textColorIn.dispatchEvent(new Event('input'));\
         const stillConnected = textColorIn.isConnected && nameIn.isConnected;\
         const warnBox = document.querySelector('.palette-editor-pane .preflight-alert');\
         const isWarn = warnBox && !warnBox.classList.contains('ok');\
         const saveBtn = document.querySelectorAll('.palette-footer-actions button')[0];\
         const applyBtn = document.querySelectorAll('.palette-footer-actions button')[1];\
         return { stillConnected, isWarn, warnText: warnBox ? warnBox.textContent : '', saveDisabled: saveBtn.disabled, applyDisabled: applyBtn.disabled };",
    );
    println!("Validação contraste paleta no navegador: {pal_check}");
    assert_eq!(
        pal_check["stillConnected"].as_bool(),
        Some(true),
        "editar cor/nome no modal de paleta não pode destruir o <input> ativo no DOM"
    );
    assert_eq!(
        pal_check["isWarn"].as_bool(),
        Some(true),
        "aviso de baixo contraste deve aparecer"
    );
    assert_eq!(
        pal_check["saveDisabled"].as_bool(),
        Some(false),
        "aviso de contraste NÃO pode bloquear salvar"
    );
    assert_eq!(
        pal_check["applyDisabled"].as_bool(),
        Some(false),
        "aviso de contraste NÃO pode bloquear aplicar"
    );

    // Aplicar ao dashboard (também salva na biblioteca via POST /api/palettes!)
    cdp.eval_json(
        "document.querySelectorAll('.palette-footer-actions button')[1].click(); return true;",
    );
    thread::sleep(Duration::from_millis(250));
    sync_host(&srv, &rich.doc, &mut cur_dash, &mut user_palettes, &mut rev);
    assert_eq!(cur_dash.palette.name, "Minha Paleta E2E");
    assert_eq!(user_palettes.len(), 1);
    assert_eq!(user_palettes[0].name, "Minha Paleta E2E");

    // Testar Duplicar e Excluir paleta na tela de configuração
    cdp.eval_json("document.getElementById('btn-palettes').click(); return true;");
    thread::sleep(Duration::from_millis(120));
    cdp.eval_json(
        "document.querySelectorAll('.palette-sidebar-actions button')[1].click(); return true;",
    ); // Duplicar
    cdp.eval_json(
        "document.querySelectorAll('.palette-footer-actions button')[0].click(); return true;",
    ); // Salvar na biblioteca
    thread::sleep(Duration::from_millis(200));
    sync_host(&srv, &rich.doc, &mut cur_dash, &mut user_palettes, &mut rev);
    assert_eq!(
        user_palettes.len(),
        2,
        "duplicar e salvar deve criar 2ª paleta customizada"
    );
    // Excluir a cópia selecionada
    cdp.eval_json("document.querySelector('.palette-sidebar button.danger').click(); return true;");
    thread::sleep(Duration::from_millis(200));
    sync_host(&srv, &rich.doc, &mut cur_dash, &mut user_palettes, &mut rev);
    assert_eq!(
        user_palettes.len(),
        1,
        "excluir deve remover a paleta duplicada da biblioteca"
    );
    cdp.eval_json("document.getElementById('btn-palette-close').click(); return true;");

    // Trocar tema escuro via contexto do host -> deve aplicar variante dark da paleta ativa!
    let mut dark_ctx = ctx.clone();
    dark_ctx.dark_mode = true;
    srv.update_context(dark_ctx);
    thread::sleep(Duration::from_millis(180));
    let dark_css = cdp.eval_json(
        "return { theme: document.documentElement.getAttribute('data-theme'), bg: getComputedStyle(document.documentElement).getPropertyValue('--bg').trim() };",
    );
    assert_eq!(dark_css["theme"].as_str(), Some("dark"));
    assert_eq!(
        dark_css["bg"].as_str(),
        Some(cur_dash.palette.dark.background.as_str())
    );

    // 8. Salvar (Ctrl+S) e Modal de Exportação HTML
    cdp.press_key("s", "KeyS", 83, 2);
    let (saw_save, _) = sync_host(&srv, &rich.doc, &mut cur_dash, &mut user_palettes, &mut rev);
    assert!(saw_save, "Ctrl+S deve disparar SaveRequested");

    cdp.eval_json("document.getElementById('btn-export-html').click(); return true;");
    thread::sleep(Duration::from_millis(150));
    let modal_vis = cdp.eval_json(
        "return { hidden: document.getElementById('export-modal').classList.contains('hidden'), body: document.getElementById('export-preflight-body').textContent };",
    );
    assert_eq!(modal_vis["hidden"].as_bool(), Some(false));
    cdp.eval_json("document.getElementById('btn-export-confirm').click(); return true;");
    let (_, saw_export) = sync_host(&srv, &rich.doc, &mut cur_dash, &mut user_palettes, &mut rev);
    assert!(
        saw_export,
        "confirmar modal deve disparar ExportHtmlRequested"
    );

    // 9. Integração ao vivo: edição de dados na grade (stale -> snapshot atualizado), exclusão de campo -> degradado -> Ctrl+Z recupera!
    srv.set_data_stale(true);
    thread::sleep(Duration::from_millis(100));
    let stale_vis = cdp
        .eval_json("return !document.getElementById('stale-badge').classList.contains('hidden');");
    assert_eq!(
        stale_vis.as_bool(),
        Some(true),
        "selo Dados desatualizados deve aparecer"
    );

    // Altera valor na grade do Nestor NO PRÓPRIO campo vinculado ao KPI[0] e envia novo snapshot
    let mut hist = UndoHistory::new();
    let kpi_type_id = cur_dash.widgets[0].bindings[0].type_id;
    let kpi_field_id = cur_dash.widgets[0].bindings[0].field_id.unwrap();
    let target_rec = if kpi_type_id == rich.ids.root_type {
        rich.doc.root_records[0]
    } else {
        rich.doc
            .record(rich.doc.root_records[0])
            .unwrap()
            .children(rich.ids.ped_itens)[0]
    };
    let kpi_before_live =
        cdp.eval_json("return (document.querySelector('.ndv-kpi-value')||{}).textContent||'';");
    hist.apply(
        &mut rich.doc,
        Operation::Data(DataOp::SetCellValue {
            address: CellAddress::new(target_rec, kpi_field_id),
            value: Value::Number(Decimal::from_i64(999_000)),
        }),
        "Edit KPI Field Live",
    )
    .unwrap();
    rev += 1;
    srv.set_data_stale(false);
    push_snapshot_to_server(&srv, &rich.doc, &cur_dash, sheet_id, rev, Locale::PtBr);
    thread::sleep(Duration::from_millis(220));
    let kpi_live =
        cdp.eval_json("return (document.querySelector('.ndv-kpi-value')||{}).textContent||'';");
    println!("KPI antes={kpi_before_live} -> após edição ao vivo na grade={kpi_live}");
    assert_ne!(
        kpi_live, kpi_before_live,
        "KPI deve atualizar ao vivo ao editar célula na grade"
    );

    // Renomeia campo e bloco na grade -> dashboard deve continuar sem erros/degradação!
    hist.apply(
        &mut rich.doc,
        Operation::Schema(SchemaOp::RenameField {
            type_id: kpi_type_id,
            field_id: kpi_field_id,
            new_name: "Valor Renomeado".into(),
        }),
        "Rename field",
    )
    .unwrap();
    hist.apply(
        &mut rich.doc,
        Operation::Schema(SchemaOp::RenameRecordType {
            type_id: kpi_type_id,
            new_name: "Pedidos Renomeados".into(),
        }),
        "Rename block",
    )
    .unwrap();
    assert!(cur_dash
        .validate_against_schema(&rich.doc.schema)
        .is_empty());
    srv.update_editor_state(DashboardEditorStatePayload {
        sheet_id,
        schema: DashboardSchemaSummary::from_schema(&rich.doc.schema),
        dashboard: cur_dash.clone(),
        palettes: builtin_dashboard_palettes(),
        issues: Vec::new(),
        stale: false,
        preflight: None,
        is_multi_sheet: false,
        available_sheets: Vec::new(),
    });
    rev += 1;
    push_snapshot_to_server(&srv, &rich.doc, &cur_dash, sheet_id, rev, Locale::PtBr);
    thread::sleep(Duration::from_millis(160));
    let deg_after_rename =
        cdp.eval_json("return document.querySelectorAll('.ndv-degraded').length;");
    assert_eq!(
        deg_after_rename.as_u64(),
        Some(0),
        "renomear campo/bloco não deve degradar widgets"
    );

    // Simula exclusão de campo na grade -> estado degradado no navegador -> Ctrl+Z na grade restaura!
    hist.apply(
        &mut rich.doc,
        Operation::Schema(SchemaOp::RemoveField {
            type_id: kpi_type_id,
            field_id: kpi_field_id,
        }),
        "Remove field",
    )
    .unwrap();
    let issues_after_del = cur_dash.validate_against_schema(&rich.doc.schema);
    assert!(!issues_after_del.is_empty());
    srv.update_editor_state(DashboardEditorStatePayload {
        sheet_id,
        schema: DashboardSchemaSummary::from_schema(&rich.doc.schema),
        dashboard: cur_dash.clone(),
        palettes: builtin_dashboard_palettes(),
        issues: issues_after_del,
        stale: false,
        preflight: None,
        is_multi_sheet: false,
        available_sheets: Vec::new(),
    });
    thread::sleep(Duration::from_millis(160));
    let deg_count = cdp.eval_json("return document.querySelectorAll('.ndv-degraded').length;");
    assert!(
        deg_count.as_u64().unwrap_or(0) >= 1,
        "widget deve entrar em estado degradado ao excluir campo"
    );

    // Ctrl+Z na grade do Nestor restaura campo -> widget volta a funcionar automaticamente!
    hist.undo(&mut rich.doc).unwrap();
    assert!(cur_dash
        .validate_against_schema(&rich.doc.schema)
        .is_empty());
    srv.update_editor_state(DashboardEditorStatePayload {
        sheet_id,
        schema: DashboardSchemaSummary::from_schema(&rich.doc.schema),
        dashboard: cur_dash.clone(),
        palettes: builtin_dashboard_palettes(),
        issues: Vec::new(),
        stale: false,
        preflight: None,
        is_multi_sheet: false,
        available_sheets: Vec::new(),
    });
    rev += 1;
    push_snapshot_to_server(&srv, &rich.doc, &cur_dash, sheet_id, rev, Locale::PtBr);
    thread::sleep(Duration::from_millis(180));
    let deg_after_undo = cdp.eval_json("return document.querySelectorAll('.ndv-degraded').length;");
    assert_eq!(
        deg_after_undo.as_u64(),
        Some(0),
        "Ctrl+Z na grade deve restaurar widget degradado"
    );

    // 10. F5 reload preserva sessão e estado
    cdp.reload();
    thread::sleep(Duration::from_millis(600));
    let after_f5 = cdp.eval_json(
        "return { widgets: document.querySelectorAll('.ndv-widget').length, connected: document.getElementById('conn-status').classList.contains('ok') };",
    );
    assert_eq!(after_f5["widgets"].as_u64(), Some(4));
    assert_eq!(after_f5["connected"].as_bool(), Some(true));

    cdp.assert_clean_console("editor_full");

    // 11. Fechar aba encerra servidor automaticamente pela conexão + Reabrir em novo servidor preserva estado + SheetDeleted notifica navegador!
    cdp.close_target();
    let close_deadline = Instant::now() + Duration::from_secs(4);
    let mut closed = false;
    while Instant::now() < close_deadline {
        if srv
            .drain_events()
            .contains(&DashboardHostEvent::ClosedByClient)
            || srv.is_stopped()
        {
            closed = true;
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    assert!(
        closed,
        "fechar aba deve encerrar DashboardServer pela conexão"
    );

    // Reabrir em novo servidor com o mesmo DashboardDef salvo e testar shutdown_sheet_deleted
    let srv2 = DashboardServer::start(ctx, fast_cfg(), Arc::new(|| {})).unwrap();
    let mut pals2 = builtin_dashboard_palettes();
    pals2.extend(user_palettes.iter().cloned());
    srv2.update_editor_state(DashboardEditorStatePayload {
        sheet_id,
        schema: DashboardSchemaSummary::from_schema(&rich.doc.schema),
        dashboard: cur_dash.clone(),
        palettes: pals2,
        issues: Vec::new(),
        stale: false,
        preflight: None,
        is_multi_sheet: false,
        available_sheets: Vec::new(),
    });
    push_snapshot_to_server(&srv2, &rich.doc, &cur_dash, sheet_id, rev, Locale::PtBr);
    let mut cdp2 = CdpSession::launch(srv2.bootstrap_url(), "editor_reopen");
    thread::sleep(Duration::from_millis(600));
    let reopened = cdp2.eval_json(
        "return { widgets: document.querySelectorAll('.ndv-widget').length, connected: document.getElementById('conn-status').classList.contains('ok') };",
    );
    assert_eq!(
        reopened["widgets"].as_u64(),
        Some(4),
        "reabrir deve restaurar os 4 widgets"
    );
    assert_eq!(reopened["connected"].as_bool(), Some(true));
    srv2.shutdown_sheet_deleted();
    thread::sleep(Duration::from_millis(250));
    let deleted_st = cdp2.eval_json(
        "return { errBadge: document.getElementById('conn-status').classList.contains('err'), bannerVis: document.getElementById('editor-banner').classList.contains('visible') };",
    );
    assert_eq!(deleted_st["errBadge"].as_bool(), Some(true));
    assert_eq!(deleted_st["bannerVis"].as_bool(), Some(true));
    cdp2.assert_clean_console("editor_reopen");
}

#[test]
#[ignore = "requer Brave instalado no ambiente Linux (matriz completa de filtros E2E)"]
fn verify_filter_matrix_editor_and_exported_html_cdp() {
    let rich = build_rich_doc();
    let sheet_id = SheetId::new();

    // Monta dashboard com TODOS os emissores e receptores em 3 níveis + bloco irmão + 2ª instância do mesmo tipo!
    let w_kpi_ped = WidgetId::from_u128(101);
    let w_bar_ped_1 = WidgetId::from_u128(102);
    let w_bar_ped_2 = WidgetId::from_u128(103); // 2ª instância bar_chart no MESMO bloco Pedido!
    let w_tbl_ped = WidgetId::from_u128(104);
    let w_kpi_item = WidgetId::from_u128(201);
    let w_bar_item = WidgetId::from_u128(202);
    let w_gantt_1 = WidgetId::from_u128(203);
    let w_gantt_2 = WidgetId::from_u128(204); // 2ª instância gantt no MESMO bloco Itens!
    let w_kpi_lote = WidgetId::from_u128(301);
    let w_kpi_pag = WidgetId::from_u128(401); // bloco irmão de Itens (filho de Pedido)

    let dash = DashboardDef {
        title: Some("Matriz de Filtros".into()),
        widgets: vec![
            DashboardWidget::kpi(
                w_kpi_ped,
                Some("KPI Pedidos".into()),
                GridRect::new(0, 0, 3, 2),
                rich.ids.root_type,
                None,
                DashboardAggKind::Count,
            ),
            DashboardWidget::kpi(
                w_kpi_item,
                Some("KPI Itens".into()),
                GridRect::new(3, 0, 3, 2),
                rich.ids.item_type,
                Some(rich.ids.item_qtde),
                DashboardAggKind::Sum,
            ),
            DashboardWidget::kpi(
                w_kpi_lote,
                Some("KPI Lotes".into()),
                GridRect::new(6, 0, 3, 2),
                rich.ids.lote_type,
                Some(rich.ids.lote_qtd),
                DashboardAggKind::Sum,
            ),
            DashboardWidget::kpi(
                w_kpi_pag,
                Some("KPI Pagamentos".into()),
                GridRect::new(9, 0, 3, 2),
                rich.ids.pag_type,
                Some(rich.ids.pag_val),
                DashboardAggKind::Sum,
            ),
            DashboardWidget::bar_chart(
                w_bar_ped_1,
                Some("Barras Pedido Cliente".into()),
                GridRect::new(0, 2, 4, 4),
                rich.ids.root_type,
                rich.ids.ped_cliente,
                None,
                DashboardAggKind::Count,
            ),
            DashboardWidget::bar_chart(
                w_bar_ped_2,
                Some("Barras Pedido Cidade".into()),
                GridRect::new(4, 2, 4, 4),
                rich.ids.root_type,
                rich.f_cidade,
                None,
                DashboardAggKind::Count,
            ),
            DashboardWidget::bar_chart(
                w_bar_item,
                Some("Barras Itens Produto".into()),
                GridRect::new(8, 2, 4, 4),
                rich.ids.item_type,
                rich.ids.item_prod,
                Some(rich.ids.item_qtde),
                DashboardAggKind::Sum,
            ),
            DashboardWidget::nested_table(
                w_tbl_ped,
                Some("Tabela Pedidos".into()),
                GridRect::new(0, 6, 6, 5),
                rich.ids.root_type,
                vec![
                    (rich.ids.root_type, vec![rich.ids.ped_cliente], true),
                    (
                        rich.ids.item_type,
                        vec![rich.ids.item_prod, rich.ids.item_qtde],
                        false,
                    ),
                ],
                true,
            ),
            DashboardWidget::gantt(
                w_gantt_1,
                Some("Gantt 1".into()),
                GridRect::new(6, 6, 3, 5),
                rich.ids.item_type,
                Some(rich.ids.item_prod),
                rich.f_start,
                rich.f_end,
                Some(rich.f_prog),
                true,
            ),
            DashboardWidget::gantt(
                w_gantt_2,
                Some("Gantt 2".into()),
                GridRect::new(9, 6, 3, 5),
                rich.ids.item_type,
                Some(rich.ids.item_prod),
                rich.f_start,
                rich.f_end,
                Some(rich.f_prog),
                true,
            ),
        ],
        ..DashboardDef::new_empty()
    };

    let snap = project_dashboard_data(
        &rich.doc,
        &dash,
        None,
        &DashboardProjectionOptions {
            sheet_id,
            sheet_name: "Pedidos".into(),
            doc_title: "Matriz".into(),
            data_revision: 1,
            locale: Locale::PtBr,
            number_locale: NumberLocale::PT_BR,
        },
    );
    let gz = encode_snapshot_gzip(&snap, false).unwrap();
    let ns = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let html_path = std::env::temp_dir().join(format!("nestor_matrix_{ns}.html"));
    export_standalone_html_atomic(&html_path, &dash, &snap, &gz, &HtmlExportOptions::default())
        .unwrap();

    // Executa TODA a matriz no HTML exportado offline (`file://`) E no Editor ao vivo!
    let srv = DashboardServer::start(
        DashboardSheetContext {
            sheet_id,
            sheet_name: "Pedidos".into(),
            doc_title: "Matriz".into(),
            data_revision: 1,
            record_count: rich.doc.total_records(),
            dark_mode: false,
            locale: "pt-BR".into(),
        },
        fast_cfg(),
        Arc::new(|| {}),
    )
    .unwrap();
    srv.update_editor_state(DashboardEditorStatePayload {
        sheet_id,
        schema: DashboardSchemaSummary::from_schema(&rich.doc.schema),
        dashboard: dash.clone(),
        palettes: builtin_dashboard_palettes(),
        issues: Vec::new(),
        stale: false,
        preflight: None,
        is_multi_sheet: false,
        available_sheets: Vec::new(),
    });
    srv.update_snapshot(gz);

    let file_url = format!("file://{}", html_path.display());
    for (mode_label, url, go_offline) in [
        ("exported_html", file_url.as_str(), true),
        ("live_editor", srv.bootstrap_url(), false),
    ] {
        let mut cdp = CdpSession::launch(if go_offline { "about:blank" } else { url }, mode_label);
        if go_offline {
            cdp.go_offline();
            cdp.navigate(url);
        }

        // Aguarda os 10 widgets renderizarem
        let read_state = |cdp: &mut CdpSession| -> serde_json::Value {
            cdp.eval_json(&format!(
                "function w(id){{ return document.querySelector('[data-widget-id=\"'+id+'\"]'); }}\
                 function kpi(id){{ return (w(id)&&w(id).querySelector('.ndv-kpi-value')||{{}}).textContent||''; }}\
                 function bars(id){{ return Number((w(id)&&w(id).querySelector('.ndv-echarts-host')||{{}}).dataset?.barCount||0); }}\
                 function rows(id){{ return w(id)?w(id).querySelectorAll('.ndv-table-row').length:0; }}\
                 function gantt(id){{ return w(id)?w(id).querySelectorAll('.ndv-gantt-bar').length:0; }}\
                 return {{ \
                   totalW: document.querySelectorAll('.ndv-widget').length,\
                   crumbs: document.querySelectorAll('.ndv-crumb-chip').length,\
                   kpiPed: kpi('{w_kpi_ped}'), kpiItem: kpi('{w_kpi_item}'), kpiLote: kpi('{w_kpi_lote}'), kpiPag: kpi('{w_kpi_pag}'),\
                   barPed1: bars('{w_bar_ped_1}'), barPed2: bars('{w_bar_ped_2}'), barItem: bars('{w_bar_item}'),\
                   tblRows: rows('{w_tbl_ped}'), gantt1: gantt('{w_gantt_1}'), gantt2: gantt('{w_gantt_2}')\
                 }};"
            ))
        };

        let mut base = serde_json::Value::Null;
        for _ in 0..40 {
            let st = read_state(&mut cdp);
            if st["totalW"].as_u64() == Some(10)
                && !st["kpiPed"].as_str().unwrap_or("").is_empty()
                && st["barPed1"].as_u64().unwrap_or(0) > 0
            {
                base = st;
                break;
            }
            thread::sleep(Duration::from_millis(100));
        }
        println!("[{mode_label}] base={base}");
        assert_eq!(base["totalW"].as_u64(), Some(10));

        let click_bar = |cdp: &mut CdpSession, wid: WidgetId, bar_idx: usize| {
            let pt = cdp.eval_json(&format!(
                "const h = document.querySelector('[data-widget-id=\"{wid}\"] .ndv-echarts-host');\
                 h.scrollIntoView({{ block: 'center' }});\
                 const ch = window.nestorECharts.getInstanceByDom(h);\
                 const v = ch.getOption().series[0].data[{bar_idx}].value;\
                 const px = ch.convertToPixel({{ seriesIndex: 0 }}, [{bar_idx}, v * 0.5]);\
                 const r = h.getBoundingClientRect();\
                 return {{ x: r.left + px[0], y: r.top + px[1] }};"
            ));
            cdp.click_xy(pt["x"].as_f64().unwrap(), pt["y"].as_f64().unwrap());
        };

        // A) Emissor: Barras Pedido 1 -> filtra KPI Pedido, Barras Pedido 2 (2ª instância!), Tabela, Itens, Lotes, Pagamentos; autoexclui Barras Pedido 1
        click_bar(&mut cdp, w_bar_ped_1, 0);
        let st_a = read_state(&mut cdp);
        println!("[{mode_label}] after bar_ped_1[0]: {st_a}");
        assert_eq!(st_a["crumbs"].as_u64(), Some(1));
        assert_eq!(
            st_a["barPed1"], base["barPed1"],
            "[{mode_label}] emissor bar_ped_1 autoexcluído"
        );
        assert_ne!(
            st_a["kpiPed"], base["kpiPed"],
            "[{mode_label}] KPI mesmo bloco Pedido deve filtrar"
        );
        assert!(
            st_a["barPed2"].as_u64().unwrap() < base["barPed2"].as_u64().unwrap(),
            "[{mode_label}] 2ª instância Barras mesmo bloco deve filtrar"
        );
        assert!(
            st_a["tblRows"].as_u64().unwrap() < base["tblRows"].as_u64().unwrap(),
            "[{mode_label}] Tabela mesmo bloco deve filtrar"
        );
        assert_ne!(
            st_a["kpiItem"], base["kpiItem"],
            "[{mode_label}] descendente Itens deve filtrar"
        );
        assert_ne!(
            st_a["kpiLote"], base["kpiLote"],
            "[{mode_label}] neto Lotes deve filtrar"
        );
        assert_ne!(
            st_a["kpiPag"], base["kpiPag"],
            "[{mode_label}] descendente Pagamentos deve filtrar"
        );
        assert!(
            st_a["gantt1"].as_u64().unwrap() < base["gantt1"].as_u64().unwrap(),
            "[{mode_label}] descendente Gantt deve filtrar"
        );

        // Desmarcar clicando na MESMA barra novamente -> restaura tudo!
        click_bar(&mut cdp, w_bar_ped_1, 0);
        let st_a_clear = read_state(&mut cdp);
        assert_eq!(st_a_clear["crumbs"].as_u64(), Some(0));
        assert_eq!(st_a_clear["kpiPed"], base["kpiPed"]);
        assert_eq!(st_a_clear["kpiItem"], base["kpiItem"]);

        // B) Emissor: Barras Itens (nível 2) -> filtra KPI Itens, Gantt 1/2, Lotes; NÃO filtra Ancestral Pedido nem Irmão Pagamentos!
        click_bar(&mut cdp, w_bar_item, 0);
        let st_b = read_state(&mut cdp);
        println!("[{mode_label}] after bar_item[0]: {st_b}");
        assert_eq!(st_b["crumbs"].as_u64(), Some(1));
        assert_eq!(
            st_b["barItem"], base["barItem"],
            "[{mode_label}] emissor bar_item autoexcluído"
        );
        assert_ne!(
            st_b["kpiItem"], base["kpiItem"],
            "[{mode_label}] KPI mesmo bloco Itens deve filtrar"
        );
        assert!(
            st_b["gantt1"].as_u64().unwrap() < base["gantt1"].as_u64().unwrap(),
            "[{mode_label}] Gantt mesmo bloco Itens deve filtrar"
        );
        assert_ne!(
            st_b["kpiLote"], base["kpiLote"],
            "[{mode_label}] descendente Lotes deve filtrar"
        );
        assert_eq!(
            st_b["kpiPed"], base["kpiPed"],
            "[{mode_label}] ANCESTRAL Pedido NÃO deve filtrar"
        );
        assert_eq!(
            st_b["kpiPag"], base["kpiPag"],
            "[{mode_label}] IRMÃO Pagamentos NÃO deve filtrar"
        );

        // Desmarca bar_item[0] clicando novamente na mesma barra antes da combinação C
        click_bar(&mut cdp, w_bar_item, 0);
        assert_eq!(
            read_state(&mut cdp)["crumbs"].as_u64(),
            Some(0),
            "[{mode_label}] clicar novamente na mesma barra de Itens deve remover o filtro"
        );

        // C) Combinar: clicar em linha Pedido na Tabela + barra Itens -> 2 chips; remover chip Itens (×) mantém Pedido!
        cdp.eval_json(&format!(
            "const r = document.querySelector('[data-widget-id=\"{w_tbl_ped}\"] .ndv-table-row'); r.scrollIntoView({{block:'center'}}); r.click(); return true;"
        ));
        thread::sleep(Duration::from_millis(120));
        click_bar(&mut cdp, w_bar_item, 0);
        let st_comb = read_state(&mut cdp);
        println!("[{mode_label}] combined Pedido+Item: {st_comb}");
        assert_eq!(
            st_comb["crumbs"].as_u64(),
            Some(2),
            "[{mode_label}] combinação pai+filho deve mostrar 2 chips"
        );
        // Remove o 2º chip (Item)
        cdp.eval_json("const xs = document.querySelectorAll('.ndv-crumb-close'); xs[xs.length - 1].click(); return true;");
        thread::sleep(Duration::from_millis(120));
        let st_after_x = read_state(&mut cdp);
        assert_eq!(
            st_after_x["crumbs"].as_u64(),
            Some(1),
            "[{mode_label}] remover chip filho deve manter filtro pai"
        );
        assert_ne!(st_after_x["kpiPed"], base["kpiPed"]);
        // Limpar tudo
        cdp.eval_json("document.querySelector('.ndv-crumb-clear').click(); return true;");
        thread::sleep(Duration::from_millis(120));
        assert_eq!(read_state(&mut cdp)["crumbs"].as_u64(), Some(0));

        // D) Emissor: Gantt 1 (Itens) -> autoexclui Gantt 1, filtra Gantt 2 (2ª instância!), KPI Itens, Barras Itens, Lotes; NÃO filtra Pedido nem Pagamentos!
        let g_pt = cdp.eval_json(&format!(
            "const row = document.querySelector('[data-widget-id=\"{w_gantt_1}\"] .ndv-gantt-row'); row.scrollIntoView({{block:'center'}}); const r = row.getBoundingClientRect(); return {{ x: r.left + 30, y: r.top + r.height/2 }};"
        ));
        cdp.click_xy(g_pt["x"].as_f64().unwrap(), g_pt["y"].as_f64().unwrap());
        let st_d = read_state(&mut cdp);
        println!("[{mode_label}] after gantt_1[0]: {st_d}");
        assert_eq!(st_d["crumbs"].as_u64(), Some(1));
        assert_eq!(
            st_d["gantt1"], base["gantt1"],
            "[{mode_label}] emissor gantt_1 autoexcluído"
        );
        assert_eq!(
            st_d["gantt2"].as_u64(),
            Some(1),
            "[{mode_label}] 2ª instância gantt_2 no mesmo bloco deve filtrar para 1 tarefa"
        );
        assert_ne!(st_d["kpiItem"], base["kpiItem"]);
        assert_eq!(
            st_d["kpiPed"], base["kpiPed"],
            "[{mode_label}] ancestral Pedido inalterado"
        );
        assert_eq!(
            st_d["kpiPag"], base["kpiPag"],
            "[{mode_label}] irmão Pagamentos inalterado"
        );

        cdp.assert_clean_console(mode_label);
    }

    srv.shutdown();
    let _ = std::fs::remove_file(&html_path);
}

#[test]
#[ignore = "requer Brave e Firefox instalados no ambiente Linux (dados difíceis, 5 idiomas, tela estreita, offline)"]
fn verify_difficult_data_5_locales_narrow_screen_and_offline_cdp() {
    let ns = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("nestor_diff_{ns}"));
    std::fs::create_dir_all(&dir).unwrap();

    // --- Cenário 1: Aba VAZIA (0 registros) ---
    let f_cat = FieldDef::scalar("Categoria", ScalarKind::Text);
    let f_cat_id = f_cat.id;
    let f_val = FieldDef::scalar("Valor", ScalarKind::Number);
    let f_val_id = f_val.id;
    let f_div = {
        let mut f = FieldDef::scalar("Razao", ScalarKind::Number);
        f.formula = Some(format!("=@F({})/0", f_val_id.0)); // força #DIV/0!
        f
    };
    let f_div_id = f_div.id;
    let f_ini = FieldDef::scalar("Inicio", ScalarKind::Date);
    let f_ini_id = f_ini.id;
    let f_fim = FieldDef::scalar("Fim", ScalarKind::Date);
    let f_fim_id = f_fim.id;
    let root_td = TypeDef::new("Lancamentos", vec![f_cat, f_val, f_div, f_ini, f_fim]);
    let root_tid = root_td.id;
    let schema = Schema::from_types(root_tid, HashMap::from([(root_tid, root_td)]));

    let dash_empty = DashboardDef {
        title: Some("Vazio".into()),
        widgets: vec![
            DashboardWidget::kpi(
                WidgetId::from_u128(1),
                Some("Soma".into()),
                GridRect::new(0, 0, 4, 2),
                root_tid,
                Some(f_val_id),
                DashboardAggKind::Sum,
            ),
            DashboardWidget::bar_chart(
                WidgetId::from_u128(2),
                Some("Barras".into()),
                GridRect::new(4, 0, 8, 4),
                root_tid,
                f_cat_id,
                Some(f_val_id),
                DashboardAggKind::Sum,
            ),
            DashboardWidget::nested_table(
                WidgetId::from_u128(3),
                Some("Tabela".into()),
                GridRect::new(0, 4, 6, 4),
                root_tid,
                vec![(root_tid, vec![f_cat_id, f_val_id], true)],
                true,
            ),
            DashboardWidget::gantt(
                WidgetId::from_u128(4),
                Some("Gantt".into()),
                GridRect::new(6, 4, 6, 4),
                root_tid,
                Some(f_cat_id),
                f_ini_id,
                f_fim_id,
                None,
                true,
            ),
        ],
        ..DashboardDef::new_empty()
    };

    let empty_doc = Document::from_parts("Vazio", schema.clone());
    let empty_opts = DashboardProjectionOptions {
        sheet_id: SheetId::new(),
        sheet_name: "Vazio".into(),
        doc_title: "Vazio".into(),
        data_revision: 1,
        locale: Locale::PtBr,
        number_locale: NumberLocale::PT_BR,
    };
    let empty_snap = project_dashboard_data(&empty_doc, &dash_empty, None, &empty_opts);
    let empty_gz = encode_snapshot_gzip(&empty_snap, false).unwrap();
    let empty_html_path = dir.join("empty.html");
    export_standalone_html_atomic(
        &empty_html_path,
        &dash_empty,
        &empty_snap,
        &empty_gz,
        &HtmlExportOptions::default(),
    )
    .unwrap();

    let mut cdp = CdpSession::launch("about:blank", "difficult_all");
    cdp.go_offline();
    cdp.navigate(&format!("file://{}", empty_html_path.display()));
    thread::sleep(Duration::from_millis(500));
    let st_empty = cdp.eval_json(
        "return { w: document.querySelectorAll('.ndv-widget').length, kpi: (document.querySelector('.ndv-kpi-value')||{}).textContent||'' };",
    );
    println!("Cenário vazio: {st_empty}");
    assert_eq!(st_empty["w"].as_u64(), Some(4));
    assert_eq!(
        st_empty["kpi"].as_str(),
        Some("—"),
        "§5.2 / DEF-01: KPI soma em aba vazia deve exibir — em vez de 0"
    );
    cdp.assert_clean_console("empty");

    // --- Cenário 2: Nulos, Negativos, Erro de Fórmula (#DIV/0!), 45 Categorias + Outros, Acentos + tentativa XSS, Datas invertidas ---
    let mut hard_doc = Document::from_parts("Dificil", schema.clone());
    let mut hist = UndoHistory::new();
    let mut add_row = |cat: Value, val: Value, ini: Value, fim: Value| {
        let mut sub = RecordSubtree::new_empty(RecordId::new(), root_tid);
        sub.scalar_values.insert(f_cat_id, cat);
        sub.scalar_values.insert(f_val_id, val);
        sub.scalar_values.insert(f_ini_id, ini);
        sub.scalar_values.insert(f_fim_id, fim);
        let idx = hard_doc.root_records.len();
        let _ = hist.apply(
            &mut hard_doc,
            Operation::Data(DataOp::InsertRecord {
                record: sub,
                index: idx,
            }),
            "row",
        );
    };
    // Nulos, negativos, datas invertidas e tentativa XSS/acentos/nome longo
    add_row(
        Value::Null,
        Value::Number(Decimal::from_parts(-15050, 2).unwrap()),
        Value::Null,
        Value::Null,
    );
    add_row(
        Value::Text("Ação & Coração — Departamento Extraordinariamente Longo São Paulo </script><img src=x onerror=window.__xss=1>".into()),
        Value::Number(Decimal::from_parts(-4200, 2).unwrap()),
        Value::Date(NaiveDate::from_ymd(2026, 5, 10).unwrap()),
        Value::Date(NaiveDate::from_ymd(2026, 5, 1).unwrap()), // invertida!
    );
    add_row(
        Value::Text("Categoria Nula Valor".into()),
        Value::Null,
        Value::Date(NaiveDate::from_ymd(2026, 5, 2).unwrap()),
        Value::Date(NaiveDate::from_ymd(2026, 5, 8).unwrap()),
    );
    for i in 1..=45i64 {
        add_row(
            Value::Text(format!("Cat-{i:02}-ÁÉÍÓÚ")),
            Value::Number(Decimal::from_i64(i * 100)),
            Value::Date(NaiveDate::from_ymd(2026, 5, 1).unwrap()),
            Value::Date(NaiveDate::from_ymd(2026, 5, 15).unwrap()),
        );
    }

    let mut hard_bar = DashboardWidget::bar_chart(
        WidgetId::from_u128(22),
        Some("Top 10 + Outros".into()),
        GridRect::new(4, 0, 8, 4),
        root_tid,
        f_cat_id,
        Some(f_val_id),
        DashboardAggKind::Sum,
    );
    hard_bar.config["max_bars"] = serde_json::json!(10);
    hard_bar.config["group_others"] = serde_json::json!(true);

    let mut neg_bar = DashboardWidget::bar_chart(
        WidgetId::from_u128(26),
        Some("Negativos Visíveis".into()),
        GridRect::new(0, 4, 12, 4),
        root_tid,
        f_cat_id,
        Some(f_val_id),
        DashboardAggKind::Sum,
    );
    neg_bar.config["sort"] = serde_json::json!("value_asc");
    neg_bar.config["max_bars"] = serde_json::json!(5);
    neg_bar.config["group_others"] = serde_json::json!(false);

    let dash_hard = DashboardDef {
        title: Some("Dados Difíceis — Ação & </script>".into()),
        widgets: vec![
            DashboardWidget::kpi(
                WidgetId::from_u128(21),
                Some("Soma".into()),
                GridRect::new(0, 0, 4, 2),
                root_tid,
                Some(f_val_id),
                DashboardAggKind::Sum,
            ),
            DashboardWidget::kpi(
                WidgetId::from_u128(25),
                Some("Erro Formula".into()),
                GridRect::new(0, 2, 4, 2),
                root_tid,
                Some(f_div_id),
                DashboardAggKind::Sum,
            ),
            hard_bar,
            neg_bar,
            DashboardWidget::nested_table(
                WidgetId::from_u128(23),
                Some("Tabela".into()),
                GridRect::new(0, 8, 6, 5),
                root_tid,
                vec![(root_tid, vec![f_cat_id, f_val_id, f_div_id], true)],
                true,
            ),
            DashboardWidget::gantt(
                WidgetId::from_u128(24),
                Some("Gantt".into()),
                GridRect::new(6, 8, 6, 5),
                root_tid,
                Some(f_cat_id),
                f_ini_id,
                f_fim_id,
                None,
                true,
            ),
        ],
        ..DashboardDef::new_empty()
    };
    let hard_snap = project_dashboard_data(&hard_doc, &dash_hard, None, &empty_opts);
    let hard_gz = encode_snapshot_gzip(&hard_snap, false).unwrap();
    let hard_html_path = dir.join("hard.html");
    export_standalone_html_atomic(
        &hard_html_path,
        &dash_hard,
        &hard_snap,
        &hard_gz,
        &HtmlExportOptions::default(),
    )
    .unwrap();

    cdp.navigate(&format!("file://{}", hard_html_path.display()));
    thread::sleep(Duration::from_millis(600));
    let st_hard = cdp.eval_json(
        "const hTop = document.querySelector('[data-widget-id=\"00000000-0000-0000-0000-000000000016\"] .ndv-echarts-host');\
         const hNeg = document.querySelector('[data-widget-id=\"00000000-0000-0000-0000-00000000001a\"] .ndv-echarts-host');\
         const chNeg = window.nestorECharts.getInstanceByDom(hNeg);\
         const sData = chNeg ? chNeg.getOption().series[0].data : [];\
         const hasNeg = sData.some(d => d && d.value < 0);\
         const negLabelBottom = sData.every(d => !d || d.value >= 0 || (d.label && d.label.position === 'bottom'));\
         return {\
           xss: Boolean(window.__xss),\
           bars: Number((hTop||{}).dataset?.barCount||0),\
           hasNeg,\
           negLabelBottom,\
           hasInverted: document.querySelectorAll('.ndv-gantt-bar.invalid').length,\
           kpiErr: (document.querySelector('[data-widget-id=\"00000000-0000-0000-0000-000000000019\"] .ndv-kpi-value')||{}).textContent||''\
         };",
    );
    println!("Cenário dados difíceis: {st_hard}");
    assert_eq!(
        st_hard["kpiErr"].as_str(),
        Some("—"),
        "§5.2 / DEF-01: KPI soma com todos os valores em erro/Null deve exibir — em vez de 0"
    );
    assert_eq!(
        st_hard["xss"].as_bool(),
        Some(false),
        "XSS nunca pode executar"
    );
    assert_eq!(
        st_hard["bars"].as_u64(),
        Some(10),
        "45 categorias devem ser agregadas em Top 9 + Outros = 10"
    );
    assert_eq!(
        st_hard["hasNeg"].as_bool(),
        Some(true),
        "gráfico ascendente deve exibir barras negativas"
    );
    assert_eq!(
        st_hard["hasInverted"].as_u64(),
        Some(1),
        "data invertida no Gantt deve ser sinalizada"
    );
    assert_eq!(
        st_hard["negLabelBottom"].as_bool(),
        Some(true),
        "barras negativas devem posicionar rótulo na ponta inferior (bottom) sem sobrepor o eixo"
    );

    // Clicar na barra "Outros" (última barra, índice 9) deve filtrar o KPI!
    let kpi_hard_before = cdp.eval_json("return (document.querySelector('[data-widget-id=\"00000000-0000-0000-0000-000000000015\"] .ndv-kpi-value')||{}).textContent||'';");
    let others_pt = cdp.eval_json(
        "const h = document.querySelector('.ndv-echarts-host'); const ch = window.nestorECharts.getInstanceByDom(h); const d = ch.getOption().series[0].data; const idx = d.length - 1; const px = ch.convertToPixel({seriesIndex:0}, [idx, d[idx].value * 0.5]); const r = h.getBoundingClientRect(); return { x: r.left + px[0], y: r.top + px[1] };",
    );
    cdp.click_xy(
        others_pt["x"].as_f64().unwrap(),
        others_pt["y"].as_f64().unwrap(),
    );
    let kpi_hard_after = cdp.eval_json("return { crumbs: document.querySelectorAll('.ndv-crumb-chip').length, kpi: (document.querySelector('[data-widget-id=\"00000000-0000-0000-0000-000000000015\"] .ndv-kpi-value')||{}).textContent||'' };");
    assert_eq!(kpi_hard_after["crumbs"].as_u64(), Some(1));
    assert_ne!(
        kpi_hard_after["kpi"], kpi_hard_before,
        "clicar na barra Outros deve filtrar o KPI"
    );
    cdp.assert_clean_console("difficult_data");

    // --- Cenário 3: Uma única categoria (e clique nela!) ---
    let mut single_doc = Document::from_parts("Unica", schema);
    let mut sub_single = RecordSubtree::new_empty(RecordId::new(), root_tid);
    sub_single
        .scalar_values
        .insert(f_cat_id, Value::Text("Única Categoria".into()));
    sub_single
        .scalar_values
        .insert(f_val_id, Value::Number(Decimal::from_i64(42)));
    hist.apply(
        &mut single_doc,
        Operation::Data(DataOp::InsertRecord {
            record: sub_single,
            index: 0,
        }),
        "single",
    )
    .unwrap();
    let dash_single = DashboardDef {
        title: Some("Uma Categoria".into()),
        widgets: vec![
            DashboardWidget::kpi(
                WidgetId::from_u128(31),
                Some("Soma".into()),
                GridRect::new(0, 0, 4, 2),
                root_tid,
                Some(f_val_id),
                DashboardAggKind::Sum,
            ),
            DashboardWidget::bar_chart(
                WidgetId::from_u128(32),
                Some("Barras".into()),
                GridRect::new(4, 0, 8, 4),
                root_tid,
                f_cat_id,
                Some(f_val_id),
                DashboardAggKind::Sum,
            ),
        ],
        ..DashboardDef::new_empty()
    };
    let s_snap = project_dashboard_data(&single_doc, &dash_single, None, &empty_opts);
    let s_gz = encode_snapshot_gzip(&s_snap, false).unwrap();
    let s_path = dir.join("single.html");
    export_standalone_html_atomic(
        &s_path,
        &dash_single,
        &s_snap,
        &s_gz,
        &HtmlExportOptions::default(),
    )
    .unwrap();
    cdp.navigate(&format!("file://{}", s_path.display()));
    thread::sleep(Duration::from_millis(500));
    let s_pt = cdp.eval_json(
        "const h = document.querySelector('.ndv-echarts-host'); const ch = window.nestorECharts.getInstanceByDom(h); const px = ch.convertToPixel({seriesIndex:0}, [0, 21]); const r = h.getBoundingClientRect(); return { x: r.left + px[0], y: r.top + px[1], bars: Number(h.dataset.barCount) };",
    );
    assert_eq!(s_pt["bars"].as_u64(), Some(1));
    cdp.click_xy(s_pt["x"].as_f64().unwrap(), s_pt["y"].as_f64().unwrap());
    let s_after =
        cdp.eval_json("return { crumbs: document.querySelectorAll('.ndv-crumb-chip').length };");
    assert_eq!(s_after["crumbs"].as_u64(), Some(1));
    cdp.assert_clean_console("single_category");

    // --- Cenário 4: Todos os 5 idiomas no HTML exportado real ---
    let (demo_doc, demo_ids) = build_demo_document();
    let demo_dash = DashboardDef {
        title: Some("Multi-Locale".into()),
        widgets: vec![
            DashboardWidget::kpi(
                WidgetId::from_u128(41),
                None,
                GridRect::new(0, 0, 4, 2),
                demo_ids.pag_type,
                Some(demo_ids.pag_val),
                DashboardAggKind::Sum,
            ),
            DashboardWidget::bar_chart(
                WidgetId::from_u128(42),
                None,
                GridRect::new(4, 0, 8, 4),
                demo_ids.item_type,
                demo_ids.item_prod,
                Some(demo_ids.item_qtde),
                DashboardAggKind::Sum,
            ),
        ],
        ..DashboardDef::new_empty()
    };
    for &loc in Locale::all() {
        let loc_snap = project_dashboard_data(
            &demo_doc,
            &demo_dash,
            None,
            &DashboardProjectionOptions {
                sheet_id: SheetId::new(),
                sheet_name: "Pedidos".into(),
                doc_title: "Demo".into(),
                data_revision: 1,
                locale: loc,
                number_locale: NumberLocale::from_locale(loc),
            },
        );
        let loc_gz = encode_snapshot_gzip(&loc_snap, false).unwrap();
        let loc_path = dir.join(format!("locale_{}.html", loc.code()));
        export_standalone_html_atomic(
            &loc_path,
            &demo_dash,
            &loc_snap,
            &loc_gz,
            &HtmlExportOptions::default(),
        )
        .unwrap();
        cdp.navigate(&format!("file://{}", loc_path.display()));
        thread::sleep(Duration::from_millis(450));
        let st_loc = cdp.eval_json(
            "return { lang: document.documentElement.lang, themeBtn: (document.querySelector('.ndv-theme-btn')||{}).textContent||'', kpi: (document.querySelector('.ndv-kpi-value')||{}).textContent||'' };",
        );
        assert_eq!(st_loc["lang"].as_str(), Some(loc.code()));
        assert_eq!(
            st_loc["themeBtn"].as_str(),
            Some(loc.strings().dashboard.web.theme_toggle.as_str())
        );
        assert!(!st_loc["kpi"].as_str().unwrap_or("").is_empty());
        cdp.assert_clean_console(&format!("locale_{}", loc.code()));
    }

    // --- Cenário 5: Tela estreita (390x844) no HTML exportado ---
    cdp.set_viewport(390, 844);
    cdp.navigate(&format!("file://{}", hard_html_path.display()));
    thread::sleep(Duration::from_millis(550));
    let narrow = cdp.eval_json(
        "return { innerW: window.innerWidth, scrollW: document.documentElement.scrollWidth, minWidgetW: Math.min(...Array.from(document.querySelectorAll('.ndv-widget'), el => Math.round(el.getBoundingClientRect().width))) };",
    );
    println!("Tela estreita (390x844) no HTML exportado: {narrow}");
    cdp.assert_clean_console("narrow_screen");
    // Verifica se há overflow horizontal ou esmagamento de widgets em 390px!
    assert!(
        narrow["scrollW"].as_u64().unwrap() <= 395,
        "overflow horizontal em tela estreita 390px: {narrow}"
    );
    assert!(
        narrow["minWidgetW"].as_u64().unwrap() >= 280,
        "widget esmagado em tela estreita 390px: {narrow}"
    );

    // --- Cenário 6: Privacidade do HTML (paleta secreta não usada + campos não escolhidos ausentes no gzip descomprimido) ---
    let html_txt = build_standalone_html(
        &demo_dash,
        &project_dashboard_data(&demo_doc, &demo_dash, None, &empty_opts),
        &encode_snapshot_gzip(
            &project_dashboard_data(&demo_doc, &demo_dash, None, &empty_opts),
            false,
        )
        .unwrap(),
        &HtmlExportOptions::default(),
    )
    .unwrap();
    let b64 = html_txt
        .split("<script type=\"application/octet-stream\" id=\"nestor-data\">")
        .nth(1)
        .unwrap()
        .split("</script>")
        .next()
        .unwrap();
    let (decoded_json, _) =
        decode_snapshot_gzip(&nestor_dashboard::base64_decode(b64).unwrap()).unwrap();
    assert!(
        !decoded_json.contains("Cliente"),
        "campo não escolhido não pode vazar"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
#[ignore = "executa Brave headless real via CDP — Parte 1: 3 emissores, erros de fórmula, importação de paleta F6 e troca 2ª/3ª aba"]
fn verify_parte1_three_emitters_formula_errors_palette_import_and_tab_switch_cdp() {
    use nestor_formulas::{compile_user_formula, DependencyGraph, FormulaLocale};

    let ns = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("nestor_p1_cdp_{ns}"));
    std::fs::create_dir_all(&dir).unwrap();

    // Documento com 6 linhas, 3 dimensões no mesmo bloco (Regiao, Canal, Status), datas e fórmula =Valor/Divisor com #DIV/0!
    let f_reg = FieldDef::scalar("Regiao", ScalarKind::Text);
    let f_can = FieldDef::scalar("Canal", ScalarKind::Text);
    let f_st = FieldDef::scalar("Status", ScalarKind::Text);
    let f_val = FieldDef::scalar("Valor", ScalarKind::Number);
    let f_den = FieldDef::scalar("Divisor", ScalarKind::Number);
    let f_ini = FieldDef::scalar("Inicio", ScalarKind::Date);
    let f_fim = FieldDef::scalar("Fim", ScalarKind::Date);
    let id_reg = f_reg.id;
    let id_can = f_can.id;
    let id_st = f_st.id;
    let id_val = f_val.id;
    let id_den = f_den.id;
    let id_ini = f_ini.id;
    let id_fim = f_fim.id;

    let root_td = TypeDef::new(
        "Vendas",
        vec![f_reg, f_can, f_st, f_val, f_den, f_ini, f_fim],
    );
    let root_tid = root_td.id;
    let mut types = HashMap::new();
    types.insert(root_tid, root_td);
    let mut schema = Schema::from_types(root_tid, types);
    let dag = DependencyGraph::from_schema(&schema);
    let comp = compile_user_formula(
        "=[Valor]/[Divisor]",
        root_tid,
        None,
        &schema,
        &dag,
        FormulaLocale::PtBr,
    )
    .unwrap();
    let mut f_taxa = FieldDef::scalar("Taxa", ScalarKind::Number);
    f_taxa.formula = Some(comp.canonical);
    let id_taxa = f_taxa.id;
    schema.type_def_mut(root_tid).unwrap().fields.push(f_taxa);

    let mut doc = Document::from_parts("Parte1", schema);
    let rows = [
        ("Sul", "Web", "Pago", 100, 0, 1, 5),       // r0: #DIV/0!
        ("Sul", "Web", "Pago", 200, 2, 2, 6),       // r1: 100
        ("Sul", "Web", "Aberto", 300, 3, 3, 7),     // r2: 100
        ("Sul", "Loja", "Pago", 400, 0, 4, 8),      // r3: #DIV/0!
        ("Norte", "Web", "Pago", 500, 5, 5, 9),     // r4: 100
        ("Norte", "Loja", "Aberto", 600, 6, 6, 10), // r5: 100
    ];
    for (reg, can, st, val, den, d1, d2) in rows {
        let mut sub = RecordSubtree::new_empty(RecordId::new(), root_tid);
        sub.scalar_values.insert(id_reg, Value::Text(reg.into()));
        sub.scalar_values.insert(id_can, Value::Text(can.into()));
        sub.scalar_values.insert(id_st, Value::Text(st.into()));
        sub.scalar_values
            .insert(id_val, Value::Number(Decimal::from_i64(val)));
        sub.scalar_values
            .insert(id_den, Value::Number(Decimal::from_i64(den)));
        sub.scalar_values.insert(
            id_ini,
            Value::Date(NaiveDate::from_ymd(2026, 4, d1).unwrap()),
        );
        sub.scalar_values.insert(
            id_fim,
            Value::Date(NaiveDate::from_ymd(2026, 4, d2).unwrap()),
        );
        doc.insert_subtree_at(None, doc.root_records.len(), sub);
    }

    let w_kpi = WidgetId::from_u128(101);
    let w_bar1 = WidgetId::from_u128(102);
    let w_bar2 = WidgetId::from_u128(103);
    let w_bar3 = WidgetId::from_u128(104);
    let w_tbl = WidgetId::from_u128(105);
    let w_gantt = WidgetId::from_u128(106);

    let dash = DashboardDef {
        title: Some("Parte 1 E2E".into()),
        widgets: vec![
            DashboardWidget::kpi(
                w_kpi,
                Some("KPI Taxa".into()),
                GridRect::new(0, 0, 4, 2),
                root_tid,
                Some(id_taxa),
                DashboardAggKind::Sum,
            ),
            DashboardWidget::bar_chart(
                w_bar1,
                Some("Por Região".into()),
                GridRect::new(4, 0, 4, 4),
                root_tid,
                id_reg,
                Some(id_taxa),
                DashboardAggKind::Sum,
            ),
            DashboardWidget::bar_chart(
                w_bar2,
                Some("Por Canal".into()),
                GridRect::new(8, 0, 4, 4),
                root_tid,
                id_can,
                Some(id_val),
                DashboardAggKind::Sum,
            ),
            DashboardWidget::bar_chart(
                w_bar3,
                Some("Por Status".into()),
                GridRect::new(0, 2, 4, 4),
                root_tid,
                id_st,
                Some(id_val),
                DashboardAggKind::Sum,
            ),
            DashboardWidget::nested_table(
                w_tbl,
                Some("Tabela".into()),
                GridRect::new(4, 4, 4, 4),
                root_tid,
                vec![(root_tid, vec![id_reg, id_can, id_st, id_taxa], true)],
                true,
            ),
            DashboardWidget::gantt(
                w_gantt,
                Some("Gantt".into()),
                GridRect::new(8, 4, 4, 4),
                root_tid,
                Some(id_reg),
                id_ini,
                id_fim,
                Some(id_taxa),
                true,
            ),
        ],
        ..DashboardDef::new_empty()
    };

    let sheet2 = SheetId::new();
    let opts2 = DashboardProjectionOptions {
        sheet_id: sheet2,
        sheet_name: "Aba 2 Vendas".into(),
        doc_title: "Multi".into(),
        data_revision: 1,
        locale: Locale::PtBr,
        number_locale: NumberLocale::PT_BR,
    };
    let snap2 = project_dashboard_data(&doc, &dash, None, &opts2);
    let gz2 = encode_snapshot_gzip(&snap2, false).unwrap();

    // Também exporta HTML standalone para testar os mesmos cliques em file://
    let html_path = dir.join("parte1.html");
    export_standalone_html_atomic(
        &html_path,
        &dash,
        &snap2,
        &gz2,
        &HtmlExportOptions::default(),
    )
    .unwrap();

    let ctx2 = DashboardSheetContext {
        sheet_id: sheet2,
        sheet_name: "Aba 2 Vendas".into(),
        doc_title: "Multi".into(),
        data_revision: 1,
        record_count: doc.total_records(),
        dark_mode: false,
        locale: "pt-BR".into(),
    };
    let server = DashboardServer::start(ctx2, fast_cfg(), Arc::new(|| {})).unwrap();
    server.update_editor_state(DashboardEditorStatePayload {
        sheet_id: sheet2,
        schema: DashboardSchemaSummary::from_schema(&doc.schema),
        dashboard: dash.clone(),
        palettes: builtin_dashboard_palettes(),
        issues: vec![],
        stale: false,
        preflight: Some(compute_export_preflight(&doc, &dash, &gz2)),
        is_multi_sheet: false,
        available_sheets: Vec::new(),
    });
    server.update_snapshot_with_preflight(
        gz2,
        Some(compute_export_preflight(
            &doc,
            &dash,
            &encode_snapshot_gzip(&snap2, false).unwrap(),
        )),
    );

    let mut cdp = CdpSession::launch(server.bootstrap_url(), "p1_e2e");
    cdp.call("DOM.enable", serde_json::json!({}));

    // Espera conectar e renderizar os 6 widgets
    let mut ready = false;
    for _ in 0..40 {
        let n = cdp.eval_json("return document.querySelectorAll('.ndv-widget').length;");
        if n.as_u64() == Some(6) {
            ready = true;
            break;
        }
        thread::sleep(Duration::from_millis(120));
    }
    assert!(ready, "editor não renderizou os 6 widgets");

    // 1) Verifica selo de erros de fórmula nos 4 tipos de componente (KPI, Barras1, Tabela, Gantt = 2 erros cada!)
    let err_badges = cdp.eval_json(&format!(
        "const getErr = id => {{ const b = document.querySelector('[data-widget-id=\"' + id + '\"] .ndv-formula-err-badge'); return b ? Number(b.dataset.formulaErrors) : 0; }};\
         return {{ kpi: getErr('{w_kpi}'), bar1: getErr('{w_bar1}'), tbl: getErr('{w_tbl}'), gantt: getErr('{w_gantt}') }};"
    ));
    assert_eq!(
        err_badges["kpi"].as_u64(),
        Some(2),
        "KPI deve mostrar 2 erros ignorados"
    );
    assert_eq!(
        err_badges["bar1"].as_u64(),
        Some(2),
        "Barras deve mostrar 2 erros ignorados"
    );
    assert_eq!(
        err_badges["tbl"].as_u64(),
        Some(2),
        "Tabela deve mostrar 2 erros ignorados"
    );
    assert_eq!(
        err_badges["gantt"].as_u64(),
        Some(2),
        "Gantt deve mostrar 2 erros ignorados"
    );

    // Helper para clicar em uma barra específica pelo rótulo no ECharts
    let click_bar_label = |cdp: &mut CdpSession, wid: WidgetId, label: &str| {
        let pt = cdp.eval_json(&format!(
            "const h = document.querySelector('[data-widget-id=\"{wid}\"] .ndv-echarts-host');\
             const ch = window.nestorECharts.getInstanceByDom(h);\
             const opt = ch.getOption();\
             const cats = opt.xAxis[0].data;\
             const idx = cats.indexOf('{label}');\
             const val = opt.series[0].data[idx].value;\
             const px = ch.convertToPixel({{seriesIndex:0}}, [idx, Math.max(1, val * 0.5)]);\
             const r = h.getBoundingClientRect();\
             return {{ idx, x: r.left + px[0], y: r.top + px[1] }};"
        ));
        assert!(
            pt["idx"].as_i64().unwrap_or(-1) >= 0,
            "categoria {label} não encontrada em {wid}"
        );
        cdp.click_xy(pt["x"].as_f64().unwrap(), pt["y"].as_f64().unwrap());
    };

    // 2) Três emissores no MESMO bloco: Região="Sul" E Canal="Web" E Status="Pago" -> sobram r0 (#DIV/0!) e r1 (100)
    click_bar_label(&mut cdp, w_bar1, "Sul");
    click_bar_label(&mut cdp, w_bar2, "Web");
    click_bar_label(&mut cdp, w_bar3, "Pago");

    let st3 = cdp.eval_json(&format!(
        "const kpi = (document.querySelector('[data-widget-id=\"{w_kpi}\"] .ndv-kpi-value')||{{}}).textContent||'';\
         const kpiErr = Number((document.querySelector('[data-widget-id=\"{w_kpi}\"] .ndv-formula-err-badge')||{{}}).dataset?.formulaErrors||0);\
         const crumbs = Array.from(document.querySelectorAll('.ndv-crumb-chip')).map(c => c.textContent);\
         return {{ kpi, kpiErr, crumbCount: crumbs.length, crumbs }};"
    ));
    assert_eq!(
        st3["crumbCount"].as_u64(),
        Some(3),
        "deve exibir 3 marcadores separados: {st3}"
    );
    assert_eq!(
        st3["kpi"].as_str(),
        Some("100"),
        "Sul AND Web AND Pago -> soma Taxa = 100"
    );
    assert_eq!(
        st3["kpiErr"].as_u64(),
        Some(1),
        "Sul AND Web AND Pago -> apenas 1 erro #DIV/0! (r0)"
    );

    // Remover APENAS o marcador do 2º emissor (Canal="Web") NÃO remove os outros 2!
    let x_pt = cdp.eval_json(&format!(
        "const btn = document.querySelector('.ndv-crumb-chip[data-source-widget-id=\"{w_bar2}\"] .ndv-crumb-close');\
         const r = btn.getBoundingClientRect(); return {{ x: r.left + r.width/2, y: r.top + r.height/2 }};"
    ));
    cdp.click_xy(x_pt["x"].as_f64().unwrap(), x_pt["y"].as_f64().unwrap());
    let st2 = cdp.eval_json(&format!(
        "const kpiErr = Number((document.querySelector('[data-widget-id=\"{w_kpi}\"] .ndv-formula-err-badge')||{{}}).dataset?.formulaErrors||0);\
         return {{ crumbCount: document.querySelectorAll('.ndv-crumb-chip').length, kpiErr }};"
    ));
    assert_eq!(
        st2["crumbCount"].as_u64(),
        Some(2),
        "remover 1 chip deve manter os outros 2"
    );
    assert_eq!(
        st2["kpiErr"].as_u64(),
        Some(2),
        "Sul AND Pago -> r0 e r3 têm #DIV/0! (2 erros)"
    );

    // Filtrar por Região="Norte" (troca o 1º emissor): Norte AND Pago -> apenas r4 (0 erros -> selo some!)
    click_bar_label(&mut cdp, w_bar1, "Norte");
    let st_norte = cdp.eval_json(&format!(
        "return {{ errBadgeExists: Boolean(document.querySelector('[data-widget-id=\"{w_kpi}\"] .ndv-formula-err-badge')), kpi: (document.querySelector('[data-widget-id=\"{w_kpi}\"] .ndv-kpi-value')||{{}}).textContent||'' }};"
    ));
    assert_eq!(
        st_norte["errBadgeExists"].as_bool(),
        Some(false),
        "sem erros no filtro, o selo deve sumir"
    );
    assert_eq!(st_norte["kpi"].as_str(), Some("100"));

    // 3) Teste F6: Importação de paleta via seleção REAL de arquivo (`DOM.setFileInputFiles`)
    let pal_btn = cdp.eval_json("const r = document.getElementById('btn-palettes').getBoundingClientRect(); return { x: r.left + r.width/2, y: r.top + r.height/2 };");
    cdp.click_xy(
        pal_btn["x"].as_f64().unwrap(),
        pal_btn["y"].as_f64().unwrap(),
    );
    thread::sleep(Duration::from_millis(200));

    let bad_json_path = dir.join("bad_palette.json");
    std::fs::write(&bad_json_path, r#"{"schema":"nestor-dashboard-palette","version":1,"palette":{"id":"bad","name":"Corrompida","light":{"background":"NAO-HEX"}}}"#).unwrap();

    let mut good_pal = DashboardPalette::default_nestor();
    good_pal.id = "pal-import-e2e".into();
    good_pal.name = "Paleta Importada Arquivo".into();
    good_pal.builtin = false;
    let good_export = nestor_core::DashboardPaletteExport {
        schema: nestor_core::PALETTE_EXPORT_SCHEMA.into(),
        version: nestor_core::PALETTE_EXPORT_VERSION,
        palette: good_pal,
    };
    let good_json_path = dir.join("good_palette.json");
    std::fs::write(
        &good_json_path,
        serde_json::to_string_pretty(&good_export).unwrap(),
    )
    .unwrap();

    // Seleciona arquivo corrompido -> deve rejeitar sem adicionar à lista e exibir banner de erro
    let doc_node = cdp.call("DOM.getDocument", serde_json::json!({ "depth": 1 }));
    let root_node_id = doc_node["result"]["root"]["nodeId"].as_i64().unwrap();
    let q_in = cdp.call(
        "DOM.querySelector",
        serde_json::json!({ "nodeId": root_node_id, "selector": "#palette-import-input" }),
    );
    let input_node_id = q_in["result"]["nodeId"].as_i64().unwrap();
    assert!(
        input_node_id > 0,
        "#palette-import-input deve estar presente no DOM do modal"
    );
    cdp.call(
        "DOM.setFileInputFiles",
        serde_json::json!({ "nodeId": input_node_id, "files": [bad_json_path.to_string_lossy()] }),
    );
    thread::sleep(Duration::from_millis(350));
    let after_bad = cdp.eval_json("return { banner: document.getElementById('editor-banner').className, items: Array.from(document.querySelectorAll('.palette-item')).map(e => e.textContent) };");
    assert!(
        after_bad["banner"].as_str().unwrap_or("").contains("error"),
        "arquivo JSON corrompido deve exibir banner de erro: {after_bad}"
    );
    assert!(
        !after_bad["items"].to_string().contains("Corrompida"),
        "paleta corrompida não pode entrar na biblioteca"
    );

    // Seleciona arquivo JSON válido -> deve importar, enviar POST /api/palettes e aparecer na lista!
    cdp.call(
        "DOM.setFileInputFiles",
        serde_json::json!({ "nodeId": input_node_id, "files": [good_json_path.to_string_lossy()] }),
    );
    thread::sleep(Duration::from_millis(450));
    let after_good = cdp.eval_json("return { items: Array.from(document.querySelectorAll('.palette-item')).map(e => e.textContent) };");
    assert!(
        after_good["items"]
            .to_string()
            .contains("Paleta Importada Arquivo"),
        "paleta válida importada via arquivo real deve aparecer na lista: {after_good}"
    );
    let evs = server.drain_events();
    assert!(
        evs.iter().any(|e| matches!(e, DashboardHostEvent::PalettesUpdated { palettes } if palettes.iter().any(|p| p.id == "pal-import-e2e"))),
        "importação de paleta via arquivo deve sincronizar com o Nestor via POST /api/palettes"
    );

    // Fecha modal de paletas
    cdp.press_key("Escape", "Escape", 27, 0);

    // 4) Troca de aba com a janela aberta (Aba 2 -> Aba 3) + F5!
    let sheet3 = SheetId::new();
    let f3_val = FieldDef::scalar("Total3", ScalarKind::Number);
    let id3_val = f3_val.id;
    let td3 = TypeDef::new("BlocoAba3", vec![f3_val]);
    let tid3 = td3.id;
    let mut types3 = HashMap::new();
    types3.insert(tid3, td3);
    let schema3 = Schema::from_types(tid3, types3);
    let mut doc3 = Document::from_parts("Multi", schema3);
    let mut sub3 = RecordSubtree::new_empty(RecordId::new(), tid3);
    sub3.scalar_values
        .insert(id3_val, Value::Number(Decimal::from_i64(9876)));
    doc3.insert_subtree_at(None, 0, sub3);
    let dash3 = DashboardDef {
        title: Some("Dash Aba 3".into()),
        widgets: vec![DashboardWidget::kpi(
            WidgetId::from_u128(301),
            Some("KPI Aba 3".into()),
            GridRect::new(0, 0, 6, 2),
            tid3,
            Some(id3_val),
            DashboardAggKind::Sum,
        )],
        ..DashboardDef::new_empty()
    };
    let snap3 = project_dashboard_data(
        &doc3,
        &dash3,
        None,
        &DashboardProjectionOptions {
            sheet_id: sheet3,
            sheet_name: "Aba 3 Destino".into(),
            doc_title: "Multi".into(),
            data_revision: 1,
            locale: Locale::PtBr,
            number_locale: NumberLocale::PT_BR,
        },
    );
    let gz3 = encode_snapshot_gzip(&snap3, false).unwrap();
    server.clear_snapshot();
    server.update_context(DashboardSheetContext {
        sheet_id: sheet3,
        sheet_name: "Aba 3 Destino".into(),
        doc_title: "Multi".into(),
        data_revision: 1,
        record_count: 1,
        dark_mode: false,
        locale: "pt-BR".into(),
    });
    server.update_editor_state(DashboardEditorStatePayload {
        sheet_id: sheet3,
        schema: DashboardSchemaSummary::from_schema(&doc3.schema),
        dashboard: dash3.clone(),
        palettes: builtin_dashboard_palettes(),
        issues: vec![],
        stale: false,
        preflight: Some(compute_export_preflight(&doc3, &dash3, &gz3)),
        is_multi_sheet: false,
        available_sheets: Vec::new(),
    });
    server.update_snapshot_with_preflight(
        gz3,
        Some(compute_export_preflight(
            &doc3,
            &dash3,
            &encode_snapshot_gzip(&snap3, false).unwrap(),
        )),
    );

    thread::sleep(Duration::from_millis(500));
    let st_tab3 = cdp.eval_json("return { title: document.getElementById('editor-sheet-title').textContent, kpi: (document.querySelector('.ndv-kpi-value')||{}).textContent||'' };");
    assert_eq!(st_tab3["title"].as_str(), Some("Aba 3 Destino"));
    assert_eq!(st_tab3["kpi"].as_str(), Some("9.876"));

    // F5 após trocar para Aba 3 deve permanecer na Aba 3 com os dados da Aba 3!
    cdp.reload();
    thread::sleep(Duration::from_millis(700));
    let st_tab3_f5 = cdp.eval_json("return { title: document.getElementById('editor-sheet-title').textContent, kpi: (document.querySelector('.ndv-kpi-value')||{}).textContent||'' };");
    assert_eq!(st_tab3_f5["title"].as_str(), Some("Aba 3 Destino"));
    assert_eq!(st_tab3_f5["kpi"].as_str(), Some("9.876"));
    cdp.assert_clean_console("parte1_editor");

    // 5) Mesma verificação de 3 emissores + selo de erros no HTML exportado offline (`file://`)
    cdp.go_offline();
    cdp.navigate(&format!("file://{}", html_path.display()));
    thread::sleep(Duration::from_millis(600));
    click_bar_label(&mut cdp, w_bar1, "Sul");
    click_bar_label(&mut cdp, w_bar2, "Web");
    click_bar_label(&mut cdp, w_bar3, "Pago");
    let st_html = cdp.eval_json(&format!(
        "return {{ crumbs: document.querySelectorAll('.ndv-crumb-chip').length, kpi: (document.querySelector('[data-widget-id=\"{w_kpi}\"] .ndv-kpi-value')||{{}}).textContent||'', err: Number((document.querySelector('[data-widget-id=\"{w_kpi}\"] .ndv-formula-err-badge')||{{}}).dataset?.formulaErrors||0) }};"
    ));
    assert_eq!(st_html["crumbs"].as_u64(), Some(3));
    assert_eq!(st_html["kpi"].as_str(), Some("100"));
    assert_eq!(st_html["err"].as_u64(), Some(1));
    cdp.assert_clean_console("parte1_exported_html");

    server.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
#[ignore = "executa Brave headless real via CDP — Parte 2: direção do filtro, 3 níveis + irmãos, sem rateio, editor + HTML"]
fn verify_parte2_filter_direction_3_levels_and_siblings_cdp() {
    let ns = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("nestor_p2_cdp_{ns}"));
    std::fs::create_dir_all(&dir).unwrap();

    // 3 níveis (Pedido -> Itens -> Lotes) + irmão (Pagamentos)
    let f_lote_cod = FieldDef::scalar("Codigo", ScalarKind::Text);
    let id_lote_cod = f_lote_cod.id;
    let lote_td = TypeDef::new("Lotes", vec![f_lote_cod]);
    let lote_tid = lote_td.id;

    let f_item_prod = FieldDef::scalar("Produto", ScalarKind::Text);
    let f_item_st = FieldDef::scalar("Status", ScalarKind::Text);
    let f_item_lotes = FieldDef::list("Lotes", lote_tid);
    let id_item_prod = f_item_prod.id;
    let id_item_st = f_item_st.id;
    let id_item_lotes = f_item_lotes.id;
    let item_td = TypeDef::new("Itens", vec![f_item_prod, f_item_st, f_item_lotes]);
    let item_tid = item_td.id;

    let f_pag_val = FieldDef::scalar("ValorPag", ScalarKind::Number);
    let id_pag_val = f_pag_val.id;
    let pag_td = TypeDef::new("Pagamentos", vec![f_pag_val]);
    let pag_tid = pag_td.id;

    let f_ped_cli = FieldDef::scalar("Cliente", ScalarKind::Text);
    let f_ped_val = FieldDef::scalar("ValorPed", ScalarKind::Number);
    let f_ped_itens = FieldDef::list("Itens", item_tid);
    let f_ped_pags = FieldDef::list("Pagamentos", pag_tid);
    let id_ped_cli = f_ped_cli.id;
    let id_ped_val = f_ped_val.id;
    let id_ped_itens = f_ped_itens.id;
    let id_ped_pags = f_ped_pags.id;
    let ped_td = TypeDef::new(
        "Pedido",
        vec![f_ped_cli, f_ped_val, f_ped_itens, f_ped_pags],
    );
    let ped_tid = ped_td.id;

    let mut types = HashMap::new();
    types.insert(ped_tid, ped_td);
    types.insert(item_tid, item_td);
    types.insert(lote_tid, lote_td);
    types.insert(pag_tid, pag_td);
    let schema = Schema::from_types(ped_tid, types);
    let mut doc = Document::from_parts("Parte2", schema);

    let mk_lote = |code: &str| {
        let mut s = RecordSubtree::new_empty(RecordId::new(), lote_tid);
        s.scalar_values
            .insert(id_lote_cod, Value::Text(code.into()));
        s
    };
    let mk_item = |prod: &str, st: &str, lotes: Vec<RecordSubtree>| {
        let mut s = RecordSubtree::new_empty(RecordId::new(), item_tid);
        s.scalar_values
            .insert(id_item_prod, Value::Text(prod.into()));
        s.scalar_values.insert(id_item_st, Value::Text(st.into()));
        s.children.insert(id_item_lotes, lotes);
        s
    };
    let mk_pag = |val: i64| {
        let mut s = RecordSubtree::new_empty(RecordId::new(), pag_tid);
        s.scalar_values
            .insert(id_pag_val, Value::Number(Decimal::from_i64(val)));
        s
    };
    let mk_ped = |cli: &str, val: i64, itens: Vec<RecordSubtree>, pags: Vec<RecordSubtree>| {
        let mut s = RecordSubtree::new_empty(RecordId::new(), ped_tid);
        s.scalar_values.insert(id_ped_cli, Value::Text(cli.into()));
        s.scalar_values
            .insert(id_ped_val, Value::Number(Decimal::from_i64(val)));
        s.children.insert(id_ped_itens, itens);
        s.children.insert(id_ped_pags, pags);
        s
    };

    doc.insert_subtree_at(
        None,
        0,
        mk_ped(
            "P0",
            1000,
            vec![
                mk_item("Mouse", "Pendente", vec![mk_lote("L-A")]),
                mk_item("Teclado", "Entregue", vec![mk_lote("L-B")]),
            ],
            vec![mk_pag(1000)],
        ),
    );
    doc.insert_subtree_at(
        None,
        1,
        mk_ped(
            "P1",
            2000,
            vec![
                mk_item("Mouse", "Entregue", vec![mk_lote("L-C"), mk_lote("L-D")]),
                mk_item("Mouse", "Entregue", vec![mk_lote("L-E")]),
            ],
            vec![mk_pag(1500), mk_pag(500)],
        ),
    );
    doc.insert_subtree_at(
        None,
        2,
        mk_ped(
            "P2",
            3000,
            vec![mk_item("Monitor", "Pendente", vec![mk_lote("L-F")])],
            vec![mk_pag(3000)],
        ),
    );

    let w_kpi_ped = WidgetId::from_u128(201);
    let w_kpi_pag = WidgetId::from_u128(202);
    let w_bar_prod = WidgetId::from_u128(203);
    let w_bar_st = WidgetId::from_u128(204);
    let w_bar_lote = WidgetId::from_u128(205);

    let dash_default = DashboardDef {
        title: Some("Parte 2 Direcao".into()),
        widgets: vec![
            DashboardWidget::kpi(
                w_kpi_ped,
                Some("KPI Pedido".into()),
                GridRect::new(0, 0, 6, 2),
                ped_tid,
                Some(id_ped_val),
                DashboardAggKind::Sum,
            ),
            DashboardWidget::kpi(
                w_kpi_pag,
                Some("KPI Pagamentos".into()),
                GridRect::new(6, 0, 6, 2),
                pag_tid,
                Some(id_pag_val),
                DashboardAggKind::Sum,
            ),
            DashboardWidget::bar_chart(
                w_bar_prod,
                Some("Itens Produto".into()),
                GridRect::new(0, 2, 4, 4),
                item_tid,
                id_item_prod,
                None,
                DashboardAggKind::Count,
            ),
            DashboardWidget::bar_chart(
                w_bar_st,
                Some("Itens Status".into()),
                GridRect::new(4, 2, 4, 4),
                item_tid,
                id_item_st,
                None,
                DashboardAggKind::Count,
            ),
            DashboardWidget::bar_chart(
                w_bar_lote,
                Some("Lotes".into()),
                GridRect::new(8, 2, 4, 4),
                lote_tid,
                id_lote_cod,
                None,
                DashboardAggKind::Count,
            ),
        ],
        ..DashboardDef::new_empty()
    };

    let sheet_id = SheetId::new();
    let opts = DashboardProjectionOptions {
        sheet_id,
        sheet_name: "Pedidos".into(),
        doc_title: "P2".into(),
        data_revision: 1,
        locale: Locale::PtBr,
        number_locale: NumberLocale::PT_BR,
    };
    let snap = project_dashboard_data(&doc, &dash_default, None, &opts);
    let gz = encode_snapshot_gzip(&snap, false).unwrap();

    let server = DashboardServer::start(
        DashboardSheetContext {
            sheet_id,
            sheet_name: "Pedidos".into(),
            doc_title: "P2".into(),
            data_revision: 1,
            record_count: doc.total_records(),
            dark_mode: false,
            locale: "pt-BR".into(),
        },
        fast_cfg(),
        Arc::new(|| {}),
    )
    .unwrap();
    server.update_editor_state(DashboardEditorStatePayload {
        sheet_id,
        schema: DashboardSchemaSummary::from_schema(&doc.schema),
        dashboard: dash_default.clone(),
        palettes: builtin_dashboard_palettes(),
        issues: vec![],
        stale: false,
        preflight: Some(compute_export_preflight(&doc, &dash_default, &gz)),
        is_multi_sheet: false,
        available_sheets: Vec::new(),
    });
    server.update_snapshot_with_preflight(gz, None);

    let mut cdp = CdpSession::launch(server.bootstrap_url(), "p2_e2e");
    let mut ready = false;
    for _ in 0..40 {
        if cdp
            .eval_json("return document.querySelectorAll('.ndv-widget').length;")
            .as_u64()
            == Some(5)
        {
            ready = true;
            break;
        }
        thread::sleep(Duration::from_millis(120));
    }
    assert!(ready, "editor P2 não carregou 5 widgets");

    let click_bar = |cdp: &mut CdpSession, wid: WidgetId, label: &str| {
        let pt = cdp.eval_json(&format!(
            "const h = document.querySelector('[data-widget-id=\"{wid}\"] .ndv-echarts-host');\
             const ch = window.nestorECharts.getInstanceByDom(h);\
             const opt = ch.getOption();\
             const idx = opt.xAxis[0].data.indexOf('{label}');\
             const val = opt.series[0].data[idx].value;\
             const px = ch.convertToPixel({{seriesIndex:0}}, [idx, Math.max(0.5, val * 0.5)]);\
             const r = h.getBoundingClientRect();\
             return {{ idx, x: r.left + px[0], y: r.top + px[1] }};"
        ));
        assert!(
            pt["idx"].as_i64().unwrap_or(-1) >= 0,
            "{label} ausente em {wid}"
        );
        cdp.click_xy(pt["x"].as_f64().unwrap(), pt["y"].as_f64().unwrap());
    };

    // 1) Padrão (opção desligada): clicar em L-C (3º nível) NÃO afeta Pedido nem Pagamentos,
    //    e ambos exibem critério padrão (`data-filter-direction="default"`).
    click_bar(&mut cdp, w_bar_lote, "L-C");
    let st_def = cdp.eval_json(&format!(
        "const ped = document.querySelector('[data-widget-id=\"{w_kpi_ped}\"]');\
         const pag = document.querySelector('[data-widget-id=\"{w_kpi_pag}\"]');\
         return {{\
           pedVal: ped.querySelector('.ndv-kpi-value').textContent,\
           pagVal: pag.querySelector('.ndv-kpi-value').textContent,\
           pedDir: (ped.querySelector('[data-filter-direction]')||{{}}).dataset?.filterDirection,\
           pagDir: (pag.querySelector('[data-filter-direction]')||{{}}).dataset?.filterDirection\
         }};"
    ));
    assert_eq!(st_def["pedVal"].as_str(), Some("6.000"));
    assert_eq!(st_def["pagVal"].as_str(), Some("6.000"));
    assert_eq!(st_def["pedDir"].as_str(), Some("default"));
    assert_eq!(st_def["pagDir"].as_str(), Some("default"));

    // 2) Liga "Filtrar pelos filhos selecionados" no inspetor para KPI Pedido e KPI Pagamentos!
    for wid in [w_kpi_ped, w_kpi_pag] {
        let card_pt = cdp.eval_json(&format!(
            "const r = document.querySelector('[data-widget-id=\"{wid}\"] .ndv-widget-head').getBoundingClientRect(); return {{ x: r.left + 20, y: r.top + 10 }};"
        ));
        cdp.click_xy(
            card_pt["x"].as_f64().unwrap(),
            card_pt["y"].as_f64().unwrap(),
        );
        let chk_pt = cdp.eval_json(
            "const el = document.getElementById('prop-filter-by-children'); el.scrollIntoView(); const r = el.getBoundingClientRect(); return { x: r.left + r.width/2, y: r.top + r.height/2 };",
        );
        cdp.click_xy(chk_pt["x"].as_f64().unwrap(), chk_pt["y"].as_f64().unwrap());
    }

    // Com L-C (Lote) ainda selecionado: Pedido -> 2.000 (P1 inteiro, sem rateio) e Pagamentos -> 2.000!
    let st_lote_up = cdp.eval_json(&format!(
        "const ped = document.querySelector('[data-widget-id=\"{w_kpi_ped}\"]');\
         const pag = document.querySelector('[data-widget-id=\"{w_kpi_pag}\"]');\
         return {{\
           pedVal: ped.querySelector('.ndv-kpi-value').textContent,\
           pagVal: pag.querySelector('.ndv-kpi-value').textContent,\
           pedDir: (ped.querySelector('[data-filter-direction]')||{{}}).dataset?.filterDirection,\
           pagDir: (pag.querySelector('[data-filter-direction]')||{{}}).dataset?.filterDirection\
         }};"
    ));
    assert_eq!(
        st_lote_up["pedVal"].as_str(),
        Some("2.000"),
        "ancestral P1 inteiro: {st_lote_up}"
    );
    assert_eq!(
        st_lote_up["pagVal"].as_str(),
        Some("2.000"),
        "irmão Pagamentos segue P1: {st_lote_up}"
    );
    assert_eq!(st_lote_up["pedDir"].as_str(), Some("children"));
    assert_eq!(st_lote_up["pagDir"].as_str(), Some("children"));

    // Limpa filtros, depois aplica DOIS filtros no mesmo bloco filho (Itens: Produto=Mouse AND Status=Entregue)
    let clr_pt = cdp.eval_json("const r = document.querySelector('.ndv-crumb-clear').getBoundingClientRect(); return { x: r.left + r.width/2, y: r.top + r.height/2 };");
    cdp.click_xy(clr_pt["x"].as_f64().unwrap(), clr_pt["y"].as_f64().unwrap());
    click_bar(&mut cdp, w_bar_prod, "Mouse");
    click_bar(&mut cdp, w_bar_st, "Entregue");

    let st_two_child = cdp.eval_json(&format!(
        "const ped = document.querySelector('[data-widget-id=\"{w_kpi_ped}\"]');\
         const pag = document.querySelector('[data-widget-id=\"{w_kpi_pag}\"]');\
         return {{\
           crumbs: document.querySelectorAll('.ndv-crumb-chip').length,\
           pedVal: ped.querySelector('.ndv-kpi-value').textContent,\
           pagVal: pag.querySelector('.ndv-kpi-value').textContent\
         }};"
    ));
    assert_eq!(st_two_child["crumbs"].as_u64(), Some(2));
    assert_eq!(
        st_two_child["pedVal"].as_str(),
        Some("2.000"),
        "só P1 tem 1 item com Mouse E Entregue; sem rateio"
    );
    assert_eq!(st_two_child["pagVal"].as_str(), Some("2.000"));
    cdp.assert_clean_console("parte2_editor");

    // 3) Exporta a definição atualizada (com filter_by_selected_children = true) para HTML e testa em file://!
    let mut dash_up = dash_default.clone();
    dash_up.widgets[0].config["filter_by_selected_children"] = serde_json::json!(true);
    dash_up.widgets[1].config["filter_by_selected_children"] = serde_json::json!(true);
    let html_path = dir.join("parte2.html");
    export_standalone_html_atomic(
        &html_path,
        &dash_up,
        &snap,
        &encode_snapshot_gzip(&snap, false).unwrap(),
        &HtmlExportOptions::default(),
    )
    .unwrap();

    cdp.go_offline();
    cdp.navigate(&format!("file://{}", html_path.display()));
    thread::sleep(Duration::from_millis(600));
    click_bar(&mut cdp, w_bar_prod, "Mouse");
    click_bar(&mut cdp, w_bar_st, "Entregue");
    let st_html = cdp.eval_json(&format!(
        "const ped = document.querySelector('[data-widget-id=\"{w_kpi_ped}\"]');\
         const pag = document.querySelector('[data-widget-id=\"{w_kpi_pag}\"]');\
         return {{\
           pedVal: ped.querySelector('.ndv-kpi-value').textContent,\
           pagVal: pag.querySelector('.ndv-kpi-value').textContent,\
           pedDir: (ped.querySelector('[data-filter-direction]')||{{}}).dataset?.filterDirection,\
           pagDir: (pag.querySelector('[data-filter-direction]')||{{}}).dataset?.filterDirection\
         }};"
    ));
    assert_eq!(st_html["pedVal"].as_str(), Some("2.000"));
    assert_eq!(st_html["pagVal"].as_str(), Some("2.000"));
    assert_eq!(st_html["pedDir"].as_str(), Some("children"));
    assert_eq!(st_html["pagDir"].as_str(), Some("children"));
    cdp.assert_clean_console("parte2_exported_html");

    server.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
#[ignore = "executa Brave headless real via CDP — Parte 3: aba Dashboard multi-abas, isolamento de filtro por aba, aviso na tela, troca de aba de origem e modal de exportação"]
fn verify_parte3_multi_sheet_dashboard_editor_and_exported_html_cdp() {
    use nestor_dashboard::{
        compute_multi_sheet_export_preflight, project_multi_sheet_dashboard_data,
        DashboardSheetSchemaEntry, MultiSheetSourceInput,
    };
    use nestor_formulas::EvalCache;

    let ns = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("nestor_p3_cdp_{ns}"));
    std::fs::create_dir_all(&dir).unwrap();

    // Aba A: Vendas (Cat: Sul=100, Norte=250)
    let f_a_cat = FieldDef::scalar("Regiao", ScalarKind::Text);
    let f_a_val = FieldDef::scalar("Receita", ScalarKind::Number);
    let id_a_cat = f_a_cat.id;
    let id_a_val = f_a_val.id;
    let td_a = TypeDef::new("Vendas", vec![f_a_cat, f_a_val]);
    let tid_a = td_a.id;
    let mut doc_a = Document::from_parts(
        "Multi",
        Schema::from_types(tid_a, HashMap::from([(tid_a, td_a)])),
    );
    for (r, v) in [("Sul", 100), ("Norte", 250)] {
        let mut s = RecordSubtree::new_empty(RecordId::new(), tid_a);
        s.scalar_values.insert(id_a_cat, Value::Text(r.into()));
        s.scalar_values
            .insert(id_a_val, Value::Number(Decimal::from_i64(v)));
        doc_a.insert_subtree_at(None, doc_a.root_records.len(), s);
    }

    // Aba B: Custos (Cat: Infra=400, Pessoal=600)
    let f_b_cat = FieldDef::scalar("Centro", ScalarKind::Text);
    let f_b_val = FieldDef::scalar("Custo", ScalarKind::Number);
    let id_b_cat = f_b_cat.id;
    let id_b_val = f_b_val.id;
    let td_b = TypeDef::new("Custos", vec![f_b_cat, f_b_val]);
    let tid_b = td_b.id;
    let mut doc_b = Document::from_parts(
        "Multi",
        Schema::from_types(tid_b, HashMap::from([(tid_b, td_b)])),
    );
    for (c, v) in [("Infra", 400), ("Pessoal", 600)] {
        let mut s = RecordSubtree::new_empty(RecordId::new(), tid_b);
        s.scalar_values.insert(id_b_cat, Value::Text(c.into()));
        s.scalar_values
            .insert(id_b_val, Value::Number(Decimal::from_i64(v)));
        doc_b.insert_subtree_at(None, doc_b.root_records.len(), s);
    }

    let sid_a = SheetId::new();
    let sid_b = SheetId::new();
    let sid_dash = SheetId::new();

    let w_kpi_a = WidgetId::from_u128(301);
    let w_bar_a = WidgetId::from_u128(302);
    let w_kpi_b = WidgetId::from_u128(303);
    let w_bar_b = WidgetId::from_u128(304);

    let dash = DashboardDef {
        title: Some("Painel Executivo".into()),
        widgets: vec![
            DashboardWidget::kpi(
                w_kpi_a,
                Some("Receita Total".into()),
                GridRect::new(0, 0, 6, 2),
                tid_a,
                Some(id_a_val),
                DashboardAggKind::Sum,
            )
            .with_sheet(sid_a),
            DashboardWidget::kpi(
                w_kpi_b,
                Some("Custo Total".into()),
                GridRect::new(6, 0, 6, 2),
                tid_b,
                Some(id_b_val),
                DashboardAggKind::Sum,
            )
            .with_sheet(sid_b),
            DashboardWidget::bar_chart(
                w_bar_a,
                Some("Vendas por Região".into()),
                GridRect::new(0, 2, 6, 4),
                tid_a,
                id_a_cat,
                Some(id_a_val),
                DashboardAggKind::Sum,
            )
            .with_sheet(sid_a),
            DashboardWidget::bar_chart(
                w_bar_b,
                Some("Custos por Centro".into()),
                GridRect::new(6, 2, 6, 4),
                tid_b,
                id_b_cat,
                Some(id_b_val),
                DashboardAggKind::Sum,
            )
            .with_sheet(sid_b),
        ],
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
        doc_title: "Empresa".into(),
        data_revision: 1,
        locale: Locale::PtBr,
        number_locale: NumberLocale::PT_BR,
    };
    let snap = project_multi_sheet_dashboard_data(&dash, &sources, &opts);
    let gz = encode_snapshot_gzip(&snap, false).unwrap();
    let schemas = HashMap::from([(sid_a, &doc_a.schema), (sid_b, &doc_b.schema)]);
    let preflight = compute_multi_sheet_export_preflight(sid_dash, &schemas, &dash, &gz);
    assert_eq!(preflight.included_sheets, vec!["Vendas", "Custos"]);

    let html_path = dir.join("parte3_multi.html");
    export_standalone_html_atomic(&html_path, &dash, &snap, &gz, &HtmlExportOptions::default())
        .unwrap();

    let server = DashboardServer::start(
        DashboardSheetContext {
            sheet_id: sid_dash,
            sheet_name: "Painel".into(),
            doc_title: "Empresa".into(),
            data_revision: 1,
            record_count: 0,
            dark_mode: false,
            locale: "pt-BR".into(),
        },
        fast_cfg(),
        Arc::new(|| {}),
    )
    .unwrap();
    server.update_editor_state(DashboardEditorStatePayload {
        sheet_id: sid_dash,
        schema: DashboardSchemaSummary::from_schema(&doc_a.schema),
        dashboard: dash.clone(),
        palettes: builtin_dashboard_palettes(),
        issues: vec![],
        stale: false,
        preflight: Some(preflight.clone()),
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
    });
    server.update_snapshot_with_preflight(gz, Some(preflight));

    let mut cdp = CdpSession::launch(server.bootstrap_url(), "p3_e2e");
    let mut ready = false;
    for _ in 0..40 {
        if cdp
            .eval_json("return document.querySelectorAll('.ndv-widget').length;")
            .as_u64()
            == Some(4)
        {
            ready = true;
            break;
        }
        thread::sleep(Duration::from_millis(120));
    }
    assert!(ready, "editor multi-abas não carregou 4 widgets");

    let click_bar = |cdp: &mut CdpSession, wid: WidgetId, label: &str| {
        let pt = cdp.eval_json(&format!(
            "const h = document.querySelector('[data-widget-id=\"{wid}\"] .ndv-echarts-host');\
             const ch = window.nestorECharts.getInstanceByDom(h);\
             const opt = ch.getOption();\
             const idx = opt.xAxis[0].data.indexOf('{label}');\
             const val = opt.series[0].data[idx].value;\
             const px = ch.convertToPixel({{seriesIndex:0}}, [idx, Math.max(1, val * 0.5)]);\
             const r = h.getBoundingClientRect();\
             return {{ idx, x: r.left + px[0], y: r.top + px[1] }};"
        ));
        assert!(pt["idx"].as_i64().unwrap_or(-1) >= 0);
        cdp.click_xy(pt["x"].as_f64().unwrap(), pt["y"].as_f64().unwrap());
    };

    // 1) Aviso na tela sobre filtros por aba + valores iniciais das 2 abas
    let init_st = cdp.eval_json(&format!(
        "return {{\
           notice: (document.querySelector('.ndv-multisheet-note')||{{}}).textContent||'',\
           kpiA: (document.querySelector('[data-widget-id=\"{w_kpi_a}\"] .ndv-kpi-value')||{{}}).textContent||'',\
           kpiB: (document.querySelector('[data-widget-id=\"{w_kpi_b}\"] .ndv-kpi-value')||{{}}).textContent||''\
         }};"
    ));
    assert!(
        !init_st["notice"].as_str().unwrap_or("").is_empty(),
        "aviso de filtro por aba de origem deve estar visível na tela"
    );
    assert_eq!(init_st["kpiA"].as_str(), Some("350"));
    assert_eq!(init_st["kpiB"].as_str(), Some("1.000"));

    // 2) Clicar em "Sul" (Aba Vendas) filtra SOMENTE KPI Vendas (350 -> 100) e NÃO afeta KPI Custos (1.000)!
    click_bar(&mut cdp, w_bar_a, "Sul");
    let after_a = cdp.eval_json(&format!(
        "return {{\
           kpiA: (document.querySelector('[data-widget-id=\"{w_kpi_a}\"] .ndv-kpi-value')||{{}}).textContent||'',\
           kpiB: (document.querySelector('[data-widget-id=\"{w_kpi_b}\"] .ndv-kpi-value')||{{}}).textContent||''\
         }};"
    ));
    assert_eq!(after_a["kpiA"].as_str(), Some("100"));
    assert_eq!(
        after_a["kpiB"].as_str(),
        Some("1.000"),
        "filtro na Aba Vendas não pode afetar componente da Aba Custos"
    );

    // 3) Seleciona KPI A e verifica seletor `#prop-source-sheet` no inspetor
    let head_pt = cdp.eval_json(&format!(
        "const r = document.querySelector('[data-widget-id=\"{w_kpi_a}\"] .ndv-widget-head').getBoundingClientRect(); return {{ x: r.left + 20, y: r.top + 10 }};"
    ));
    cdp.click_xy(
        head_pt["x"].as_f64().unwrap(),
        head_pt["y"].as_f64().unwrap(),
    );
    let has_sheet_sel = cdp.eval_json(
        "const s = document.getElementById('prop-source-sheet'); return s ? Array.from(s.options).map(o => o.textContent) : [];",
    );
    assert_eq!(has_sheet_sel, serde_json::json!(["Vendas", "Custos"]));

    // 4) Modal de exportação HTML deve listar explicitamente as abas incluídas ("Vendas, Custos")!
    let exp_btn = cdp.eval_json("const r = document.getElementById('btn-export-html').getBoundingClientRect(); return { x: r.left + r.width/2, y: r.top + r.height/2 };");
    cdp.click_xy(
        exp_btn["x"].as_f64().unwrap(),
        exp_btn["y"].as_f64().unwrap(),
    );
    thread::sleep(Duration::from_millis(250));
    let modal_sheets =
        cdp.eval_json("return (document.querySelector('.preflight-sheets')||{}).textContent||'';");
    assert!(
        modal_sheets.as_str().unwrap_or("").contains("Vendas")
            && modal_sheets.as_str().unwrap_or("").contains("Custos"),
        "aviso de exportação deve listar as abas incluídas: {modal_sheets}"
    );
    cdp.press_key("Escape", "Escape", 27, 0);
    cdp.assert_clean_console("parte3_editor");

    // 5) HTML exportado offline (`file://`): mesmo aviso na tela e mesmo isolamento de filtros por aba!
    cdp.go_offline();
    cdp.navigate(&format!("file://{}", html_path.display()));
    thread::sleep(Duration::from_millis(600));
    click_bar(&mut cdp, w_bar_b, "Infra");
    let html_st = cdp.eval_json(&format!(
        "return {{\
           notice: Boolean(document.querySelector('.ndv-multisheet-note')),\
           kpiA: (document.querySelector('[data-widget-id=\"{w_kpi_a}\"] .ndv-kpi-value')||{{}}).textContent||'',\
           kpiB: (document.querySelector('[data-widget-id=\"{w_kpi_b}\"] .ndv-kpi-value')||{{}}).textContent||''\
         }};"
    ));
    assert_eq!(html_st["notice"].as_bool(), Some(true));
    assert_eq!(
        html_st["kpiA"].as_str(),
        Some("350"),
        "filtro em Custos não pode afetar Vendas no HTML exportado"
    );
    assert_eq!(html_st["kpiB"].as_str(), Some("400"));
    cdp.assert_clean_console("parte3_exported_html");

    server.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
#[ignore = "requer Brave instalado no ambiente Linux (Onda 6: cartesiano, agrupamento datas, Pareto, Curva S, PNG e tela cheia)"]
fn verify_onda6_cartesian_pareto_scurve_png_fullscreen_cdp() {
    use nestor_core::{
        DashboardAggKind, DashboardDef, DashboardWidget, FieldDef, GridRect, RecordId,
        RecordSubtree, ScalarKind, Schema, SheetId, TypeDef, Value, WidgetId,
    };

    let f_cat = FieldDef::scalar("Categoria", ScalarKind::Text);
    let f_dt = FieldDef::scalar("Data", ScalarKind::Date);
    let f_plan = FieldDef::scalar("Previsto", ScalarKind::Number);
    let f_real = FieldDef::scalar("Realizado", ScalarKind::Number);
    let id_cat = f_cat.id;
    let id_dt = f_dt.id;
    let id_plan = f_plan.id;
    let id_real = f_real.id;

    let td = TypeDef::new("Obra", vec![f_cat, f_dt, f_plan, f_real]);
    let tid = td.id;
    let mut types = HashMap::new();
    types.insert(tid, td);
    let mut doc = Document::from_parts("Onda6Doc", Schema::from_types(tid, types));

    let d = |y, m, day| nestor_core::NaiveDate::from_ymd(y, m, day).unwrap();
    let samples: &[(&str, nestor_core::NaiveDate, i64, i64)] = &[
        ("Fundacao", d(2026, 1, 15), 100, 90),
        ("Estrutura", d(2026, 2, 10), 250, 210),
        ("Acabamento", d(2026, 3, 13), 150, 120),
        ("Estorno", d(2026, 4, 5), -30, 0),
    ];
    for (idx, (cat, dt, plan, real)) in samples.iter().enumerate() {
        let mut s = RecordSubtree::new_empty(RecordId::new(), tid);
        s.scalar_values.insert(id_cat, Value::Text((*cat).into()));
        s.scalar_values.insert(id_dt, Value::Date(*dt));
        s.scalar_values
            .insert(id_plan, Value::Number(Decimal::from_i64(*plan)));
        s.scalar_values
            .insert(id_real, Value::Number(Decimal::from_i64(*real)));
        doc.insert_subtree_at(None, idx, s);
    }

    let w_kpi = WidgetId::from_u128(6101);
    let w_pareto = WidgetId::from_u128(6102);
    let w_scurve = WidgetId::from_u128(6103);

    let mut pareto_w = DashboardWidget::cartesian(
        w_pareto,
        Some("Pareto Obra".into()),
        GridRect::new(0, 2, 6, 4),
        "pareto",
        tid,
        id_cat,
        None,
        vec![(Some(id_plan), DashboardAggKind::Sum, "bar", 0)],
    );
    pareto_w.config["target_line"] = serde_json::json!(200);

    let mut scurve_w = DashboardWidget::cartesian(
        w_scurve,
        Some("Curva S Obra".into()),
        GridRect::new(6, 2, 6, 4),
        "s_curve",
        tid,
        id_dt,
        None,
        vec![
            (Some(id_plan), DashboardAggKind::Sum, "line", 0),
            (Some(id_real), DashboardAggKind::Sum, "line", 0),
        ],
    );
    scurve_w.config["date_granularity"] = serde_json::json!("month");
    scurve_w.config["actual_cutoff"] = serde_json::json!("2026-03");

    let dash = DashboardDef {
        title: Some("Onda 6".into()),
        widgets: vec![
            DashboardWidget::kpi(
                w_kpi,
                Some("Total Previsto".into()),
                GridRect::new(0, 0, 4, 2),
                tid,
                Some(id_plan),
                DashboardAggKind::Sum,
            ),
            pareto_w,
            scurve_w,
        ],
        ..DashboardDef::new_empty()
    };

    let sheet_id = SheetId::new();
    let snap = project_dashboard_data(
        &doc,
        &dash,
        None,
        &DashboardProjectionOptions {
            sheet_id,
            sheet_name: "Obra".into(),
            doc_title: "Onda6Doc".into(),
            data_revision: 1,
            locale: Locale::PtBr,
            number_locale: NumberLocale::PT_BR,
        },
    );
    let gz = encode_snapshot_gzip(&snap, false).unwrap();

    let ns = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let html_path = std::env::temp_dir().join(format!("nestor_onda6_{ns}.html"));
    export_standalone_html_atomic(&html_path, &dash, &snap, &gz, &HtmlExportOptions::default())
        .unwrap();

    let srv = DashboardServer::start(
        DashboardSheetContext {
            sheet_id,
            sheet_name: "Obra".into(),
            doc_title: "Onda6Doc".into(),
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
        issues: Vec::new(),
        stale: false,
        preflight: None,
        is_multi_sheet: false,
        available_sheets: Vec::new(),
    });
    srv.update_snapshot(gz);

    let file_url = format!("file://{}", html_path.display());
    for (mode, url, go_offline) in [
        ("onda6_editor", srv.bootstrap_url(), false),
        ("onda6_html", file_url.as_str(), true),
    ] {
        let mut cdp = CdpSession::launch(if go_offline { "about:blank" } else { url }, mode);
        if go_offline {
            cdp.go_offline();
            cdp.navigate(url);
        }
        let mut ready = false;
        for _ in 0..40 {
            let cnt = cdp
                .eval_json("return document.querySelectorAll('.ndv-echarts-host').length;")
                .as_u64()
                .unwrap_or(0);
            if cnt >= 2 {
                ready = true;
                break;
            }
            thread::sleep(Duration::from_millis(120));
        }
        assert!(ready, "[{mode}] charts cartesianos não renderizaram");

        // 1. Verifica Pareto (3 barras positivas + aviso de negativo omitido) e Curva S (4 meses)
        let check = cdp.eval_json(&format!(
            "const ph = document.querySelector('[data-widget-id=\"{w_pareto}\"] .ndv-echarts-host');\
             const sh = document.querySelector('[data-widget-id=\"{w_scurve}\"] .ndv-echarts-host');\
             const pc = window.nestorECharts.getInstanceByDom(ph);\
             const sc = window.nestorECharts.getInstanceByDom(sh);\
             const pngUrl = pc ? pc.getDataURL({{ type: 'png' }}) : '';\
             return {{\
               kpi: (document.querySelector('[data-widget-id=\"{w_kpi}\"] .ndv-kpi-value')||{{}}).textContent||'',\
               paretoCats: pc ? pc.getOption().xAxis[0].data : [],\
               paretoWarn: document.querySelectorAll('[data-widget-id=\"{w_pareto}\"] .ndv-warn-badge').length,\
               scurveSeries: sc ? sc.getOption().series.length : 0,\
               hasPngBtn: Boolean(document.querySelector('[data-widget-id=\"{w_pareto}\"] .ndv-act-btn')),\
               pngOk: pngUrl.startsWith('data:image/png;base64,')\
             }};"
        ));
        assert_eq!(check["kpi"].as_str(), Some("470"));
        assert_eq!(
            check["paretoCats"],
            serde_json::json!(["Estrutura", "Acabamento", "Fundacao"])
        );
        assert!(
            check["paretoWarn"].as_u64().unwrap_or(0) >= 1,
            "[{mode}] Pareto deve exibir badge de negativo omitido"
        );
        assert_eq!(check["scurveSeries"].as_u64(), Some(2));
        assert_eq!(check["hasPngBtn"].as_bool(), Some(true));
        assert_eq!(check["pngOk"].as_bool(), Some(true));

        // 2. Clique real na 1ª barra do Pareto ("Estrutura" = 250) -> filtra KPI para 250!
        let pt = cdp.eval_json(&format!(
            "const h = document.querySelector('[data-widget-id=\"{w_pareto}\"] .ndv-echarts-host');\
             h.scrollIntoView({{ block: 'center' }});\
             const ch = window.nestorECharts.getInstanceByDom(h);\
             const px = ch.convertToPixel({{ seriesIndex: 0 }}, [0, 125]);\
             const r = h.getBoundingClientRect();\
             return {{ x: r.left + px[0], y: r.top + px[1] }};"
        ));
        cdp.click_xy(pt["x"].as_f64().unwrap(), pt["y"].as_f64().unwrap());
        thread::sleep(Duration::from_millis(160));
        let kpi_filtered = cdp.eval_json(&format!(
            "return (document.querySelector('[data-widget-id=\"{w_kpi}\"] .ndv-kpi-value')||{{}}).textContent||'';"
        ));
        assert_eq!(
            kpi_filtered.as_str(),
            Some("250"),
            "[{mode}] clique real no Pareto deve filtrar KPI para 250"
        );

        // 3. Tela cheia (`⤢`) abre e fecha sem erros
        cdp.eval_json(&format!(
            "const btns = document.querySelectorAll('[data-widget-id=\"{w_pareto}\"] .ndv-act-btn');\
             btns[btns.length - 1].click(); return true;"
        ));
        thread::sleep(Duration::from_millis(120));
        let fs_open = cdp.eval_json(&format!(
            "return document.querySelector('[data-widget-id=\"{w_pareto}\"]').classList.contains('ndv-fullscreen');"
        ));
        assert_eq!(
            fs_open.as_bool(),
            Some(true),
            "[{mode}] modo tela cheia deve ativar .ndv-fullscreen"
        );
        cdp.eval_json(&format!(
            "const btns = document.querySelectorAll('[data-widget-id=\"{w_pareto}\"] .ndv-act-btn');\
             btns[btns.length - 1].click(); return true;"
        ));
        thread::sleep(Duration::from_millis(120));
        let fs_closed = cdp.eval_json(&format!(
            "return !document.querySelector('[data-widget-id=\"{w_pareto}\"]').classList.contains('ndv-fullscreen');"
        ));
        assert_eq!(fs_closed.as_bool(), Some(true));

        // 4. No editor, testa menu "+ Mais ▾" adicionando um gráfico de Linha
        if !go_offline {
            cdp.eval_json("document.getElementById('btn-add-catalog').click(); return true;");
            thread::sleep(Duration::from_millis(100));
            let menu_open = cdp.eval_json(
                "return !document.getElementById('add-catalog-menu').classList.contains('hidden');",
            );
            assert_eq!(menu_open.as_bool(), Some(true));
            cdp.eval_json(
                "document.querySelector('#add-catalog-menu [data-catalog-preset=\"line\"]').click(); return true;",
            );
            thread::sleep(Duration::from_millis(200));
            let w_cnt = cdp.eval_json("return document.querySelectorAll('.ndv-widget').length;");
            assert_eq!(
                w_cnt.as_u64(),
                Some(4),
                "menu + Mais deve adicionar gráfico de Linha"
            );
        }

        cdp.assert_clean_console(mode);
    }

    srv.shutdown();
    let _ = std::fs::remove_file(&html_path);
}

#[test]
#[ignore = "requer Brave instalado no ambiente Linux (Onda 7: filtros lista/data/faixa, Ctrl+Clique, cross_filter_role e KPI com meta + sparkline)"]
fn verify_onda7_filters_ctrl_click_and_enriched_kpi_cdp() {
    use nestor_core::{
        DashboardAggKind, DashboardDef, DashboardWidget, FieldDef, GridRect, NaiveDate, RecordId,
        RecordSubtree, ScalarKind, Schema, SheetId, TypeDef, Value, WidgetFieldBinding, WidgetId,
    };

    let f_cat = FieldDef::scalar("Categoria", ScalarKind::Text);
    let f_dt = FieldDef::scalar("Data", ScalarKind::Date);
    let f_val = FieldDef::scalar("Valor", ScalarKind::Number);
    let id_cat = f_cat.id;
    let id_dt = f_dt.id;
    let id_val = f_val.id;

    let td = TypeDef::new("Venda", vec![f_cat, f_dt, f_val]);
    let tid = td.id;
    let mut types = HashMap::new();
    types.insert(tid, td);
    let mut doc = Document::from_parts("Onda7Doc", Schema::from_types(tid, types));

    let d = |y, m, day| NaiveDate::from_ymd(y, m, day).unwrap();
    let rows: &[(&str, NaiveDate, i64)] = &[
        ("Norte", d(2026, 1, 10), 100),
        ("Sul", d(2026, 2, 15), 250),
        ("Leste", d(2026, 3, 20), 150),
    ];
    for (i, (c, dt, v)) in rows.iter().enumerate() {
        let mut s = RecordSubtree::new_empty(RecordId::new(), tid);
        s.scalar_values.insert(id_cat, Value::Text((*c).into()));
        s.scalar_values.insert(id_dt, Value::Date(*dt));
        s.scalar_values
            .insert(id_val, Value::Number(Decimal::from_i64(*v)));
        doc.insert_subtree_at(None, i, s);
    }

    let w_kpi = WidgetId::from_u128(7101);
    let w_kpi_iso = WidgetId::from_u128(7102);
    let w_flist = WidgetId::from_u128(7103);
    let w_fdate = WidgetId::from_u128(7104);
    let w_frange = WidgetId::from_u128(7105);
    let w_bar = WidgetId::from_u128(7106);

    let mut kpi_main = DashboardWidget::kpi(
        w_kpi,
        Some("Receita".into()),
        GridRect::new(0, 0, 4, 3),
        tid,
        Some(id_val),
        DashboardAggKind::Sum,
    );
    kpi_main.config["target_value"] = serde_json::json!(400);
    kpi_main.config["higher_is_better"] = serde_json::json!(true);
    kpi_main.bindings.push(WidgetFieldBinding::field(
        "sparkline_date",
        tid,
        id_dt,
        vec![ScalarKind::Date],
    ));

    let mut kpi_iso = DashboardWidget::kpi(
        w_kpi_iso,
        Some("Isolado".into()),
        GridRect::new(4, 0, 4, 3),
        tid,
        Some(id_val),
        DashboardAggKind::Sum,
    );
    kpi_iso.config["cross_filter_role"] = serde_json::json!("none");

    let mut flist = DashboardWidget::filter_list(
        w_flist,
        Some("Regiao".into()),
        GridRect::new(0, 3, 4, 4),
        tid,
        id_cat,
    );
    // Estado inicial salvo na definição -> deve abrir pré-aplicado no HTML exportado!
    flist.config["initial_values"] = serde_json::json!(["Norte", "Sul"]);

    let fdate = DashboardWidget::filter_date(
        w_fdate,
        Some("Periodo".into()),
        GridRect::new(4, 3, 4, 3),
        tid,
        id_dt,
    );
    let frange = DashboardWidget::filter_range(
        w_frange,
        Some("Faixa".into()),
        GridRect::new(8, 3, 4, 3),
        tid,
        id_val,
    );
    let bar = DashboardWidget::bar_chart(
        w_bar,
        Some("Por Regiao".into()),
        GridRect::new(8, 0, 4, 3),
        tid,
        id_cat,
        Some(id_val),
        DashboardAggKind::Sum,
    );

    let dash = DashboardDef {
        title: Some("Onda 7".into()),
        widgets: vec![kpi_main, kpi_iso, flist, fdate, frange, bar],
        ..DashboardDef::new_empty()
    };

    let sheet_id = SheetId::new();
    let snap = project_dashboard_data(
        &doc,
        &dash,
        None,
        &DashboardProjectionOptions {
            sheet_id,
            sheet_name: "Vendas".into(),
            doc_title: "Onda7Doc".into(),
            data_revision: 1,
            locale: Locale::PtBr,
            number_locale: NumberLocale::PT_BR,
        },
    );
    let gz = encode_snapshot_gzip(&snap, false).unwrap();

    let ns = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let html_path = std::env::temp_dir().join(format!("nestor_onda7_{ns}.html"));
    export_standalone_html_atomic(&html_path, &dash, &snap, &gz, &HtmlExportOptions::default())
        .unwrap();

    let srv = DashboardServer::start(
        DashboardSheetContext {
            sheet_id,
            sheet_name: "Vendas".into(),
            doc_title: "Onda7Doc".into(),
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
        issues: Vec::new(),
        stale: false,
        preflight: None,
        is_multi_sheet: false,
        available_sheets: Vec::new(),
    });
    srv.update_snapshot(gz);

    let file_url = format!("file://{}", html_path.display());
    for (mode, url, go_offline) in [
        ("onda7_editor", srv.bootstrap_url(), false),
        ("onda7_html", file_url.as_str(), true),
    ] {
        let mut cdp = CdpSession::launch(if go_offline { "about:blank" } else { url }, mode);
        if go_offline {
            cdp.go_offline();
            cdp.navigate(url);
        }
        let mut ready = false;
        for _ in 0..40 {
            let cnt = cdp
                .eval_json("return document.querySelectorAll('.ndv-widget').length;")
                .as_u64()
                .unwrap_or(0);
            if cnt >= 6 {
                ready = true;
                break;
            }
            thread::sleep(Duration::from_millis(120));
        }
        assert!(ready, "[{mode}] 6 widgets Onda 7 não renderizaram");

        // 1. Estado inicial do filtro lista (Norte + Sul = 350) já aplicado; KPI exibe delta negativo (-50 vs meta 400) e sparkline SVG!
        let st0 = cdp.eval_json(&format!(
            "return {{\
               kpi: (document.querySelector('[data-widget-id=\"{w_kpi}\"] .ndv-kpi-value')||{{}}).textContent||'',\
               deltaStatus: (document.querySelector('[data-widget-id=\"{w_kpi}\"] .ndv-kpi-delta')||{{}}).getAttribute?.('data-kpi-delta-status')||'',\
               hasSpark: Boolean(document.querySelector('[data-widget-id=\"{w_kpi}\"] svg.ndv-kpi-sparkline polyline')),\
               chips: document.querySelectorAll('.ndv-crumb-chip').length\
             }};"
        ));
        assert_eq!(
            st0["kpi"].as_str(),
            Some("350"),
            "[{mode}] filtro inicial Norte+Sul = 350"
        );
        assert_eq!(
            st0["deltaStatus"].as_str(),
            Some("negative"),
            "[{mode}] 350 < meta 400 deve ser negative"
        );
        assert_eq!(
            st0["hasSpark"].as_bool(),
            Some(true),
            "[{mode}] KPI deve renderizar sparkline SVG"
        );
        assert_eq!(st0["chips"].as_u64(), Some(1));

        // 2. Limpar todos -> volta para 500 (> meta 400 => status positive!)
        cdp.eval_json("document.querySelector('.ndv-crumb-clear').click(); return true;");
        thread::sleep(Duration::from_millis(160));
        let st_all = cdp.eval_json(&format!(
            "return {{\
               kpi: (document.querySelector('[data-widget-id=\"{w_kpi}\"] .ndv-kpi-value')||{{}}).textContent||'',\
               deltaStatus: (document.querySelector('[data-widget-id=\"{w_kpi}\"] .ndv-kpi-delta')||{{}}).getAttribute?.('data-kpi-delta-status')||''\
             }};"
        ));
        assert_eq!(st_all["kpi"].as_str(), Some("500"));
        assert_eq!(st_all["deltaStatus"].as_str(), Some("positive"));

        // 3. Combinar filter_range (min=150 -> Sul 250 + Leste 150 = 400) + clique na barra Sul -> KPI principal=250, mas KPI isolado (cross_filter_role="none") continua em 400!
        cdp.eval_json(&format!(
            "const inp = document.querySelector('[data-widget-id=\"{w_frange}\"] input[type=\"number\"]');\
             inp.value = '150'; inp.dispatchEvent(new Event('change', {{ bubbles: true }})); return true;"
        ));
        thread::sleep(Duration::from_millis(160));
        let pt = cdp.eval_json(&format!(
            "const h = document.querySelector('[data-widget-id=\"{w_bar}\"] .ndv-echarts-host');\
             h.scrollIntoView({{ block: 'center' }});\
             const ch = window.nestorECharts.getInstanceByDom(h);\
             const idx = ch.getOption().xAxis[0].data.indexOf('Sul');\
             const px = ch.convertToPixel({{ seriesIndex: 0 }}, [idx, 100]);\
             const r = h.getBoundingClientRect();\
             return {{ x: r.left + px[0], y: r.top + px[1] }};"
        ));
        cdp.click_xy(pt["x"].as_f64().unwrap(), pt["y"].as_f64().unwrap());
        thread::sleep(Duration::from_millis(160));
        let st_cf = cdp.eval_json(&format!(
            "return {{\
               kpi: (document.querySelector('[data-widget-id=\"{w_kpi}\"] .ndv-kpi-value')||{{}}).textContent||'',\
               kpiIso: (document.querySelector('[data-widget-id=\"{w_kpi_iso}\"] .ndv-kpi-value')||{{}}).textContent||'',\
               chips: document.querySelectorAll('.ndv-crumb-chip').length\
             }};"
        ));
        assert_eq!(
            st_cf["kpi"].as_str(),
            Some("250"),
            "[{mode}] KPI principal recebe range + cross-filter = 250"
        );
        assert_eq!(
            st_cf["kpiIso"].as_str(),
            Some("400"),
            "[{mode}] KPI isolado ignora cross-filter mas obedece filter_range = 400"
        );
        assert_eq!(st_cf["chips"].as_u64(), Some(2));

        cdp.assert_clean_console(mode);
    }

    srv.shutdown();
    let _ = std::fs::remove_file(&html_path);
}

#[test]
#[ignore = "requer Brave instalado no ambiente Linux (Onda 8: Pizza/Rosca, Cascata, Dispersão/Bolhas, Bullet SVG e Gauge)"]
fn verify_onda8_pie_waterfall_scatter_bullet_gauge_cdp() {
    use nestor_core::{
        DashboardAggKind, DashboardDef, DashboardWidget, FieldDef, GridRect, RecordId,
        RecordSubtree, ScalarKind, Schema, SheetId, TypeDef, Value, WidgetId,
    };

    let f_cat = FieldDef::scalar("Conta", ScalarKind::Text);
    let f_x = FieldDef::scalar("Custo", ScalarKind::Number);
    let f_y = FieldDef::scalar("Valor", ScalarKind::Number);
    let f_sz = FieldDef::scalar("Volume", ScalarKind::Number);
    let id_cat = f_cat.id;
    let id_x = f_x.id;
    let id_y = f_y.id;
    let id_sz = f_sz.id;

    let td = TypeDef::new("DRE", vec![f_cat, f_x, f_y, f_sz]);
    let tid = td.id;
    let mut types = HashMap::new();
    types.insert(tid, td);
    let mut doc = Document::from_parts("Onda8Doc", Schema::from_types(tid, types));

    let rows: &[(&str, i64, i64, i64)] = &[
        ("Receita", 100, 500, 20),
        ("Servicos", 140, 200, 12),
        ("Impostos", 60, -150, -5),
    ];
    for (i, (c, x, y, sz)) in rows.iter().enumerate() {
        let mut s = RecordSubtree::new_empty(RecordId::new(), tid);
        s.scalar_values.insert(id_cat, Value::Text((*c).into()));
        s.scalar_values
            .insert(id_x, Value::Number(Decimal::from_i64(*x)));
        s.scalar_values
            .insert(id_y, Value::Number(Decimal::from_i64(*y)));
        s.scalar_values
            .insert(id_sz, Value::Number(Decimal::from_i64(*sz)));
        doc.insert_subtree_at(None, i, s);
    }

    let w_kpi = WidgetId::from_u128(8101);
    let w_pie = WidgetId::from_u128(8102);
    let w_wf = WidgetId::from_u128(8103);
    let w_sc = WidgetId::from_u128(8104);
    let w_bul = WidgetId::from_u128(8105);
    let w_gau = WidgetId::from_u128(8106);

    let dash = DashboardDef {
        title: Some("Onda 8".into()),
        widgets: vec![
            DashboardWidget::kpi(
                w_kpi,
                Some("Resultado".into()),
                GridRect::new(0, 0, 4, 2),
                tid,
                Some(id_y),
                DashboardAggKind::Sum,
            ),
            DashboardWidget::gauge_bullet(
                w_bul,
                Some("Meta Bullet".into()),
                GridRect::new(4, 0, 4, 2),
                tid,
                Some(id_y),
                DashboardAggKind::Sum,
                "bullet",
                Some(500.0),
            ),
            DashboardWidget::gauge_bullet(
                w_gau,
                Some("Medidor".into()),
                GridRect::new(8, 0, 4, 3),
                tid,
                Some(id_y),
                DashboardAggKind::Sum,
                "gauge",
                Some(500.0),
            ),
            DashboardWidget::pie_donut(
                w_pie,
                Some("Rosca".into()),
                GridRect::new(0, 2, 4, 4),
                tid,
                id_cat,
                Some(id_y),
                DashboardAggKind::Sum,
                true,
            ),
            DashboardWidget::waterfall(
                w_wf,
                Some("Cascata".into()),
                GridRect::new(4, 2, 4, 4),
                tid,
                id_cat,
                id_y,
                DashboardAggKind::Sum,
            ),
            DashboardWidget::scatter(
                w_sc,
                Some("Bolhas".into()),
                GridRect::new(8, 3, 4, 4),
                tid,
                id_x,
                id_y,
                Some(id_sz),
                Some(id_cat),
            ),
        ],
        ..DashboardDef::new_empty()
    };

    let sheet_id = SheetId::new();
    let snap = project_dashboard_data(
        &doc,
        &dash,
        None,
        &DashboardProjectionOptions {
            sheet_id,
            sheet_name: "DRE".into(),
            doc_title: "Onda8Doc".into(),
            data_revision: 1,
            locale: Locale::PtBr,
            number_locale: NumberLocale::PT_BR,
        },
    );
    let gz = encode_snapshot_gzip(&snap, false).unwrap();

    let ns = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let html_path = std::env::temp_dir().join(format!("nestor_onda8_{ns}.html"));
    export_standalone_html_atomic(&html_path, &dash, &snap, &gz, &HtmlExportOptions::default())
        .unwrap();

    let srv = DashboardServer::start(
        DashboardSheetContext {
            sheet_id,
            sheet_name: "DRE".into(),
            doc_title: "Onda8Doc".into(),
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
        issues: Vec::new(),
        stale: false,
        preflight: None,
        is_multi_sheet: false,
        available_sheets: Vec::new(),
    });
    srv.update_snapshot(gz);

    let file_url = format!("file://{}", html_path.display());
    for (mode, url, go_offline) in [
        ("onda8_editor", srv.bootstrap_url(), false),
        ("onda8_html", file_url.as_str(), true),
    ] {
        let mut cdp = CdpSession::launch(if go_offline { "about:blank" } else { url }, mode);
        if go_offline {
            cdp.go_offline();
            cdp.navigate(url);
        }
        let mut ready = false;
        for _ in 0..40 {
            let cnt = cdp
                .eval_json("return document.querySelectorAll('.ndv-echarts-host').length;")
                .as_u64()
                .unwrap_or(0);
            if cnt >= 4 {
                ready = true;
                break;
            }
            thread::sleep(Duration::from_millis(120));
        }
        assert!(ready, "[{mode}] 4 charts ECharts Onda 8 não renderizaram");

        let st = cdp.eval_json(&format!(
            "return {{\
               kpi: (document.querySelector('[data-widget-id=\"{w_kpi}\"] .ndv-kpi-value')||{{}}).textContent||'',\
               pieWarn: document.querySelectorAll('[data-widget-id=\"{w_pie}\"] [data-chart-warn=\"neg_pie\"]').length,\
               scWarn: document.querySelectorAll('[data-widget-id=\"{w_sc}\"] [data-chart-warn=\"neg_bubble\"]').length,\
               hasBulletSvg: Boolean(document.querySelector('[data-widget-id=\"{w_bul}\"] svg.ndv-bullet-svg')),\
               hasGauge: Boolean(document.querySelector('[data-widget-id=\"{w_gau}\"] .ndv-echarts-host[data-chart-type=\"gauge\"]')),\
               wfSteps: Number((document.querySelector('[data-widget-id=\"{w_wf}\"] .ndv-echarts-host')||{{}}).dataset?.barCount||0)\
             }};"
        ));
        assert_eq!(st["kpi"].as_str(), Some("550"));
        assert_eq!(
            st["pieWarn"].as_u64(),
            Some(1),
            "[{mode}] Rosca deve avisar categoria negativa omitida"
        );
        assert_eq!(
            st["scWarn"].as_u64(),
            Some(1),
            "[{mode}] Bolhas deve avisar tamanho negativo omitido"
        );
        assert_eq!(
            st["hasBulletSvg"].as_bool(),
            Some(true),
            "[{mode}] Bullet SVG deve renderizar"
        );
        assert_eq!(
            st["hasGauge"].as_bool(),
            Some(true),
            "[{mode}] Gauge ECharts deve renderizar"
        );
        assert_eq!(
            st["wfSteps"].as_u64(),
            Some(4),
            "[{mode}] Cascata deve ter 3 etapas + Total = 4"
        );

        // Clique real na barra "Receita" da Cascata -> filtra KPI para 500!
        let pt = cdp.eval_json(&format!(
            "const h = document.querySelector('[data-widget-id=\"{w_wf}\"] .ndv-echarts-host');\
             h.scrollIntoView({{ block: 'center' }});\
             const ch = window.nestorECharts.getInstanceByDom(h);\
             const idx = ch.getOption().xAxis[0].data.indexOf('Receita');\
             const base = ch.getOption().series[0].data[idx];\
             const val = ch.getOption().series[1].data[idx].value;\
             const px = ch.convertToPixel({{ seriesIndex: 1 }}, [idx, base + val * 0.5]);\
             const r = h.getBoundingClientRect();\
             return {{ x: r.left + px[0], y: r.top + px[1] }};"
        ));
        cdp.click_xy(pt["x"].as_f64().unwrap(), pt["y"].as_f64().unwrap());
        thread::sleep(Duration::from_millis(160));
        let kpi_f = cdp.eval_json(&format!(
            "return (document.querySelector('[data-widget-id=\"{w_kpi}\"] .ndv-kpi-value')||{{}}).textContent||'';"
        ));
        assert_eq!(
            kpi_f.as_str(),
            Some("500"),
            "[{mode}] clique real na Cascata deve filtrar KPI para 500"
        );

        cdp.assert_clean_console(mode);
    }

    srv.shutdown();
    let _ = std::fs::remove_file(&html_path);
}

#[test]
#[ignore = "requer Brave instalado no ambiente Linux (Onda 9: Tabela Dinâmica, Treemap, Mapa de Calor, Funil e Formatação Condicional)"]
fn verify_onda9_pivot_treemap_heatmap_funnel_and_conditional_cdp() {
    use nestor_core::{
        DashboardAggKind, DashboardDef, DashboardWidget, FieldDef, GridRect, RecordId,
        RecordSubtree, ScalarKind, Schema, SheetId, TypeDef, Value, WidgetId,
    };

    let f_reg = FieldDef::scalar("Regiao", ScalarKind::Text);
    let f_prod = FieldDef::scalar("Produto", ScalarKind::Text);
    let f_canal = FieldDef::scalar("Canal", ScalarKind::Text);
    let f_val = FieldDef::scalar("Valor", ScalarKind::Number);
    let id_reg = f_reg.id;
    let id_prod = f_prod.id;
    let id_canal = f_canal.id;
    let id_val = f_val.id;

    let td = TypeDef::new("Venda", vec![f_reg, f_prod, f_canal, f_val]);
    let tid = td.id;
    let mut types = HashMap::new();
    types.insert(tid, td);
    let mut doc = Document::from_parts("Onda9Doc", Schema::from_types(tid, types));

    let rows: &[(&str, &str, &str, i64)] = &[
        ("Norte", "Alpha", "Web", 100),
        ("Norte", "Beta", "Loja", 50),
        ("Sul", "Alpha", "Web", 200),
        ("Sul", "Beta", "Loja", 150),
        ("Estorno", "Gamma", "Web", -20),
    ];
    for (i, (r, p, c, v)) in rows.iter().enumerate() {
        let mut s = RecordSubtree::new_empty(RecordId::new(), tid);
        s.scalar_values.insert(id_reg, Value::Text((*r).into()));
        s.scalar_values.insert(id_prod, Value::Text((*p).into()));
        s.scalar_values.insert(id_canal, Value::Text((*c).into()));
        s.scalar_values
            .insert(id_val, Value::Number(Decimal::from_i64(*v)));
        doc.insert_subtree_at(None, i, s);
    }

    let w_kpi = WidgetId::from_u128(9101);
    let w_piv = WidgetId::from_u128(9102);
    let w_tm = WidgetId::from_u128(9103);
    let w_hm = WidgetId::from_u128(9104);
    let w_fn = WidgetId::from_u128(9105);

    let mut kpi_w = DashboardWidget::kpi(
        w_kpi,
        Some("Total".into()),
        GridRect::new(0, 0, 4, 2),
        tid,
        Some(id_val),
        DashboardAggKind::Sum,
    );
    kpi_w.config["conditional_rules"] = serde_json::json!([
        { "kind": "threshold", "op": "gte", "value": 400, "color_role": "positive" }
    ]);

    let mut piv_w = DashboardWidget::pivot_table(
        w_piv,
        Some("Dinamica".into()),
        GridRect::new(4, 0, 8, 4),
        tid,
        vec![id_reg, id_prod],
        Some(id_canal),
        vec![(Some(id_val), DashboardAggKind::Sum)],
    );
    piv_w.config["conditional_rules"] = serde_json::json!([
        { "kind": "data_bar", "color_role": "accent" }
    ]);

    let dash = DashboardDef {
        title: Some("Onda 9".into()),
        widgets: vec![
            kpi_w,
            piv_w,
            DashboardWidget::treemap(
                w_tm,
                Some("Treemap".into()),
                GridRect::new(0, 4, 4, 4),
                tid,
                id_reg,
                Some(id_prod),
                Some(id_val),
                DashboardAggKind::Sum,
            ),
            DashboardWidget::heatmap(
                w_hm,
                Some("Calor".into()),
                GridRect::new(4, 4, 4, 4),
                tid,
                id_reg,
                id_prod,
                Some(id_val),
                DashboardAggKind::Sum,
            ),
            DashboardWidget::funnel(
                w_fn,
                Some("Funil".into()),
                GridRect::new(8, 4, 4, 4),
                tid,
                id_reg,
                Some(id_val),
                DashboardAggKind::Sum,
            ),
        ],
        ..DashboardDef::new_empty()
    };

    let sheet_id = SheetId::new();
    let snap = project_dashboard_data(
        &doc,
        &dash,
        None,
        &DashboardProjectionOptions {
            sheet_id,
            sheet_name: "Vendas".into(),
            doc_title: "Onda9Doc".into(),
            data_revision: 1,
            locale: Locale::PtBr,
            number_locale: NumberLocale::PT_BR,
        },
    );
    let gz = encode_snapshot_gzip(&snap, false).unwrap();

    let ns = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let html_path = std::env::temp_dir().join(format!("nestor_onda9_{ns}.html"));
    export_standalone_html_atomic(&html_path, &dash, &snap, &gz, &HtmlExportOptions::default())
        .unwrap();

    let srv = DashboardServer::start(
        DashboardSheetContext {
            sheet_id,
            sheet_name: "Vendas".into(),
            doc_title: "Onda9Doc".into(),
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
        issues: Vec::new(),
        stale: false,
        preflight: None,
        is_multi_sheet: false,
        available_sheets: Vec::new(),
    });
    srv.update_snapshot(gz);

    let file_url = format!("file://{}", html_path.display());
    for (mode, url, go_offline) in [
        ("onda9_editor", srv.bootstrap_url(), false),
        ("onda9_html", file_url.as_str(), true),
    ] {
        let mut cdp = CdpSession::launch(if go_offline { "about:blank" } else { url }, mode);
        if go_offline {
            cdp.go_offline();
            cdp.navigate(url);
        }
        let mut ready = false;
        for _ in 0..40 {
            let cnt = cdp
                .eval_json("return document.querySelectorAll('.ndv-echarts-host').length;")
                .as_u64()
                .unwrap_or(0);
            if cnt >= 3 {
                ready = true;
                break;
            }
            thread::sleep(Duration::from_millis(120));
        }
        assert!(ready, "[{mode}] 3 charts ECharts Onda 9 não renderizaram");

        let st = cdp.eval_json(&format!(
            "return {{\
               kpi: (document.querySelector('[data-widget-id=\"{w_kpi}\"] .ndv-kpi-value')||{{}}).textContent||'',\
               kpiCond: Boolean(document.querySelector('[data-widget-id=\"{w_kpi}\"] [data-cond-applied=\"true\"]')),\
               pivRows: document.querySelectorAll('[data-widget-id=\"{w_piv}\"] .ndv-pivot-row').length,\
               pivBars: document.querySelectorAll('[data-widget-id=\"{w_piv}\"] .ndv-cond-bar').length,\
               tmWarn: document.querySelectorAll('[data-widget-id=\"{w_tm}\"] [data-chart-warn=\"neg_treemap\"]').length,\
               fnWarn: document.querySelectorAll('[data-widget-id=\"{w_fn}\"] [data-chart-warn=\"neg_funnel\"]').length\
             }};"
        ));
        assert_eq!(st["kpi"].as_str(), Some("480"));
        assert_eq!(
            st["kpiCond"].as_bool(),
            Some(true),
            "[{mode}] formatação condicional no KPI"
        );
        assert_eq!(
            st["pivRows"].as_u64(),
            Some(4),
            "[{mode}] Pivot: 3 regiões + Total geral = 4"
        );
        assert!(
            st["pivBars"].as_u64().unwrap_or(0) >= 3,
            "[{mode}] Pivot deve renderizar barras de dados condicionais"
        );
        assert_eq!(
            st["tmWarn"].as_u64(),
            Some(1),
            "[{mode}] Treemap deve avisar negativo omitido"
        );
        assert_eq!(
            st["fnWarn"].as_u64(),
            Some(1),
            "[{mode}] Funil deve avisar negativo omitido"
        );

        // Expandir 1ª linha da Pivot (Estorno) ou clicar em "Sul" na Pivot -> filtra KPI para 350!
        cdp.eval_json(&format!(
            "const rows = document.querySelectorAll('[data-widget-id=\"{w_piv}\"] .ndv-pivot-row');\
             for (const r of rows) {{ if (r.textContent.includes('Sul')) {{ r.click(); break; }} }}\
             return true;"
        ));
        thread::sleep(Duration::from_millis(160));
        let kpi_sul = cdp.eval_json(&format!(
            "return (document.querySelector('[data-widget-id=\"{w_kpi}\"] .ndv-kpi-value')||{{}}).textContent||'';"
        ));
        assert_eq!(
            kpi_sul.as_str(),
            Some("350"),
            "[{mode}] clique na linha Sul da Pivot deve filtrar KPI para 350"
        );

        cdp.assert_clean_console(mode);
    }

    srv.shutdown();
    let _ = std::fs::remove_file(&html_path);
}

#[test]
#[ignore = "requer Brave instalado no ambiente Linux (Onda 10: múltiplas páginas, blocos editoriais sem XSS, hachuras decal, tema Office e tela estreita)"]
fn verify_onda10_multipage_editorial_decal_office_theme_and_mobile_cdp() {
    use nestor_core::{
        DashboardAggKind, DashboardDef, DashboardPage, DashboardWidget, FieldDef, GridRect,
        RecordId, RecordSubtree, ScalarKind, Schema, SheetId, TypeDef, Value, WidgetId,
    };
    use nestor_dashboard::image_sanitizer::sanitize_and_encode_image;

    let f_cat = FieldDef::scalar("Regiao", ScalarKind::Text);
    let f_val = FieldDef::scalar("Valor", ScalarKind::Number);
    let id_cat = f_cat.id;
    let id_val = f_val.id;

    let td = TypeDef::new("Venda", vec![f_cat, f_val]);
    let tid = td.id;
    let mut types = HashMap::new();
    types.insert(tid, td);
    let mut doc = Document::from_parts("Onda10Doc", Schema::from_types(tid, types));
    for (i, (c, v)) in [("Norte", 100), ("Sul", 250)].iter().enumerate() {
        let mut s = RecordSubtree::new_empty(RecordId::new(), tid);
        s.scalar_values.insert(id_cat, Value::Text((*c).into()));
        s.scalar_values
            .insert(id_val, Value::Number(Decimal::from_i64(*v)));
        doc.insert_subtree_at(None, i, s);
    }

    // PNG 1x1 real (CRC válido) para exibir em editorial_image sem erro no console
    let tiny_png: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
        0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00,
        0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49,
        0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];
    let img_asset = sanitize_and_encode_image(tiny_png).unwrap();

    let w_title = WidgetId::from_u128(10101);
    let w_text = WidgetId::from_u128(10102);
    let w_bar = WidgetId::from_u128(10103);
    let w_kpi_p2 = WidgetId::from_u128(10104);
    let w_img_p2 = WidgetId::from_u128(10105);

    let dash = DashboardDef {
        title: Some("Onda 10".into()),
        pages: vec![
            DashboardPage {
                id: "p1".into(),
                name: "Visao Geral".into(),
            },
            DashboardPage {
                id: "p2".into(),
                name: "Anexos".into(),
            },
        ],
        assets: vec![img_asset.clone()],
        widgets: vec![
            DashboardWidget::editorial_title(
                w_title,
                GridRect::new(0, 0, 12, 2),
                "Painel {{doc_title}} — {{sheet_name}}",
                Some("Subtitulo seguro".into()),
            )
            .with_page("p1"),
            DashboardWidget::editorial_text(
                w_text,
                Some("Nota".into()),
                GridRect::new(0, 2, 6, 3),
                "<img src=x onerror=window.__xss=1> Nota literal",
            )
            .with_page("p1"),
            DashboardWidget::bar_chart(
                w_bar,
                Some("Regioes".into()),
                GridRect::new(6, 2, 6, 4),
                tid,
                id_cat,
                Some(id_val),
                DashboardAggKind::Sum,
            )
            .with_page("p1"),
            DashboardWidget::kpi(
                w_kpi_p2,
                Some("Total Pag 2".into()),
                GridRect::new(0, 0, 6, 2),
                tid,
                Some(id_val),
                DashboardAggKind::Sum,
            )
            .with_page("p2"),
            DashboardWidget::editorial_image(
                w_img_p2,
                Some("Logo".into()),
                GridRect::new(6, 0, 6, 3),
                Some(img_asset.sha256.clone()),
                "Logo Nestor",
            )
            .with_page("p2"),
        ],
        ..DashboardDef::new_empty()
    };

    let sheet_id = SheetId::new();
    let snap = project_dashboard_data(
        &doc,
        &dash,
        None,
        &DashboardProjectionOptions {
            sheet_id,
            sheet_name: "Vendas".into(),
            doc_title: "Onda10Doc".into(),
            data_revision: 1,
            locale: Locale::PtBr,
            number_locale: NumberLocale::PT_BR,
        },
    );
    let gz = encode_snapshot_gzip(&snap, false).unwrap();

    let ns = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let html_path = std::env::temp_dir().join(format!("nestor_onda10_{ns}.html"));
    export_standalone_html_atomic(&html_path, &dash, &snap, &gz, &HtmlExportOptions::default())
        .unwrap();

    // Cria arquivo .thmx sintético para testar importação de tema Office via modal no editor!
    let thmx_path = std::env::temp_dir().join(format!("nestor_theme_{ns}.thmx"));
    {
        use std::io::Write;
        let f = std::fs::File::create(&thmx_path).unwrap();
        let mut zw = zip::ZipWriter::new(f);
        zw.start_file(
            "theme/theme/theme1.xml",
            zip::write::SimpleFileOptions::default(),
        )
        .unwrap();
        zw.write_all(
            br#"<?xml version="1.0" encoding="UTF-8"?>
<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" name="Office Verde">
  <a:themeElements><a:clrScheme name="Office Verde">
    <a:dk1><a:srgbClr val="111827"/></a:dk1>
    <a:lt1><a:srgbClr val="FFFFFF"/></a:lt1>
    <a:dk2><a:srgbClr val="475569"/></a:dk2>
    <a:lt2><a:srgbClr val="F8FAFC"/></a:lt2>
    <a:accent1><a:srgbClr val="15803D"/></a:accent1>
    <a:accent2><a:srgbClr val="B45309"/></a:accent2>
    <a:accent3><a:srgbClr val="1D4ED8"/></a:accent3>
    <a:accent4><a:srgbClr val="7E22CE"/></a:accent4>
    <a:accent5><a:srgbClr val="BE123C"/></a:accent5>
    <a:accent6><a:srgbClr val="0F766E"/></a:accent6>
  </a:clrScheme></a:themeElements>
</a:theme>"#,
        )
        .unwrap();
        zw.finish().unwrap();
    }

    let srv = DashboardServer::start(
        DashboardSheetContext {
            sheet_id,
            sheet_name: "Vendas".into(),
            doc_title: "Onda10Doc".into(),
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
        issues: Vec::new(),
        stale: false,
        preflight: None,
        is_multi_sheet: false,
        available_sheets: Vec::new(),
    });
    srv.update_snapshot(gz);

    let file_url = format!("file://{}", html_path.display());
    for (mode, url, go_offline) in [
        ("onda10_editor", srv.bootstrap_url(), false),
        ("onda10_html", file_url.as_str(), true),
    ] {
        let mut cdp = CdpSession::launch(if go_offline { "about:blank" } else { url }, mode);
        if go_offline {
            cdp.go_offline();
            cdp.navigate(url);
        }
        let mut ready = false;
        for _ in 0..40 {
            let cnt = cdp
                .eval_json("return document.querySelectorAll('.ndv-page-tab').length;")
                .as_u64()
                .unwrap_or(0);
            if cnt >= 2 {
                ready = true;
                break;
            }
            thread::sleep(Duration::from_millis(120));
        }
        assert!(ready, "[{mode}] abas de página não renderizaram");

        // 1. Página 1 lazy: somente 3 widgets da P1 no DOM (widgets da P2 não montados!), zero XSS, placeholder resolvido!
        let p1 = cdp.eval_json(&format!(
            "return {{\
               wCount: document.querySelectorAll('.ndv-widget').length,\
               hasP2Kpi: Boolean(document.querySelector('[data-widget-id=\"{w_kpi_p2}\"]')),\
               titleTxt: (document.querySelector('[data-widget-id=\"{w_title}\"] h1')||{{}}).textContent||'',\
               xssFired: Boolean(window.__xss),\
               textHasLiteral: ((document.querySelector('[data-widget-id=\"{w_text}\"] .ndv-ed-text')||{{}}).textContent||'').includes('<img src=x')\
             }};"
        ));
        assert_eq!(
            p1["wCount"].as_u64(),
            Some(3),
            "[{mode}] P1 lazy deve montar só 3 widgets"
        );
        assert_eq!(p1["hasP2Kpi"].as_bool(), Some(false));
        assert_eq!(p1["titleTxt"].as_str(), Some("Painel Onda10Doc — Vendas"));
        assert_eq!(
            p1["xssFired"].as_bool(),
            Some(false),
            "[{mode}] XSS não pode executar"
        );
        assert_eq!(p1["textHasLiteral"].as_bool(), Some(true));

        // 2. No HTML exportado, testar toggle Hachuras (`decal`) -> ativa aria.decal.show no ECharts!
        if go_offline {
            cdp.eval_json(
                "document.querySelector('[data-action=\"toggle-decal\"]').click(); return true;",
            );
            thread::sleep(Duration::from_millis(140));
            let decal_st = cdp.eval_json(&format!(
                "const h = document.querySelector('[data-widget-id=\"{w_bar}\"] .ndv-echarts-host');\
                 const ch = window.nestorECharts.getInstanceByDom(h);\
                 const opt = ch ? ch.getOption() : {{}};\
                 const ariaObj = Array.isArray(opt.aria) ? opt.aria[0] : opt.aria;\
                 return {{ attr: document.documentElement.getAttribute('data-decal'), decal: Boolean(ariaObj && ariaObj.decal && ariaObj.decal.show) }};"
            ));
            assert_eq!(decal_st["attr"].as_str(), Some("on"));
            assert_eq!(
                decal_st["decal"].as_bool(),
                Some(true),
                "[{mode}] decal deve ativar aria.decal.show no ECharts"
            );
        }

        // 3. Trocar para Página 2 -> desmonta P1 e monta KPI P2 + Imagem PNG sanitizada!
        cdp.eval_json(
            "document.querySelector('.ndv-page-tab[data-page-id=\"p2\"]').click(); return true;",
        );
        thread::sleep(Duration::from_millis(160));
        let p2 = cdp.eval_json(&format!(
            "const img = document.querySelector('[data-widget-id=\"{w_img_p2}\"] img.ndv-ed-img');\
             return {{\
               wCount: document.querySelectorAll('.ndv-widget').length,\
               kpiP2: (document.querySelector('[data-widget-id=\"{w_kpi_p2}\"] .ndv-kpi-value')||{{}}).textContent||'',\
               imgSrcOk: Boolean(img && img.src.startsWith('data:image/png;base64,'))\
             }};"
        ));
        assert_eq!(
            p2["wCount"].as_u64(),
            Some(2),
            "[{mode}] P2 lazy deve montar só 2 widgets"
        );
        assert_eq!(p2["kpiP2"].as_str(), Some("350"));
        assert_eq!(p2["imgSrcOk"].as_bool(), Some(true));

        // 4. No Editor, testar importação de tema Office (.thmx) via seleção real de arquivo!
        if !go_offline {
            cdp.eval_json("document.getElementById('btn-palettes').click(); return true;");
            thread::sleep(Duration::from_millis(150));
            let doc_node = cdp.call("DOM.getDocument", serde_json::json!({ "depth": 1 }));
            let root_node_id = doc_node["result"]["root"]["nodeId"].as_i64().unwrap();
            let q_in = cdp.call(
                "DOM.querySelector",
                serde_json::json!({ "nodeId": root_node_id, "selector": "#palette-import-office-file" }),
            );
            let input_node_id = q_in["result"]["nodeId"].as_i64().unwrap();
            assert!(input_node_id > 0);
            cdp.call(
                "DOM.setFileInputFiles",
                serde_json::json!({ "nodeId": input_node_id, "files": [thmx_path.to_string_lossy()] }),
            );
            thread::sleep(Duration::from_millis(350));
            let office_ok = cdp.eval_json(
                "return Array.from(document.querySelectorAll('.palette-item')).some(el => el.textContent.includes('Office Verde'));",
            );
            assert_eq!(
                office_ok.as_bool(),
                Some(true),
                "importação de tema .thmx do Office deve adicionar paleta 'Office Verde'"
            );
            cdp.eval_json("document.getElementById('btn-palette-close').click(); return true;");
        }

        cdp.assert_clean_console(mode);
    }

    srv.shutdown();
    let _ = std::fs::remove_file(&html_path);
    let _ = std::fs::remove_file(&thmx_path);
}

#[test]
#[ignore = "requer Brave instalado no ambiente Linux (Onda 11: vínculos explícitos entre abas no editor e no HTML exportado)"]
fn verify_onda11_cross_sheet_links_editor_and_exported_html_cdp() {
    use nestor_core::{
        DashboardAggKind, DashboardDef, DashboardSheetLink, DashboardWidget, FieldDef, GridRect,
        RecordId, RecordSubtree, ScalarKind, Schema, SheetId, TypeDef, Value, WidgetId,
    };
    use nestor_dashboard::projection::{project_multi_sheet_dashboard_data, MultiSheetSourceInput};

    let fa_reg = FieldDef::scalar("Regiao", ScalarKind::Text);
    let fa_val = FieldDef::scalar("Valor", ScalarKind::Number);
    let ida_reg = fa_reg.id;
    let ida_val = fa_val.id;
    let tda = TypeDef::new("Venda", vec![fa_reg, fa_val]);
    let tida = tda.id;
    let mut doc_a = Document::from_parts(
        "Onda11",
        Schema::from_types(tida, [(tida, tda)].into_iter().collect()),
    );
    for (i, (r, v)) in [("Sul", 100), ("Norte", 250)].iter().enumerate() {
        let mut s = RecordSubtree::new_empty(RecordId::new(), tida);
        s.scalar_values.insert(ida_reg, Value::Text((*r).into()));
        s.scalar_values
            .insert(ida_val, Value::Number(Decimal::from_i64(*v)));
        doc_a.insert_subtree_at(None, i, s);
    }

    let fb_reg = FieldDef::scalar("Regiao", ScalarKind::Text);
    let fb_meta = FieldDef::scalar("Meta", ScalarKind::Number);
    let idb_reg = fb_reg.id;
    let idb_meta = fb_meta.id;
    let tdb = TypeDef::new("Meta", vec![fb_reg, fb_meta]);
    let tidb = tdb.id;
    let mut doc_b = Document::from_parts(
        "Onda11",
        Schema::from_types(tidb, [(tidb, tdb)].into_iter().collect()),
    );
    for (i, (r, m)) in [("Sul", 120), ("Norte", 300)].iter().enumerate() {
        let mut s = RecordSubtree::new_empty(RecordId::new(), tidb);
        s.scalar_values.insert(idb_reg, Value::Text((*r).into()));
        s.scalar_values
            .insert(idb_meta, Value::Number(Decimal::from_i64(*m)));
        doc_b.insert_subtree_at(None, i, s);
    }

    let fc_c = FieldDef::scalar("Centro", ScalarKind::Text);
    let fc_v = FieldDef::scalar("Custo", ScalarKind::Number);
    let idc_c = fc_c.id;
    let idc_v = fc_v.id;
    let tdc = TypeDef::new("Custo", vec![fc_c, fc_v]);
    let tidc = tdc.id;
    let mut doc_c = Document::from_parts(
        "Onda11",
        Schema::from_types(tidc, [(tidc, tdc)].into_iter().collect()),
    );
    let mut rc = RecordSubtree::new_empty(RecordId::new(), tidc);
    rc.scalar_values.insert(idc_c, Value::Text("TI".into()));
    rc.scalar_values
        .insert(idc_v, Value::Number(Decimal::from_i64(500)));
    doc_c.insert_subtree_at(None, 0, rc);

    let sid_dash = SheetId::new();
    let sid_a = SheetId::new();
    let sid_b = SheetId::new();
    let sid_c = SheetId::new();

    let w_bar_a = WidgetId::from_u128(11101);
    let w_kpi_b = WidgetId::from_u128(11102);
    let w_kpi_c = WidgetId::from_u128(11103);

    let dash = DashboardDef {
        title: Some("Executivo Onda 11".into()),
        sheet_links: vec![DashboardSheetLink {
            id: "lk-reg".into(),
            from_sheet_id: sid_a,
            from_type_id: tida,
            from_field_id: ida_reg,
            to_sheet_id: sid_b,
            to_type_id: tidb,
            to_field_id: idb_reg,
        }],
        widgets: vec![
            DashboardWidget::bar_chart(
                w_bar_a,
                Some("Vendas".into()),
                GridRect::new(0, 0, 4, 4),
                tida,
                ida_reg,
                Some(ida_val),
                DashboardAggKind::Sum,
            )
            .with_sheet(sid_a),
            DashboardWidget::kpi(
                w_kpi_b,
                Some("Meta Vinculada".into()),
                GridRect::new(4, 0, 4, 2),
                tidb,
                Some(idb_meta),
                DashboardAggKind::Sum,
            )
            .with_sheet(sid_b),
            DashboardWidget::kpi(
                w_kpi_c,
                Some("Custo Isolado".into()),
                GridRect::new(8, 0, 4, 2),
                tidc,
                Some(idc_v),
                DashboardAggKind::Sum,
            )
            .with_sheet(sid_c),
        ],
        ..DashboardDef::new_empty()
    };

    let ec_a = nestor_formulas::EvalCache::new(&doc_a);
    let ec_b = nestor_formulas::EvalCache::new(&doc_b);
    let ec_c = nestor_formulas::EvalCache::new(&doc_c);
    let snap = project_multi_sheet_dashboard_data(
        &dash,
        &[
            MultiSheetSourceInput {
                sheet_id: sid_a,
                sheet_name: "Vendas".into(),
                doc: &doc_a,
                data_revision: 1,
                view_cache: None,
                eval_cache: &ec_a,
            },
            MultiSheetSourceInput {
                sheet_id: sid_b,
                sheet_name: "Metas".into(),
                doc: &doc_b,
                data_revision: 1,
                view_cache: None,
                eval_cache: &ec_b,
            },
            MultiSheetSourceInput {
                sheet_id: sid_c,
                sheet_name: "Custos".into(),
                doc: &doc_c,
                data_revision: 1,
                view_cache: None,
                eval_cache: &ec_c,
            },
        ],
        &DashboardProjectionOptions {
            sheet_id: sid_dash,
            sheet_name: "Executivo".into(),
            doc_title: "Onda11".into(),
            data_revision: 1,
            locale: Locale::PtBr,
            number_locale: NumberLocale::PT_BR,
        },
    );
    let gz = encode_snapshot_gzip(&snap, false).unwrap();

    let ns = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let html_path = std::env::temp_dir().join(format!("nestor_onda11_{ns}.html"));
    export_standalone_html_atomic(&html_path, &dash, &snap, &gz, &HtmlExportOptions::default())
        .unwrap();

    let srv = DashboardServer::start(
        DashboardSheetContext {
            sheet_id: sid_dash,
            sheet_name: "Executivo".into(),
            doc_title: "Onda11".into(),
            data_revision: 1,
            record_count: 5,
            dark_mode: false,
            locale: "pt-BR".into(),
        },
        fast_cfg(),
        Arc::new(|| {}),
    )
    .unwrap();
    srv.update_editor_state(DashboardEditorStatePayload {
        sheet_id: sid_dash,
        schema: DashboardSchemaSummary::from_schema(&doc_a.schema),
        dashboard: dash.clone(),
        palettes: builtin_dashboard_palettes(),
        issues: Vec::new(),
        stale: false,
        preflight: None,
        is_multi_sheet: true,
        available_sheets: vec![
            nestor_dashboard::DashboardSheetSchemaEntry {
                sheet_id: sid_a,
                sheet_name: "Vendas".into(),
                schema: DashboardSchemaSummary::from_schema(&doc_a.schema),
            },
            nestor_dashboard::DashboardSheetSchemaEntry {
                sheet_id: sid_b,
                sheet_name: "Metas".into(),
                schema: DashboardSchemaSummary::from_schema(&doc_b.schema),
            },
            nestor_dashboard::DashboardSheetSchemaEntry {
                sheet_id: sid_c,
                sheet_name: "Custos".into(),
                schema: DashboardSchemaSummary::from_schema(&doc_c.schema),
            },
        ],
    });
    srv.update_snapshot(gz);

    let file_url = format!("file://{}", html_path.display());
    for (mode, url, go_offline) in [
        ("onda11_editor", srv.bootstrap_url(), false),
        ("onda11_html", file_url.as_str(), true),
    ] {
        let mut cdp = CdpSession::launch(if go_offline { "about:blank" } else { url }, mode);
        if go_offline {
            cdp.go_offline();
            cdp.navigate(url);
        }
        let mut ready = false;
        for _ in 0..40 {
            let cnt = cdp
                .eval_json("return document.querySelectorAll('.ndv-widget').length;")
                .as_u64()
                .unwrap_or(0);
            if cnt >= 3 {
                ready = true;
                break;
            }
            thread::sleep(Duration::from_millis(120));
        }
        assert!(ready, "[{mode}] 3 widgets multi-abas não renderizaram");

        let before = cdp.eval_json(&format!(
            "return {{\
               notice: (document.querySelector('.ndv-multisheet-note')||{{}}).textContent||'',\
               kpiB: (document.querySelector('[data-widget-id=\"{w_kpi_b}\"] .ndv-kpi-value')||{{}}).textContent||'',\
               kpiC: (document.querySelector('[data-widget-id=\"{w_kpi_c}\"] .ndv-kpi-value')||{{}}).textContent||''\
             }};"
        ));
        assert!(
            before["notice"].as_str().unwrap_or("").contains('1'),
            "[{mode}] aviso deve indicar 1 vínculo explícito ativo: {before}"
        );
        assert_eq!(before["kpiB"].as_str(), Some("420"));
        assert_eq!(before["kpiC"].as_str(), Some("500"));

        // Clique real na barra "Sul" da Aba Vendas -> propaga via sheet_link para Meta (420 -> 120) e mantém Custo isolado (500)!
        let pt = cdp.eval_json(&format!(
            "const h = document.querySelector('[data-widget-id=\"{w_bar_a}\"] .ndv-echarts-host');\
             const ch = window.nestorECharts.getInstanceByDom(h);\
             const idx = ch.getOption().xAxis[0].data.indexOf('Sul');\
             const val = ch.getOption().series[0].data[idx].value;\
             const px = ch.convertToPixel({{ seriesIndex: 0 }}, [idx, val * 0.5]);\
             const r = h.getBoundingClientRect();\
             return {{ x: r.left + px[0], y: r.top + px[1] }};"
        ));
        cdp.click_xy(pt["x"].as_f64().unwrap(), pt["y"].as_f64().unwrap());
        thread::sleep(Duration::from_millis(160));
        let after = cdp.eval_json(&format!(
            "return {{\
               kpiB: (document.querySelector('[data-widget-id=\"{w_kpi_b}\"] .ndv-kpi-value')||{{}}).textContent||'',\
               kpiC: (document.querySelector('[data-widget-id=\"{w_kpi_c}\"] .ndv-kpi-value')||{{}}).textContent||''\
             }};"
        ));
        assert_eq!(
            after["kpiB"].as_str(),
            Some("120"),
            "[{mode}] clique em Sul (Vendas) deve propagar via sheet_link para Metas (120)"
        );
        assert_eq!(
            after["kpiC"].as_str(),
            Some("500"),
            "[{mode}] aba Custos sem vínculo deve permanecer isolada (500)"
        );

        cdp.assert_clean_console(mode);
    }

    srv.shutdown();
    let _ = std::fs::remove_file(&html_path);
}
