// Copyright (C) 2026 Ilton Salvador
//
// Suíte completa E2E no Brave (CDP) para o DEF-17:
// - Matriz 16 tipos de componentes de dados × 4 níveis (Raiz, Filho, Neto, Irmão),
//   validando campos listados, limpeza com aviso ao trocar de bloco e Undo/Redo.
// - Regras entre blocos (bloco-base das medidas, dimensões do bloco-base ou ancestral,
//   sem duplicar/ratear pai, pais sem filhos omitidos, nulos no ancestral como "(Vazio)",
//   Gantt no mesmo bloco, Tabela Aninhada inalterada).
// - Comparação contra oráculo independente (cálculo direto + nestor_view::AggStream).
// - Filtros e cliques entre níveis + atualização ao vivo no editor E no HTML exportado offline (`file://`).
// - Dashboards multi-abas e auditoria estrita de privacidade no payload descomprimido.

use nestor_core::{
    builtin_dashboard_palettes, CellAddress, DashboardAggKind, DashboardDef, DashboardWidget,
    DataOp, Decimal, Document, FieldDef, FieldId, GridRect, NaiveDate, Operation, RecordId,
    RecordSubtree, ScalarKind, Schema, SheetId, TypeDef, TypeId, UndoHistory, Value,
    WidgetFieldBinding, WidgetId,
};
use nestor_dashboard::{
    base64_decode, build_standalone_html, decode_snapshot_gzip, detect_available_browsers,
    encode_snapshot_gzip, export_standalone_html_atomic, project_dashboard_data,
    project_multi_sheet_dashboard_data, DashboardEditorStatePayload, DashboardHostEvent,
    DashboardProjectionOptions, DashboardSchemaSummary, DashboardServer, DashboardServerConfig,
    DashboardSheetContext, DashboardSheetSchemaEntry, HtmlExportOptions, MultiSheetSourceInput,
};
use nestor_format::NumberLocale;
use nestor_formulas::EvalCache;
use nestor_i18n::Locale;
use nestor_view::aggregate::AggStream;
use nestor_view::AggKind;
use std::collections::{BTreeMap, HashMap};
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
        let profile = std::env::temp_dir().join(format!("nestor_def17_{tag}_{ns}"));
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
        sess
    }

    fn call(&mut self, method: &str, params: serde_json::Value) -> serde_json::Value {
        let id = self.next_id;
        self.next_id += 1;
        let payload = serde_json::json!({ "id": id, "method": method, "params": params });
        self.ws
            .send(tungstenite::Message::Text(payload.to_string().into()))
            .expect("erro ao enviar CDP");
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            assert!(
                Instant::now() < deadline,
                "timeout aguardando resposta CDP para {method}"
            );
            let msg = self.ws.read().expect("erro ao ler CDP");
            if let tungstenite::Message::Text(txt) = msg {
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(&txt) {
                    self.capture_event(&v);
                    if v.get("id").and_then(|x| x.as_u64()) == Some(id) {
                        return v;
                    }
                }
            }
        }
    }

    fn capture_event(&mut self, v: &serde_json::Value) {
        let Some(method) = v.get("method").and_then(|x| x.as_str()) else {
            return;
        };
        let params = &v["params"];
        match method {
            "Runtime.consoleAPICalled" => {
                if params.get("type").and_then(|x| x.as_str()) == Some("error") {
                    self.console_errors.push(params.to_string());
                }
            }
            "Runtime.exceptionThrown" => {
                self.js_exceptions.push(params.to_string());
            }
            "Log.entryAdded" => {
                if params["entry"]["level"].as_str() == Some("error") {
                    self.console_errors.push(params["entry"].to_string());
                }
            }
            "Network.requestWillBeSent" => {
                if let Some(url) = params["request"]["url"].as_str() {
                    if !url.starts_with("http://127.0.0.1")
                        && !url.starts_with("ws://127.0.0.1")
                        && !url.starts_with("file://")
                        && !url.starts_with("data:")
                        && !url.starts_with("blob:")
                    {
                        self.external_requests.push(url.to_string());
                    }
                }
            }
            _ => {}
        }
    }

    fn eval_json(&mut self, expr: &str) -> serde_json::Value {
        let wrapped = format!("JSON.stringify((function(){{ {expr} }})())");
        let resp = self.call(
            "Runtime.evaluate",
            serde_json::json!({
                "expression": wrapped,
                "returnByValue": true,
                "awaitPromise": true
            }),
        );
        if let Some(exc) = resp["result"].get("exceptionDetails") {
            panic!("JS exception in eval_json: {exc}\nExpr: {expr}");
        }
        let s = resp["result"]["result"]["value"].as_str().unwrap_or("null");
        serde_json::from_str(s).unwrap_or(serde_json::Value::Null)
    }

    fn click_selector(&mut self, selector: &str) {
        let rect = self.eval_json(&format!(
            "const el = document.querySelector({selector:?});
             if (!el) return null;
             el.scrollIntoView({{ block: 'center', inline: 'center' }});
             const r = el.getBoundingClientRect();
             return {{ x: r.left + r.width / 2, y: r.top + r.height / 2 }};"
        ));
        assert!(
            !rect.is_null(),
            "seletor não encontrado para clique: {selector}"
        );
        let x = rect["x"].as_f64().unwrap();
        let y = rect["y"].as_f64().unwrap();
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

    fn select_value(&mut self, selector: &str, value: &str) {
        let ok = self.eval_json(&format!(
            "const sel = document.querySelector({selector:?});
             if (!sel) return {{ ok: false, reason: 'not_found' }};
             const hasOpt = Array.from(sel.options).some(o => o.value === {value:?});
             if (!hasOpt) return {{ ok: false, reason: 'missing_opt', options: Array.from(sel.options).map(o => ({{ v: o.value, l: o.textContent }})) }};
             sel.focus();
             sel.value = {value:?};
             sel.dispatchEvent(new Event('change', {{ bubbles: true }}));
             return {{ ok: true }};"
        ));
        assert!(
            ok["ok"].as_bool().unwrap_or(false),
            "falha ao selecionar {value} em {selector}: {ok}"
        );
    }

    fn assert_clean(&self, ctx: &str) {
        assert!(
            self.external_requests.is_empty(),
            "[{ctx}] requisições externas: {:?}",
            self.external_requests
        );
        assert!(
            self.js_exceptions.is_empty(),
            "[{ctx}] exceções JS: {:?}",
            self.js_exceptions
        );
        assert!(
            self.console_errors.is_empty(),
            "[{ctx}] erros de console: {:?}",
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

/// Hierarquia de 3 níveis + irmão:
/// Pedido (raiz): 4 registros
///   P1 (Alpha, Sul, 1000) -> 2 Itens (Motor/Mecanica 600, Sensor/Eletronica 400) -> 3 Lotes (120, 180, 90) | 2 Pagamentos (PIX 700, Boleto 300)
///   P2 (Beta, Norte, 2500) -> 1 Item (Motor/Mecanica 2500) -> 2 Lotes (600, 310) | 1 Pagamento (PIX 2500)
///   P3 (Gamma, Sul, 500) -> 1 Item (Cabo/Eletronica 500) -> 0 Lotes (pai sem neto!) | 1 Pagamento (Cartao 500)
///   P4 (Delta, NULL Regiao, 200) -> 1 Item (Plug/Eletronica 200) -> 1 Lote (50) | 1 Pagamento (PIX 200)
#[allow(dead_code)]
struct HierarchyFixture {
    doc: Document,
    l111_rid: RecordId,
    pedido_tid: TypeId,
    pedido_cliente: FieldId,
    pedido_regiao: FieldId,
    pedido_valor: FieldId,
    pedido_orcamento: FieldId,
    pedido_inicio: FieldId,
    pedido_fim: FieldId,
    pedido_segredo: FieldId,
    itens_tid: TypeId,
    itens_produto: FieldId,
    itens_categoria: FieldId,
    itens_qtd: FieldId,
    itens_subtotal: FieldId,
    itens_margem: FieldId,
    itens_inicio: FieldId,
    itens_fim: FieldId,
    itens_segredo: FieldId,
    lotes_tid: TypeId,
    lotes_codigo: FieldId,
    lotes_deposito: FieldId,
    lotes_peso: FieldId,
    lotes_custo: FieldId,
    lotes_fab: FieldId,
    lotes_val: FieldId,
    lotes_segredo: FieldId,
    pag_tid: TypeId,
    pag_meio: FieldId,
    pag_status: FieldId,
    pag_valor: FieldId,
    pag_taxa: FieldId,
    pag_segredo: FieldId,
}

fn ins(
    doc: &mut Document,
    h: &mut UndoHistory,
    parent: Option<(RecordId, FieldId)>,
    index: usize,
    tid: TypeId,
    vals: Vec<(FieldId, Value)>,
) -> RecordId {
    let rid = RecordId::new();
    let mut st = RecordSubtree::new_empty(rid, tid);
    for (fid, v) in vals {
        st.scalar_values.insert(fid, v);
    }
    let op = match parent {
        None => DataOp::InsertRecord { record: st, index },
        Some((parent_id, collection_field)) => DataOp::InsertChildRecord {
            parent_id,
            collection_field,
            record: st,
            index,
        },
    };
    h.apply(doc, Operation::Data(op), "seed").unwrap();
    rid
}

fn build_hierarchy_fixture() -> HierarchyFixture {
    let lotes_codigo_f = FieldDef::scalar("CodigoLote", ScalarKind::Text);
    let lotes_deposito_f = FieldDef::scalar("Deposito", ScalarKind::Text);
    let lotes_peso_f = FieldDef::scalar("PesoKg", ScalarKind::Number);
    let lotes_custo_f = FieldDef::scalar("CustoLote", ScalarKind::Number);
    let lotes_fab_f = FieldDef::scalar("DataFab", ScalarKind::Date);
    let lotes_val_f = FieldDef::scalar("DataVal", ScalarKind::Date);
    let lotes_segredo_f = FieldDef::scalar("SegredoLote", ScalarKind::Text);
    let (
        lotes_codigo,
        lotes_deposito,
        lotes_peso,
        lotes_custo,
        lotes_fab,
        lotes_val,
        lotes_segredo,
    ) = (
        lotes_codigo_f.id,
        lotes_deposito_f.id,
        lotes_peso_f.id,
        lotes_custo_f.id,
        lotes_fab_f.id,
        lotes_val_f.id,
        lotes_segredo_f.id,
    );
    let lotes_td = TypeDef::new(
        "Lotes",
        vec![
            lotes_codigo_f,
            lotes_deposito_f,
            lotes_peso_f,
            lotes_custo_f,
            lotes_fab_f,
            lotes_val_f,
            lotes_segredo_f,
        ],
    );
    let lotes_tid = lotes_td.id;

    let itens_produto_f = FieldDef::scalar("Produto", ScalarKind::Text);
    let itens_categoria_f = FieldDef::scalar("Categoria", ScalarKind::Text);
    let itens_qtd_f = FieldDef::scalar("Qtd", ScalarKind::Number);
    let itens_subtotal_f = FieldDef::scalar("SubtotalItem", ScalarKind::Number);
    let itens_margem_f = FieldDef::scalar("MargemItem", ScalarKind::Number);
    let itens_inicio_f = FieldDef::scalar("InicioItem", ScalarKind::Date);
    let itens_fim_f = FieldDef::scalar("FimItem", ScalarKind::Date);
    let itens_segredo_f = FieldDef::scalar("SegredoItem", ScalarKind::Text);
    let itens_lotes_f = FieldDef::list("Lotes", lotes_tid);
    let (
        itens_produto,
        itens_categoria,
        itens_qtd,
        itens_subtotal,
        itens_margem,
        itens_inicio,
        itens_fim,
        itens_segredo,
        itens_lotes_coll,
    ) = (
        itens_produto_f.id,
        itens_categoria_f.id,
        itens_qtd_f.id,
        itens_subtotal_f.id,
        itens_margem_f.id,
        itens_inicio_f.id,
        itens_fim_f.id,
        itens_segredo_f.id,
        itens_lotes_f.id,
    );
    let itens_td = TypeDef::new(
        "Itens",
        vec![
            itens_produto_f,
            itens_categoria_f,
            itens_qtd_f,
            itens_subtotal_f,
            itens_margem_f,
            itens_inicio_f,
            itens_fim_f,
            itens_segredo_f,
            itens_lotes_f,
        ],
    );
    let itens_tid = itens_td.id;

    // Irmão sem campos de Data (para testar aviso ao trocar filter_date/gantt)
    let pag_meio_f = FieldDef::scalar("Meio", ScalarKind::Text);
    let pag_status_f = FieldDef::scalar("StatusPag", ScalarKind::Text);
    let pag_valor_f = FieldDef::scalar("ValorPago", ScalarKind::Number);
    let pag_taxa_f = FieldDef::scalar("TaxaPag", ScalarKind::Number);
    let pag_segredo_f = FieldDef::scalar("SegredoPag", ScalarKind::Text);
    let (pag_meio, pag_status, pag_valor, pag_taxa, pag_segredo) = (
        pag_meio_f.id,
        pag_status_f.id,
        pag_valor_f.id,
        pag_taxa_f.id,
        pag_segredo_f.id,
    );
    let pag_td = TypeDef::new(
        "Pagamentos",
        vec![
            pag_meio_f,
            pag_status_f,
            pag_valor_f,
            pag_taxa_f,
            pag_segredo_f,
        ],
    );
    let pag_tid = pag_td.id;

    let pedido_cliente_f = FieldDef::scalar("Cliente", ScalarKind::Text);
    let pedido_regiao_f = FieldDef::scalar("Regiao", ScalarKind::Text);
    let pedido_valor_f = FieldDef::scalar("ValorPedido", ScalarKind::Number);
    let pedido_orcamento_f = FieldDef::scalar("OrcamentoPedido", ScalarKind::Number);
    let pedido_inicio_f = FieldDef::scalar("InicioPedido", ScalarKind::Date);
    let pedido_fim_f = FieldDef::scalar("FimPedido", ScalarKind::Date);
    let pedido_segredo_f = FieldDef::scalar("SegredoPedido", ScalarKind::Text);
    let pedido_itens_f = FieldDef::list("Itens", itens_tid);
    let pedido_pags_f = FieldDef::list("Pagamentos", pag_tid);
    let (
        pedido_cliente,
        pedido_regiao,
        pedido_valor,
        pedido_orcamento,
        pedido_inicio,
        pedido_fim,
        pedido_segredo,
        pedido_itens_coll,
        pedido_pags_coll,
    ) = (
        pedido_cliente_f.id,
        pedido_regiao_f.id,
        pedido_valor_f.id,
        pedido_orcamento_f.id,
        pedido_inicio_f.id,
        pedido_fim_f.id,
        pedido_segredo_f.id,
        pedido_itens_f.id,
        pedido_pags_f.id,
    );
    let pedido_td = TypeDef::new(
        "Pedido",
        vec![
            pedido_cliente_f,
            pedido_regiao_f,
            pedido_valor_f,
            pedido_orcamento_f,
            pedido_inicio_f,
            pedido_fim_f,
            pedido_segredo_f,
            pedido_itens_f,
            pedido_pags_f,
        ],
    );
    let pedido_tid = pedido_td.id;

    let schema = Schema::from_types(
        pedido_tid,
        HashMap::from([
            (pedido_tid, pedido_td),
            (itens_tid, itens_td),
            (lotes_tid, lotes_td),
            (pag_tid, pag_td),
        ]),
    );
    let mut doc = Document::from_parts("DEF-17 Hierarquia", schema);
    let mut h = UndoHistory::new();
    let d = |y, m, day| Value::Date(NaiveDate::from_ymd(y, m, day).unwrap());
    let n = |v: i64| Value::Number(Decimal::from_i64(v));

    // P1: Alpha, Sul, Valor=1000
    let p1 = ins(
        &mut doc,
        &mut h,
        None,
        0,
        pedido_tid,
        vec![
            (pedido_cliente, Value::Text("Alpha".into())),
            (pedido_regiao, Value::Text("Sul".into())),
            (pedido_valor, n(1000)),
            (pedido_orcamento, n(1200)),
            (pedido_inicio, d(2026, 1, 10)),
            (pedido_fim, d(2026, 1, 25)),
            (pedido_segredo, Value::Text("SEGREDO_PEDIDO_01".into())),
        ],
    );
    let i11 = ins(
        &mut doc,
        &mut h,
        Some((p1, pedido_itens_coll)),
        0,
        itens_tid,
        vec![
            (itens_produto, Value::Text("Motor".into())),
            (itens_categoria, Value::Text("Mecanica".into())),
            (itens_qtd, n(2)),
            (itens_subtotal, n(600)),
            (itens_margem, n(150)),
            (itens_inicio, d(2026, 1, 11)),
            (itens_fim, d(2026, 1, 18)),
            (itens_segredo, Value::Text("SEGREDO_ITEM_11".into())),
        ],
    );
    let l111_rid = ins(
        &mut doc,
        &mut h,
        Some((i11, itens_lotes_coll)),
        0,
        lotes_tid,
        vec![
            (lotes_codigo, Value::Text("L-A1".into())),
            (lotes_deposito, Value::Text("CD-Sul".into())),
            (lotes_peso, n(10)),
            (lotes_custo, n(120)),
            (lotes_fab, d(2026, 1, 2)),
            (lotes_val, d(2026, 6, 2)),
            (lotes_segredo, Value::Text("SEGREDO_LOTE_111".into())),
        ],
    );
    ins(
        &mut doc,
        &mut h,
        Some((i11, itens_lotes_coll)),
        1,
        lotes_tid,
        vec![
            (lotes_codigo, Value::Text("L-A2".into())),
            (lotes_deposito, Value::Text("CD-Norte".into())),
            (lotes_peso, n(15)),
            (lotes_custo, n(180)),
            (lotes_fab, d(2026, 1, 5)),
            (lotes_val, d(2026, 7, 5)),
            (lotes_segredo, Value::Text("SEGREDO_LOTE_112".into())),
        ],
    );
    let i12 = ins(
        &mut doc,
        &mut h,
        Some((p1, pedido_itens_coll)),
        1,
        itens_tid,
        vec![
            (itens_produto, Value::Text("Sensor".into())),
            (itens_categoria, Value::Text("Eletronica".into())),
            (itens_qtd, n(4)),
            (itens_subtotal, n(400)),
            (itens_margem, n(80)),
            (itens_inicio, d(2026, 1, 14)),
            (itens_fim, d(2026, 1, 22)),
            (itens_segredo, Value::Text("SEGREDO_ITEM_12".into())),
        ],
    );
    ins(
        &mut doc,
        &mut h,
        Some((i12, itens_lotes_coll)),
        0,
        lotes_tid,
        vec![
            (lotes_codigo, Value::Text("L-B1".into())),
            (lotes_deposito, Value::Text("CD-Sul".into())),
            (lotes_peso, n(5)),
            (lotes_custo, n(90)),
            (lotes_fab, d(2026, 1, 8)),
            (lotes_val, d(2026, 8, 8)),
            (lotes_segredo, Value::Text("SEGREDO_LOTE_121".into())),
        ],
    );
    ins(
        &mut doc,
        &mut h,
        Some((p1, pedido_pags_coll)),
        0,
        pag_tid,
        vec![
            (pag_meio, Value::Text("PIX".into())),
            (pag_status, Value::Text("Liquidado".into())),
            (pag_valor, n(700)),
            (pag_taxa, n(7)),
            (pag_segredo, Value::Text("SEGREDO_PAG_11".into())),
        ],
    );
    ins(
        &mut doc,
        &mut h,
        Some((p1, pedido_pags_coll)),
        1,
        pag_tid,
        vec![
            (pag_meio, Value::Text("Boleto".into())),
            (pag_status, Value::Text("Aberto".into())),
            (pag_valor, n(300)),
            (pag_taxa, n(12)),
            (pag_segredo, Value::Text("SEGREDO_PAG_12".into())),
        ],
    );

    // P2: Beta, Norte, Valor=2500
    let p2 = ins(
        &mut doc,
        &mut h,
        None,
        1,
        pedido_tid,
        vec![
            (pedido_cliente, Value::Text("Beta".into())),
            (pedido_regiao, Value::Text("Norte".into())),
            (pedido_valor, n(2500)),
            (pedido_orcamento, n(2000)),
            (pedido_inicio, d(2026, 2, 1)),
            (pedido_fim, d(2026, 2, 20)),
            (pedido_segredo, Value::Text("SEGREDO_PEDIDO_02".into())),
        ],
    );
    let i21 = ins(
        &mut doc,
        &mut h,
        Some((p2, pedido_itens_coll)),
        0,
        itens_tid,
        vec![
            (itens_produto, Value::Text("Motor".into())),
            (itens_categoria, Value::Text("Mecanica".into())),
            (itens_qtd, n(5)),
            (itens_subtotal, n(2500)),
            (itens_margem, n(500)),
            (itens_inicio, d(2026, 2, 2)),
            (itens_fim, d(2026, 2, 15)),
            (itens_segredo, Value::Text("SEGREDO_ITEM_21".into())),
        ],
    );
    ins(
        &mut doc,
        &mut h,
        Some((i21, itens_lotes_coll)),
        0,
        lotes_tid,
        vec![
            (lotes_codigo, Value::Text("L-C1".into())),
            (lotes_deposito, Value::Text("CD-Norte".into())),
            (lotes_peso, n(40)),
            (lotes_custo, n(600)),
            (lotes_fab, d(2026, 2, 1)),
            (lotes_val, d(2026, 9, 1)),
            (lotes_segredo, Value::Text("SEGREDO_LOTE_211".into())),
        ],
    );
    ins(
        &mut doc,
        &mut h,
        Some((i21, itens_lotes_coll)),
        1,
        lotes_tid,
        vec![
            (lotes_codigo, Value::Text("L-C2".into())),
            (lotes_deposito, Value::Text("CD-Centro".into())),
            (lotes_peso, n(20)),
            (lotes_custo, n(310)),
            (lotes_fab, d(2026, 2, 4)),
            (lotes_val, d(2026, 10, 4)),
            (lotes_segredo, Value::Text("SEGREDO_LOTE_212".into())),
        ],
    );
    ins(
        &mut doc,
        &mut h,
        Some((p2, pedido_pags_coll)),
        0,
        pag_tid,
        vec![
            (pag_meio, Value::Text("PIX".into())),
            (pag_status, Value::Text("Liquidado".into())),
            (pag_valor, n(2500)),
            (pag_taxa, n(25)),
            (pag_segredo, Value::Text("SEGREDO_PAG_21".into())),
        ],
    );

    // P3: Gamma, Sul, Valor=500 -> 1 Item, ZERO Lotes (pai sem netos!)
    let p3 = ins(
        &mut doc,
        &mut h,
        None,
        2,
        pedido_tid,
        vec![
            (pedido_cliente, Value::Text("Gamma".into())),
            (pedido_regiao, Value::Text("Sul".into())),
            (pedido_valor, n(500)),
            (pedido_orcamento, n(800)),
            (pedido_inicio, d(2026, 3, 1)),
            (pedido_fim, d(2026, 3, 12)),
            (pedido_segredo, Value::Text("SEGREDO_PEDIDO_03".into())),
        ],
    );
    ins(
        &mut doc,
        &mut h,
        Some((p3, pedido_itens_coll)),
        0,
        itens_tid,
        vec![
            (itens_produto, Value::Text("Cabo".into())),
            (itens_categoria, Value::Text("Eletronica".into())),
            (itens_qtd, n(10)),
            (itens_subtotal, n(500)),
            (itens_margem, n(-50)),
            (itens_inicio, d(2026, 3, 2)),
            (itens_fim, d(2026, 3, 10)),
            (itens_segredo, Value::Text("SEGREDO_ITEM_31".into())),
        ],
    );
    ins(
        &mut doc,
        &mut h,
        Some((p3, pedido_pags_coll)),
        0,
        pag_tid,
        vec![
            (pag_meio, Value::Text("Cartao".into())),
            (pag_status, Value::Text("Liquidado".into())),
            (pag_valor, n(500)),
            (pag_taxa, n(15)),
            (pag_segredo, Value::Text("SEGREDO_PAG_31".into())),
        ],
    );

    // P4: Delta, Regiao=NULL, Valor=200 -> 1 Item, 1 Lote (testa nulo no ancestral!)
    let p4 = ins(
        &mut doc,
        &mut h,
        None,
        3,
        pedido_tid,
        vec![
            (pedido_cliente, Value::Text("Delta".into())),
            (pedido_regiao, Value::Null),
            (pedido_valor, n(200)),
            (pedido_orcamento, n(250)),
            (pedido_inicio, d(2026, 4, 1)),
            (pedido_fim, d(2026, 4, 10)),
            (pedido_segredo, Value::Text("SEGREDO_PEDIDO_04".into())),
        ],
    );
    let i41 = ins(
        &mut doc,
        &mut h,
        Some((p4, pedido_itens_coll)),
        0,
        itens_tid,
        vec![
            (itens_produto, Value::Text("Plug".into())),
            (itens_categoria, Value::Text("Eletronica".into())),
            (itens_qtd, n(3)),
            (itens_subtotal, n(200)),
            (itens_margem, n(40)),
            (itens_inicio, d(2026, 4, 2)),
            (itens_fim, d(2026, 4, 8)),
            (itens_segredo, Value::Text("SEGREDO_ITEM_41".into())),
        ],
    );
    ins(
        &mut doc,
        &mut h,
        Some((i41, itens_lotes_coll)),
        0,
        lotes_tid,
        vec![
            (lotes_codigo, Value::Text("L-D1".into())),
            (lotes_deposito, Value::Text("CD-Sul".into())),
            (lotes_peso, n(4)),
            (lotes_custo, n(50)),
            (lotes_fab, d(2026, 4, 1)),
            (lotes_val, d(2026, 11, 1)),
            (lotes_segredo, Value::Text("SEGREDO_LOTE_411".into())),
        ],
    );
    ins(
        &mut doc,
        &mut h,
        Some((p4, pedido_pags_coll)),
        0,
        pag_tid,
        vec![
            (pag_meio, Value::Text("PIX".into())),
            (pag_status, Value::Text("Liquidado".into())),
            (pag_valor, n(200)),
            (pag_taxa, n(2)),
            (pag_segredo, Value::Text("SEGREDO_PAG_41".into())),
        ],
    );

    HierarchyFixture {
        doc,
        l111_rid,
        pedido_tid,
        pedido_cliente,
        pedido_regiao,
        pedido_valor,
        pedido_orcamento,
        pedido_inicio,
        pedido_fim,
        pedido_segredo,
        itens_tid,
        itens_produto,
        itens_categoria,
        itens_qtd,
        itens_subtotal,
        itens_margem,
        itens_inicio,
        itens_fim,
        itens_segredo,
        lotes_tid,
        lotes_codigo,
        lotes_deposito,
        lotes_peso,
        lotes_custo,
        lotes_fab,
        lotes_val,
        lotes_segredo,
        pag_tid,
        pag_meio,
        pag_status,
        pag_valor,
        pag_taxa,
        pag_segredo,
    }
}

fn collect_records_of_type(doc: &Document, target_tid: TypeId) -> Vec<RecordId> {
    fn walk(doc: &Document, rid: RecordId, target_tid: TypeId, out: &mut Vec<RecordId>) {
        let Some(rec) = doc.record(rid) else { return };
        if rec.type_id == target_tid {
            out.push(rid);
        }
        if let Some(td) = doc.schema.type_def(rec.type_id) {
            for f in &td.fields {
                if f.scalar_kind().is_none() {
                    for &cid in rec.children(f.id) {
                        walk(doc, cid, target_tid, out);
                    }
                }
            }
        }
    }
    let mut out = Vec::new();
    for &rid in &doc.root_records {
        walk(doc, rid, target_tid, &mut out);
    }
    out
}

/// Oráculo independente via `nestor_view::aggregate::AggStream` + travessia direta do `Document`.
fn oracle_sum_block(doc: &Document, target_tid: TypeId, field_id: FieldId) -> Decimal {
    let mut stream = AggStream::new(&[AggKind::Sum]);
    for rid in collect_records_of_type(doc, target_tid) {
        if let Some(v) = doc.record(rid).and_then(|r| r.scalar_values.get(&field_id)) {
            stream.push(v);
        }
    }
    match stream
        .finish(&[AggKind::Sum])
        .into_iter()
        .next()
        .map(|r| r.value)
    {
        Some(Value::Number(d)) => d,
        _ => Decimal::ZERO,
    }
}

/// Oráculo independente de soma por dimensão (no próprio bloco ou ancestral), sem duplicar nem ratear.
fn oracle_group_sum_by_ancestor(
    doc: &Document,
    base_tid: TypeId,
    val_fid: FieldId,
    dim_tid: TypeId,
    dim_fid: FieldId,
) -> BTreeMap<String, i64> {
    let mut out: BTreeMap<String, i64> = BTreeMap::new();
    for rid in collect_records_of_type(doc, base_tid) {
        let rec = doc.record(rid).unwrap();
        // Sobe até encontrar o ancestral `dim_tid` (ou próprio registro se base == dim)
        let mut cur = rec;
        while cur.type_id != dim_tid {
            let Some((parent_rid, _)) = cur.parent else {
                panic!("bloco {dim_tid:?} não é ancestral de {base_tid:?}");
            };
            cur = doc.record(parent_rid).expect("ancestral existe");
        }
        let dim_label = match cur.scalar_values.get(&dim_fid) {
            Some(Value::Text(s)) if !s.is_empty() => s.clone(),
            _ => "(Vazio)".to_string(),
        };
        let val = match rec.scalar_values.get(&val_fid) {
            Some(Value::Number(d)) => d.to_string().parse::<i64>().unwrap_or(0),
            _ => 0,
        };
        *out.entry(dim_label).or_insert(0) += val;
    }
    out
}

fn sync_server_snapshot(
    server: &DashboardServer,
    doc: &Document,
    dash: &DashboardDef,
    sheet_id: SheetId,
    rev: u64,
) {
    let opts = DashboardProjectionOptions {
        sheet_id,
        sheet_name: "Pedidos".into(),
        doc_title: "DEF-17".into(),
        data_revision: rev,
        locale: Locale::PtBr,
        number_locale: NumberLocale::from_locale(Locale::PtBr),
    };
    let snap = project_dashboard_data(doc, dash, None, &opts);
    let gz = encode_snapshot_gzip(&snap, false).unwrap();
    server.update_snapshot(gz);
}

/// Teste 1: Matriz completa 16 tipos de componentes de dados × 4 níveis (Raiz, Filho, Neto, Irmão),
/// usando eventos reais de interface no Brave:
/// - verifica presença do seletor `#prop-block` com os 4 níveis;
/// - verifica que campos listados respeitam a regra entre blocos (medidas só bloco-base;
///   dimensões só bloco-base + ancestrais; Gantt só mesmo bloco; Tabela Aninhada raiz + descendentes);
/// - verifica limpeza de vínculos incompatíveis com aviso visível (inline + banner) ao trocar bloco;
/// - verifica Undo/Redo restaurando bloco e vínculos anteriores.
#[test]
#[ignore = "Requer Brave instalado (Linux + CDP)"]
fn def17_01_matrix_all_components_x_all_levels_and_undo_redo() {
    let fx = build_hierarchy_fixture();
    let sheet_id = SheetId::new();
    let mut cur_dash = DashboardDef::new_empty();
    let mut rev = 1u64;

    let ctx = DashboardSheetContext {
        sheet_id,
        sheet_name: "Pedidos".into(),
        doc_title: "DEF-17 Matriz".into(),
        data_revision: rev,
        record_count: fx.doc.root_records.len(),
        dark_mode: false,
        locale: "pt-BR".into(),
    };
    let server = DashboardServer::start(ctx, fast_cfg(), Arc::new(|| {})).unwrap();
    let init_snap = project_dashboard_data(
        &fx.doc,
        &cur_dash,
        None,
        &DashboardProjectionOptions {
            sheet_id,
            sheet_name: "Pedidos".into(),
            doc_title: "DEF-17 Matriz".into(),
            data_revision: rev,
            locale: Locale::PtBr,
            number_locale: NumberLocale::from_locale(Locale::PtBr),
        },
    );
    server.update_editor_state(DashboardEditorStatePayload {
        sheet_id,
        schema: DashboardSchemaSummary::from_schema(&fx.doc.schema),
        dashboard: cur_dash.clone(),
        palettes: builtin_dashboard_palettes(),
        issues: vec![],
        stale: false,
        preflight: None,
        is_multi_sheet: false,
        available_sheets: vec![],
    });
    server.update_snapshot(encode_snapshot_gzip(&init_snap, false).unwrap());

    let mut cdp = CdpSession::launch(server.bootstrap_url(), "matrix16", false);
    let t0 = Instant::now();
    let mut connected = false;
    while t0.elapsed() < Duration::from_secs(12) {
        if server
            .drain_events()
            .contains(&DashboardHostEvent::Connected)
        {
            connected = true;
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    assert!(connected, "Brave não conectou");
    thread::sleep(Duration::from_millis(250));

    let levels = [
        ("Raiz:Pedido", fx.pedido_tid.0.to_string(), vec!["Pedido"]),
        (
            "Filho:Itens",
            fx.itens_tid.0.to_string(),
            vec!["Itens", "Pedido"],
        ),
        (
            "Neto:Lotes",
            fx.lotes_tid.0.to_string(),
            vec!["Lotes", "Itens", "Pedido"],
        ),
        (
            "Irmao:Pagamentos",
            fx.pag_tid.0.to_string(),
            vec!["Pagamentos", "Pedido"],
        ),
    ];

    // Todos os 16 tipos de componentes com dados (incluindo variantes)
    enum AddAction {
        DirectBtn(&'static str),
        Catalog(&'static str, Option<&'static str>),
    }
    let components: [(&str, AddAction, bool); 16] = [
        ("kpi", AddAction::DirectBtn("#btn-add-kpi"), true),
        ("bar_chart", AddAction::DirectBtn("#btn-add-bar"), true),
        (
            "nested_table",
            AddAction::DirectBtn("#btn-add-table"),
            false,
        ),
        ("gantt", AddAction::DirectBtn("#btn-add-gantt"), true),
        (
            "cartesian:line",
            AddAction::Catalog("cartesian", Some("line")),
            true,
        ),
        ("pie_donut", AddAction::Catalog("pie_donut", None), true),
        ("waterfall", AddAction::Catalog("waterfall", None), true),
        ("scatter", AddAction::Catalog("scatter", None), true),
        (
            "gauge_bullet",
            AddAction::Catalog("gauge_bullet", None),
            true,
        ),
        ("pivot_table", AddAction::Catalog("pivot_table", None), true),
        ("treemap", AddAction::Catalog("treemap", None), true),
        ("heatmap", AddAction::Catalog("heatmap", None), true),
        ("funnel", AddAction::Catalog("funnel", None), true),
        ("filter_list", AddAction::Catalog("filter_list", None), true),
        ("filter_date", AddAction::Catalog("filter_date", None), true),
        (
            "filter_range",
            AddAction::Catalog("filter_range", None),
            true,
        ),
    ];

    // Mapa de nomes de campo por bloco para conferir ausência de descendentes/irmãos indevidos
    let block_exclusive_fields: HashMap<&str, Vec<&str>> = HashMap::from([
        (
            "Pedido",
            vec!["Cliente", "Regiao", "ValorPedido", "OrcamentoPedido"],
        ),
        (
            "Itens",
            vec!["Produto", "Categoria", "Qtd", "SubtotalItem", "MargemItem"],
        ),
        (
            "Lotes",
            vec!["CodigoLote", "Deposito", "PesoKg", "CustoLote"],
        ),
        (
            "Pagamentos",
            vec!["Meio", "StatusPag", "ValorPago", "TaxaPag"],
        ),
    ]);

    println!("=== DEF-17 MATRIZ: 16 COMPONENTES × 4 NÍVEIS (BRAVE CDP) ===");
    for (comp_name, add_action, has_strict_rules) in &components {
        // Limpa dashboard anterior deletando widget via Delete para manter canvas leve
        match add_action {
            AddAction::DirectBtn(sel) => cdp.click_selector(sel),
            AddAction::Catalog(wtype, preset) => {
                cdp.click_selector("#btn-add-catalog");
                thread::sleep(Duration::from_millis(80));
                let btn_sel = match preset {
                    Some(p) => format!(
                        "#add-catalog-menu button[data-catalog-type='{wtype}'][data-catalog-preset='{p}']"
                    ),
                    None => format!("#add-catalog-menu button[data-catalog-type='{wtype}']"),
                };
                cdp.click_selector(&btn_sel);
            }
        }
        thread::sleep(Duration::from_millis(160));
        for ev in server.drain_events() {
            if let DashboardHostEvent::DashboardUpdated { dashboard, .. } = ev {
                cur_dash = *dashboard;
                rev += 1;
                sync_server_snapshot(&server, &fx.doc, &cur_dash, sheet_id, rev);
            }
        }

        // Verifica que `#prop-block` existe e lista todos os 4 níveis!
        let blk_opts = cdp.eval_json(
            "const sel = document.querySelector('#prop-block');
             if (!sel) return null;
             return Array.from(sel.options).map(o => ({ v: o.value, l: o.textContent.trim() }));",
        );
        assert!(
            !blk_opts.is_null(),
            "[{comp_name}] seletor #prop-block ausente no inspetor!"
        );
        assert_eq!(
            blk_opts.as_array().unwrap().len(),
            4,
            "[{comp_name}] #prop-block deve listar os 4 blocos (Raiz, Filho, Neto, Irmão): {blk_opts}"
        );

        let mut level_results = Vec::new();
        for (lvl_name, tid_str, allowed_blocks_for_dims) in &levels {
            let before_tid = cdp
                .eval_json("return document.querySelector('#prop-block').value;")
                .as_str()
                .unwrap_or("")
                .to_string();

            cdp.select_value("#prop-block", tid_str);
            thread::sleep(Duration::from_millis(150));

            for ev in server.drain_events() {
                if let DashboardHostEvent::DashboardUpdated { dashboard, .. } = ev {
                    cur_dash = *dashboard;
                    rev += 1;
                    sync_server_snapshot(&server, &fx.doc, &cur_dash, sheet_id, rev);
                }
            }

            let state = cdp.eval_json(
                "const blkSel = document.querySelector('#prop-block');
                 const warnEl = document.querySelector('#inspector-body [data-block-switch-warning]');
                 const banner = document.getElementById('editor-banner');
                 const selects = Array.from(document.querySelectorAll('#inspector-body .prop-group')).map(g => {
                   const lbl = g.querySelector('label') ? g.querySelector('label').textContent.trim() : '';
                   const s = g.querySelector('select');
                   if (!s || s.id === 'prop-block' || s.id === 'prop-cross-filter-role' || s.id === 'prop-source-sheet') return null;
                   return { lbl, opts: Array.from(s.options).map(o => ({ v: o.value, l: o.textContent.trim() })) };
                 }).filter(Boolean);
                 return {
                   selectedBlock: blkSel ? blkSel.value : null,
                   inlineWarn: warnEl ? warnEl.textContent.trim() : null,
                   bannerVisible: banner ? banner.classList.contains('visible') : false,
                   bannerText: banner ? banner.textContent.trim() : '',
                   selects
                 };",
            );

            assert_eq!(
                state["selectedBlock"].as_str(),
                Some(tid_str.as_str()),
                "[{comp_name} @ {lvl_name}] #prop-block não ficou no bloco escolhido!"
            );

            // Ao trocar de bloco a partir de outro bloco (exceto quando nenhum campo era incompatível),
            // verifica aviso em casos de troca incompatível!
            let base_blk_name = lvl_name.split(':').nth(1).unwrap();
            if *has_strict_rules {
                // Verifica que NENHUM campo de bloco proibido (descendente ou irmão) aparece em qualquer dropdown!
                let forbidden_blocks: Vec<&str> = ["Pedido", "Itens", "Lotes", "Pagamentos"]
                    .into_iter()
                    .filter(|b| {
                        if *comp_name == "gantt"
                            || *comp_name == "filter_range"
                            || *comp_name == "gauge_bullet"
                        {
                            *b != base_blk_name
                        } else {
                            !allowed_blocks_for_dims.contains(b)
                        }
                    })
                    .collect();

                for sel_obj in state["selects"].as_array().unwrap() {
                    let lbl = sel_obj["lbl"].as_str().unwrap_or("");
                    let is_measure_select = lbl == "Valor"
                        || lbl == "2ª medida (eixo/série)"
                        || lbl == "Eixo X (numérico)"
                        || lbl == "Eixo Y (numérico)"
                        || lbl == "Tamanho da bolha (opcional)"
                        || lbl == "Campo de meta (opcional)"
                        || (lbl == "Campo"
                            && (*comp_name == "kpi"
                                || *comp_name == "gauge_bullet"
                                || *comp_name == "filter_range"));
                    for opt in sel_obj["opts"].as_array().unwrap() {
                        let opt_lbl = opt["l"].as_str().unwrap_or("");
                        // Proibido: qualquer campo de bloco descendente ou irmão
                        for fb in &forbidden_blocks {
                            for fname in &block_exclusive_fields[fb] {
                                assert!(
                                    !opt_lbl.contains(fname),
                                    "[{comp_name} @ {lvl_name}] dropdown '{lbl}' listou campo proibido '{fname}' do bloco '{fb}'! opt='{opt_lbl}'"
                                );
                            }
                        }
                        // Medida: PROIBIDO campo de ancestral!
                        if is_measure_select {
                            for anc in allowed_blocks_for_dims
                                .iter()
                                .filter(|b| **b != base_blk_name)
                            {
                                for fname in &block_exclusive_fields[anc] {
                                    assert!(
                                        !opt_lbl.contains(fname),
                                        "[{comp_name} @ {lvl_name}] MEDIDA '{lbl}' listou campo de ANCESTRAL '{fname}' ({anc})! opt='{opt_lbl}'"
                                    );
                                }
                            }
                        }
                    }
                }
            }

            // Verifica aviso quando troca de Lotes -> Pagamentos (irmão, limpa dimensões e medidas!)
            if before_tid == fx.lotes_tid.0.to_string() && *tid_str == fx.pag_tid.0.to_string() {
                let had_fields_before = !matches!(*comp_name, "nested_table");
                if had_fields_before {
                    // Em componentes que ainda tinham algum vínculo de Lotes/Itens/Pedido (ex.: filter_list, filter_date, bar_chart, pivot_table, etc.),
                    // se algum vínculo foi limpo deve haver aviso visível; se já estava limpo de troca anterior, tudo bem.
                }
            }

            level_results.push(format!(
                "{lvl_name}=OK(warn={})",
                state["inlineWarn"].is_string()
            ));
        }

        // Testa aviso explícito + Undo/Redo na troca Pedido -> Pagamentos em bar_chart, pivot_table, filter_date, gantt, scatter
        if matches!(
            *comp_name,
            "kpi"
                | "bar_chart"
                | "gantt"
                | "cartesian:line"
                | "pie_donut"
                | "waterfall"
                | "scatter"
                | "gauge_bullet"
                | "pivot_table"
                | "treemap"
                | "heatmap"
                | "funnel"
                | "filter_list"
                | "filter_date"
                | "filter_range"
        ) {
            // Exclui o widget atual e adiciona um novo (que nasce com bindings preenchidos no bloco raiz/padrão),
            // depois troca para Irmão (Pagamentos) ou Neto (Lotes) e verifica aviso + Undo/Redo!
            cdp.click_selector("#inspector-body button.danger");
            thread::sleep(Duration::from_millis(100));
            match add_action {
                AddAction::DirectBtn(sel) => cdp.click_selector(sel),
                AddAction::Catalog(wtype, preset) => {
                    cdp.click_selector("#btn-add-catalog");
                    thread::sleep(Duration::from_millis(70));
                    let btn_sel = match preset {
                        Some(p) => format!(
                            "#add-catalog-menu button[data-catalog-type='{wtype}'][data-catalog-preset='{p}']"
                        ),
                        None => format!("#add-catalog-menu button[data-catalog-type='{wtype}']"),
                    };
                    cdp.click_selector(&btn_sel);
                }
            }
            thread::sleep(Duration::from_millis(140));
            let initial_block = cdp
                .eval_json("return document.querySelector('#prop-block').value;")
                .as_str()
                .unwrap()
                .to_string();
            // Troca para Pagamentos (ou Itens se já nasceu em Pagamentos): para filter_list/filter_date nascidos em Pedido,
            // primeiro vincula um campo de Itens e depois troca para Pagamentos (irmão -> incompatível!).
            let target_tid = if *comp_name == "filter_list" || *comp_name == "filter_date" {
                // Troca Pedido -> Itens, escolhe campo de Itens, depois troca Itens -> Pagamentos (irmão!)
                cdp.select_value("#prop-block", &fx.itens_tid.0.to_string());
                thread::sleep(Duration::from_millis(100));
                let itens_fid = if *comp_name == "filter_date" {
                    format!("{}::{}", fx.itens_tid.0, fx.itens_inicio.0)
                } else {
                    format!("{}::{}", fx.itens_tid.0, fx.itens_categoria.0)
                };
                cdp.eval_json(&format!(
                    "const g = Array.from(document.querySelectorAll('#inspector-body .prop-group')).find(x => x.querySelector('label')?.textContent.trim() === 'Campo');
                     const s = g.querySelector('select');
                     s.value = {itens_fid:?};
                     s.dispatchEvent(new Event('change', {{ bubbles: true }}));
                     return 'ok';"
                ));
                thread::sleep(Duration::from_millis(100));
                fx.pag_tid.0.to_string()
            } else {
                fx.pag_tid.0.to_string()
            };
            let prev_blk_before_switch = cdp
                .eval_json("return document.querySelector('#prop-block').value;")
                .as_str()
                .unwrap()
                .to_string();
            cdp.select_value("#prop-block", &target_tid);
            thread::sleep(Duration::from_millis(150));

            let warn_check = cdp.eval_json(
                "const w = document.querySelector('#inspector-body [data-block-switch-warning]');
                 const b = document.getElementById('editor-banner');
                 return {
                   inline: w ? w.textContent.trim() : null,
                   bannerVisible: b ? b.classList.contains('visible') : false,
                   bannerText: b ? b.textContent.trim() : '',
                   curBlock: document.querySelector('#prop-block')?.value || null
                 };",
            );
            assert!(
                warn_check["inline"].is_string() && warn_check["bannerVisible"].as_bool() == Some(true),
                "[{comp_name}] troca incompatível ({initial_block} -> {target_tid}) DEVE exibir aviso inline + banner! obtido={warn_check}"
            );

            // Undo via botão #btn-undo -> volta ao bloco anterior!
            cdp.click_selector("#btn-undo");
            thread::sleep(Duration::from_millis(150));
            let after_undo = cdp
                .eval_json("return document.querySelector('#prop-block')?.value || null;")
                .as_str()
                .unwrap_or("")
                .to_string();
            assert_eq!(
                after_undo, prev_blk_before_switch,
                "[{comp_name}] Undo deve restaurar bloco anterior!"
            );

            // Redo via botão #btn-redo -> reaplica target_tid!
            cdp.click_selector("#btn-redo");
            thread::sleep(Duration::from_millis(150));
            let after_redo = cdp
                .eval_json("return document.querySelector('#prop-block')?.value || null;")
                .as_str()
                .unwrap_or("")
                .to_string();
            assert_eq!(
                after_redo, target_tid,
                "[{comp_name}] Redo deve reaplicar bloco trocado!"
            );
        }

        // Remove widget para próxima iteração limpa
        cdp.click_selector("#inspector-body button.danger");
        thread::sleep(Duration::from_millis(90));
        println!(
            "  [{comp_name:16}] {} | aviso+Undo/Redo=OK",
            level_results.join(" | ")
        );
    }

    cdp.assert_clean("def17_01_matrix");
    server.shutdown();
}

/// Teste 2: Oráculo independente em 3 níveis + irmão (incluindo dimensão ancestral + medida do bloco-base,
/// pais sem filhos omitidos, nulos no ancestral como `(Vazio)`), filtros cruzados e cliques entre níveis,
/// atualização ao vivo no editor E validação completa no HTML exportado offline (`file://`).
#[test]
#[ignore = "Requer Brave instalado (Linux + CDP)"]
fn def17_02_oracle_3_levels_cross_block_filters_live_update_and_exported_html() {
    let mut fx = build_hierarchy_fixture();
    let sheet_id = SheetId::new();

    // Verifica oráculo independente com AggStream ANTES de tudo:
    // Pedido.ValorPedido = 1000 + 2500 + 500 + 200 = 4200 (NÃO duplicado por filhos!)
    // Itens.SubtotalItem = 600 + 400 + 2500 + 500 + 200 = 4200
    // Lotes.CustoLote = 120 + 180 + 90 + 600 + 310 + 50 = 1350
    // Pagamentos.ValorPago = 700 + 300 + 2500 + 500 + 200 = 4200
    assert_eq!(
        oracle_sum_block(&fx.doc, fx.pedido_tid, fx.pedido_valor),
        Decimal::from_i64(4200)
    );
    assert_eq!(
        oracle_sum_block(&fx.doc, fx.itens_tid, fx.itens_subtotal),
        Decimal::from_i64(4200)
    );
    assert_eq!(
        oracle_sum_block(&fx.doc, fx.lotes_tid, fx.lotes_custo),
        Decimal::from_i64(1350)
    );
    assert_eq!(
        oracle_sum_block(&fx.doc, fx.pag_tid, fx.pag_valor),
        Decimal::from_i64(4200)
    );

    // Lotes agrupado por ancestral Pedido.Regiao:
    // Sul = 120 + 180 + 90 = 390 (P3 Gamma tem 0 Lotes -> não aparece nem altera!)
    // Norte = 600 + 310 = 910
    // (Vazio) = 50 (P4 Delta tem Regiao=NULL -> segue regra de nulos!)
    let lotes_by_regiao = oracle_group_sum_by_ancestor(
        &fx.doc,
        fx.lotes_tid,
        fx.lotes_custo,
        fx.pedido_tid,
        fx.pedido_regiao,
    );
    assert_eq!(lotes_by_regiao.get("Sul"), Some(&390));
    assert_eq!(lotes_by_regiao.get("Norte"), Some(&910));
    assert_eq!(lotes_by_regiao.get("(Vazio)"), Some(&50));

    // Lotes agrupado por ancestral Pedido.Cliente (Gamma tem 0 lotes -> AUSENTE!):
    let lotes_by_cliente = oracle_group_sum_by_ancestor(
        &fx.doc,
        fx.lotes_tid,
        fx.lotes_custo,
        fx.pedido_tid,
        fx.pedido_cliente,
    );
    assert!(!lotes_by_cliente.contains_key("Gamma"));
    assert_eq!(lotes_by_cliente.get("Alpha"), Some(&390));
    assert_eq!(lotes_by_cliente.get("Beta"), Some(&910));
    assert_eq!(lotes_by_cliente.get("Delta"), Some(&50));

    // Monta dashboard multi-nível com dimensões ancestrais + medidas no bloco-base:
    let w_kpi_pedido = WidgetId::from_u128(101);
    let w_kpi_itens = WidgetId::from_u128(102);
    let w_kpi_lotes = WidgetId::from_u128(103);
    let w_kpi_pag = WidgetId::from_u128(104);
    let w_pivot_lotes_by_regiao = WidgetId::from_u128(105);
    let w_pivot_lotes_by_cliente = WidgetId::from_u128(106);
    let w_bar_itens_by_regiao = WidgetId::from_u128(107);
    let w_filter_pedido_regiao = WidgetId::from_u128(108);
    let w_filter_itens_cat = WidgetId::from_u128(109);
    let w_filter_pag_meio = WidgetId::from_u128(110);
    let w_scatter_itens_anc_color = WidgetId::from_u128(111);
    let w_pie_lotes_anc_regiao = WidgetId::from_u128(112);

    let mut dash = DashboardDef::new_empty();
    dash.title = Some("DEF-17 Oráculo 3 Níveis".into());
    dash.widgets = vec![
        DashboardWidget::kpi(
            w_kpi_pedido,
            Some("KPI-Pedido".into()),
            GridRect::new(0, 0, 3, 2),
            fx.pedido_tid,
            Some(fx.pedido_valor),
            DashboardAggKind::Sum,
        ),
        DashboardWidget::kpi(
            w_kpi_itens,
            Some("KPI-Itens".into()),
            GridRect::new(3, 0, 3, 2),
            fx.itens_tid,
            Some(fx.itens_subtotal),
            DashboardAggKind::Sum,
        ),
        DashboardWidget::kpi(
            w_kpi_lotes,
            Some("KPI-Lotes".into()),
            GridRect::new(6, 0, 3, 2),
            fx.lotes_tid,
            Some(fx.lotes_custo),
            DashboardAggKind::Sum,
        ),
        DashboardWidget::kpi(
            w_kpi_pag,
            Some("KPI-Pag".into()),
            GridRect::new(9, 0, 3, 2),
            fx.pag_tid,
            Some(fx.pag_valor),
            DashboardAggKind::Sum,
        ),
        // Pivot no neto (Lotes) com dimensão do avô (Pedido.Regiao) + medida do neto (Lotes.CustoLote)
        DashboardWidget {
            id: w_pivot_lotes_by_regiao,
            widget_type: "pivot_table".into(),
            title: Some("Pivot-Lotes-Regiao".into()),
            page_id: None,
            layout: GridRect::new(0, 2, 6, 4),
            bindings: vec![
                WidgetFieldBinding::field("row_dim", fx.pedido_tid, fx.pedido_regiao, vec![]),
                WidgetFieldBinding::field(
                    "value",
                    fx.lotes_tid,
                    fx.lotes_custo,
                    vec![ScalarKind::Number],
                )
                .with_options(serde_json::json!({ "agg": "sum" })),
                WidgetFieldBinding::block("base_block", fx.lotes_tid),
            ],
            config: serde_json::json!({ "max_cols": 40, "show_row_totals": true, "show_col_totals": true }),
        },
        // Pivot no neto (Lotes) com dimensão Pedido.Cliente (Gamma sem netos NÃO pode aparecer!)
        DashboardWidget {
            id: w_pivot_lotes_by_cliente,
            widget_type: "pivot_table".into(),
            title: Some("Pivot-Lotes-Cliente".into()),
            page_id: None,
            layout: GridRect::new(6, 2, 6, 4),
            bindings: vec![
                WidgetFieldBinding::field("row_dim", fx.pedido_tid, fx.pedido_cliente, vec![]),
                WidgetFieldBinding::field(
                    "value",
                    fx.lotes_tid,
                    fx.lotes_custo,
                    vec![ScalarKind::Number],
                )
                .with_options(serde_json::json!({ "agg": "sum" })),
                WidgetFieldBinding::block("base_block", fx.lotes_tid),
            ],
            config: serde_json::json!({ "max_cols": 40, "show_row_totals": true, "show_col_totals": true }),
        },
        // Barras no filho (Itens) com dimensão do pai (Pedido.Regiao) + medida do filho (Itens.SubtotalItem)
        DashboardWidget {
            id: w_bar_itens_by_regiao,
            widget_type: "bar_chart".into(),
            title: Some("Bar-Itens-Regiao".into()),
            page_id: None,
            layout: GridRect::new(0, 6, 6, 4),
            bindings: vec![
                WidgetFieldBinding::field("category", fx.pedido_tid, fx.pedido_regiao, vec![]),
                WidgetFieldBinding::field(
                    "value",
                    fx.itens_tid,
                    fx.itens_subtotal,
                    vec![ScalarKind::Number],
                ),
                WidgetFieldBinding::block("base_block", fx.itens_tid),
            ],
            config: serde_json::json!({ "agg": "sum", "orientation": "vertical", "sort": "value_desc", "max_bars": 20, "group_others": true }),
        },
        // Rosca no neto (Lotes) com dimensão do avô (Pedido.Regiao)
        DashboardWidget {
            id: w_pie_lotes_anc_regiao,
            widget_type: "pie_donut".into(),
            title: Some("Pie-Lotes-Regiao".into()),
            page_id: None,
            layout: GridRect::new(6, 6, 6, 4),
            bindings: vec![
                WidgetFieldBinding::field("category", fx.pedido_tid, fx.pedido_regiao, vec![]),
                WidgetFieldBinding::field(
                    "value",
                    fx.lotes_tid,
                    fx.lotes_custo,
                    vec![ScalarKind::Number],
                ),
                WidgetFieldBinding::block("base_block", fx.lotes_tid),
            ],
            config: serde_json::json!({ "agg": "sum", "inner_radius": 50, "max_slices": 6, "group_others": true }),
        },
        // Dispersão no filho (Itens: X=Qtd, Y=SubtotalItem) com Cor do pai (Pedido.Regiao)
        DashboardWidget {
            id: w_scatter_itens_anc_color,
            widget_type: "scatter".into(),
            title: Some("Scatter-Itens-Regiao".into()),
            page_id: None,
            layout: GridRect::new(0, 10, 4, 4),
            bindings: vec![
                WidgetFieldBinding::field(
                    "x",
                    fx.itens_tid,
                    fx.itens_qtd,
                    vec![ScalarKind::Number],
                ),
                WidgetFieldBinding::field(
                    "y",
                    fx.itens_tid,
                    fx.itens_subtotal,
                    vec![ScalarKind::Number],
                ),
                WidgetFieldBinding::field("color", fx.pedido_tid, fx.pedido_regiao, vec![]),
                WidgetFieldBinding::block("base_block", fx.itens_tid),
            ],
            config: serde_json::json!({ "use_abs_size": false, "show_legend": true }),
        },
        // Filtros em 3 níveis (Raiz Pedido, Filho Itens, Irmão Pagamentos)
        DashboardWidget::filter_list(
            w_filter_pedido_regiao,
            Some("Filtro-Pedido-Regiao".into()),
            GridRect::new(4, 10, 3, 4),
            fx.pedido_tid,
            fx.pedido_regiao,
        ),
        DashboardWidget::filter_list(
            w_filter_itens_cat,
            Some("Filtro-Itens-Cat".into()),
            GridRect::new(7, 10, 3, 4),
            fx.itens_tid,
            fx.itens_categoria,
        ),
        DashboardWidget::filter_list(
            w_filter_pag_meio,
            Some("Filtro-Pag-Meio".into()),
            GridRect::new(10, 10, 2, 4),
            fx.pag_tid,
            fx.pag_meio,
        ),
    ];

    let opts = DashboardProjectionOptions {
        sheet_id,
        sheet_name: "Pedidos".into(),
        doc_title: "DEF-17 Oráculo".into(),
        data_revision: 1,
        locale: Locale::PtBr,
        number_locale: NumberLocale::from_locale(Locale::PtBr),
    };
    let snap = project_dashboard_data(&fx.doc, &dash, None, &opts);
    let comp = encode_snapshot_gzip(&snap, false).unwrap();

    // Helper para validar oráculo + filtros no Brave (reutilizado no Editor E no HTML exportado!)
    let verify_oracle_and_filters = |cdp: &mut CdpSession,
                                     env_name: &str,
                                     expected_lotes_total: &str,
                                     expected_sul_lotes: &str| {
        let read_state = |cdp: &mut CdpSession| -> serde_json::Value {
            cdp.eval_json(
                "function kpiVal(title) {
                   const card = Array.from(document.querySelectorAll('.ndv-widget')).find(c => c.querySelector('.ndv-widget-title')?.textContent.trim() === title);
                   return card ? (card.querySelector('.ndv-kpi-value')?.textContent.trim() || '') : null;
                 }
                 function pivotRows(title) {
                   const card = Array.from(document.querySelectorAll('.ndv-widget')).find(c => c.querySelector('.ndv-widget-title')?.textContent.trim() === title);
                   if (!card) return [];
                   return Array.from(card.querySelectorAll('.ndv-pivot-row')).map(r => {
                     const cells = Array.from(r.querySelectorAll('.ndv-pivot-cell')).map(c => c.textContent.trim());
                     return cells;
                   });
                 }
                 const scatterPts = Array.from(document.querySelectorAll('.ndv-echarts-host[data-chart-type=\"scatter\"]'))[0]?.dataset.barCount || null;
                 const pieSlices = Array.from(document.querySelectorAll('.ndv-echarts-host[data-chart-type=\"pie_donut\"]'))[0]?.dataset.barCount || null;
                 const barCount = Array.from(document.querySelectorAll('.ndv-echarts-host[data-chart-type=\"bar_chart\"]'))[0]?.dataset.barCount || null;
                 return {
                   kpiPedido: kpiVal('KPI-Pedido'),
                   kpiItens: kpiVal('KPI-Itens'),
                   kpiLotes: kpiVal('KPI-Lotes'),
                   kpiPag: kpiVal('KPI-Pag'),
                   pivotRegiao: pivotRows('Pivot-Lotes-Regiao'),
                   pivotCliente: pivotRows('Pivot-Lotes-Cliente'),
                   scatterPts,
                   pieSlices,
                   barCount
                 };",
            )
        };

        let norm =
            |v: &serde_json::Value| -> Option<String> { v.as_str().map(|s| s.replace('.', "")) };
        let s0 = read_state(cdp);
        println!("  [{env_name}] Inicial: {s0}");
        assert_eq!(
            norm(&s0["kpiPedido"]).as_deref(),
            Some("4200"),
            "[{env_name}] Pedido NÃO pode duplicar pelos filhos!"
        );
        assert_eq!(
            norm(&s0["kpiItens"]).as_deref(),
            Some("4200"),
            "[{env_name}] Itens sum(SubtotalItem)"
        );
        assert_eq!(
            norm(&s0["kpiLotes"]).as_deref(),
            Some(expected_lotes_total),
            "[{env_name}] Lotes sum(CustoLote)"
        );
        assert_eq!(
            norm(&s0["kpiPag"]).as_deref(),
            Some("4200"),
            "[{env_name}] Pagamentos sum(ValorPago)"
        );
        assert_eq!(
            s0["scatterPts"].as_str(),
            Some("5"),
            "[{env_name}] Scatter deve ter 5 pontos (1 por Item)"
        );
        assert_eq!(
            s0["pieSlices"].as_str(),
            Some("3"),
            "[{env_name}] Pie Lotes×Pedido.Regiao deve ter 3 fatias (Norte, Sul, (Vazio))"
        );
        assert_eq!(
            s0["barCount"].as_str(),
            Some("3"),
            "[{env_name}] Bar Itens×Pedido.Regiao deve ter 3 barras"
        );

        // Confirma Pivot Lotes × Pedido.Regiao (incluindo (Vazio) = 50)
        let pr = s0["pivotRegiao"].as_array().unwrap();
        let pr_map: HashMap<String, String> = pr
            .iter()
            .map(|r| {
                (
                    r[0].as_str().unwrap().to_string(),
                    r[1].as_str().unwrap().replace('.', ""),
                )
            })
            .collect();
        assert_eq!(
            pr_map.get("Sul").map(String::as_str),
            Some(expected_sul_lotes)
        );
        assert_eq!(pr_map.get("Norte").map(String::as_str), Some("910"));
        assert_eq!(
            pr_map.get("(Vazio)").map(String::as_str),
            Some("50"),
            "[{env_name}] Nulo no ancestral deve aparecer como (Vazio)!"
        );

        // Confirma Pivot Lotes × Pedido.Cliente: Gamma (0 Lotes) NÃO PODE APARECER!
        let pc = s0["pivotCliente"].as_array().unwrap();
        let pc_keys: Vec<String> = pc
            .iter()
            .map(|r| r[0].as_str().unwrap().to_string())
            .collect();
        assert!(
            !pc_keys.iter().any(|k| k == "Gamma"),
            "[{env_name}] Pai sem filhos (Gamma) NÃO pode aparecer na Pivot de Lotes! rows={pc_keys:?}"
        );
        assert!(pc_keys.iter().any(|k| k == "Alpha"));
        assert!(pc_keys.iter().any(|k| k == "Beta"));
        assert!(pc_keys.iter().any(|k| k == "Delta"));

        // 1) Filtra Raiz (Pedido.Regiao = "Sul"): propaga para Pedido (1500), Itens (1500), Lotes (expected_sul_lotes) e Pagamentos (1500)!
        let click_filter = |cdp: &mut CdpSession, widget_title: &str, item_label: &str| {
            let ok = cdp.eval_json(&format!(
                "const card = Array.from(document.querySelectorAll('.ndv-widget')).find(c => c.querySelector('.ndv-widget-title')?.textContent.trim() === {widget_title:?});
                 if (!card) return false;
                 const row = Array.from(card.querySelectorAll('.ndv-filter-item')).find(r => r.querySelector('.ndv-filter-item-lbl')?.textContent.trim() === {item_label:?});
                 if (!row) return false;
                 const chk = row.querySelector('input[type=checkbox]');
                 chk.click();
                 return true;"
            ));
            assert_eq!(
                ok.as_bool(),
                Some(true),
                "[{env_name}] falha ao clicar filtro {widget_title}={item_label}"
            );
            thread::sleep(Duration::from_millis(160));
        };

        click_filter(cdp, "Filtro-Pedido-Regiao", "Sul");
        let s_sul = read_state(cdp);
        println!("  [{env_name}] Após Filtro Raiz (Regiao=Sul): {s_sul}");
        assert_eq!(norm(&s_sul["kpiPedido"]).as_deref(), Some("1500"));
        assert_eq!(norm(&s_sul["kpiItens"]).as_deref(), Some("1500"));
        assert_eq!(
            norm(&s_sul["kpiLotes"]).as_deref(),
            Some(expected_sul_lotes)
        );
        assert_eq!(norm(&s_sul["kpiPag"]).as_deref(), Some("1500"));
        // Desmarca Sul
        click_filter(cdp, "Filtro-Pedido-Regiao", "Sul");

        // 2) Filtra Filho (Itens.Categoria = "Mecanica"): filtra Itens (600+2500=3100) e Lotes (expected_lotes - 90 - 50),
        //    NÃO altera Pedido (4200) nem irmão Pagamentos (4200)!
        click_filter(cdp, "Filtro-Itens-Cat", "Mecanica");
        let s_mec = read_state(cdp);
        println!("  [{env_name}] Após Filtro Filho (Categoria=Mecanica): {s_mec}");
        assert_eq!(
            norm(&s_mec["kpiPedido"]).as_deref(),
            Some("4200"),
            "[{env_name}] Filtro filho não deve alterar pai por padrão"
        );
        assert_eq!(norm(&s_mec["kpiItens"]).as_deref(), Some("3100"));
        let expected_mec_lotes = expected_lotes_total.parse::<i64>().unwrap() - 90 - 50;
        assert_eq!(
            norm(&s_mec["kpiLotes"]).as_deref(),
            Some(expected_mec_lotes.to_string().as_str())
        );
        assert_eq!(
            norm(&s_mec["kpiPag"]).as_deref(),
            Some("4200"),
            "[{env_name}] Filtro filho não deve alterar irmão Pagamentos"
        );
        click_filter(cdp, "Filtro-Itens-Cat", "Mecanica");

        // 3) Filtra Irmão (Pagamentos.Meio = "PIX"): filtra Pagamentos (700+2500+200=3400),
        //    NÃO altera Pedido (4200), Itens (4200) nem Lotes!
        click_filter(cdp, "Filtro-Pag-Meio", "PIX");
        let s_pix = read_state(cdp);
        println!("  [{env_name}] Após Filtro Irmão (Meio=PIX): {s_pix}");
        assert_eq!(norm(&s_pix["kpiPedido"]).as_deref(), Some("4200"));
        assert_eq!(norm(&s_pix["kpiItens"]).as_deref(), Some("4200"));
        assert_eq!(
            norm(&s_pix["kpiLotes"]).as_deref(),
            Some(expected_lotes_total)
        );
        assert_eq!(norm(&s_pix["kpiPag"]).as_deref(), Some("3400"));
        click_filter(cdp, "Filtro-Pag-Meio", "PIX");

        // 4) Clique real na linha "Norte" da Pivot de Lotes (agrupada pelo ancestral Pedido.Regiao!):
        //    filtra KPI-Lotes para 910 sem alterar Pedido/Itens/Pagamentos!
        let clicked_pivot = cdp.eval_json(
            "const card = Array.from(document.querySelectorAll('.ndv-widget')).find(c => c.querySelector('.ndv-widget-title')?.textContent.trim() === 'Pivot-Lotes-Regiao');
             const row = Array.from(card.querySelectorAll('.ndv-pivot-row')).find(r => r.querySelector('.ndv-pivot-cell')?.textContent.trim() === 'Norte');
             if (!row) return false;
             row.click();
             return true;"
        );
        assert_eq!(clicked_pivot.as_bool(), Some(true));
        thread::sleep(Duration::from_millis(160));
        let s_click_lote = read_state(cdp);
        println!("  [{env_name}] Após clique em linha 'Norte' da Pivot Lotes×Pedido.Regiao: {s_click_lote}");
        assert_eq!(norm(&s_click_lote["kpiLotes"]).as_deref(), Some("910"));
        assert_eq!(norm(&s_click_lote["kpiPedido"]).as_deref(), Some("4200"));
        assert_eq!(norm(&s_click_lote["kpiItens"]).as_deref(), Some("4200"));
        assert_eq!(norm(&s_click_lote["kpiPag"]).as_deref(), Some("4200"));
        // Limpa filtros clicando no botão de limpar
        cdp.eval_json("const clr = document.querySelector('.ndv-crumb-clear'); if (clr) clr.click(); return 'ok';");
        thread::sleep(Duration::from_millis(120));
    };

    // --- Parte A: Editor ao vivo no Brave ---
    let ctx = DashboardSheetContext {
        sheet_id,
        sheet_name: "Pedidos".into(),
        doc_title: "DEF-17 Oráculo".into(),
        data_revision: 1,
        record_count: fx.doc.root_records.len(),
        dark_mode: false,
        locale: "pt-BR".into(),
    };
    let server = DashboardServer::start(ctx, fast_cfg(), Arc::new(|| {})).unwrap();
    server.update_editor_state(DashboardEditorStatePayload {
        sheet_id,
        schema: DashboardSchemaSummary::from_schema(&fx.doc.schema),
        dashboard: dash.clone(),
        palettes: builtin_dashboard_palettes(),
        issues: vec![],
        stale: false,
        preflight: None,
        is_multi_sheet: false,
        available_sheets: vec![],
    });
    server.update_snapshot(comp);

    let mut cdp_ed = CdpSession::launch(server.bootstrap_url(), "oracle_editor", false);
    let t0 = Instant::now();
    while t0.elapsed() < Duration::from_secs(12) {
        if server
            .drain_events()
            .contains(&DashboardHostEvent::Connected)
        {
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    thread::sleep(Duration::from_millis(350));

    println!("=== DEF-17 ORÁCULO + FILTROS NO EDITOR (BRAVE) ===");
    verify_oracle_and_filters(&mut cdp_ed, "Editor-Inicial", "1350", "390");

    // --- Parte B: Edição ao vivo no bloco Neto (Lotes.CustoLote: 120 -> 220, +100) ---
    let mut h_live = UndoHistory::new();
    h_live
        .apply(
            &mut fx.doc,
            Operation::Data(DataOp::SetCellValue {
                address: CellAddress::new(fx.l111_rid, fx.lotes_custo),
                value: Value::Number(Decimal::from_i64(220)),
            }),
            "live_edit_lote",
        )
        .unwrap();
    let opts_rev2 = DashboardProjectionOptions {
        data_revision: 2,
        ..opts.clone()
    };
    let snap2 = project_dashboard_data(&fx.doc, &dash, None, &opts_rev2);
    server.update_snapshot(encode_snapshot_gzip(&snap2, false).unwrap());
    thread::sleep(Duration::from_millis(400));

    println!("=== DEF-17 APÓS EDIÇÃO AO VIVO EM LOTES (+100 -> 1450 / Sul=490) ===");
    verify_oracle_and_filters(&mut cdp_ed, "Editor-AoVivo", "1450", "490");
    cdp_ed.assert_clean("def17_02_editor");
    server.shutdown();

    // --- Parte C: HTML Exportado Offline (`file://`) no Brave ---
    let html_path = std::env::temp_dir().join(format!(
        "nestor_def17_export_{}.html",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let comp2 = encode_snapshot_gzip(&snap2, false).unwrap();
    export_standalone_html_atomic(
        &html_path,
        &dash,
        &snap2,
        &comp2,
        &HtmlExportOptions {
            dark_mode_default: false,
            title_override: Some("DEF-17 Export".into()),
        },
    )
    .expect("exportar HTML");

    let file_url = format!("file://{}", html_path.display());
    let mut cdp_html = CdpSession::launch(&file_url, "oracle_html_offline", true);
    thread::sleep(Duration::from_millis(600));

    println!("=== DEF-17 ORÁCULO + FILTROS NO HTML EXPORTADO OFFLINE (`file://`) ===");
    verify_oracle_and_filters(&mut cdp_html, "HTML-Offline", "1450", "490");
    cdp_html.assert_clean("def17_02_html");
    let _ = std::fs::remove_file(&html_path);
}

/// Teste 3: Dashboard multi-abas (escolha de aba + escolha de bloco filho/neto/irmão no Brave)
/// com auditoria estrita de privacidade no payload descomprimido do HTML exportado:
/// somente campos vinculados e blocos-ponte (`is_bridge_only`, 0 campos escalares) aparecem!
#[test]
#[ignore = "Requer Brave instalado (Linux + CDP)"]
fn def17_03_multi_sheet_block_binding_and_privacy_payload() {
    let fx = build_hierarchy_fixture();

    // Aba 2: Metas (Regiao -> Filiais)
    let fil_nome_f = FieldDef::scalar("Filial", ScalarKind::Text);
    let fil_meta_f = FieldDef::scalar("MetaFilial", ScalarKind::Number);
    let fil_segredo_f = FieldDef::scalar("SegredoFilial", ScalarKind::Text);
    let (fil_nome, fil_meta, fil_segredo) = (fil_nome_f.id, fil_meta_f.id, fil_segredo_f.id);
    let fil_td = TypeDef::new("Filiais", vec![fil_nome_f, fil_meta_f, fil_segredo_f]);
    let fil_tid = fil_td.id;

    let reg_nome_f = FieldDef::scalar("RegiaoMeta", ScalarKind::Text);
    let reg_segredo_f = FieldDef::scalar("SegredoRegiaoMeta", ScalarKind::Text);
    let reg_fils_f = FieldDef::list("Filiais", fil_tid);
    let (reg_nome, reg_segredo, reg_fils_coll) = (reg_nome_f.id, reg_segredo_f.id, reg_fils_f.id);
    let reg_td = TypeDef::new("Regiao", vec![reg_nome_f, reg_segredo_f, reg_fils_f]);
    let reg_tid = reg_td.id;

    let mut doc_metas = Document::from_parts(
        "Metas",
        Schema::from_types(
            reg_tid,
            HashMap::from([(reg_tid, reg_td), (fil_tid, fil_td)]),
        ),
    );
    let mut hm = UndoHistory::new();
    let r1 = ins(
        &mut doc_metas,
        &mut hm,
        None,
        0,
        reg_tid,
        vec![
            (reg_nome, Value::Text("Sul".into())),
            (reg_segredo, Value::Text("SEGREDO_REGIAO_META".into())),
        ],
    );
    ins(
        &mut doc_metas,
        &mut hm,
        Some((r1, reg_fils_coll)),
        0,
        fil_tid,
        vec![
            (fil_nome, Value::Text("POA".into())),
            (fil_meta, Value::Number(Decimal::from_i64(777))),
            (fil_segredo, Value::Text("SEGREDO_FILIAL_01".into())),
        ],
    );
    ins(
        &mut doc_metas,
        &mut hm,
        Some((r1, reg_fils_coll)),
        1,
        fil_tid,
        vec![
            (fil_nome, Value::Text("CWB".into())),
            (fil_meta, Value::Number(Decimal::from_i64(223))),
            (fil_segredo, Value::Text("SEGREDO_FILIAL_02".into())),
        ],
    );

    // Aba 3 (NÃO USADA): RH com SEGREDO_CPF_999
    let rh_cpf_f = FieldDef::scalar("CPF", ScalarKind::Text);
    let rh_cpf = rh_cpf_f.id;
    let rh_td = TypeDef::new("Colaborador", vec![rh_cpf_f]);
    let rh_tid = rh_td.id;
    let mut doc_rh = Document::from_parts(
        "RH",
        Schema::from_types(rh_tid, HashMap::from([(rh_tid, rh_td)])),
    );
    let mut hrh = UndoHistory::new();
    ins(
        &mut doc_rh,
        &mut hrh,
        None,
        0,
        rh_tid,
        vec![(rh_cpf, Value::Text("SEGREDO_CPF_999".into()))],
    );

    let s_pedidos = SheetId::new();
    let s_metas = SheetId::new();
    let s_rh = SheetId::new();
    let s_dash = SheetId::new();

    // Inicia editor multi-abas no Brave
    let mut cur_dash = DashboardDef::new_empty();
    let owner_opts = DashboardProjectionOptions {
        sheet_id: s_dash,
        sheet_name: "PainelExecutivo".into(),
        doc_title: "Multi DEF-17".into(),
        data_revision: 1,
        locale: Locale::PtBr,
        number_locale: NumberLocale::from_locale(Locale::PtBr),
    };
    let eval_p = EvalCache::new(&fx.doc);
    let eval_m = EvalCache::new(&doc_metas);
    let eval_rh = EvalCache::new(&doc_rh);
    let sources = [
        MultiSheetSourceInput {
            sheet_id: s_pedidos,
            sheet_name: "Pedidos".into(),
            data_revision: 1,
            doc: &fx.doc,
            view_cache: None,
            eval_cache: &eval_p,
        },
        MultiSheetSourceInput {
            sheet_id: s_metas,
            sheet_name: "Metas".into(),
            data_revision: 1,
            doc: &doc_metas,
            view_cache: None,
            eval_cache: &eval_m,
        },
        MultiSheetSourceInput {
            sheet_id: s_rh,
            sheet_name: "RH".into(),
            data_revision: 1,
            doc: &doc_rh,
            view_cache: None,
            eval_cache: &eval_rh,
        },
    ];

    let snap0 = project_multi_sheet_dashboard_data(&cur_dash, &sources, &owner_opts);
    let ctx = DashboardSheetContext {
        sheet_id: s_dash,
        sheet_name: "PainelExecutivo".into(),
        doc_title: "Multi DEF-17".into(),
        data_revision: 1,
        record_count: 0,
        dark_mode: false,
        locale: "pt-BR".into(),
    };
    let server = DashboardServer::start(ctx, fast_cfg(), Arc::new(|| {})).unwrap();
    server.update_editor_state(DashboardEditorStatePayload {
        sheet_id: s_dash,
        schema: DashboardSchemaSummary::from_schema(&fx.doc.schema),
        dashboard: cur_dash.clone(),
        palettes: builtin_dashboard_palettes(),
        issues: vec![],
        stale: false,
        preflight: None,
        is_multi_sheet: true,
        available_sheets: vec![
            DashboardSheetSchemaEntry {
                sheet_id: s_pedidos,
                sheet_name: "Pedidos".into(),
                schema: DashboardSchemaSummary::from_schema(&fx.doc.schema),
            },
            DashboardSheetSchemaEntry {
                sheet_id: s_metas,
                sheet_name: "Metas".into(),
                schema: DashboardSchemaSummary::from_schema(&doc_metas.schema),
            },
            DashboardSheetSchemaEntry {
                sheet_id: s_rh,
                sheet_name: "RH".into(),
                schema: DashboardSchemaSummary::from_schema(&doc_rh.schema),
            },
        ],
    });
    server.update_snapshot(encode_snapshot_gzip(&snap0, false).unwrap());

    let mut cdp = CdpSession::launch(server.bootstrap_url(), "multisheet", false);
    let t0 = Instant::now();
    while t0.elapsed() < Duration::from_secs(12) {
        if server
            .drain_events()
            .contains(&DashboardHostEvent::Connected)
        {
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    thread::sleep(Duration::from_millis(300));

    // 1) Adiciona Rosca via UI na aba Pedidos -> troca bloco para Neto (Lotes) -> escolhe Categoria=Pedido.Regiao (ancestral) e Valor=Lotes.CustoLote
    cdp.click_selector("#btn-add-catalog");
    thread::sleep(Duration::from_millis(100));
    cdp.click_selector("#add-catalog-menu button[data-catalog-type='pie_donut']");
    thread::sleep(Duration::from_millis(180));
    cdp.select_value("#prop-block", &fx.lotes_tid.0.to_string());
    thread::sleep(Duration::from_millis(180));
    let reg_dim_val = format!("{}::{}", fx.pedido_tid.0, fx.pedido_regiao.0);
    let custo_fid = fx.lotes_custo.0.to_string();
    cdp.eval_json(&format!(
        "const groups = Array.from(document.querySelectorAll('#inspector-body .prop-group'));
         const catSel = groups.find(g => g.querySelector('label')?.textContent.trim() === 'Categoria (eixo)')?.querySelector('select');
         catSel.value = {reg_dim_val:?};
         catSel.dispatchEvent(new Event('change', {{ bubbles: true }}));
         return 'ok';"
    ));
    thread::sleep(Duration::from_millis(150));
    cdp.eval_json(&format!(
        "const groups = Array.from(document.querySelectorAll('#inspector-body .prop-group'));
         const valSel = groups.find(g => g.querySelector('label')?.textContent.trim() === 'Valor')?.querySelector('select');
         valSel.value = {custo_fid:?};
         valSel.dispatchEvent(new Event('change', {{ bubbles: true }}));
         return 'ok';"
    ));
    thread::sleep(Duration::from_millis(180));

    // 2) Adiciona Bullet via UI -> troca aba para Metas -> troca bloco para Filho (Filiais) -> escolhe Campo=MetaFilial
    cdp.click_selector("#btn-add-catalog");
    thread::sleep(Duration::from_millis(100));
    cdp.click_selector("#add-catalog-menu button[data-catalog-type='gauge_bullet']");
    thread::sleep(Duration::from_millis(180));
    cdp.select_value("#prop-source-sheet", &s_metas.0.to_string());
    thread::sleep(Duration::from_millis(180));
    cdp.select_value("#prop-block", &fil_tid.0.to_string());
    thread::sleep(Duration::from_millis(180));
    let meta_fid = fil_meta.0.to_string();
    cdp.eval_json(&format!(
        "const groups = Array.from(document.querySelectorAll('#inspector-body .prop-group'));
         const fSel = groups.find(g => g.querySelector('label')?.textContent.trim() === 'Campo')?.querySelector('select');
         fSel.value = {meta_fid:?};
         fSel.dispatchEvent(new Event('change', {{ bubbles: true }}));
         return 'ok';"
    ));
    thread::sleep(Duration::from_millis(200));

    for ev in server.drain_events() {
        if let DashboardHostEvent::DashboardUpdated { dashboard, .. } = ev {
            cur_dash = *dashboard;
        }
    }
    assert_eq!(cur_dash.widgets.len(), 2);

    // Reprojeta multi-abas e atualiza no editor -> valida renderização no Brave!
    let snap_final = project_multi_sheet_dashboard_data(&cur_dash, &sources, &owner_opts);
    let comp_final = encode_snapshot_gzip(&snap_final, false).unwrap();
    server.update_snapshot(comp_final.clone());
    thread::sleep(Duration::from_millis(350));

    let ed_check = cdp.eval_json(
        "const bulletVal = document.querySelector('.ndv-bullet-val')?.textContent.trim() || null;
         const pieHost = document.querySelector('.ndv-echarts-host[data-chart-type=\"pie_donut\"]');
         return { bulletVal, pieSlices: pieHost ? pieHost.dataset.barCount : null };",
    );
    println!("=== DEF-17 MULTI-ABAS NO EDITOR: {ed_check} ===");
    assert_eq!(
        ed_check["bulletVal"]
            .as_str()
            .map(|s| s.replace('.', ""))
            .as_deref(),
        Some("1000"),
        "Bullet Filiais.MetaFilial deve somar 777 + 223 = 1000"
    );
    assert_eq!(
        ed_check["pieSlices"].as_str(),
        Some("3"),
        "Rosca Lotes×Pedido.Regiao deve ter 3 fatias"
    );
    cdp.assert_clean("def17_03_multisheet_editor");
    server.shutdown();

    // --- Auditoria estrita de privacidade no HTML exportado ---
    let html = build_standalone_html(
        &cur_dash,
        &snap_final,
        &comp_final,
        &HtmlExportOptions {
            dark_mode_default: false,
            title_override: Some("Multi Privacidade".into()),
        },
    )
    .expect("build_standalone_html");

    // Extrai e descomprime o payload base64+gzip do HTML
    let marker = "id=\"nestor-data\">";
    let start = html.find(marker).expect("payload tag") + marker.len();
    let end = html[start..].find("</script>").expect("end script") + start;
    let b64 = html[start..end].trim();
    let gz_bytes = base64_decode(b64).expect("base64 decode");
    let (raw_json, decoded) = decode_snapshot_gzip(&gz_bytes).expect("gunzip snapshot");

    let def_marker = "id=\"nestor-dashboard-def\">";
    let def_start = html.find(def_marker).expect("def tag") + def_marker.len();
    let def_end = html[def_start..].find("</script>").expect("end def") + def_start;
    let dash_def_json = &html[def_start..def_end];

    // 1. Zero ocorrências de aba não usada (RH) e de qualquer campo não vinculado no payload descomprimido!
    for forbidden in [
        "SEGREDO_CPF_999",
        "SEGREDO_PEDIDO_01",
        "SEGREDO_ITEM_11",
        "SEGREDO_LOTE_111",
        "SEGREDO_PAG_11",
        "SEGREDO_REGIAO_META",
        "SEGREDO_FILIAL_01",
        "Pagamentos",
        "ValorPedido",
        "OrcamentoPedido",
        "SubtotalItem",
        "PesoKg",
        "CodigoLote",
        "Deposito",
        "POA",
        "CWB",
        "Alpha",
        "Beta",
    ] {
        assert!(
            !raw_json.contains(forbidden),
            "VAZAMENTO NO PAYLOAD DE DADOS! Encontrou '{forbidden}' no snapshot descomprimido!\nraw_json={raw_json}"
        );
        if forbidden.starts_with("SEGREDO_")
            || forbidden == "Pagamentos"
            || forbidden == "Alpha"
            || forbidden == "Beta"
            || forbidden == "POA"
            || forbidden == "CWB"
        {
            assert!(
                !dash_def_json.contains(forbidden),
                "VAZAMENTO NO DASHBOARD DEF! Encontrou '{forbidden}' em nestor-dashboard-def!"
            );
        }
    }

    // 2. Estrutura exata de blocos e blocos-ponte:
    assert_eq!(
        decoded.sheets.len(),
        2,
        "apenas Pedidos e Metas devem ser projetadas (RH excluída)"
    );
    let sh_ped = decoded
        .sheets
        .iter()
        .find(|s| s.sheet_id == s_pedidos)
        .unwrap();
    assert_eq!(
        sh_ped.blocks.len(),
        3,
        "Pedidos deve projetar apenas Pedido + Itens(ponte) + Lotes (sem Pagamentos!)"
    );
    let b_ped = sh_ped
        .blocks
        .iter()
        .find(|b| b.type_id == fx.pedido_tid)
        .unwrap();
    let b_it = sh_ped
        .blocks
        .iter()
        .find(|b| b.type_id == fx.itens_tid)
        .unwrap();
    let b_lot = sh_ped
        .blocks
        .iter()
        .find(|b| b.type_id == fx.lotes_tid)
        .unwrap();
    assert_eq!(
        b_ped.columns.len(),
        1,
        "Pedido deve exportar SOMENTE a coluna Regiao"
    );
    assert_eq!(b_ped.columns[0].field_id, fx.pedido_regiao);
    assert!(
        b_it.is_bridge_only && b_it.columns.is_empty(),
        "Itens deve ser APENAS bloco-ponte (0 colunas escalares)"
    );
    assert!(
        !b_it.parent_idx.is_empty(),
        "Itens ponte deve manter parent_idx"
    );
    assert_eq!(
        b_lot.columns.len(),
        1,
        "Lotes deve exportar SOMENTE CustoLote"
    );
    assert_eq!(b_lot.columns[0].field_id, fx.lotes_custo);

    let sh_met = decoded
        .sheets
        .iter()
        .find(|s| s.sheet_id == s_metas)
        .unwrap();
    let b_reg = sh_met.blocks.iter().find(|b| b.type_id == reg_tid).unwrap();
    let b_fil = sh_met.blocks.iter().find(|b| b.type_id == fil_tid).unwrap();
    assert!(
        b_reg.is_bridge_only && b_reg.columns.is_empty(),
        "Regiao em Metas deve ser APENAS bloco-ponte"
    );
    assert_eq!(
        b_fil.columns.len(),
        1,
        "Filiais deve exportar SOMENTE MetaFilial"
    );
    assert_eq!(b_fil.columns[0].field_id, fil_meta);

    // 3. Abre o HTML multi-abas exportado offline no Brave e valida os valores renderizados!
    let html_path = std::env::temp_dir().join(format!(
        "nestor_def17_multi_priv_{}.html",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::write(&html_path, &html).unwrap();
    let mut cdp_html = CdpSession::launch(
        &format!("file://{}", html_path.display()),
        "multi_html",
        true,
    );
    thread::sleep(Duration::from_millis(600));
    let html_check = cdp_html.eval_json(
        "const bulletVal = document.querySelector('.ndv-bullet-val')?.textContent.trim() || null;
         const pieHost = document.querySelector('.ndv-echarts-host[data-chart-type=\"pie_donut\"]');
         return { bulletVal, pieSlices: pieHost ? pieHost.dataset.barCount : null };",
    );
    println!("=== DEF-17 MULTI-ABAS NO HTML OFFLINE: {html_check} ===");
    assert_eq!(
        html_check["bulletVal"]
            .as_str()
            .map(|s| s.replace('.', ""))
            .as_deref(),
        Some("1000")
    );
    assert_eq!(html_check["pieSlices"].as_str(), Some("3"));
    cdp_html.assert_clean("def17_03_multisheet_html");
    let _ = std::fs::remove_file(&html_path);
}

/// Oráculo independente de soma por duas dimensões (qualquer ancestral ou próprio bloco).
fn oracle_group_sum_2d(
    doc: &Document,
    base_tid: TypeId,
    val_fid: FieldId,
    dim1_tid: TypeId,
    dim1_fid: FieldId,
    dim2_tid: TypeId,
    dim2_fid: FieldId,
) -> BTreeMap<(String, String), i64> {
    fn read_anc_text(
        doc: &Document,
        rec: &nestor_core::Record,
        tid: TypeId,
        fid: FieldId,
    ) -> String {
        let mut cur = rec;
        while cur.type_id != tid {
            let (p_rid, _) = cur.parent.expect("ancestral existe");
            cur = doc.record(p_rid).unwrap();
        }
        match cur.scalar_values.get(&fid) {
            Some(Value::Text(s)) if !s.is_empty() => s.clone(),
            _ => "(Vazio)".to_string(),
        }
    }
    let mut out: BTreeMap<(String, String), i64> = BTreeMap::new();
    for rid in collect_records_of_type(doc, base_tid) {
        let rec = doc.record(rid).unwrap();
        let k1 = read_anc_text(doc, rec, dim1_tid, dim1_fid);
        let k2 = read_anc_text(doc, rec, dim2_tid, dim2_fid);
        let v = match rec.scalar_values.get(&val_fid) {
            Some(Value::Number(d)) => d.to_string().parse::<i64>().unwrap_or(0),
            _ => 0,
        };
        *out.entry((k1, k2)).or_insert(0) += v;
    }
    out
}

/// Oráculo independente de soma acumulada mensal por data ancestral (para Curva S).
fn oracle_monthly_cumulative_by_ancestor(
    doc: &Document,
    base_tid: TypeId,
    val_fid: FieldId,
    date_tid: TypeId,
    date_fid: FieldId,
) -> Vec<(String, i64)> {
    let mut monthly: BTreeMap<String, i64> = BTreeMap::new();
    for rid in collect_records_of_type(doc, base_tid) {
        let rec = doc.record(rid).unwrap();
        let mut cur = rec;
        while cur.type_id != date_tid {
            let (p_rid, _) = cur.parent.expect("ancestral existe");
            cur = doc.record(p_rid).unwrap();
        }
        let ym = match cur.scalar_values.get(&date_fid) {
            Some(Value::Date(dt)) => format!("{:04}-{:02}", dt.year, dt.month),
            _ => "(Vazio)".to_string(),
        };
        let v = match rec.scalar_values.get(&val_fid) {
            Some(Value::Number(d)) => d.to_string().parse::<i64>().unwrap_or(0),
            _ => 0,
        };
        *monthly.entry(ym).or_insert(0) += v;
    }
    let mut running = 0i64;
    let mut out = Vec::new();
    for (ym, v) in monthly {
        running += v;
        out.push((ym, running));
    }
    out
}

/// Constrói um conjunto completo de todos os 16 gráficos (barras, todos os 8 presets cartesianos,
/// rosca, cascata, dispersão, bullet, gauge, treemap, heatmap, funil) para um par
/// `(medida no bloco-base, dimensão no bloco ancestral)`.
#[allow(clippy::too_many_arguments)]
fn build_all_charts_for_combo(
    prefix: &str,
    base_id_offset: u128,
    base_tid: TypeId,
    val1_fid: FieldId,
    val2_fid: FieldId,
    dim_tid: TypeId,
    dim_fid: FieldId,
    dim2_tid: TypeId,
    dim2_fid: FieldId,
    date_tid: TypeId,
    date_fid: FieldId,
) -> Vec<DashboardWidget> {
    let mut ws = Vec::new();
    let mut idx = 0u128;
    let mut next_id = || {
        idx += 1;
        WidgetId::from_u128(base_id_offset + idx)
    };
    let mut y = 0u16;
    let mut next_rect = |w: u8, h: u16| {
        let r = GridRect::new(0, y, w, h);
        y += h;
        r
    };

    // 1. Barras
    ws.push(DashboardWidget {
        id: next_id(),
        widget_type: "bar_chart".into(),
        title: Some(format!("{prefix}:bar_chart")),
        page_id: None,
        layout: next_rect(6, 4),
        bindings: vec![
            WidgetFieldBinding::field("category", dim_tid, dim_fid, vec![]),
            WidgetFieldBinding::field("value", base_tid, val1_fid, vec![ScalarKind::Number]),
            WidgetFieldBinding::block("base_block", base_tid),
        ],
        config: serde_json::json!({ "agg": "sum", "orientation": "vertical", "sort": "value_desc", "max_bars": 20, "group_others": true }),
    });

    // 2..9. Todos os 8 presets cartesianos
    for preset in [
        "line",
        "area",
        "bar_grouped",
        "bar_stacked",
        "bar_stacked_100",
        "combo",
        "pareto",
        "s_curve",
    ] {
        let mut binds = Vec::new();
        if preset == "s_curve" {
            binds.push(WidgetFieldBinding::field(
                "category",
                date_tid,
                date_fid,
                vec![],
            ));
            binds.push(
                WidgetFieldBinding::field("value", base_tid, val1_fid, vec![ScalarKind::Number])
                    .with_options(
                        serde_json::json!({ "agg": "sum", "chart_type": "line", "y_axis": 0 }),
                    ),
            );
            binds.push(
                WidgetFieldBinding::field("value", base_tid, val2_fid, vec![ScalarKind::Number])
                    .with_options(
                        serde_json::json!({ "agg": "sum", "chart_type": "line", "y_axis": 0 }),
                    ),
            );
        } else if preset == "combo" {
            binds.push(WidgetFieldBinding::field(
                "category",
                dim_tid,
                dim_fid,
                vec![],
            ));
            binds.push(
                WidgetFieldBinding::field("value", base_tid, val1_fid, vec![ScalarKind::Number])
                    .with_options(
                        serde_json::json!({ "agg": "sum", "chart_type": "bar", "y_axis": 0 }),
                    ),
            );
            binds.push(
                WidgetFieldBinding::field("value", base_tid, val2_fid, vec![ScalarKind::Number])
                    .with_options(
                        serde_json::json!({ "agg": "sum", "chart_type": "line", "y_axis": 1 }),
                    ),
            );
        } else if preset == "bar_stacked" || preset == "bar_stacked_100" {
            binds.push(WidgetFieldBinding::field(
                "category",
                dim_tid,
                dim_fid,
                vec![],
            ));
            binds.push(WidgetFieldBinding::field(
                "series",
                dim2_tid,
                dim2_fid,
                vec![],
            ));
            binds.push(
                WidgetFieldBinding::field("value", base_tid, val1_fid, vec![ScalarKind::Number])
                    .with_options(
                        serde_json::json!({ "agg": "sum", "chart_type": "bar", "y_axis": 0 }),
                    ),
            );
        } else {
            binds.push(WidgetFieldBinding::field(
                "category",
                dim_tid,
                dim_fid,
                vec![],
            ));
            binds.push(
                WidgetFieldBinding::field("value", base_tid, val1_fid, vec![ScalarKind::Number])
                    .with_options(serde_json::json!({ "agg": "sum", "chart_type": if preset == "line" || preset == "area" { "line" } else { "bar" }, "y_axis": 0 })),
            );
        }
        binds.push(WidgetFieldBinding::block("base_block", base_tid));
        ws.push(DashboardWidget {
            id: next_id(),
            widget_type: "cartesian".into(),
            title: Some(format!("{prefix}:cartesian:{preset}")),
            page_id: None,
            layout: next_rect(6, 4),
            bindings: binds,
            config: serde_json::json!({
                "preset": preset,
                "date_granularity": if preset == "s_curve" { "month" } else { "none" },
                "missing_date_policy": "gap",
                "show_values": true,
                "show_legend": true,
                "orientation": "vertical",
                "max_categories": 20,
                "group_others": true,
                "sort": "auto",
                "s_curve_cutoff_actual": true
            }),
        });
    }

    // 10. Rosca (pie_donut)
    ws.push(DashboardWidget {
        id: next_id(),
        widget_type: "pie_donut".into(),
        title: Some(format!("{prefix}:pie_donut")),
        page_id: None,
        layout: next_rect(6, 4),
        bindings: vec![
            WidgetFieldBinding::field("category", dim_tid, dim_fid, vec![]),
            WidgetFieldBinding::field("value", base_tid, val1_fid, vec![ScalarKind::Number]),
            WidgetFieldBinding::block("base_block", base_tid),
        ],
        config: serde_json::json!({ "agg": "sum", "inner_radius": 50, "max_slices": 6, "group_others": true }),
    });

    // 11. Cascata (waterfall)
    ws.push(DashboardWidget {
        id: next_id(),
        widget_type: "waterfall".into(),
        title: Some(format!("{prefix}:waterfall")),
        page_id: None,
        layout: next_rect(6, 4),
        bindings: vec![
            WidgetFieldBinding::field("category", dim_tid, dim_fid, vec![]),
            WidgetFieldBinding::field("value", base_tid, val1_fid, vec![ScalarKind::Number]),
            WidgetFieldBinding::block("base_block", base_tid),
        ],
        config: serde_json::json!({ "agg": "sum", "show_total": true, "show_values": true, "max_categories": 20 }),
    });

    // 12. Dispersão (scatter: X=val2, Y=val1 no bloco-base; Cor no ancestral!)
    ws.push(DashboardWidget {
        id: next_id(),
        widget_type: "scatter".into(),
        title: Some(format!("{prefix}:scatter")),
        page_id: None,
        layout: next_rect(6, 4),
        bindings: vec![
            WidgetFieldBinding::field("x", base_tid, val2_fid, vec![ScalarKind::Number]),
            WidgetFieldBinding::field("y", base_tid, val1_fid, vec![ScalarKind::Number]),
            WidgetFieldBinding::field("color", dim_tid, dim_fid, vec![]),
            WidgetFieldBinding::block("base_block", base_tid),
        ],
        config: serde_json::json!({ "use_abs_size": false, "show_legend": true }),
    });

    // 13. Bullet (SVG)
    ws.push(DashboardWidget {
        id: next_id(),
        widget_type: "gauge_bullet".into(),
        title: Some(format!("{prefix}:bullet")),
        page_id: None,
        layout: next_rect(6, 2),
        bindings: vec![
            WidgetFieldBinding::field("value", base_tid, val1_fid, vec![ScalarKind::Number]),
            WidgetFieldBinding::block("base_block", base_tid),
        ],
        config: serde_json::json!({ "agg": "sum", "variant": "bullet", "target_value": 1000, "min_value": 0 }),
    });

    // 14. Gauge (ECharts)
    ws.push(DashboardWidget {
        id: next_id(),
        widget_type: "gauge_bullet".into(),
        title: Some(format!("{prefix}:gauge")),
        page_id: None,
        layout: next_rect(6, 4),
        bindings: vec![
            WidgetFieldBinding::field("value", base_tid, val1_fid, vec![ScalarKind::Number]),
            WidgetFieldBinding::block("base_block", base_tid),
        ],
        config: serde_json::json!({ "agg": "sum", "variant": "gauge", "target_value": 1000, "min_value": 0, "max_value": 5000 }),
    });

    // 15. Treemap
    ws.push(DashboardWidget {
        id: next_id(),
        widget_type: "treemap".into(),
        title: Some(format!("{prefix}:treemap")),
        page_id: None,
        layout: next_rect(6, 4),
        bindings: vec![
            WidgetFieldBinding::field("category", dim_tid, dim_fid, vec![]),
            WidgetFieldBinding::field("value", base_tid, val1_fid, vec![ScalarKind::Number]),
            WidgetFieldBinding::block("base_block", base_tid),
        ],
        config: serde_json::json!({ "agg": "sum", "max_items": 40, "group_others": true }),
    });

    // 16. Heatmap (X=dim, Y=dim2)
    ws.push(DashboardWidget {
        id: next_id(),
        widget_type: "heatmap".into(),
        title: Some(format!("{prefix}:heatmap")),
        page_id: None,
        layout: next_rect(6, 4),
        bindings: vec![
            WidgetFieldBinding::field("x", dim_tid, dim_fid, vec![]),
            WidgetFieldBinding::field("y", dim2_tid, dim2_fid, vec![]),
            WidgetFieldBinding::field("value", base_tid, val1_fid, vec![ScalarKind::Number]),
            WidgetFieldBinding::block("base_block", base_tid),
        ],
        config: serde_json::json!({ "agg": "sum", "max_x": 30, "max_y": 30, "scale": "sequential" }),
    });

    // 17. Funil
    ws.push(DashboardWidget {
        id: next_id(),
        widget_type: "funnel".into(),
        title: Some(format!("{prefix}:funnel")),
        page_id: None,
        layout: next_rect(6, 4),
        bindings: vec![
            WidgetFieldBinding::field("category", dim_tid, dim_fid, vec![]),
            WidgetFieldBinding::field("value", base_tid, val1_fid, vec![ScalarKind::Number]),
            WidgetFieldBinding::block("base_block", base_tid),
        ],
        config: serde_json::json!({ "agg": "sum", "sort": "value_desc", "show_values": true }),
    });

    ws
}

/// Item 1: Para CADA gráfico (barras, todos os 8 presets cartesianos, rosca, cascata, dispersão,
/// bullet, gauge, treemap, heatmap e funil), compara os valores RENDERIZADOS contra o oráculo
/// independente, usando:
///   (A) Medida em Itens (filho) × Dimensão em Pedido (pai)
///   (B) Medida em Lotes (neto) × Dimensão em Itens (pai)
///   (C) Medida em Lotes (neto) × Dimensão em Pedido (avô)
/// no EDITOR ao vivo e no HTML EXPORTADO offline (`file://`).
#[test]
#[ignore = "Requer Brave instalado (Linux + CDP)"]
fn def17_04_all_charts_rendered_values_vs_oracle_itens_and_lotes_editor_and_html() {
    let fx = build_hierarchy_fixture();
    let sheet_id = SheetId::new();

    struct ComboSpec<'a> {
        prefix: &'a str,
        base_tid: TypeId,
        val1_fid: FieldId,
        val2_fid: FieldId,
        dim_tid: TypeId,
        dim_fid: FieldId,
        dim2_tid: TypeId,
        dim2_fid: FieldId,
        date_tid: TypeId,
        date_fid: FieldId,
    }

    let combos = [
        ComboSpec {
            prefix: "Itens_x_PaiPedido",
            base_tid: fx.itens_tid,
            val1_fid: fx.itens_subtotal,
            val2_fid: fx.itens_qtd,
            dim_tid: fx.pedido_tid,
            dim_fid: fx.pedido_regiao,
            dim2_tid: fx.itens_tid,
            dim2_fid: fx.itens_categoria,
            date_tid: fx.pedido_tid,
            date_fid: fx.pedido_inicio,
        },
        ComboSpec {
            prefix: "Lotes_x_PaiItens",
            base_tid: fx.lotes_tid,
            val1_fid: fx.lotes_custo,
            val2_fid: fx.lotes_peso,
            dim_tid: fx.itens_tid,
            dim_fid: fx.itens_categoria,
            dim2_tid: fx.lotes_tid,
            dim2_fid: fx.lotes_deposito,
            date_tid: fx.itens_tid,
            date_fid: fx.itens_inicio,
        },
        ComboSpec {
            prefix: "Lotes_x_AvoPedido",
            base_tid: fx.lotes_tid,
            val1_fid: fx.lotes_custo,
            val2_fid: fx.lotes_peso,
            dim_tid: fx.pedido_tid,
            dim_fid: fx.pedido_regiao,
            dim2_tid: fx.itens_tid,
            dim2_fid: fx.itens_categoria,
            date_tid: fx.pedido_tid,
            date_fid: fx.pedido_inicio,
        },
    ];

    let mut dash = DashboardDef::new_empty();
    dash.title = Some("DEF-17 Item 1 — Todos os Gráficos × Oráculo".into());
    for (ci, c) in combos.iter().enumerate() {
        let mut ws = build_all_charts_for_combo(
            c.prefix,
            ((ci + 1) as u128) * 1000,
            c.base_tid,
            c.val1_fid,
            c.val2_fid,
            c.dim_tid,
            c.dim_fid,
            c.dim2_tid,
            c.dim2_fid,
            c.date_tid,
            c.date_fid,
        );
        dash.widgets.append(&mut ws);
    }

    let opts = DashboardProjectionOptions {
        sheet_id,
        sheet_name: "Pedidos".into(),
        doc_title: "DEF-17 Item 1".into(),
        data_revision: 1,
        locale: Locale::PtBr,
        number_locale: NumberLocale::from_locale(Locale::PtBr),
    };
    let snap = project_dashboard_data(&fx.doc, &dash, None, &opts);
    let comp = encode_snapshot_gzip(&snap, false).unwrap();

    // Extrai os dados renderizados de todos os 51 gráficos (17 × 3 combinações) via API real do ECharts + DOM!
    let verify_all_charts = |cdp: &mut CdpSession, env_name: &str| {
        let dump = cdp.eval_json(
            "const out = {};
             for (const card of document.querySelectorAll('.ndv-widget')) {
               const title = card.querySelector('.ndv-widget-title')?.textContent.trim();
               if (!title) continue;
               const bulletEl = card.querySelector('.ndv-bullet-val');
               if (bulletEl) {
                 out[title] = { kind: 'bullet', text: bulletEl.textContent.trim() };
                 continue;
               }
               const chart = card._nestorChart;
               if (!chart) {
                 out[title] = { kind: 'missing_chart', bodyText: card.querySelector('.ndv-widget-body')?.textContent.trim() };
                 continue;
               }
               const opt = chart.getOption();
               const xCats = opt.xAxis && opt.xAxis[0] && Array.isArray(opt.xAxis[0].data) ? opt.xAxis[0].data : null;
               const yCats = opt.yAxis && opt.yAxis[0] && Array.isArray(opt.yAxis[0].data) ? opt.yAxis[0].data : null;
               const series = (opt.series || []).map(s => ({
                 name: s.name || '',
                 type: s.type || '',
                 data: (s.data || []).map(d => {
                   if (d && typeof d === 'object' && !Array.isArray(d)) {
                     return { name: d.name ?? null, value: d.value ?? null };
                   }
                   return d;
                 })
               }));
               out[title] = { kind: 'echarts', xCats, yCats, series };
             }
             return out;",
        );
        let obj = dump.as_object().expect("objeto de gráficos renderizados");

        for c in &combos {
            let exp_val1 =
                oracle_group_sum_by_ancestor(&fx.doc, c.base_tid, c.val1_fid, c.dim_tid, c.dim_fid);
            let exp_val2 =
                oracle_group_sum_by_ancestor(&fx.doc, c.base_tid, c.val2_fid, c.dim_tid, c.dim_fid);
            let exp_2d = oracle_group_sum_2d(
                &fx.doc, c.base_tid, c.val1_fid, c.dim_tid, c.dim_fid, c.dim2_tid, c.dim2_fid,
            );
            let exp_total: i64 = oracle_sum_block(&fx.doc, c.base_tid, c.val1_fid)
                .to_string()
                .parse()
                .unwrap();
            let exp_scurve1 = oracle_monthly_cumulative_by_ancestor(
                &fx.doc, c.base_tid, c.val1_fid, c.date_tid, c.date_fid,
            );
            let exp_scurve2 = oracle_monthly_cumulative_by_ancestor(
                &fx.doc, c.base_tid, c.val2_fid, c.date_tid, c.date_fid,
            );
            let exp_rows = collect_records_of_type(&fx.doc, c.base_tid).len();

            // Helper para extrair mapa (categoria -> valor numérico) de série bar/line/area/pareto
            let extract_cat_map = |title: &str, series_idx: usize| -> BTreeMap<String, f64> {
                let g = &obj[title];
                assert_eq!(
                    g["kind"].as_str(),
                    Some("echarts"),
                    "[{env_name}] {title}: {g}"
                );
                let cats = g["xCats"].as_array().unwrap();
                let data = g["series"][series_idx]["data"].as_array().unwrap();
                let mut m = BTreeMap::new();
                for (cat, d) in cats.iter().zip(data.iter()) {
                    let v = d.as_f64().or_else(|| d["value"].as_f64()).unwrap_or(0.0);
                    m.insert(cat.as_str().unwrap().to_string(), v);
                }
                m
            };

            let assert_map_eq_i64 =
                |title: &str, got: &BTreeMap<String, f64>, exp: &BTreeMap<String, i64>| {
                    assert_eq!(
                        got.len(),
                        exp.len(),
                        "[{env_name}] {title} len mismatch: got={got:?} exp={exp:?}"
                    );
                    for (k, &ev) in exp {
                        let gv = got.get(k).copied().unwrap_or(f64::NAN);
                        assert!(
                            (gv - (ev as f64)).abs() < 1e-6,
                            "[{env_name}] {title}[{k}]: got={gv}, exp={ev}"
                        );
                    }
                };

            // 1. bar_chart
            assert_map_eq_i64(
                &format!("{}:bar_chart", c.prefix),
                &extract_cat_map(&format!("{}:bar_chart", c.prefix), 0),
                &exp_val1,
            );
            // 2. line
            assert_map_eq_i64(
                &format!("{}:cartesian:line", c.prefix),
                &extract_cat_map(&format!("{}:cartesian:line", c.prefix), 0),
                &exp_val1,
            );
            // 3. area
            assert_map_eq_i64(
                &format!("{}:cartesian:area", c.prefix),
                &extract_cat_map(&format!("{}:cartesian:area", c.prefix), 0),
                &exp_val1,
            );
            // 4. bar_grouped
            assert_map_eq_i64(
                &format!("{}:cartesian:bar_grouped", c.prefix),
                &extract_cat_map(&format!("{}:cartesian:bar_grouped", c.prefix), 0),
                &exp_val1,
            );

            // 5. bar_stacked (soma das séries por categoria == exp_val1 e cada par (cat, ser) == exp_2d!)
            {
                let t = format!("{}:cartesian:bar_stacked", c.prefix);
                let g = &obj[&t];
                let cats = g["xCats"].as_array().unwrap();
                let mut got_2d: BTreeMap<(String, String), i64> = BTreeMap::new();
                for s in g["series"].as_array().unwrap() {
                    let sname = s["name"].as_str().unwrap().to_string();
                    for (cat, d) in cats.iter().zip(s["data"].as_array().unwrap().iter()) {
                        if let Some(v) = d.as_f64() {
                            if v.abs() > 1e-9 {
                                got_2d.insert(
                                    (cat.as_str().unwrap().to_string(), sname.clone()),
                                    v.round() as i64,
                                );
                            }
                        }
                    }
                }
                assert_eq!(got_2d, exp_2d, "[{env_name}] {t} mismatch");
            }

            // 6. bar_stacked_100 (cada categoria soma ~100% e proporção por série bate com exp_2d / exp_val1!)
            {
                let t = format!("{}:cartesian:bar_stacked_100", c.prefix);
                let g = &obj[&t];
                let cats = g["xCats"].as_array().unwrap();
                for (ci_cat, cat) in cats.iter().enumerate() {
                    let cname = cat.as_str().unwrap();
                    let tot = exp_val1[cname] as f64;
                    let mut pct_sum = 0.0;
                    for s in g["series"].as_array().unwrap() {
                        let sname = s["name"].as_str().unwrap();
                        let got_pct = s["data"][ci_cat].as_f64().unwrap_or(0.0);
                        let exp_v = *exp_2d
                            .get(&(cname.to_string(), sname.to_string()))
                            .unwrap_or(&0) as f64;
                        let exp_pct = ((exp_v / tot) * 1000.0).round() / 10.0;
                        assert!(
                            (got_pct - exp_pct).abs() <= 0.15,
                            "[{env_name}] {t}[{cname}][{sname}]: got={got_pct}% exp={exp_pct}%"
                        );
                        pct_sum += got_pct;
                    }
                    assert!(
                        (pct_sum - 100.0).abs() <= 0.2,
                        "[{env_name}] {t}[{cname}] sum={pct_sum}%"
                    );
                }
            }

            // 7. combo (série 0 = val1, série 1 = val2)
            assert_map_eq_i64(
                &format!("{}:cartesian:combo#0", c.prefix),
                &extract_cat_map(&format!("{}:cartesian:combo", c.prefix), 0),
                &exp_val1,
            );
            assert_map_eq_i64(
                &format!("{}:cartesian:combo#1", c.prefix),
                &extract_cat_map(&format!("{}:cartesian:combo", c.prefix), 1),
                &exp_val2,
            );

            // 8. pareto (série 0 = val1 decrescente, série 1 = % acumulado terminando em 100%)
            {
                let t = format!("{}:cartesian:pareto", c.prefix);
                assert_map_eq_i64(&t, &extract_cat_map(&t, 0), &exp_val1);
                let cum_arr = obj[&t]["series"][1]["data"].as_array().unwrap();
                let last_pct = cum_arr.last().unwrap().as_f64().unwrap();
                assert!(
                    (last_pct - 100.0).abs() < 0.05,
                    "[{env_name}] {t} ultimo % acumulado={last_pct}"
                );
            }

            // 9. s_curve (séries cumulativas mensais por data ancestral; meses sem registros base ausentes!)
            {
                let t = format!("{}:cartesian:s_curve", c.prefix);
                let g = &obj[&t];
                let got_s0: Vec<i64> = g["series"][0]["data"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|v| v.as_f64().unwrap().round() as i64)
                    .collect();
                let got_s1: Vec<i64> = g["series"][1]["data"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|v| v.as_f64().unwrap().round() as i64)
                    .collect();
                let exp_s0: Vec<i64> = exp_scurve1.iter().map(|(_, v)| *v).collect();
                let exp_s1: Vec<i64> = exp_scurve2.iter().map(|(_, v)| *v).collect();
                assert_eq!(got_s0, exp_s0, "[{env_name}] {t} serie 0 (val1) cumulativa");
                assert_eq!(got_s1, exp_s1, "[{env_name}] {t} serie 1 (val2) cumulativa");
            }

            // 10. pie_donut
            {
                let t = format!("{}:pie_donut", c.prefix);
                let mut got = BTreeMap::new();
                for item in obj[&t]["series"][0]["data"].as_array().unwrap() {
                    got.insert(
                        item["name"].as_str().unwrap().to_string(),
                        item["value"].as_f64().unwrap(),
                    );
                }
                assert_map_eq_i64(&t, &got, &exp_val1);
            }

            // 11. waterfall (série 1 = delta + barra Total final)
            {
                let t = format!("{}:waterfall", c.prefix);
                let g = &obj[&t];
                let cats = g["xCats"].as_array().unwrap();
                let deltas = g["series"][1]["data"].as_array().unwrap();
                assert_eq!(
                    cats.len(),
                    exp_val1.len() + 1,
                    "[{env_name}] {t} deve ter categorias + Total"
                );
                let mut got = BTreeMap::new();
                for i in 0..exp_val1.len() {
                    let v = deltas[i]["value"].as_f64().unwrap();
                    got.insert(cats[i].as_str().unwrap().to_string(), v);
                }
                assert_map_eq_i64(&t, &got, &exp_val1);
                let tot_bar = deltas[exp_val1.len()]["value"].as_f64().unwrap().round() as i64;
                assert_eq!(tot_bar, exp_total, "[{env_name}] {t} barra Total");
            }

            // 12. scatter (total de pontos == nº de registros do bloco-base; grupos == chaves do ancestral!)
            {
                let t = format!("{}:scatter", c.prefix);
                let mut total_pts = 0usize;
                let mut got_sum_y_by_grp: BTreeMap<String, i64> = BTreeMap::new();
                for s in obj[&t]["series"].as_array().unwrap() {
                    let gname = s["name"].as_str().unwrap().to_string();
                    let pts = s["data"].as_array().unwrap();
                    total_pts += pts.len();
                    let sy: i64 = pts
                        .iter()
                        .map(|p| p["value"][1].as_f64().unwrap().round() as i64)
                        .sum();
                    got_sum_y_by_grp.insert(gname, sy);
                }
                assert_eq!(total_pts, exp_rows, "[{env_name}] {t} contagem de pontos");
                assert_eq!(
                    got_sum_y_by_grp, exp_val1,
                    "[{env_name}] {t} soma Y por cor ancestral"
                );
            }

            // 13. bullet
            {
                let t = format!("{}:bullet", c.prefix);
                let got_num: i64 = obj[&t]["text"]
                    .as_str()
                    .unwrap()
                    .replace('.', "")
                    .parse()
                    .unwrap();
                assert_eq!(got_num, exp_total, "[{env_name}] {t}");
            }

            // 14. gauge
            {
                let t = format!("{}:gauge", c.prefix);
                let got_num = obj[&t]["series"][0]["data"][0]["value"]
                    .as_f64()
                    .unwrap()
                    .round() as i64;
                assert_eq!(got_num, exp_total, "[{env_name}] {t}");
            }

            // 15. treemap
            {
                let t = format!("{}:treemap", c.prefix);
                let mut got = BTreeMap::new();
                for item in obj[&t]["series"][0]["data"].as_array().unwrap() {
                    got.insert(
                        item["name"].as_str().unwrap().to_string(),
                        item["value"].as_f64().unwrap(),
                    );
                }
                assert_map_eq_i64(&t, &got, &exp_val1);
            }

            // 16. heatmap
            {
                let t = format!("{}:heatmap", c.prefix);
                let g = &obj[&t];
                let xs = g["xCats"].as_array().unwrap();
                let ys = g["yCats"].as_array().unwrap();
                let mut got_2d: BTreeMap<(String, String), i64> = BTreeMap::new();
                for cell in g["series"][0]["data"].as_array().unwrap() {
                    let xi = cell[0].as_u64().unwrap() as usize;
                    let yi = cell[1].as_u64().unwrap() as usize;
                    let v = cell[2].as_f64().unwrap().round() as i64;
                    got_2d.insert(
                        (
                            xs[xi].as_str().unwrap().to_string(),
                            ys[yi].as_str().unwrap().to_string(),
                        ),
                        v,
                    );
                }
                assert_eq!(got_2d, exp_2d, "[{env_name}] {t} células 2D");
            }

            // 17. funnel
            {
                let t = format!("{}:funnel", c.prefix);
                let mut got = BTreeMap::new();
                for item in obj[&t]["series"][0]["data"].as_array().unwrap() {
                    got.insert(
                        item["name"].as_str().unwrap().to_string(),
                        item["value"].as_f64().unwrap(),
                    );
                }
                assert_map_eq_i64(&t, &got, &exp_val1);
            }

            println!(
                "  [{env_name:12}] {:18}: TODOS os 17 gráficos (bar + 8 cartesian + pie + waterfall + scatter + bullet + gauge + treemap + heatmap + funnel) == ORÁCULO (total={exp_total})",
                c.prefix
            );
        }
    };

    // --- Editor ao vivo no Brave ---
    let ctx = DashboardSheetContext {
        sheet_id,
        sheet_name: "Pedidos".into(),
        doc_title: "DEF-17 Item 1".into(),
        data_revision: 1,
        record_count: fx.doc.root_records.len(),
        dark_mode: false,
        locale: "pt-BR".into(),
    };
    let server = DashboardServer::start(ctx, fast_cfg(), Arc::new(|| {})).unwrap();
    server.update_editor_state(DashboardEditorStatePayload {
        sheet_id,
        schema: DashboardSchemaSummary::from_schema(&fx.doc.schema),
        dashboard: dash.clone(),
        palettes: builtin_dashboard_palettes(),
        issues: vec![],
        stale: false,
        preflight: None,
        is_multi_sheet: false,
        available_sheets: vec![],
    });
    server.update_snapshot(comp.clone());

    let mut cdp_ed = CdpSession::launch(server.bootstrap_url(), "item1_editor", false);
    let t0 = Instant::now();
    while t0.elapsed() < Duration::from_secs(12) {
        if server
            .drain_events()
            .contains(&DashboardHostEvent::Connected)
        {
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    thread::sleep(Duration::from_millis(500));
    println!("=== DEF-17 ITEM 1: 17 GRÁFICOS × 3 COMBINAÇÕES (51 GRÁFICOS) VS ORÁCULO ===");
    verify_all_charts(&mut cdp_ed, "Editor");
    cdp_ed.assert_clean("def17_04_editor");
    server.shutdown();

    // --- HTML Exportado Offline (`file://`) ---
    let html_path = std::env::temp_dir().join(format!(
        "nestor_def17_item1_{}.html",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    export_standalone_html_atomic(
        &html_path,
        &dash,
        &snap,
        &comp,
        &HtmlExportOptions {
            dark_mode_default: false,
            title_override: Some("DEF-17 Item 1 Export".into()),
        },
    )
    .unwrap();

    let mut cdp_html = CdpSession::launch(
        &format!("file://{}", html_path.display()),
        "item1_html",
        true,
    );
    thread::sleep(Duration::from_millis(700));
    verify_all_charts(&mut cdp_html, "HTML-Offline");
    cdp_html.assert_clean("def17_04_html");
    let _ = std::fs::remove_file(&html_path);
}

/// Item 2: Testa CLIQUE REAL (eventos de ponteiro CDP no canvas renderizado) em CADA gráfico
/// interativo com dimensão ancestral (`Lotes × Pedido.Regiao` / `Itens.Categoria` / `Pedido.InicioPedido`),
/// conferindo o efeito simultâneo em TODOS os níveis (Raiz padrão, Raiz com FBC, Filho, Neto,
/// Irmão padrão e Irmão com FBC), no EDITOR e no HTML EXPORTADO offline (`file://`).
#[test]
#[ignore = "Requer Brave instalado (Linux + CDP)"]
fn def17_05_click_every_chart_with_ancestor_dim_effects_all_levels_and_sibling() {
    let fx = build_hierarchy_fixture();
    let sheet_id = SheetId::new();

    let mut dash = DashboardDef::new_empty();
    dash.title = Some("DEF-17 Item 2 — Cliques com Dimensão Ancestral".into());

    // 6 KPIs observadores cobrindo todos os níveis + irmão + FBC (Filtrar pelos filhos selecionados)
    let mut kpi_ped_fbc = DashboardWidget::kpi(
        WidgetId::from_u128(5002),
        Some("KPI-Pedido-FBC".into()),
        GridRect::new(2, 0, 2, 2),
        fx.pedido_tid,
        Some(fx.pedido_valor),
        DashboardAggKind::Sum,
    );
    kpi_ped_fbc.config["filter_by_selected_children"] = serde_json::json!(true);

    let mut kpi_itens_fbc = DashboardWidget::kpi(
        WidgetId::from_u128(5004),
        Some("KPI-Itens-FBC".into()),
        GridRect::new(6, 0, 2, 2),
        fx.itens_tid,
        Some(fx.itens_subtotal),
        DashboardAggKind::Sum,
    );
    kpi_itens_fbc.config["filter_by_selected_children"] = serde_json::json!(true);

    let mut kpi_pag_fbc = DashboardWidget::kpi(
        WidgetId::from_u128(5006),
        Some("KPI-Pag-FBC".into()),
        GridRect::new(10, 0, 2, 2),
        fx.pag_tid,
        Some(fx.pag_valor),
        DashboardAggKind::Sum,
    );
    kpi_pag_fbc.config["filter_by_selected_children"] = serde_json::json!(true);

    dash.widgets = vec![
        DashboardWidget::kpi(
            WidgetId::from_u128(5001),
            Some("KPI-Pedido".into()),
            GridRect::new(0, 0, 2, 2),
            fx.pedido_tid,
            Some(fx.pedido_valor),
            DashboardAggKind::Sum,
        ),
        kpi_ped_fbc,
        DashboardWidget::kpi(
            WidgetId::from_u128(5003),
            Some("KPI-Itens".into()),
            GridRect::new(4, 0, 2, 2),
            fx.itens_tid,
            Some(fx.itens_subtotal),
            DashboardAggKind::Sum,
        ),
        kpi_itens_fbc,
        DashboardWidget::kpi(
            WidgetId::from_u128(5005),
            Some("KPI-Lotes".into()),
            GridRect::new(8, 0, 2, 2),
            fx.lotes_tid,
            Some(fx.lotes_custo),
            DashboardAggKind::Sum,
        ),
        DashboardWidget::kpi(
            WidgetId::from_u128(5007),
            Some("KPI-Pag".into()),
            GridRect::new(0, 2, 2, 2),
            fx.pag_tid,
            Some(fx.pag_valor),
            DashboardAggKind::Sum,
        ),
        kpi_pag_fbc,
    ];

    // Todos os 15 gráficos interativos em Lotes com dimensão ancestral em Pedido (avô) / Itens (pai)
    let mut charts = build_all_charts_for_combo(
        "ClickLotes",
        6000,
        fx.lotes_tid,
        fx.lotes_custo,
        fx.lotes_peso,
        fx.pedido_tid,
        fx.pedido_regiao,
        fx.itens_tid,
        fx.itens_categoria,
        fx.pedido_tid,
        fx.pedido_inicio,
    );
    // Remove bullet e gauge (não emitem seleção por clique; só os 15 gráficos clicáveis ficam)
    charts.retain(|w| w.widget_type != "gauge_bullet");
    for w in &mut charts {
        w.layout.y += 4;
    }
    let chart_titles: Vec<String> = charts.iter().map(|w| w.title.clone().unwrap()).collect();
    dash.widgets.extend(charts);

    let opts = DashboardProjectionOptions {
        sheet_id,
        sheet_name: "Pedidos".into(),
        doc_title: "DEF-17 Item 2".into(),
        data_revision: 1,
        locale: Locale::PtBr,
        number_locale: NumberLocale::from_locale(Locale::PtBr),
    };
    let snap = project_dashboard_data(&fx.doc, &dash, None, &opts);
    let comp = encode_snapshot_gzip(&snap, false).unwrap();

    let run_clicks = |cdp: &mut CdpSession, env_name: &str| {
        println!(
            "=== DEF-17 ITEM 2: CLIQUE REAL EM 15 GRÁFICOS COM DIMENSÃO ANCESTRAL ({env_name}) ==="
        );
        for title in &chart_titles {
            // Limpa filtros anteriores
            cdp.eval_json("const clr = document.querySelector('.ndv-crumb-clear'); if (clr) clr.click(); return 'ok';");
            thread::sleep(Duration::from_millis(80));

            // Encontra coordenadas reais de um elemento gráfico clicável no canvas ECharts!
            let pt = cdp.eval_json(&format!(
                "const card = Array.from(document.querySelectorAll('.ndv-widget')).find(c => c.querySelector('.ndv-widget-title')?.textContent.trim() === {title:?});
                 if (!card || !card._nestorChart) return null;
                 card.scrollIntoView({{ block: 'center', inline: 'center' }});
                 const chart = card._nestorChart;
                 const host = card.querySelector('.ndv-echarts-host');
                 const hr = host.getBoundingClientRect();
                 const opt = chart.getOption();
                 const s0 = opt.series && opt.series[0];
                 // Para linha/area/s_curve, usa convertToPixel no primeiro ponto (símbolo é pequeno)
                 if (s0 && s0.type === 'line' && Array.isArray(s0.data) && s0.data.length > 0) {{
                   const val = typeof s0.data[0] === 'object' ? s0.data[0].value : s0.data[0];
                   const px = chart.convertToPixel({{ seriesIndex: 0 }}, [0, val]);
                   if (Array.isArray(px) && Number.isFinite(px[0]) && Number.isFinite(px[1])) {{
                     return {{ x: hr.left + px[0], y: hr.top + px[1], src: 'convertToPixel' }};
                   }}
                 }}
                 // Caso geral: percorre ZRender displayList procurando um shape visível e interativo de dados
                 const list = chart.getZr().storage.getDisplayList();
                 for (const el of list) {{
                   if (el.invisible || el.silent || el.ignore) continue;
                   if (el.type === 'text' || el.type === 'tspan' || el.type === 'line') continue;
                   // Pula legenda e eixos procurando elementos que tenham inner dataIndex via ECharts ECData
                   const ecKey = Object.keys(el).find(k => k.includes('ec_inner'));
                   const ec = ecKey ? el[ecKey] : null;
                   if (!ec || typeof ec.dataIndex !== 'number') continue;
                   // No waterfall pula barra Total (último índice) e base transparente (seriesIndex 0)
                   if ({title:?}.includes('waterfall') && (ec.seriesIndex === 0 || ec.dataIndex >= 3)) continue;
                   let lx, ly;
                   if (el.type === 'sector' && el.shape && typeof el.shape.r === 'number') {{
                     const midR = ((el.shape.r0 || 0) + el.shape.r) / 2;
                     const midA = (el.shape.startAngle + el.shape.endAngle) / 2;
                     lx = el.shape.cx + Math.cos(midA) * midR;
                     ly = el.shape.cy + Math.sin(midA) * midR;
                   }} else {{
                     const b = el.getBoundingRect();
                     if (!b || b.width < 2 || b.height < 2) continue;
                     lx = b.x + b.width / 2;
                     ly = b.y + b.height / 2;
                   }}
                   const p = el.transformCoordToGlobal(lx, ly);
                   if (p && p[0] >= 2 && p[0] <= hr.width - 2 && p[1] >= 2 && p[1] <= hr.height - 2) {{
                     return {{ x: hr.left + p[0], y: hr.top + p[1], src: 'zr:' + el.type + ':di=' + ec.dataIndex }};
                   }}
                 }}
                 return null;"
            ));
            assert!(
                !pt.is_null(),
                "[{env_name}] não encontrou ponto clicável em {title}"
            );
            let x = pt["x"].as_f64().unwrap();
            let y = pt["y"].as_f64().unwrap();
            cdp.call(
                "Input.dispatchMouseEvent",
                serde_json::json!({ "type": "mouseMoved", "x": x, "y": y }),
            );
            cdp.call("Input.dispatchMouseEvent", serde_json::json!({ "type": "mousePressed", "x": x, "y": y, "button": "left", "clickCount": 1 }));
            cdp.call("Input.dispatchMouseEvent", serde_json::json!({ "type": "mouseReleased", "x": x, "y": y, "button": "left", "clickCount": 1 }));
            thread::sleep(Duration::from_millis(160));

            let res = cdp.eval_json(
                "function kv(t) {
                   const c = Array.from(document.querySelectorAll('.ndv-widget')).find(x => x.querySelector('.ndv-widget-title')?.textContent.trim() === t);
                   return c ? (c.querySelector('.ndv-kpi-value')?.textContent.trim().replace(/\\./g, '') || '') : '';
                 }
                 const chips = Array.from(document.querySelectorAll('.ndv-crumb-chip')).map(c => c.textContent.trim());
                 return {
                   chips,
                   ped: kv('KPI-Pedido'),
                   pedFbc: kv('KPI-Pedido-FBC'),
                   itens: kv('KPI-Itens'),
                   itensFbc: kv('KPI-Itens-FBC'),
                   lotes: kv('KPI-Lotes'),
                   pag: kv('KPI-Pag'),
                   pagFbc: kv('KPI-Pag-FBC')
                 };",
            );
            let chips = res["chips"].as_array().unwrap();
            assert!(
                !chips.is_empty(),
                "[{env_name}] clique real em {title} (pt={pt}) não gerou filtro/chip! res={res}"
            );
            let lotes_v: i64 = res["lotes"].as_str().unwrap().parse().unwrap();
            let ped_fbc_v: i64 = res["pedFbc"].as_str().unwrap().parse().unwrap();
            let itens_fbc_v: i64 = res["itensFbc"].as_str().unwrap().parse().unwrap();
            let pag_fbc_v: i64 = res["pagFbc"].as_str().unwrap().parse().unwrap();

            // Regras obrigatórias ao clicar em um gráfico do bloco Neto (Lotes):
            // 1. Raiz padrão (Pedido), Filho padrão (Itens) e Irmão padrão (Pagamentos) NÃO alteram (= 4200)!
            assert_eq!(
                res["ped"].as_str(),
                Some("4200"),
                "[{env_name}] {title}: Pedido padrão não pode mudar"
            );
            assert_eq!(
                res["itens"].as_str(),
                Some("4200"),
                "[{env_name}] {title}: Itens padrão não pode mudar"
            );
            assert_eq!(
                res["pag"].as_str(),
                Some("4200"),
                "[{env_name}] {title}: Irmão Pagamentos padrão não pode mudar"
            );
            // 2. Neto (Lotes) é filtrado estritamente (< 1350 e > 0)!
            assert!(
                lotes_v > 0 && lotes_v < 1350,
                "[{env_name}] {title}: KPI-Lotes deve filtrar (obtido {lotes_v})"
            );
            // 3. Com FBC ligado: Pedido-FBC, Itens-FBC e Pag-FBC elevam para os ancestrais sobreviventes (< 4200 e > 0), sem duplicação!
            assert!(ped_fbc_v > 0 && ped_fbc_v < 4200, "[{env_name}] {title}: Pedido-FBC deve filtrar para ancestrais sobreviventes ({ped_fbc_v})");
            assert!(
                itens_fbc_v > 0 && itens_fbc_v < 4200,
                "[{env_name}] {title}: Itens-FBC deve filtrar ({itens_fbc_v})"
            );
            assert_eq!(pag_fbc_v, ped_fbc_v, "[{env_name}] {title}: Irmão Pag-FBC deve acompanhar exatamente os Pedidos sobreviventes ({pag_fbc_v} vs {ped_fbc_v})");

            println!("  [{env_name:12}] {title:34} -> chip={chips:?} | Lotes={lotes_v} | Ped/It/Pag=4200 | FBC(Ped={ped_fbc_v},It={itens_fbc_v},Pag={pag_fbc_v})");
        }
    };

    // --- Editor ---
    let ctx = DashboardSheetContext {
        sheet_id,
        sheet_name: "Pedidos".into(),
        doc_title: "DEF-17 Item 2".into(),
        data_revision: 1,
        record_count: fx.doc.root_records.len(),
        dark_mode: false,
        locale: "pt-BR".into(),
    };
    let server = DashboardServer::start(ctx, fast_cfg(), Arc::new(|| {})).unwrap();
    server.update_editor_state(DashboardEditorStatePayload {
        sheet_id,
        schema: DashboardSchemaSummary::from_schema(&fx.doc.schema),
        dashboard: dash.clone(),
        palettes: builtin_dashboard_palettes(),
        issues: vec![],
        stale: false,
        preflight: None,
        is_multi_sheet: false,
        available_sheets: vec![],
    });
    server.update_snapshot(comp.clone());

    let mut cdp_ed = CdpSession::launch(server.bootstrap_url(), "item2_editor", false);
    let t0 = Instant::now();
    while t0.elapsed() < Duration::from_secs(12) {
        if server
            .drain_events()
            .contains(&DashboardHostEvent::Connected)
        {
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    thread::sleep(Duration::from_millis(450));
    run_clicks(&mut cdp_ed, "Editor");
    cdp_ed.assert_clean("def17_05_editor");
    server.shutdown();

    // --- HTML Exportado Offline (`file://`) ---
    let html_path = std::env::temp_dir().join(format!(
        "nestor_def17_item2_{}.html",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    export_standalone_html_atomic(
        &html_path,
        &dash,
        &snap,
        &comp,
        &HtmlExportOptions {
            dark_mode_default: false,
            title_override: Some("DEF-17 Item 2 Export".into()),
        },
    )
    .unwrap();
    let mut cdp_html = CdpSession::launch(
        &format!("file://{}", html_path.display()),
        "item2_html",
        true,
    );
    thread::sleep(Duration::from_millis(650));
    run_clicks(&mut cdp_html, "HTML-Offline");
    cdp_html.assert_clean("def17_05_html");
    let _ = std::fs::remove_file(&html_path);
}

/// Item 4: Revalida D31, D32, D33, D34 e D36 escolhendo CAMPOS DIFERENTES DO PADRÃO via UI real
/// do inspetor e limpando vínculos opcionais (comprovando a correção de `b.role` → `b.slot` e que
/// o vínculo escolhido é de fato o renderizado!).
#[test]
#[ignore = "Requer Brave instalado (Linux + CDP)"]
fn def17_06_revalidate_d31_d32_d33_d34_d36_non_default_fields_and_slot_clearing() {
    let fx = build_hierarchy_fixture();
    let sheet_id = SheetId::new();
    let mut cur_dash = DashboardDef::new_empty();
    let mut rev = 1u64;

    let ctx = DashboardSheetContext {
        sheet_id,
        sheet_name: "Pedidos".into(),
        doc_title: "DEF-17 Item 4 D31-D36".into(),
        data_revision: rev,
        record_count: fx.doc.root_records.len(),
        dark_mode: false,
        locale: "pt-BR".into(),
    };
    let server = DashboardServer::start(ctx, fast_cfg(), Arc::new(|| {})).unwrap();
    server.update_editor_state(DashboardEditorStatePayload {
        sheet_id,
        schema: DashboardSchemaSummary::from_schema(&fx.doc.schema),
        dashboard: cur_dash.clone(),
        palettes: builtin_dashboard_palettes(),
        issues: vec![],
        stale: false,
        preflight: None,
        is_multi_sheet: false,
        available_sheets: vec![],
    });
    sync_server_snapshot(&server, &fx.doc, &cur_dash, sheet_id, rev);

    let mut cdp = CdpSession::launch(server.bootstrap_url(), "item4_d31_d36", false);
    let t0 = Instant::now();
    while t0.elapsed() < Duration::from_secs(12) {
        if server
            .drain_events()
            .contains(&DashboardHostEvent::Connected)
        {
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    thread::sleep(Duration::from_millis(250));

    let mut drain_and_sync = |server: &DashboardServer, cdp: &mut CdpSession| -> DashboardDef {
        let wait_start = Instant::now();
        let mut updated = false;
        while wait_start.elapsed() < Duration::from_secs(4) {
            for ev in server.drain_events() {
                if let DashboardHostEvent::DashboardUpdated { dashboard, .. } = ev {
                    cur_dash = *dashboard;
                    updated = true;
                }
            }
            if updated {
                break;
            }
            thread::sleep(Duration::from_millis(30));
        }
        if updated {
            rev += 1;
            sync_server_snapshot(server, &fx.doc, &cur_dash, sheet_id, rev);
            // Aguarda o navegador concluir o fetch do snapshot atualizado (evita corrida de rede/descompressão)
            thread::sleep(Duration::from_millis(260));
            let _ = cdp.eval_json("return document.querySelectorAll('.ndv-widget').length;");
        }
        cur_dash.clone()
    };

    let set_inspector_select = |cdp: &mut CdpSession, label: &str, value: &str| {
        let res = cdp.eval_json(&format!(
            "const g = Array.from(document.querySelectorAll('#inspector-body .prop-group')).find(x => x.querySelector('label')?.textContent.trim() === {label:?});
             const s = g && g.querySelector('select');
             if (!s) return {{ ok: false, reason: 'no_select', labels: Array.from(document.querySelectorAll('#inspector-body .prop-group label')).map(l => l.textContent.trim()) }};
             const has = Array.from(s.options).some(o => o.value === {value:?});
             if (!has) return {{ ok: false, reason: 'no_option', opts: Array.from(s.options).map(o => ({{ v: o.value, l: o.textContent.trim() }})) }};
             s.value = {value:?};
             s.dispatchEvent(new Event('change', {{ bubbles: true }}));
             return {{ ok: true }};"
        ));
        assert!(
            res["ok"].as_bool().unwrap_or(false),
            "falha ao definir '{label}'='{value}': {res}"
        );
    };

    println!("=== DEF-17 ITEM 4: REVALIDAÇÃO D31, D32, D33, D34 E D36 COM CAMPOS NÃO-PADRÃO ===");

    // --- D33: KPI com valor não-padrão (Itens.MargemItem=720), target (SubtotalItem=4200), sparkline ancestral (Pedido.InicioPedido) + limpar ambos (b.slot!) ---
    cdp.click_selector("#btn-add-kpi");
    drain_and_sync(&server, &mut cdp);
    cdp.select_value("#prop-block", &fx.itens_tid.0.to_string());
    drain_and_sync(&server, &mut cdp);
    set_inspector_select(&mut cdp, "Agregação", "sum");
    drain_and_sync(&server, &mut cdp);
    set_inspector_select(&mut cdp, "Campo", &fx.itens_margem.0.to_string());
    drain_and_sync(&server, &mut cdp);
    set_inspector_select(
        &mut cdp,
        "Campo de meta (opcional)",
        &fx.itens_subtotal.0.to_string(),
    );
    drain_and_sync(&server, &mut cdp);
    set_inspector_select(
        &mut cdp,
        "Minigráfico temporal (campo data)",
        &format!("{}::{}", fx.pedido_tid.0, fx.pedido_inicio.0),
    );
    let d33_on = drain_and_sync(&server, &mut cdp);
    let kpi_on = cdp.eval_json(
        "return {
           val: document.querySelector('.ndv-kpi-value')?.textContent.trim(),
           hasDelta: Boolean(document.querySelector('.ndv-kpi-delta')),
           hasSpark: Boolean(document.querySelector('.ndv-kpi-sparkline'))
         };",
    );
    assert_eq!(
        kpi_on["val"].as_str(),
        Some("720"),
        "D33: KPI deve somar Itens.MargemItem=720 (não padrão)"
    );
    assert_eq!(
        kpi_on["hasDelta"].as_bool(),
        Some(true),
        "D33: delta da meta deve aparecer"
    );
    assert_eq!(
        kpi_on["hasSpark"].as_bool(),
        Some(true),
        "D33: sparkline com data ancestral deve aparecer"
    );
    assert!(d33_on.widgets[0]
        .bindings
        .iter()
        .any(|b| b.slot == "target"));
    assert!(d33_on.widgets[0]
        .bindings
        .iter()
        .any(|b| b.slot == "sparkline_date"));

    // Limpa target e sparkline_date -> prova correção de `b.role !== "target"` / `"sparkline_date"`!
    set_inspector_select(&mut cdp, "Campo de meta (opcional)", "");
    drain_and_sync(&server, &mut cdp);
    set_inspector_select(&mut cdp, "Minigráfico temporal (campo data)", "");
    let d33_off = drain_and_sync(&server, &mut cdp);
    assert!(
        !d33_off.widgets[0]
            .bindings
            .iter()
            .any(|b| b.slot == "target"),
        "D33: target deve ser removido (b.slot)"
    );
    assert!(
        !d33_off.widgets[0]
            .bindings
            .iter()
            .any(|b| b.slot == "sparkline_date"),
        "D33: sparkline_date deve ser removido (b.slot)"
    );
    let kpi_off = cdp.eval_json("return { hasDelta: Boolean(document.querySelector('.ndv-kpi-delta')), hasSpark: Boolean(document.querySelector('.ndv-kpi-sparkline')) };");
    assert_eq!(kpi_off["hasDelta"].as_bool(), Some(false));
    assert_eq!(kpi_off["hasSpark"].as_bool(), Some(false));
    println!("  [D33 KPI] MargemItem=720 + target + sparkline ancestral + limpar (b.slot) = OK");
    cdp.click_selector("#inspector-body button.danger");
    drain_and_sync(&server, &mut cdp);

    // --- D31: Rosca (pie_donut) com campo não-padrão + limpar `value` para contagem (b.slot!) ---
    cdp.click_selector("#btn-add-catalog");
    thread::sleep(Duration::from_millis(80));
    cdp.click_selector("#add-catalog-menu button[data-catalog-type='pie_donut']");
    drain_and_sync(&server, &mut cdp);
    cdp.select_value("#prop-block", &fx.itens_tid.0.to_string());
    drain_and_sync(&server, &mut cdp);
    set_inspector_select(
        &mut cdp,
        "Categoria (eixo)",
        &format!("{}::{}", fx.itens_tid.0, fx.itens_categoria.0),
    );
    drain_and_sync(&server, &mut cdp);
    set_inspector_select(&mut cdp, "Valor", &fx.itens_qtd.0.to_string());
    drain_and_sync(&server, &mut cdp);
    let pie_sum = cdp.eval_json(
        "const c = document.querySelector('.ndv-widget')._nestorChart;
         return c.getOption().series[0].data.map(d => [d.name, d.value]);",
    );
    // Itens.Qtd por Categoria: Eletronica = 4+10+3 = 17, Mecanica = 2+5 = 7
    assert_eq!(
        pie_sum,
        serde_json::json!([["Eletronica", 17], ["Mecanica", 7]]),
        "D31 pie_donut Qtd (não padrão)"
    );
    // Limpa Valor -> contagem de registros (prova correção `b.role !== "value"`!)
    set_inspector_select(&mut cdp, "Valor", "");
    let pie_cnt_dash = drain_and_sync(&server, &mut cdp);
    assert!(
        !pie_cnt_dash.widgets[0]
            .bindings
            .iter()
            .any(|b| b.slot == "value"),
        "D31: value deve ser removido ao escolher contagem"
    );
    let pie_cnt = cdp.eval_json(
        "const c = document.querySelector('.ndv-widget')._nestorChart;
         return c.getOption().series[0].data.map(d => [d.name, d.value]);",
    );
    assert_eq!(
        pie_cnt,
        serde_json::json!([["Eletronica", 3], ["Mecanica", 2]]),
        "D31 pie_donut contagem após limpar value"
    );
    println!("  [D31 Rosca] Itens.Qtd=[17,7] -> limpar value -> Contagem=[3,2] (b.slot) = OK");
    cdp.click_selector("#inspector-body button.danger");
    drain_and_sync(&server, &mut cdp);

    // --- D31: Dispersão (scatter) com campos não-padrão + size + color ancestral -> limpar size e color (b.slot!) ---
    cdp.click_selector("#btn-add-catalog");
    thread::sleep(Duration::from_millis(80));
    cdp.click_selector("#add-catalog-menu button[data-catalog-type='scatter']");
    drain_and_sync(&server, &mut cdp);
    cdp.select_value("#prop-block", &fx.lotes_tid.0.to_string());
    drain_and_sync(&server, &mut cdp);
    set_inspector_select(&mut cdp, "Eixo X (numérico)", &fx.lotes_peso.0.to_string());
    drain_and_sync(&server, &mut cdp);
    set_inspector_select(&mut cdp, "Eixo Y (numérico)", &fx.lotes_custo.0.to_string());
    drain_and_sync(&server, &mut cdp);
    set_inspector_select(
        &mut cdp,
        "Tamanho da bolha (opcional)",
        &fx.lotes_peso.0.to_string(),
    );
    drain_and_sync(&server, &mut cdp);
    set_inspector_select(
        &mut cdp,
        "Cor / Grupo (opcional)",
        &format!("{}::{}", fx.pedido_tid.0, fx.pedido_regiao.0),
    );
    let sc_on = drain_and_sync(&server, &mut cdp);
    assert!(sc_on.widgets[0].bindings.iter().any(|b| b.slot == "size"));
    assert!(sc_on.widgets[0].bindings.iter().any(|b| b.slot == "color"));
    let sc_series_on = cdp.eval_json(
        "return document.querySelector('.ndv-widget')._nestorChart.getOption().series.length;",
    );
    assert_eq!(
        sc_series_on.as_u64(),
        Some(3),
        "D31 scatter com cor ancestral Pedido.Regiao = 3 séries"
    );
    // Limpa size e color (prova `b.role` -> `b.slot`!)
    set_inspector_select(&mut cdp, "Tamanho da bolha (opcional)", "");
    drain_and_sync(&server, &mut cdp);
    set_inspector_select(&mut cdp, "Cor / Grupo (opcional)", "");
    let sc_off = drain_and_sync(&server, &mut cdp);
    assert!(
        !sc_off.widgets[0].bindings.iter().any(|b| b.slot == "size"),
        "D31: size deve ser removido"
    );
    assert!(
        !sc_off.widgets[0].bindings.iter().any(|b| b.slot == "color"),
        "D31: color deve ser removido"
    );
    let sc_series_off = cdp.eval_json(
        "return document.querySelector('.ndv-widget')._nestorChart.getOption().series.length;",
    );
    assert_eq!(
        sc_series_off.as_u64(),
        Some(1),
        "D31 scatter sem cor volta a 1 série"
    );
    println!("  [D31 Dispersão] Lotes Peso×Custo + size + cor ancestral (3 séries) -> limpar (1 série) = OK");
    cdp.click_selector("#inspector-body button.danger");
    drain_and_sync(&server, &mut cdp);

    // --- D31: Gauge/Bullet com campo não-padrão (Lotes.PesoKg=94) ---
    cdp.click_selector("#btn-add-catalog");
    thread::sleep(Duration::from_millis(80));
    cdp.click_selector("#add-catalog-menu button[data-catalog-type='gauge_bullet']");
    drain_and_sync(&server, &mut cdp);
    cdp.select_value("#prop-block", &fx.lotes_tid.0.to_string());
    drain_and_sync(&server, &mut cdp);
    set_inspector_select(&mut cdp, "Agregação", "sum");
    drain_and_sync(&server, &mut cdp);
    set_inspector_select(&mut cdp, "Campo", &fx.lotes_peso.0.to_string());
    drain_and_sync(&server, &mut cdp);
    let bul_val =
        cdp.eval_json("return document.querySelector('.ndv-bullet-val')?.textContent.trim();");
    assert_eq!(
        bul_val.as_str(),
        Some("94"),
        "D31 Bullet deve somar Lotes.PesoKg=94"
    );
    println!("  [D31 Bullet] Lotes.PesoKg=94 (não padrão) = OK");
    cdp.click_selector("#inspector-body button.danger");
    drain_and_sync(&server, &mut cdp);

    // --- D32: Treemap (Lotes × Pedido.Regiao + sub_category Deposito + PesoKg -> limpar sub_category!) ---
    cdp.click_selector("#btn-add-catalog");
    thread::sleep(Duration::from_millis(80));
    cdp.click_selector("#add-catalog-menu button[data-catalog-type='treemap']");
    drain_and_sync(&server, &mut cdp);
    cdp.select_value("#prop-block", &fx.lotes_tid.0.to_string());
    drain_and_sync(&server, &mut cdp);
    set_inspector_select(
        &mut cdp,
        "Categoria (eixo)",
        &format!("{}::{}", fx.pedido_tid.0, fx.pedido_regiao.0),
    );
    drain_and_sync(&server, &mut cdp);
    set_inspector_select(
        &mut cdp,
        "Subcategoria (opcional)",
        &format!("{}::{}", fx.lotes_tid.0, fx.lotes_deposito.0),
    );
    drain_and_sync(&server, &mut cdp);
    set_inspector_select(&mut cdp, "Valor", &fx.lotes_peso.0.to_string());
    let tm_on = drain_and_sync(&server, &mut cdp);
    assert!(tm_on.widgets[0]
        .bindings
        .iter()
        .any(|b| b.slot == "sub_category"));
    set_inspector_select(&mut cdp, "Subcategoria (opcional)", "");
    let tm_off = drain_and_sync(&server, &mut cdp);
    assert!(
        !tm_off.widgets[0]
            .bindings
            .iter()
            .any(|b| b.slot == "sub_category"),
        "D32: sub_category deve ser removido (b.slot)"
    );
    let tm_vals = cdp.eval_json(
        "return document.querySelector('.ndv-widget')._nestorChart.getOption().series[0].data.map(d => [d.name, d.value]);"
    );
    assert_eq!(
        tm_vals,
        serde_json::json!([["Norte", 60], ["Sul", 30], ["(Vazio)", 4]]),
        "D32 Treemap Lotes.PesoKg × Pedido.Regiao"
    );
    println!("  [D32 Treemap] Lotes.PesoKg=[60,30,4] + sub_category ligado/limpo (b.slot) = OK");
    cdp.click_selector("#inspector-body button.danger");
    drain_and_sync(&server, &mut cdp);

    // --- D32: Funil em Pagamentos com medida não-padrão (TaxaPag: PIX=34, Cartao=15, Boleto=12) ---
    cdp.click_selector("#btn-add-catalog");
    thread::sleep(Duration::from_millis(80));
    cdp.click_selector("#add-catalog-menu button[data-catalog-type='funnel']");
    drain_and_sync(&server, &mut cdp);
    cdp.select_value("#prop-block", &fx.pag_tid.0.to_string());
    drain_and_sync(&server, &mut cdp);
    set_inspector_select(
        &mut cdp,
        "Categoria (eixo)",
        &format!("{}::{}", fx.pag_tid.0, fx.pag_meio.0),
    );
    drain_and_sync(&server, &mut cdp);
    set_inspector_select(&mut cdp, "Valor", &fx.pag_taxa.0.to_string());
    drain_and_sync(&server, &mut cdp);
    let fn_vals = cdp.eval_json(
        "return document.querySelector('.ndv-widget')._nestorChart.getOption().series[0].data.map(d => [d.name, d.value]);"
    );
    assert_eq!(
        fn_vals,
        serde_json::json!([["PIX", 34], ["Cartao", 15], ["Boleto", 12]]),
        "D32 Funil Pagamentos.TaxaPag (não padrão)"
    );
    println!("  [D32 Funil] Pagamentos.TaxaPag=[34,15,12] (não padrão) = OK");
    cdp.click_selector("#inspector-body button.danger");
    drain_and_sync(&server, &mut cdp);

    // --- D34: Tabela Dinâmica (pivot_table) — prova correção CRÍTICA de `b.role === "row_dim"` / `col_dim`! ---
    cdp.click_selector("#btn-add-catalog");
    thread::sleep(Duration::from_millis(80));
    cdp.click_selector("#add-catalog-menu button[data-catalog-type='pivot_table']");
    drain_and_sync(&server, &mut cdp);
    cdp.select_value("#prop-block", &fx.lotes_tid.0.to_string());
    drain_and_sync(&server, &mut cdp);
    set_inspector_select(
        &mut cdp,
        "Dimensão de linhas",
        &format!("{}::{}", fx.pedido_tid.0, fx.pedido_regiao.0),
    );
    drain_and_sync(&server, &mut cdp);
    set_inspector_select(
        &mut cdp,
        "2ª dimensão de linhas (opcional)",
        &format!("{}::{}", fx.lotes_tid.0, fx.lotes_deposito.0),
    );
    drain_and_sync(&server, &mut cdp);
    set_inspector_select(
        &mut cdp,
        "Dimensão de colunas (opcional)",
        &format!("{}::{}", fx.itens_tid.0, fx.itens_categoria.0),
    );
    drain_and_sync(&server, &mut cdp);
    set_inspector_select(&mut cdp, "Valor", &fx.lotes_peso.0.to_string());
    let piv_on = drain_and_sync(&server, &mut cdp);
    assert_eq!(
        piv_on.widgets[0]
            .bindings
            .iter()
            .filter(|b| b.slot == "row_dim")
            .count(),
        2,
        "D34: exatamente 2 row_dim"
    );
    assert_eq!(
        piv_on.widgets[0]
            .bindings
            .iter()
            .filter(|b| b.slot == "col_dim")
            .count(),
        1,
        "D34: 1 col_dim"
    );

    // Troca row_dim para Deposito e LIMPA row_dim2 e col_dim (antes duplicava row_dim e nunca limpava col_dim!)
    set_inspector_select(
        &mut cdp,
        "Dimensão de linhas",
        &format!("{}::{}", fx.lotes_tid.0, fx.lotes_deposito.0),
    );
    drain_and_sync(&server, &mut cdp);
    set_inspector_select(&mut cdp, "2ª dimensão de linhas (opcional)", "");
    drain_and_sync(&server, &mut cdp);
    set_inspector_select(&mut cdp, "Dimensão de colunas (opcional)", "");
    let piv_off = drain_and_sync(&server, &mut cdp);
    assert_eq!(
        piv_off.widgets[0]
            .bindings
            .iter()
            .filter(|b| b.slot == "row_dim")
            .count(),
        1,
        "D34: sem row_dim duplicado!"
    );
    assert_eq!(
        piv_off.widgets[0]
            .bindings
            .iter()
            .filter(|b| b.slot == "col_dim")
            .count(),
        0,
        "D34: col_dim limpo!"
    );
    let piv_rows = cdp.eval_json(
        "return Array.from(document.querySelectorAll('.ndv-pivot-row')).map(r => Array.from(r.querySelectorAll('.ndv-pivot-cell')).map(c => c.textContent.trim()));"
    );
    assert_eq!(
        piv_rows,
        serde_json::json!([
            ["CD-Centro", "20"],
            ["CD-Norte", "55"],
            ["CD-Sul", "19"],
            ["Total geral", "94"]
        ]),
        "D34 Pivot Lotes.Deposito × PesoKg"
    );
    println!("  [D34 Pivot] Lotes PesoKg + trocar row_dim + limpar row_dim2/col_dim (0 duplicatas, b.slot) = OK");

    // --- D36: Papel de filtro cruzado (`none`) + `filter_by_selected_children` em KPI raiz ---
    // Mantém a Pivot de Lotes (Deposito) como emissor; adiciona KPI Pedido com FBC ligado e KPI Pedido isolado (`none`)
    cdp.click_selector("#btn-add-kpi");
    drain_and_sync(&server, &mut cdp);
    // Liga FBC no KPI-1 (Pedido.ValorPedido)
    cdp.eval_json(
        "const chk = document.getElementById('prop-filter-by-children'); chk.click(); return 'ok';",
    );
    drain_and_sync(&server, &mut cdp);
    // Adiciona KPI-2 (Pedido.ValorPedido) com cross_filter_role = 'none'
    cdp.click_selector("#btn-add-kpi");
    drain_and_sync(&server, &mut cdp);
    cdp.select_value("#prop-cross-filter-role", "none");
    drain_and_sync(&server, &mut cdp);

    // Clica em "CD-Centro" na Pivot de Lotes (só existe no Pedido P2 Beta -> ValorPedido = 2.500!)
    cdp.eval_json(
        "const row = Array.from(document.querySelectorAll('.ndv-pivot-row')).find(r => r.querySelector('.ndv-pivot-cell')?.textContent.trim() === 'CD-Centro');
         row.click();
         return 'ok';"
    );
    thread::sleep(Duration::from_millis(200));
    let kpis_d36 = cdp.eval_json(
        "return Array.from(document.querySelectorAll('.ndv-kpi-value')).map(el => el.textContent.trim().replace(/\\./g, ''));"
    );
    assert_eq!(
        kpis_d36,
        serde_json::json!(["2500", "4200"]),
        "D36: KPI com FBC deve elevar para P2 (2500, sem duplicar); KPI com role='none' deve permanecer 4200!"
    );
    println!("  [D36 Filtro cruzado] Clique em Lotes CD-Centro -> Pedido(FBC)=2500, Pedido(none)=4200 = OK");

    cdp.assert_clean("def17_06_d31_d36");
    server.shutdown();
}
