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

//! Testes E2E opcionais (`--ignored`) usando os navegadores reais instalados na máquina
//! (Brave e Firefox) contra o `DashboardServer` real da Onda 1.

use nestor_core::SheetId;
use nestor_dashboard::{
    detect_available_browsers, DashboardHostEvent, DashboardServer, DashboardServerConfig,
    DashboardSheetContext,
};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

fn temp_profile(tag: &str) -> PathBuf {
    let ns = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let p = std::env::temp_dir().join(format!("nestor_e2e_{tag}_{ns}"));
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn sample_ctx() -> DashboardSheetContext {
    DashboardSheetContext {
        sheet_id: SheetId::new(),
        sheet_name: "Pedidos".to_string(),
        doc_title: "Teste Onda 1".to_string(),
        data_revision: 1,
        record_count: 15,
        dark_mode: false,
        locale: "pt-BR".to_string(),
    }
}

fn fast_e2e_config() -> DashboardServerConfig {
    DashboardServerConfig {
        initial_connect_timeout: Duration::from_secs(12),
        manual_open_timeout: Duration::from_secs(20),
        ping_interval: Duration::from_secs(3),
        pong_timeout: Duration::from_secs(8),
        close_grace_period: Duration::from_millis(800),
        ws_auth_timeout: Duration::from_secs(3),
    }
}

fn post_exchange_status(addr: SocketAddr, bootstrap: &str) -> u16 {
    let host = format!("127.0.0.1:{}", addr.port());
    let body = serde_json::json!({ "bootstrap_token": bootstrap }).to_string();
    let req = format!(
        "POST /api/auth/exchange HTTP/1.1\r\n\
         Host: {host}\r\n\
         Origin: http://{host}\r\n\
         Content-Type: application/json\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n\r\n\
         {body}",
        body.len()
    );
    let mut s = TcpStream::connect(addr).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    s.write_all(req.as_bytes()).unwrap();
    let mut reader = BufReader::new(s);
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    let mut sink = String::new();
    let _ = reader.read_to_string(&mut sink);
    line.split_whitespace()
        .nth(1)
        .and_then(|c| c.parse::<u16>().ok())
        .unwrap_or(0)
}

#[test]
#[ignore = "requer Brave e Firefox instalados no ambiente Linux"]
fn e2e_real_brave_and_firefox_connect_consume_bootstrap_and_close_server() {
    let detected = detect_available_browsers();
    println!("Navegadores detectados: {detected:#?}");

    // 1) Brave real (headless=new + perfil isolado + --password-store=basic)
    let brave_path = detected
        .iter()
        .find(|b| b.id == "brave")
        .map(|b| b.executable.clone())
        .expect("Brave deve estar detectado no ambiente");
    {
        let srv = DashboardServer::start(sample_ctx(), fast_e2e_config(), Arc::new(|| {})).unwrap();
        let url = srv.bootstrap_url().to_string();
        let bootstrap = url.split("#bootstrap=").nth(1).unwrap().to_string();
        let profile = temp_profile("brave");

        let mut child = Command::new(&brave_path)
            .args([
                "--headless=new",
                &format!("--user-data-dir={}", profile.display()),
                "--no-first-run",
                "--no-default-browser-check",
                "--disable-sync",
                "--disable-extensions",
                "--password-store=basic",
                &url,
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("falha ao iniciar Brave");

        let deadline = Instant::now() + Duration::from_secs(10);
        let mut connected = false;
        while Instant::now() < deadline {
            if srv.drain_events().contains(&DashboardHostEvent::Connected) {
                connected = true;
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
        assert!(connected, "Brave não conectou ao WebSocket autenticado");

        // Token único da URL já deve estar consumido -> 403 em qualquer reuso!
        assert_eq!(post_exchange_status(srv.local_addr(), &bootstrap), 403);

        // Push de atualização de contexto enquanto aberto
        let mut ctx2 = sample_ctx();
        ctx2.data_revision = 2;
        ctx2.record_count = 30;
        srv.update_context(ctx2);
        thread::sleep(Duration::from_millis(150));

        // Encerra o Brave -> servidor deve detectar fechamento pela conexão e encerrar sozinho!
        let _ = child.kill();
        let _ = child.wait();

        let close_deadline = Instant::now() + Duration::from_secs(5);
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
        assert!(closed, "Servidor não encerrou após fechamento do Brave");
        let _ = std::fs::remove_dir_all(&profile);
        println!(
            "OK: Brave real conectou, consumiu bootstrap único e encerrou servidor pela conexão."
        );
    }

    // 2) Firefox real (headless + --no-remote + perfil isolado)
    let firefox_path = detected
        .iter()
        .find(|b| b.id == "firefox")
        .map(|b| b.executable.clone())
        .expect("Firefox deve estar detectado no ambiente");
    {
        let srv = DashboardServer::start(sample_ctx(), fast_e2e_config(), Arc::new(|| {})).unwrap();
        let url = srv.bootstrap_url().to_string();
        let bootstrap = url.split("#bootstrap=").nth(1).unwrap().to_string();
        let profile = temp_profile("firefox");

        let mut child = Command::new(&firefox_path)
            .args([
                "--headless",
                "--no-remote",
                "--profile",
                &profile.display().to_string(),
                &url,
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("falha ao iniciar Firefox");

        let deadline = Instant::now() + Duration::from_secs(12);
        let mut connected = false;
        while Instant::now() < deadline {
            if srv.drain_events().contains(&DashboardHostEvent::Connected) {
                connected = true;
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
        assert!(connected, "Firefox não conectou ao WebSocket autenticado");

        // Token único da URL já deve estar consumido -> 403 em qualquer reuso!
        assert_eq!(post_exchange_status(srv.local_addr(), &bootstrap), 403);

        let mut ctx2 = sample_ctx();
        ctx2.data_revision = 3;
        ctx2.record_count = 45;
        srv.update_context(ctx2);
        thread::sleep(Duration::from_millis(150));

        let _ = child.kill();
        let _ = child.wait();

        let close_deadline = Instant::now() + Duration::from_secs(5);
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
        assert!(closed, "Servidor não encerrou após fechamento do Firefox");
        let _ = std::fs::remove_dir_all(&profile);
        println!(
            "OK: Firefox real conectou, consumiu bootstrap único e encerrou servidor pela conexão."
        );
    }
}

#[test]
#[ignore = "requer Brave instalado com suporte a remote-debugging-port"]
fn e2e_real_brave_f5_reload_hash_strip_ping_and_tab_close() {
    let detected = detect_available_browsers();
    let brave_path = detected
        .iter()
        .find(|b| b.id == "brave")
        .map(|b| b.executable.clone())
        .expect("Brave deve estar detectado");

    let srv = DashboardServer::start(sample_ctx(), fast_e2e_config(), Arc::new(|| {})).unwrap();
    let url = srv.bootstrap_url().to_string();
    let profile = temp_profile("brave_cdp");

    // Reserva porta livre para CDP do Brave headless.
    let cdp_port = {
        let l = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        l.local_addr().unwrap().port()
    };

    let mut child = Command::new(&brave_path)
        .args([
            "--headless=new",
            &format!("--remote-debugging-port={cdp_port}"),
            &format!("--user-data-dir={}", profile.display()),
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-sync",
            "--disable-extensions",
            "--password-store=basic",
            &url,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("falha ao iniciar Brave com CDP");

    // 1. Aguarda conexão inicial da página no DashboardServer.
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut connected = false;
    while Instant::now() < deadline {
        if srv.drain_events().contains(&DashboardHostEvent::Connected) {
            connected = true;
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    assert!(connected, "Brave CDP não conectou inicialmente");

    // 2. Descobre WebSocket da aba aberta via CDP /json/list.
    let cdp_addr: SocketAddr = ([127, 0, 0, 1], cdp_port).into();
    let mut page_ws_url: Option<String> = None;
    let mut target_id: Option<String> = None;
    for _ in 0..40 {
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
                                    target_id =
                                        item.get("id").and_then(|v| v.as_str()).map(str::to_string);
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
    let target_id = target_id.expect("CDP target id ausente");

    let (mut cdp_ws, _) = tungstenite::connect(&page_ws_url).expect("falha ao conectar WS CDP");
    let cdp_eval =
        |ws: &mut tungstenite::WebSocket<tungstenite::stream::MaybeTlsStream<TcpStream>>,
         id: u64,
         expr: &str|
         -> serde_json::Value {
            let cmd = serde_json::json!({
                "id": id,
                "method": "Runtime.evaluate",
                "params": { "expression": expr, "returnByValue": true }
            });
            ws.send(tungstenite::Message::Text(cmd.to_string().into()))
                .unwrap();
            loop {
                let msg = ws.read().unwrap().into_text().unwrap();
                let v: serde_json::Value = serde_json::from_str(&msg).unwrap();
                if v.get("id").and_then(|x| x.as_u64()) == Some(id) {
                    return v;
                }
            }
        };

    // Verifica que `#bootstrap=...` já foi removido da URL e o token está em sessionStorage.
    let check_state = cdp_eval(
        &mut cdp_ws,
        1,
        "JSON.stringify({ hash: location.hash, hasTok: Boolean(sessionStorage.getItem('nestor_dash_session_token')), badge: document.getElementById('conn-status').textContent })",
    );
    let state_str = check_state["result"]["result"]["value"].as_str().unwrap();
    println!("Estado inicial Brave DOM: {state_str}");
    assert!(state_str.contains("\"hash\":\"\""));
    assert!(state_str.contains("\"hasTok\":true"));
    assert!(state_str.contains("Conectado ao Nestor"));

    // 3. Simula F5 real (`Page.reload`) e verifica reconexão sem reutilizar bootstrap!
    cdp_ws
        .send(tungstenite::Message::Text(
            serde_json::json!({ "id": 2, "method": "Page.reload", "params": {} })
                .to_string()
                .into(),
        ))
        .unwrap();

    let reload_deadline = Instant::now() + Duration::from_secs(5);
    let mut reconnected = false;
    while Instant::now() < reload_deadline {
        if srv.drain_events().contains(&DashboardHostEvent::Connected) {
            reconnected = true;
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    assert!(reconnected, "Brave não reconectou após F5 (Page.reload)");
    assert!(!srv.is_stopped());

    // 4. Clica no botão real `#btn-ping-host` e verifica chegada do `ClientPing` no Nestor!
    let _ = cdp_eval(
        &mut cdp_ws,
        3,
        "document.getElementById('btn-ping-host').click(); 'clicked'",
    );
    let ping_deadline = Instant::now() + Duration::from_secs(3);
    let mut saw_ping = false;
    while Instant::now() < ping_deadline {
        for ev in srv.drain_events() {
            if matches!(ev, DashboardHostEvent::ClientPing { ref message } if message == "teste-1")
            {
                saw_ping = true;
            }
        }
        if saw_ping {
            break;
        }
        thread::sleep(Duration::from_millis(40));
    }
    assert!(
        saw_ping,
        "Clique no botão do Brave não chegou ao DashboardServer"
    );

    // 5. Fecha APENAS a aba via CDP (`/json/close/<id>`) mantendo o processo Brave VIVO!
    drop(cdp_ws);
    if let Ok(mut s) = TcpStream::connect(cdp_addr) {
        let req = format!(
            "GET /json/close/{target_id} HTTP/1.1\r\nHost: 127.0.0.1:{cdp_port}\r\nConnection: close\r\n\r\n"
        );
        let _ = s.write_all(req.as_bytes());
    }

    let close_deadline = Instant::now() + Duration::from_secs(5);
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
        "Servidor deve encerrar ao fechar apenas a aba mesmo com processo do navegador vivo"
    );

    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&profile);
    println!("OK: Brave CDP validou remoção de #bootstrap, F5 reload, ping bidirecional e fechamento de aba com processo vivo.");
}

#[test]
#[ignore = "requer Brave e Firefox instalados no ambiente Linux"]
fn e2e_exported_html_file_url_offline_brave_and_firefox() {
    use nestor_core::synthetic::build_demo_document;
    use nestor_core::{
        CellAddress, DashboardAggKind, DashboardDef, DashboardWidget, DataOp, Decimal, FieldDef,
        GridRect, NaiveDate, Operation, ScalarKind, SchemaOp, UndoHistory, Value, WidgetId,
    };
    use nestor_dashboard::{
        encode_snapshot_gzip, export_standalone_html_atomic, project_dashboard_data,
        DashboardProjectionOptions, HtmlExportOptions,
    };
    use nestor_format::NumberLocale;
    use nestor_i18n::Locale;

    let detected = detect_available_browsers();
    let brave_path = detected
        .iter()
        .find(|b| b.id == "brave")
        .map(|b| b.executable.clone())
        .expect("Brave deve estar detectado");
    let firefox_path = detected
        .iter()
        .find(|b| b.id == "firefox")
        .map(|b| b.executable.clone())
        .expect("Firefox deve estar detectado");

    // 1. Constrói documento com os 4 componentes + coluna sensível não escolhida.
    let (mut doc, ids) = build_demo_document();
    let mut hist = UndoHistory::new();
    let secret_field = FieldDef::scalar("SEGREDO_OFFLINE_COL", ScalarKind::Text);
    let secret_id = secret_field.id;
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
            field: secret_field,
            index: 1,
        }),
        "secret",
    )
    .unwrap();
    for (idx, f) in [f_start, f_end, f_prog].into_iter().enumerate() {
        hist.apply(
            &mut doc,
            Operation::Schema(SchemaOp::AddField {
                type_id: ids.item_type,
                field: f,
                index: 3 + idx,
            }),
            "gantt col",
        )
        .unwrap();
    }
    for (i, &rid) in doc.root_records.clone().iter().enumerate() {
        hist.apply(
            &mut doc,
            Operation::Data(DataOp::SetCellValue {
                address: CellAddress::new(rid, secret_id),
                value: Value::Text(format!("SEGREDO_OFFLINE_999_{i}")),
            }),
            "secret val",
        )
        .unwrap();
        let items = doc.record(rid).unwrap().children(ids.ped_itens).to_vec();
        for (j, iid) in items.into_iter().enumerate() {
            let d0 = NaiveDate::from_ymd(2026, 3, (1 + ((i * 3 + j) % 15)) as u8).unwrap();
            let d1 = NaiveDate::from_ymd(2026, 3, (10 + ((i * 3 + j) % 15)) as u8).unwrap();
            hist.apply(
                &mut doc,
                Operation::Data(DataOp::SetCellValue {
                    address: CellAddress::new(iid, f_start_id),
                    value: Value::Date(d0),
                }),
                "start",
            )
            .unwrap();
            hist.apply(
                &mut doc,
                Operation::Data(DataOp::SetCellValue {
                    address: CellAddress::new(iid, f_end_id),
                    value: Value::Date(d1),
                }),
                "end",
            )
            .unwrap();
            hist.apply(
                &mut doc,
                Operation::Data(DataOp::SetCellValue {
                    address: CellAddress::new(iid, f_prog_id),
                    value: Value::Number(Decimal::from_i64(((j + 1) * 25).min(100) as i64)),
                }),
                "prog",
            )
            .unwrap();
        }
    }

    let dash = DashboardDef {
        title: Some("Offline Report".into()),
        widgets: vec![
            DashboardWidget::kpi(
                WidgetId::from_u128(1),
                Some("Items Qty".into()),
                GridRect::new(0, 0, 4, 2),
                ids.item_type,
                Some(ids.item_qtde),
                DashboardAggKind::Sum,
            ),
            DashboardWidget::bar_chart(
                WidgetId::from_u128(2),
                Some("Qty by Product".into()),
                GridRect::new(4, 0, 8, 4),
                ids.item_type,
                ids.item_prod,
                Some(ids.item_qtde),
                DashboardAggKind::Sum,
            ),
            DashboardWidget::nested_table(
                WidgetId::from_u128(3),
                Some("Orders & Items".into()),
                GridRect::new(0, 4, 12, 5),
                ids.root_type,
                vec![
                    (ids.root_type, vec![ids.ped_cliente], false),
                    (ids.item_type, vec![ids.item_prod, ids.item_qtde], false),
                ],
                true,
            ),
            DashboardWidget::gantt(
                WidgetId::from_u128(4),
                Some("Schedule".into()),
                GridRect::new(0, 9, 12, 5),
                ids.item_type,
                Some(ids.item_prod),
                f_start_id,
                f_end_id,
                Some(f_prog_id),
                true,
            ),
        ],
        ..DashboardDef::new_empty()
    };

    let opts = DashboardProjectionOptions {
        sheet_id: SheetId::new(),
        sheet_name: "Orders".into(),
        doc_title: "OfflineDoc".into(),
        data_revision: 1,
        locale: Locale::En,
        number_locale: NumberLocale::from_locale(Locale::En),
    };
    let snap = project_dashboard_data(&doc, &dash, None, &opts);
    let compressed = encode_snapshot_gzip(&snap, false).unwrap();

    let out_dir = temp_profile("offline_html");
    let html_path = out_dir.join("dashboard-offline-en.html");
    let written = export_standalone_html_atomic(
        &html_path,
        &dash,
        &snap,
        &compressed,
        &HtmlExportOptions::default(),
    )
    .unwrap();
    assert!(written > 2000);
    let file_url = format!("file://{}", html_path.display());

    // 2. Abre via `file://` no Brave real com rede bloqueada (`--host-resolver-rules` + CDP offline).
    let profile = temp_profile("brave_offline_file");
    let cdp_port = {
        let l = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        l.local_addr().unwrap().port()
    };
    let mut child = Command::new(&brave_path)
        .args([
            "--headless=new",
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
        .expect("falha ao iniciar Brave offline");

    let cdp_addr: SocketAddr = ([127, 0, 0, 1], cdp_port).into();
    let mut page_ws_url: Option<String> = None;
    for _ in 0..40 {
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
    let (mut cdp_ws, _) = tungstenite::connect(&page_ws_url).expect("falha ao conectar WS CDP");

    let mut external_requests: Vec<String> = Vec::new();
    let mut js_exceptions: Vec<String> = Vec::new();
    let mut cdp_call = |id: u64, method: &str, params: serde_json::Value| -> serde_json::Value {
        let cmd = serde_json::json!({ "id": id, "method": method, "params": params });
        cdp_ws
            .send(tungstenite::Message::Text(cmd.to_string().into()))
            .unwrap();
        loop {
            let msg = cdp_ws.read().unwrap().into_text().unwrap();
            let v: serde_json::Value = serde_json::from_str(&msg).unwrap();
            if let Some(ev_m) = v.get("method").and_then(|x| x.as_str()) {
                if ev_m == "Network.requestWillBeSent" {
                    if let Some(u) = v["params"]["request"]["url"].as_str() {
                        if u.starts_with("http://") || u.starts_with("https://") {
                            external_requests.push(u.to_string());
                        }
                    }
                } else if ev_m == "Runtime.exceptionThrown" {
                    js_exceptions.push(v["params"].to_string());
                }
            }
            if v.get("id").and_then(|x| x.as_u64()) == Some(id) {
                return v;
            }
        }
    };

    // Ativa monitoramento de rede/exceções e emula modo 100% offline antes de navegar para file://
    let _ = cdp_call(1, "Network.enable", serde_json::json!({}));
    let _ = cdp_call(2, "Runtime.enable", serde_json::json!({}));
    let _ = cdp_call(
        3,
        "Network.emulateNetworkConditions",
        serde_json::json!({
            "offline": true,
            "latency": 0,
            "downloadThroughput": 0,
            "uploadThroughput": 0
        }),
    );
    let _ = cdp_call(4, "Page.navigate", serde_json::json!({ "url": file_url }));

    // Aguarda DecompressionStream('gzip') + bootStandalone renderizar os 4 componentes
    let mut state_val = serde_json::Value::Null;
    for step in 0..40u64 {
        let resp = cdp_call(
            10 + step,
            "Runtime.evaluate",
            serde_json::json!({
                "expression": "JSON.stringify({ widgets: document.querySelectorAll('.ndv-widget').length, kpi: (document.querySelector('.ndv-kpi-value')||{}).textContent||'', bars: Number((document.querySelector('.ndv-echarts-host')||{}).dataset?.barCount || 0), echartsCanvas: document.querySelectorAll('.ndv-echarts-host canvas').length, echartsVersion: (window.nestorECharts && window.nestorECharts.version) || '', rows: document.querySelectorAll('.ndv-table-row').length, gantt: document.querySelectorAll('.ndv-gantt-bar').length, themeBtn: (document.querySelector('.ndv-theme-btn')||{}).textContent||'', crumb: (document.querySelector('.ndv-breadcrumb')||{}).textContent||'', accentVar: getComputedStyle(document.documentElement).getPropertyValue('--accent').trim(), hasSecret: document.body.innerText.includes('SEGREDO_OFFLINE') })",
                "returnByValue": true
            }),
        );
        if let Some(s) = resp["result"]["result"]["value"].as_str() {
            if let Ok(parsed) = serde_json::from_str::<serde_json::Value>(s) {
                if parsed["widgets"].as_u64() == Some(4)
                    && !parsed["kpi"].as_str().unwrap_or("").is_empty()
                {
                    state_val = parsed;
                    break;
                }
            }
        }
        thread::sleep(Duration::from_millis(100));
    }

    println!("Estado HTML offline via file:// no Brave: {state_val}");
    assert_eq!(state_val["widgets"].as_u64(), Some(4));
    assert!(state_val["bars"].as_u64().unwrap_or(0) >= 1);
    assert!(state_val["echartsCanvas"].as_u64().unwrap_or(0) >= 1);
    assert_eq!(state_val["echartsVersion"].as_str(), Some("6.1.0"));
    assert!(state_val["rows"].as_u64().unwrap_or(0) >= 2);
    assert!(state_val["gantt"].as_u64().unwrap_or(0) >= 1);
    assert_eq!(state_val["themeBtn"].as_str(), Some("Toggle theme"));
    assert!(!state_val["accentVar"].as_str().unwrap_or("").is_empty());
    assert!(state_val["crumb"]
        .as_str()
        .unwrap_or("")
        .contains("Hierarchy filter:"));
    assert_eq!(state_val["hasSecret"].as_bool(), Some(false));
    let kpi_before = state_val["kpi"].as_str().unwrap().to_string();
    let gantt_before = state_val["gantt"].as_u64().unwrap();
    let bars_before = state_val["bars"].as_u64().unwrap();

    // Testa clique REAL em uma coluna do gráfico de barras ECharts (propagação para KPI e Gantt do mesmo bloco + autoexclusão do gráfico emissor)
    let bar_pt_res = cdp_call(
        90,
        "Runtime.evaluate",
        serde_json::json!({
            "expression": "(function(){ const h = document.querySelector('.ndv-echarts-host'); const ch = window.nestorECharts.getInstanceByDom(h); const opt = ch.getOption(); const v = opt.series[0].data[0].value; const px = ch.convertToPixel({ seriesIndex: 0 }, [0, v * 0.5]); const r = h.getBoundingClientRect(); return JSON.stringify({ x: r.left + px[0], y: r.top + px[1] }); })()",
            "returnByValue": true
        }),
    );
    let bar_pt: serde_json::Value =
        serde_json::from_str(bar_pt_res["result"]["result"]["value"].as_str().unwrap()).unwrap();
    let bx = bar_pt["x"].as_f64().unwrap();
    let by = bar_pt["y"].as_f64().unwrap();
    let _ = cdp_call(
        91,
        "Input.dispatchMouseEvent",
        serde_json::json!({ "type": "mousePressed", "x": bx, "y": by, "button": "left", "clickCount": 1 }),
    );
    let _ = cdp_call(
        92,
        "Input.dispatchMouseEvent",
        serde_json::json!({ "type": "mouseReleased", "x": bx, "y": by, "button": "left", "clickCount": 1 }),
    );
    thread::sleep(Duration::from_millis(120));
    let bar_after_res = cdp_call(
        93,
        "Runtime.evaluate",
        serde_json::json!({
            "expression": "JSON.stringify({ kpiAfterBar: (document.querySelector('.ndv-kpi-value')||{}).textContent||'', ganttAfterBar: document.querySelectorAll('.ndv-gantt-bar').length, barsAfterBar: Number((document.querySelector('.ndv-echarts-host')||{}).dataset?.barCount || 0), crumbs: document.querySelectorAll('.ndv-crumb-chip').length })",
            "returnByValue": true
        }),
    );
    let bar_after: serde_json::Value =
        serde_json::from_str(bar_after_res["result"]["result"]["value"].as_str().unwrap()).unwrap();
    println!("Após clique real na coluna do gráfico de barras ECharts: {bar_after}");
    assert_eq!(bar_after["crumbs"].as_u64(), Some(1));
    assert_ne!(
        bar_after["kpiAfterBar"].as_str().unwrap(),
        kpi_before,
        "clicar em uma coluna do gráfico de barras deve filtrar o KPI do mesmo bloco"
    );
    assert!(
        bar_after["ganttAfterBar"].as_u64().unwrap() < gantt_before,
        "clicar em uma coluna do gráfico de barras deve filtrar o Gantt do mesmo bloco"
    );
    assert_eq!(
        bar_after["barsAfterBar"].as_u64(),
        Some(bars_before),
        "o gráfico de barras emissor não deve ocultar as demais colunas ao filtrar"
    );
    // Limpa filtro para testar o clique hierárquico na tabela
    let _ = cdp_call(
        94,
        "Runtime.evaluate",
        serde_json::json!({ "expression": "document.querySelector('.ndv-crumb-clear').click(); 'ok'", "returnByValue": true }),
    );

    // Testa clique hierárquico na 1ª linha da tabela + alternância de tema
    let click_res = cdp_call(
        100,
        "Runtime.evaluate",
        serde_json::json!({
            "expression": "document.querySelector('.ndv-table-row').click(); document.querySelector('.ndv-theme-btn').click(); JSON.stringify({ kpiAfter: (document.querySelector('.ndv-kpi-value')||{}).textContent||'', crumbs: document.querySelectorAll('.ndv-crumb-chip').length, clearText: (document.querySelector('.ndv-crumb-clear')||{}).textContent||'', theme: document.documentElement.getAttribute('data-theme') })",
            "returnByValue": true
        }),
    );
    let after_str = click_res["result"]["result"]["value"].as_str().unwrap();
    let after: serde_json::Value = serde_json::from_str(after_str).unwrap();
    println!("Após clique hierárquico e troca de tema offline: {after}");
    assert_eq!(after["crumbs"].as_u64(), Some(1));
    assert_eq!(after["clearText"].as_str(), Some("Clear filters"));
    assert_eq!(after["theme"].as_str(), Some("dark"));
    assert_ne!(
        after["kpiAfter"].as_str().unwrap(),
        kpi_before,
        "clicar em um Pedido deve recalcular o KPI dos Itens filhos"
    );
    assert!(
        external_requests.is_empty(),
        "HTML exportado não pode fazer requisições externas: {external_requests:?}"
    );
    assert!(
        js_exceptions.is_empty(),
        "HTML exportado não pode lançar exceções JS: {js_exceptions:?}"
    );

    drop(cdp_ws);
    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&profile);

    // 3. Verifica abertura e renderização offline via `file://` também no Firefox real (`--headless --screenshot`).
    let ff_profile = temp_profile("firefox_offline_file");
    let ff_png = out_dir.join("firefox-offline.png");
    std::fs::write(
        ff_profile.join("user.js"),
        "user_pref(\"network.proxy.type\", 1);\n\
         user_pref(\"network.proxy.http\", \"127.0.0.1\");\n\
         user_pref(\"network.proxy.http_port\", 1);\n\
         user_pref(\"network.proxy.ssl\", \"127.0.0.1\");\n\
         user_pref(\"network.proxy.ssl_port\", 1);\n\
         user_pref(\"toolkit.telemetry.enabled\", false);\n",
    )
    .unwrap();
    let mut ff_child = Command::new(&firefox_path)
        .args([
            "--headless",
            "--no-remote",
            "--profile",
            &ff_profile.display().to_string(),
            "--window-size=1280,900",
            &format!("--screenshot={}", ff_png.display()),
            &file_url,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("falha ao executar Firefox headless");
    let ff_deadline = Instant::now() + Duration::from_secs(20);
    let mut ff_status = None;
    while Instant::now() < ff_deadline {
        if let Ok(Some(st)) = ff_child.try_wait() {
            ff_status = Some(st);
            break;
        }
        thread::sleep(Duration::from_millis(100));
    }
    let st = match ff_status {
        Some(s) => s,
        None => {
            let _ = ff_child.kill();
            let _ = ff_child.wait();
            panic!("timeout aguardando Firefox headless renderizar file:// offline");
        }
    };
    assert!(st.success(), "Firefox headless retornou erro: {st}");
    let png_bytes =
        std::fs::read(&ff_png).expect("Firefox deve gerar screenshot da página file://");
    assert!(
        png_bytes.len() > 8_000 && png_bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
        "Firefox deve renderizar PNG válido do dashboard offline via file:// (len={})",
        png_bytes.len()
    );
    let _ = std::fs::remove_dir_all(&ff_profile);
    let _ = std::fs::remove_dir_all(&out_dir);
    println!(
        "OK: HTML exportado validado via file:// 100% offline no Brave (CDP: 4 componentes, drill-down, tema, 0 reqs externas) e no Firefox (screenshot={} bytes).",
        png_bytes.len()
    );
}
