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

//! Servidor HTTP/1.1 (`httparse`) + WebSocket (`tungstenite`) estritamente em `127.0.0.1:0`.
//!
//! Segurança implementada:
//! - Escuta exclusivamente em `127.0.0.1` com porta aleatória escolhida pelo SO.
//! - Token de inicialização (`bootstrap_token`, 256 bits) **de uso único**, enviado no fragmento
//!   `#bootstrap=...` e trocado via `POST /api/auth/exchange` por `session_token` (256 bits),
//!   permitindo recarregar (`F5`) sem reutilizar o token da URL.
//! - Validação estrita de `Host == 127.0.0.1:<porta>` em todas as requisições e de
//!   `Origin == http://127.0.0.1:<porta>` em `POST` e upgrades `WebSocket`.
//! - Detecção de fechamento exclusivamente pela conexão WebSocket com período de graça (`F5`).

use crate::html_export::DashboardExportPreflight;
use crate::projection::CompressedSnapshot;
use crate::{echarts_bundle_js, ECHARTS_BUNDLE_GZ, EDITOR_CSS, EDITOR_JS, VIEWER_CSS, VIEWER_JS};
use nestor_core::{
    builtin_dashboard_palettes, check_palette_contrast, DashboardDef, DashboardPalette,
    DashboardSchemaIssue, FieldId, ScalarKind, Schema, SheetId, TypeId, DASHBOARD_SCHEMA_VERSION,
};
use nestor_i18n::Locale;
use serde::{Deserialize, Serialize};
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use thiserror::Error;
use tungstenite::handshake::server::{ErrorResponse, Request as WsRequest, Response as WsResponse};
use tungstenite::{Message, WebSocket};

const MAX_HTTP_HEADER_BYTES: usize = 16 * 1024;
const MAX_HTTP_BODY_BYTES: usize = 4 * 1024 * 1024;
const MAX_CONCURRENT_HTTP_WORKERS: usize = 16;

#[derive(Debug, Error)]
pub enum DashboardServerError {
    #[error("falha ao iniciar servidor local em 127.0.0.1: {0}")]
    BindFailed(#[from] io::Error),
    #[error("falha ao gerar token criptográfico de sessão: {0}")]
    EntropyFailed(String),
}

/// Parâmetros temporais do servidor (ajustáveis em testes automatizados).
#[derive(Clone, Debug)]
pub struct DashboardServerConfig {
    /// Tempo máximo aguardando a primeira conexão antes de alertar o usuário com a URL copiável.
    pub initial_connect_timeout: Duration,
    /// Tempo máximo em espera manual antes de encerrar um servidor que nunca recebeu conexão.
    pub manual_open_timeout: Duration,
    /// Intervalo de `Ping` WebSocket enviado pelo servidor.
    pub ping_interval: Duration,
    /// Tempo máximo sem `Pong` antes de considerar a conexão morta.
    pub pong_timeout: Duration,
    /// Período de graça após fechamento do WebSocket para distinguir recarregamento (`F5`) de fechamento.
    pub close_grace_period: Duration,
    /// Tempo máximo para o cliente enviar o quadro inicial `{ "type": "auth" }` após o upgrade WS.
    pub ws_auth_timeout: Duration,
}

impl Default for DashboardServerConfig {
    fn default() -> Self {
        Self {
            initial_connect_timeout: Duration::from_secs(20),
            manual_open_timeout: Duration::from_secs(300),
            ping_interval: Duration::from_secs(5),
            pong_timeout: Duration::from_secs(12),
            close_grace_period: Duration::from_secs(3),
            ws_auth_timeout: Duration::from_secs(2),
        }
    }
}

/// Contexto leve da aba enviado à página na Onda 1.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DashboardSheetContext {
    pub sheet_id: SheetId,
    pub sheet_name: String,
    pub doc_title: String,
    pub data_revision: u64,
    pub record_count: usize,
    pub dark_mode: bool,
    pub locale: String,
}

/// Campo escalar resumido exposto ao editor do navegador para seleção em widgets.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DashboardFieldSchema {
    pub field_id: FieldId,
    pub name: String,
    pub kind: String,
    pub is_calculated: bool,
}

/// Bloco da hierarquia exposto ao editor do navegador.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DashboardBlockSchema {
    pub type_id: TypeId,
    pub name: String,
    pub parent_type_id: Option<TypeId>,
    pub depth: usize,
    pub fields: Vec<DashboardFieldSchema>,
}

/// Resumo do schema da aba de dados vinculada ao dashboard.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DashboardSchemaSummary {
    pub root_type: TypeId,
    pub blocks: Vec<DashboardBlockSchema>,
}

impl DashboardSchemaSummary {
    #[must_use]
    pub fn from_schema(schema: &Schema) -> Self {
        let mut blocks = Vec::new();
        for (tid, _) in schema.preorder_types() {
            let Some(td) = schema.type_def(tid) else {
                continue;
            };
            let parent_type_id = schema.parent_of_type(tid).map(|(p, _)| p);
            let mut depth = 0usize;
            let mut cur = tid;
            while let Some((p, _)) = schema.parent_of_type(cur) {
                depth += 1;
                cur = p;
                if depth > schema.types.len() {
                    break;
                }
            }
            let fields = td
                .scalar_fields()
                .map(|f| {
                    let kind = match f.scalar_kind().unwrap_or(ScalarKind::Text) {
                        ScalarKind::Text => "text",
                        ScalarKind::Number => "number",
                        ScalarKind::Date => "date",
                        ScalarKind::Boolean => "boolean",
                    }
                    .to_string();
                    DashboardFieldSchema {
                        field_id: f.id,
                        name: f.name.clone(),
                        kind,
                        is_calculated: f.is_calculated(),
                    }
                })
                .collect();
            blocks.push(DashboardBlockSchema {
                type_id: tid,
                name: td.name.clone(),
                parent_type_id,
                depth,
                fields,
            });
        }
        Self {
            root_type: schema.root_type,
            blocks,
        }
    }
}

/// Entrada de aba de dados disponível para seleção em um dashboard multi-abas (`SheetKind::Dashboard`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DashboardSheetSchemaEntry {
    pub sheet_id: SheetId,
    pub sheet_name: String,
    pub schema: DashboardSchemaSummary,
}

/// Estado completo do editor (schema, definição do dashboard, problemas e preflight).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DashboardEditorStatePayload {
    pub sheet_id: SheetId,
    pub schema: DashboardSchemaSummary,
    pub dashboard: DashboardDef,
    pub palettes: Vec<DashboardPalette>,
    pub issues: Vec<DashboardSchemaIssue>,
    pub stale: bool,
    pub preflight: Option<DashboardExportPreflight>,
    /// `true` quando o editor está aberto sobre uma aba `SheetKind::Dashboard` (multi-abas).
    #[serde(default)]
    pub is_multi_sheet: bool,
    /// Abas de dados disponíveis para escolha por componente quando `is_multi_sheet == true`.
    #[serde(default)]
    pub available_sheets: Vec<DashboardSheetSchemaEntry>,
}

/// Eventos assíncronos enviados pelo servidor local para a thread principal do Nestor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DashboardHostEvent {
    /// Navegador autenticou via WebSocket (ou reconectou após `F5`).
    Connected,
    /// Primeira conexão não ocorreu dentro do timeout inicial; UI pode exibir endereço copiável.
    ConnectionTimeout,
    /// Mensagem de teste recebida do navegador na Onda 1.
    ClientPing { message: String },
    /// Usuário alterou a definição do dashboard no navegador (Onda 3+).
    DashboardUpdated {
        sheet_id: SheetId,
        dashboard: Box<DashboardDef>,
    },
    /// Usuário alterou a biblioteca pessoal de paletas nas configurações do editor (Onda 5).
    PalettesUpdated { palettes: Vec<DashboardPalette> },
    /// Usuário clicou em "Salvar (.eda)" no editor do navegador.
    SaveRequested,
    /// Usuário confirmou "Exportar HTML" no editor do navegador.
    ExportHtmlRequested,
    /// Página desconectou e não reconectou dentro do período de graça; servidor encerrado.
    ClosedByClient,
}

enum HostCommand {
    UpdateContext(DashboardSheetContext),
    UpdateEditorState(Box<DashboardEditorStatePayload>),
    SetDataStale(bool),
    SnapshotReady {
        revision: u64,
        stale: bool,
        preflight: Option<DashboardExportPreflight>,
    },
    ActionResult {
        action: String,
        ok: bool,
        message: String,
    },
    Focus,
    SheetDeleted,
    Shutdown,
}

#[derive(Deserialize)]
struct ExchangeRequest {
    bootstrap_token: String,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum ClientWsMessage {
    Auth { token: String },
    PingHost { message: String },
    PageClosing,
}

/// Wrapper de stream que reproduz bytes já lidos (cabeçalho HTTP) antes de delegar ao `TcpStream`,
/// permitindo que `httparse` roteie `/ws` e `tungstenite::accept_hdr` execute o handshake completo.
struct PrefixedTcpStream {
    prefix: Vec<u8>,
    offset: usize,
    inner: TcpStream,
}

impl PrefixedTcpStream {
    fn new(prefix: Vec<u8>, inner: TcpStream) -> Self {
        Self {
            prefix,
            offset: 0,
            inner,
        }
    }

    fn inner_ref(&self) -> &TcpStream {
        &self.inner
    }
}

impl Read for PrefixedTcpStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.offset < self.prefix.len() {
            let remaining = &self.prefix[self.offset..];
            let n = remaining.len().min(buf.len());
            buf[..n].copy_from_slice(&remaining[..n]);
            self.offset += n;
            if self.offset >= self.prefix.len() {
                self.prefix.clear();
                self.prefix.shrink_to_fit();
            }
            return Ok(n);
        }
        self.inner.read(buf)
    }
}

impl Write for PrefixedTcpStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.inner.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

struct SharedServerState {
    expected_host: String,
    expected_origin: String,
    bootstrap_token: String,
    bootstrap_consumed: AtomicBool,
    session_token: String,
    context: Mutex<DashboardSheetContext>,
    editor_state: Mutex<Option<DashboardEditorStatePayload>>,
    snapshot: Mutex<Option<CompressedSnapshot>>,
    preflight: Mutex<Option<DashboardExportPreflight>>,
    data_stale: AtomicBool,
    stop_flag: AtomicBool,
    active_http_workers: AtomicUsize,
}

/// Servidor local ativo enquanto o editor de dashboard está aberto.
pub struct DashboardServer {
    addr: SocketAddr,
    bootstrap_url: String,
    shared: Arc<SharedServerState>,
    cmd_tx: mpsc::Sender<HostCommand>,
    event_rx: mpsc::Receiver<DashboardHostEvent>,
    accept_join: Option<JoinHandle<()>>,
    coord_join: Option<JoinHandle<()>>,
}

impl DashboardServer {
    /// Inicia um novo servidor em `127.0.0.1:0`.
    ///
    /// `on_event` é chamado apenas quando um [`DashboardHostEvent`] é enfileirado (ex.:
    /// `ctx.request_repaint()` no `egui`), garantindo zero quadros ociosos em repouso.
    pub fn start(
        initial_context: DashboardSheetContext,
        config: DashboardServerConfig,
        on_event: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<Self, DashboardServerError> {
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let addr = listener.local_addr()?;
        listener.set_nonblocking(true)?;

        let bootstrap_token = generate_hex_token_256()?;
        let session_token = generate_hex_token_256()?;
        let expected_host = format!("127.0.0.1:{}", addr.port());
        let expected_origin = format!("http://{expected_host}");
        let bootstrap_url = format!("{expected_origin}/#bootstrap={bootstrap_token}");

        let shared = Arc::new(SharedServerState {
            expected_host,
            expected_origin,
            bootstrap_token,
            bootstrap_consumed: AtomicBool::new(false),
            session_token,
            context: Mutex::new(initial_context),
            editor_state: Mutex::new(None),
            snapshot: Mutex::new(None),
            preflight: Mutex::new(None),
            data_stale: AtomicBool::new(false),
            stop_flag: AtomicBool::new(false),
            active_http_workers: AtomicUsize::new(0),
        });

        let (cmd_tx, cmd_rx) = mpsc::channel::<HostCommand>();
        let (event_tx, event_rx) = mpsc::channel::<DashboardHostEvent>();
        let (ws_tx, ws_rx) = mpsc::channel::<WebSocket<PrefixedTcpStream>>();

        let shared_accept = Arc::clone(&shared);
        let ws_tx_accept = ws_tx.clone();
        let event_tx_accept = event_tx.clone();
        let on_event_accept = Arc::clone(&on_event);
        let accept_join = thread::Builder::new()
            .name("nestor-dash-http".to_string())
            .spawn(move || {
                run_accept_loop(
                    listener,
                    shared_accept,
                    ws_tx_accept,
                    event_tx_accept,
                    on_event_accept,
                    config.ws_auth_timeout,
                );
            })?;

        let shared_coord = Arc::clone(&shared);
        let coord_join = thread::Builder::new()
            .name("nestor-dash-coord".to_string())
            .spawn(move || {
                run_coordinator_loop(shared_coord, cmd_rx, ws_rx, event_tx, config, on_event);
            })?;

        tracing::info!(
            port = addr.port(),
            "servidor local do dashboard iniciado em 127.0.0.1"
        );

        Ok(Self {
            addr,
            bootstrap_url,
            shared,
            cmd_tx,
            event_rx,
            accept_join: Some(accept_join),
            coord_join: Some(coord_join),
        })
    }

    #[must_use]
    pub const fn local_addr(&self) -> SocketAddr {
        self.addr
    }

    #[must_use]
    pub fn bootstrap_url(&self) -> &str {
        &self.bootstrap_url
    }

    #[must_use]
    pub fn is_stopped(&self) -> bool {
        self.shared.stop_flag.load(Ordering::Acquire)
    }

    #[must_use]
    pub fn has_snapshot(&self) -> bool {
        self.shared
            .snapshot
            .lock()
            .map(|g| g.is_some())
            .unwrap_or(false)
    }

    /// Limpa snapshot, preflight e estado em cache ao alternar o servidor para outra aba,
    /// impedindo que o navegador leia dados da aba anterior durante a transição ou após F5.
    pub fn clear_snapshot(&self) {
        if let Ok(mut guard) = self.shared.snapshot.lock() {
            *guard = None;
        }
        if let Ok(mut guard) = self.shared.preflight.lock() {
            *guard = None;
        }
        if let Ok(mut guard) = self.shared.editor_state.lock() {
            *guard = None;
        }
    }

    /// Atualiza o contexto da aba e notifica o navegador conectado em tempo real.
    pub fn update_context(&self, context: DashboardSheetContext) {
        if let Ok(mut guard) = self.shared.context.lock() {
            *guard = context.clone();
        }
        let _ = self.cmd_tx.send(HostCommand::UpdateContext(context));
    }

    /// Publica um snapshot colunar comprimido em `gzip` para `GET /api/snapshot` e avisa o navegador.
    pub fn update_snapshot(&self, snapshot: CompressedSnapshot) {
        self.update_snapshot_with_preflight(snapshot, None);
    }

    /// Publica snapshot comprimido e diagnóstico de preflight de exportação HTML.
    pub fn update_snapshot_with_preflight(
        &self,
        snapshot: CompressedSnapshot,
        preflight: Option<DashboardExportPreflight>,
    ) {
        let revision = snapshot.revision;
        if let Ok(mut guard) = self.shared.snapshot.lock() {
            *guard = Some(snapshot);
        }
        if let Ok(mut guard) = self.shared.preflight.lock() {
            *guard = preflight.clone();
        }
        if let Ok(mut guard) = self.shared.editor_state.lock() {
            if let Some(st) = guard.as_mut() {
                st.preflight = preflight.clone();
            }
        }
        let stale = self.shared.data_stale.load(Ordering::Acquire);
        let _ = self.cmd_tx.send(HostCommand::SnapshotReady {
            revision,
            stale,
            preflight,
        });
    }

    /// Atualiza o estado estrutural do editor (schema, definição do dashboard e problemas).
    pub fn update_editor_state(&self, mut state: DashboardEditorStatePayload) {
        state.stale = self.shared.data_stale.load(Ordering::Acquire);
        if state.preflight.is_none() {
            if let Ok(guard) = self.shared.preflight.lock() {
                state.preflight = guard.clone();
            }
        }
        if let Ok(mut guard) = self.shared.editor_state.lock() {
            *guard = Some(state.clone());
        }
        let _ = self
            .cmd_tx
            .send(HostCommand::UpdateEditorState(Box::new(state)));
    }

    /// Sinaliza ao navegador se os dados exibidos estão temporariamente desatualizados
    /// enquanto uma nova extração fatiada/compressão está pendente ou em andamento.
    pub fn set_data_stale(&self, stale: bool) {
        let prev = self.shared.data_stale.swap(stale, Ordering::AcqRel);
        if prev != stale {
            if let Ok(mut guard) = self.shared.editor_state.lock() {
                if let Some(st) = guard.as_mut() {
                    st.stale = stale;
                }
            }
            let _ = self.cmd_tx.send(HostCommand::SetDataStale(stale));
        }
    }

    /// Informa resultado de ação iniciada pelo editor (ex.: salvar `.eda` ou exportar `.html`).
    pub fn notify_action_result(
        &self,
        action: impl Into<String>,
        ok: bool,
        message: impl Into<String>,
    ) {
        let _ = self.cmd_tx.send(HostCommand::ActionResult {
            action: action.into(),
            ok,
            message: message.into(),
        });
    }

    /// Notifica a página que a aba vinculada foi excluída e encerra o servidor.
    pub fn shutdown_sheet_deleted(mut self) {
        let _ = self.cmd_tx.send(HostCommand::SheetDeleted);
        thread::sleep(Duration::from_millis(40));
        self.shutdown_inner();
    }

    /// Solicita foco à janela do navegador já conectada.
    pub fn request_focus(&self) {
        let _ = self.cmd_tx.send(HostCommand::Focus);
    }

    /// Drena eventos pendentes sem bloquear a thread de UI.
    pub fn drain_events(&self) -> Vec<DashboardHostEvent> {
        let mut out = Vec::new();
        while let Ok(ev) = self.event_rx.try_recv() {
            out.push(ev);
        }
        out
    }

    /// Encerra o servidor local ordenadamente, notificando o cliente e liberando a porta.
    pub fn shutdown(mut self) {
        self.shutdown_inner();
    }

    fn shutdown_inner(&mut self) {
        let _ = self.cmd_tx.send(HostCommand::Shutdown);
        self.shared.stop_flag.store(true, Ordering::Release);
        // Acorda eventual listener sem depender de timeout longo.
        let _ = TcpStream::connect_timeout(&self.addr, Duration::from_millis(100));
        if let Some(j) = self.coord_join.take() {
            let _ = j.join();
        }
        if let Some(j) = self.accept_join.take() {
            let _ = j.join();
        }
    }
}

impl Drop for DashboardServer {
    fn drop(&mut self) {
        self.shutdown_inner();
    }
}

fn generate_hex_token_256() -> Result<String, DashboardServerError> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|e| DashboardServerError::EntropyFailed(e.to_string()))?;
    let mut out = String::with_capacity(64);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    Ok(out)
}

/// Comparação em tempo constante para tokens de autenticação.
fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn run_accept_loop(
    listener: TcpListener,
    shared: Arc<SharedServerState>,
    ws_tx: mpsc::Sender<WebSocket<PrefixedTcpStream>>,
    event_tx: mpsc::Sender<DashboardHostEvent>,
    on_event: Arc<dyn Fn() + Send + Sync>,
    ws_auth_timeout: Duration,
) {
    while !shared.stop_flag.load(Ordering::Acquire) {
        match listener.accept() {
            Ok((stream, _peer)) => {
                if shared.stop_flag.load(Ordering::Acquire) {
                    break;
                }
                let active = shared.active_http_workers.fetch_add(1, Ordering::AcqRel);
                if active >= MAX_CONCURRENT_HTTP_WORKERS {
                    shared.active_http_workers.fetch_sub(1, Ordering::AcqRel);
                    let _ = send_http_response(
                        &stream,
                        503,
                        "Service Unavailable",
                        "text/plain; charset=utf-8",
                        b"too many concurrent requests",
                        &shared.expected_host,
                    );
                    continue;
                }
                let shared_w = Arc::clone(&shared);
                let ws_tx_w = ws_tx.clone();
                let event_tx_w = event_tx.clone();
                let on_event_w = Arc::clone(&on_event);
                let _ = thread::Builder::new()
                    .name("nestor-dash-conn".to_string())
                    .spawn(move || {
                        handle_connection(
                            stream,
                            &shared_w,
                            &ws_tx_w,
                            &event_tx_w,
                            &on_event_w,
                            ws_auth_timeout,
                        );
                        shared_w.active_http_workers.fetch_sub(1, Ordering::Release);
                    });
            }
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(30));
            }
            Err(err) => {
                if !shared.stop_flag.load(Ordering::Acquire) {
                    tracing::warn!("erro no accept do servidor do dashboard: {err}");
                }
                thread::sleep(Duration::from_millis(50));
            }
        }
    }
}

struct ParsedHttpHead {
    method: String,
    path: String,
    host: Option<String>,
    origin: Option<String>,
    sec_fetch_site: Option<String>,
    accept_encoding: Option<String>,
    upgrade: Option<String>,
    nestor_token: Option<String>,
    nestor_sheet: Option<String>,
    content_length: Option<usize>,
    body_start: usize,
}

enum HeadParseOutcome {
    Ok(Box<ParsedHttpHead>),
    BadRequest(&'static str),
    PayloadTooLarge,
}

fn parse_http_head(buf: &[u8]) -> Option<HeadParseOutcome> {
    let mut headers = [httparse::EMPTY_HEADER; 48];
    let mut req = httparse::Request::new(&mut headers);
    let body_start = match req.parse(buf) {
        Ok(httparse::Status::Complete(n)) => n,
        Ok(httparse::Status::Partial) => return None,
        Err(_) => return Some(HeadParseOutcome::BadRequest("malformed HTTP request")),
    };

    if req.version != Some(1) {
        return Some(HeadParseOutcome::BadRequest("HTTP/1.1 required"));
    }
    let Some(method) = req.method else {
        return Some(HeadParseOutcome::BadRequest("missing method"));
    };
    let Some(path) = req.path else {
        return Some(HeadParseOutcome::BadRequest("missing path"));
    };

    let mut host: Option<String> = None;
    let mut origin: Option<String> = None;
    let mut sec_fetch_site: Option<String> = None;
    let mut accept_encoding: Option<String> = None;
    let mut upgrade: Option<String> = None;
    let mut nestor_token: Option<String> = None;
    let mut nestor_sheet: Option<String> = None;
    let mut content_length: Option<usize> = None;

    for h in req.headers.iter() {
        let name = h.name;
        let Ok(val_raw) = std::str::from_utf8(h.value) else {
            return Some(HeadParseOutcome::BadRequest("non-UTF-8 header"));
        };
        let val = val_raw.trim();
        if name.eq_ignore_ascii_case("host") {
            if host.is_some() {
                return Some(HeadParseOutcome::BadRequest("duplicate Host header"));
            }
            host = Some(val.to_string());
        } else if name.eq_ignore_ascii_case("origin") {
            if origin.is_some() {
                return Some(HeadParseOutcome::BadRequest("duplicate Origin header"));
            }
            origin = Some(val.to_string());
        } else if name.eq_ignore_ascii_case("sec-fetch-site") {
            sec_fetch_site = Some(val.to_string());
        } else if name.eq_ignore_ascii_case("accept-encoding") {
            accept_encoding = Some(val.to_string());
        } else if name.eq_ignore_ascii_case("upgrade") {
            upgrade = Some(val.to_string());
        } else if name.eq_ignore_ascii_case("x-nestor-token") {
            nestor_token = Some(val.to_string());
        } else if name.eq_ignore_ascii_case("x-nestor-sheet") {
            nestor_sheet = Some(val.to_string());
        } else if name.eq_ignore_ascii_case("transfer-encoding") {
            return Some(HeadParseOutcome::BadRequest(
                "Transfer-Encoding not supported",
            ));
        } else if name.eq_ignore_ascii_case("content-length") {
            if content_length.is_some() {
                return Some(HeadParseOutcome::BadRequest("duplicate Content-Length"));
            }
            let Ok(cl) = val.parse::<usize>() else {
                return Some(HeadParseOutcome::BadRequest("invalid Content-Length"));
            };
            if cl > MAX_HTTP_BODY_BYTES {
                return Some(HeadParseOutcome::PayloadTooLarge);
            }
            content_length = Some(cl);
        }
    }

    Some(HeadParseOutcome::Ok(Box::new(ParsedHttpHead {
        method: method.to_string(),
        path: path.to_string(),
        host,
        origin,
        sec_fetch_site,
        accept_encoding,
        upgrade,
        nestor_token,
        nestor_sheet,
        content_length,
        body_start,
    })))
}

fn read_http_request_head(
    stream: &mut TcpStream,
) -> Result<(Vec<u8>, HeadParseOutcome), io::Error> {
    let mut buf = Vec::with_capacity(2048);
    let mut chunk = [0u8; 2048];
    loop {
        if let Some(outcome) = parse_http_head(&buf) {
            return Ok((buf, outcome));
        }
        if buf.len() >= MAX_HTTP_HEADER_BYTES {
            return Ok((buf, HeadParseOutcome::PayloadTooLarge));
        }
        let n = stream.read(&mut chunk)?;
        if n == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "EOF before HTTP headers completed",
            ));
        }
        let allowed = (MAX_HTTP_HEADER_BYTES - buf.len()).min(n);
        buf.extend_from_slice(&chunk[..allowed]);
    }
}

fn read_exact_http_body(
    stream: &mut TcpStream,
    buf: &mut Vec<u8>,
    body_start: usize,
    content_len: usize,
) -> Result<(), ()> {
    let total_needed = body_start.saturating_add(content_len);
    while buf.len() < total_needed {
        let mut tmp = [0u8; 4096];
        let to_read = (total_needed - buf.len()).min(tmp.len());
        match stream.read(&mut tmp[..to_read]) {
            Ok(0) | Err(_) => return Err(()),
            Ok(n) => buf.extend_from_slice(&tmp[..n]),
        }
    }
    Ok(())
}

fn check_session_token(head: &ParsedHttpHead, shared: &SharedServerState) -> bool {
    head.nestor_token
        .as_deref()
        .is_some_and(|tok| constant_time_eq(tok.as_bytes(), shared.session_token.as_bytes()))
}

fn handle_connection(
    mut stream: TcpStream,
    shared: &Arc<SharedServerState>,
    ws_tx: &mpsc::Sender<WebSocket<PrefixedTcpStream>>,
    event_tx: &mpsc::Sender<DashboardHostEvent>,
    on_event: &Arc<dyn Fn() + Send + Sync>,
    ws_auth_timeout: Duration,
) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));

    let (mut buf, outcome) = match read_http_request_head(&mut stream) {
        Ok(res) => res,
        Err(_) => return,
    };

    let head = match outcome {
        HeadParseOutcome::Ok(h) => *h,
        HeadParseOutcome::BadRequest(msg) => {
            let _ = send_http_response(
                &stream,
                400,
                "Bad Request",
                "text/plain; charset=utf-8",
                msg.as_bytes(),
                &shared.expected_host,
            );
            return;
        }
        HeadParseOutcome::PayloadTooLarge => {
            let _ = send_http_response(
                &stream,
                413,
                "Payload Too Large",
                "text/plain; charset=utf-8",
                b"payload too large",
                &shared.expected_host,
            );
            return;
        }
    };

    // 1. Validação estrita de Host em TODA requisição (anti DNS rebinding).
    if head.host.as_deref() != Some(shared.expected_host.as_str()) {
        let _ = send_http_response(
            &stream,
            403,
            "Forbidden",
            "text/plain; charset=utf-8",
            b"invalid Host header",
            &shared.expected_host,
        );
        return;
    }

    // 2. Roteamento de WebSocket (`/ws` com `Upgrade: websocket`): delega handshake ao `tungstenite`.
    let path_only = head.path.split('?').next().unwrap_or("");
    if head.method == "GET"
        && path_only == "/ws"
        && head
            .upgrade
            .as_deref()
            .is_some_and(|u| u.eq_ignore_ascii_case("websocket"))
    {
        handle_websocket_upgrade(buf, stream, shared, ws_tx, ws_auth_timeout);
        return;
    }

    // 3. Validação de Origin / Sec-Fetch-Site conforme método HTTP.
    if head.method == "POST" {
        if head.origin.as_deref() != Some(shared.expected_origin.as_str()) {
            let _ = send_http_response(
                &stream,
                403,
                "Forbidden",
                "application/json; charset=utf-8",
                br#"{"error":"invalid_origin"}"#,
                &shared.expected_host,
            );
            return;
        }
    } else if head.method == "GET" {
        if let Some(orig) = head.origin.as_deref() {
            if orig != shared.expected_origin {
                let _ = send_http_response(
                    &stream,
                    403,
                    "Forbidden",
                    "text/plain; charset=utf-8",
                    b"invalid Origin header",
                    &shared.expected_host,
                );
                return;
            }
        }
        if let Some(sfs) = head.sec_fetch_site.as_deref() {
            if !sfs.eq_ignore_ascii_case("none") && !sfs.eq_ignore_ascii_case("same-origin") {
                let _ = send_http_response(
                    &stream,
                    403,
                    "Forbidden",
                    "text/plain; charset=utf-8",
                    b"cross-site request blocked",
                    &shared.expected_host,
                );
                return;
            }
        }
    } else {
        let _ = send_http_response(
            &stream,
            405,
            "Method Not Allowed",
            "text/plain; charset=utf-8",
            b"method not allowed",
            &shared.expected_host,
        );
        return;
    }

    // 4. Despacho das rotas locais.
    match (head.method.as_str(), path_only) {
        ("GET", "/") => {
            let locale_code = shared
                .context
                .lock()
                .map(|g| g.locale.clone())
                .unwrap_or_else(|_| "en".to_string());
            let html = render_editor_index_html(&locale_code);
            let _ = send_http_response(
                &stream,
                200,
                "OK",
                "text/html; charset=utf-8",
                html.as_bytes(),
                &shared.expected_host,
            );
        }
        ("GET", "/assets/viewer.css") => {
            let _ = send_http_response(
                &stream,
                200,
                "OK",
                "text/css; charset=utf-8",
                VIEWER_CSS.as_bytes(),
                &shared.expected_host,
            );
        }
        ("GET", "/assets/echarts.min.js") => {
            let accepts_gzip = head
                .accept_encoding
                .as_deref()
                .is_some_and(|enc| enc.to_ascii_lowercase().contains("gzip"));
            if accepts_gzip {
                let _ = send_http_response_with_encoding(
                    &stream,
                    200,
                    "OK",
                    "application/javascript; charset=utf-8",
                    Some("gzip"),
                    ECHARTS_BUNDLE_GZ,
                    &shared.expected_host,
                );
            } else {
                let _ = send_http_response(
                    &stream,
                    200,
                    "OK",
                    "application/javascript; charset=utf-8",
                    echarts_bundle_js().as_bytes(),
                    &shared.expected_host,
                );
            }
        }
        ("GET", "/assets/viewer.js") => {
            let _ = send_http_response(
                &stream,
                200,
                "OK",
                "application/javascript; charset=utf-8",
                VIEWER_JS.as_bytes(),
                &shared.expected_host,
            );
        }
        ("GET", "/assets/editor.css") => {
            let _ = send_http_response(
                &stream,
                200,
                "OK",
                "text/css; charset=utf-8",
                EDITOR_CSS.as_bytes(),
                &shared.expected_host,
            );
        }
        ("GET", "/assets/editor.js") => {
            let _ = send_http_response(
                &stream,
                200,
                "OK",
                "application/javascript; charset=utf-8",
                EDITOR_JS.as_bytes(),
                &shared.expected_host,
            );
        }
        ("GET", "/favicon.ico") => {
            let _ = send_http_response(
                &stream,
                204,
                "No Content",
                "image/x-icon",
                b"",
                &shared.expected_host,
            );
        }
        ("POST", "/api/auth/exchange") => {
            let content_len = head.content_length.unwrap_or(0);
            let total_needed = head.body_start.saturating_add(content_len);
            while buf.len() < total_needed {
                let mut tmp = [0u8; 1024];
                let to_read = (total_needed - buf.len()).min(tmp.len());
                match stream.read(&mut tmp[..to_read]) {
                    Ok(0) | Err(_) => {
                        let _ = send_http_response(
                            &stream,
                            400,
                            "Bad Request",
                            "application/json; charset=utf-8",
                            br#"{"error":"incomplete_body"}"#,
                            &shared.expected_host,
                        );
                        return;
                    }
                    Ok(n) => buf.extend_from_slice(&tmp[..n]),
                }
            }
            let body = &buf[head.body_start..total_needed];
            let Ok(req_payload) = serde_json::from_slice::<ExchangeRequest>(body) else {
                let _ = send_http_response(
                    &stream,
                    400,
                    "Bad Request",
                    "application/json; charset=utf-8",
                    br#"{"error":"invalid_json"}"#,
                    &shared.expected_host,
                );
                return;
            };
            let valid = constant_time_eq(
                req_payload.bootstrap_token.as_bytes(),
                shared.bootstrap_token.as_bytes(),
            );
            if !valid {
                let _ = send_http_response(
                    &stream,
                    403,
                    "Forbidden",
                    "application/json; charset=utf-8",
                    br#"{"error":"invalid_bootstrap_token"}"#,
                    &shared.expected_host,
                );
                return;
            }
            // Consumo atômico de uso único: segunda chamada com o mesmo token sempre recebe 403.
            let already_used = shared.bootstrap_consumed.swap(true, Ordering::AcqRel);
            if already_used {
                let _ = send_http_response(
                    &stream,
                    403,
                    "Forbidden",
                    "application/json; charset=utf-8",
                    br#"{"error":"bootstrap_token_already_used"}"#,
                    &shared.expected_host,
                );
                return;
            }
            let resp_body = serde_json::json!({
                "session_token": shared.session_token,
            })
            .to_string();
            let _ = send_http_response(
                &stream,
                200,
                "OK",
                "application/json; charset=utf-8",
                resp_body.as_bytes(),
                &shared.expected_host,
            );
        }
        ("GET", "/api/snapshot") => {
            let token_ok = head.nestor_token.as_deref().is_some_and(|tok| {
                constant_time_eq(tok.as_bytes(), shared.session_token.as_bytes())
            });
            if !token_ok {
                let _ = send_http_response(
                    &stream,
                    403,
                    "Forbidden",
                    "application/json; charset=utf-8",
                    br#"{"error":"invalid_session_token"}"#,
                    &shared.expected_host,
                );
                return;
            }
            let snap_opt = shared.snapshot.lock().ok().and_then(|g| g.clone());
            let Some(snap) = snap_opt else {
                let _ = send_http_response(
                    &stream,
                    204,
                    "No Content",
                    "application/json; charset=utf-8",
                    b"",
                    &shared.expected_host,
                );
                return;
            };
            let accepts_gzip = head
                .accept_encoding
                .as_deref()
                .is_some_and(|ae| ae.to_ascii_lowercase().contains("gzip"));
            if accepts_gzip {
                let _ = send_http_response_with_encoding(
                    &stream,
                    200,
                    "OK",
                    "application/json; charset=utf-8",
                    Some("gzip"),
                    &snap.gzip_bytes,
                    &shared.expected_host,
                );
            } else if let Ok((raw_json, _)) =
                crate::projection::decode_snapshot_gzip(&snap.gzip_bytes)
            {
                let _ = send_http_response(
                    &stream,
                    200,
                    "OK",
                    "application/json; charset=utf-8",
                    raw_json.as_bytes(),
                    &shared.expected_host,
                );
            } else {
                let _ = send_http_response(
                    &stream,
                    500,
                    "Internal Server Error",
                    "application/json; charset=utf-8",
                    br#"{"error":"snapshot_decode_failed"}"#,
                    &shared.expected_host,
                );
            }
        }
        ("GET", "/api/state") => {
            if !check_session_token(&head, shared) {
                let _ = send_http_response(
                    &stream,
                    403,
                    "Forbidden",
                    "application/json; charset=utf-8",
                    br#"{"error":"invalid_session_token"}"#,
                    &shared.expected_host,
                );
                return;
            }
            let st_opt = shared.editor_state.lock().ok().and_then(|g| g.clone());
            let Some(st) = st_opt else {
                let _ = send_http_response(
                    &stream,
                    204,
                    "No Content",
                    "application/json; charset=utf-8",
                    b"",
                    &shared.expected_host,
                );
                return;
            };
            if let Ok(json) = serde_json::to_vec(&st) {
                let _ = send_http_response(
                    &stream,
                    200,
                    "OK",
                    "application/json; charset=utf-8",
                    &json,
                    &shared.expected_host,
                );
            }
        }
        ("POST", "/api/dashboard") => {
            if !check_session_token(&head, shared) {
                let _ = send_http_response(
                    &stream,
                    403,
                    "Forbidden",
                    "application/json; charset=utf-8",
                    br#"{"error":"invalid_session_token"}"#,
                    &shared.expected_host,
                );
                return;
            }
            let content_len = head.content_length.unwrap_or(0);
            if read_exact_http_body(&mut stream, &mut buf, head.body_start, content_len).is_err() {
                let _ = send_http_response(
                    &stream,
                    400,
                    "Bad Request",
                    "application/json; charset=utf-8",
                    br#"{"error":"incomplete_body"}"#,
                    &shared.expected_host,
                );
                return;
            }
            let body = &buf[head.body_start..head.body_start + content_len];
            let mut dashboard = match serde_json::from_slice::<DashboardDef>(body) {
                Ok(d) => d,
                Err(err) => {
                    tracing::warn!("POST /api/dashboard rejeitado (JSON inválido): {err}");
                    let _ = send_http_response(
                        &stream,
                        400,
                        "Bad Request",
                        "application/json; charset=utf-8",
                        br#"{"error":"invalid_dashboard_json"}"#,
                        &shared.expected_host,
                    );
                    return;
                }
            };
            if dashboard.widgets.len() > 128 {
                let _ = send_http_response(
                    &stream,
                    400,
                    "Bad Request",
                    "application/json; charset=utf-8",
                    br#"{"error":"too_many_widgets"}"#,
                    &shared.expected_host,
                );
                return;
            }
            dashboard.version = DASHBOARD_SCHEMA_VERSION;
            dashboard.grid_columns = dashboard.grid_columns.clamp(4, 24);
            if dashboard.palette.validate_and_normalize().is_err() {
                let _ = send_http_response(
                    &stream,
                    400,
                    "Bad Request",
                    "application/json; charset=utf-8",
                    br#"{"error":"invalid_palette"}"#,
                    &shared.expected_host,
                );
                return;
            }
            let sheet_id = shared
                .context
                .lock()
                .map(|g| g.sheet_id)
                .unwrap_or_else(|_| SheetId::new());
            if let Some(req_sheet) = head.nestor_sheet.as_deref() {
                if !req_sheet.is_empty() && req_sheet != sheet_id.0.to_string() {
                    let _ = send_http_response(
                        &stream,
                        409,
                        "Conflict",
                        "application/json; charset=utf-8",
                        br#"{"error":"sheet_switched"}"#,
                        &shared.expected_host,
                    );
                    return;
                }
            }
            if let Ok(mut guard) = shared.editor_state.lock() {
                if let Some(st) = guard.as_mut() {
                    st.dashboard = dashboard.clone();
                }
            }
            let _ = event_tx.send(DashboardHostEvent::DashboardUpdated {
                sheet_id,
                dashboard: Box::new(dashboard),
            });
            (on_event)();
            let _ = send_http_response(
                &stream,
                200,
                "OK",
                "application/json; charset=utf-8",
                br#"{"ok":true}"#,
                &shared.expected_host,
            );
        }
        ("POST", "/api/palettes") => {
            if !check_session_token(&head, shared) {
                let _ = send_http_response(
                    &stream,
                    403,
                    "Forbidden",
                    "application/json; charset=utf-8",
                    br#"{"error":"invalid_session_token"}"#,
                    &shared.expected_host,
                );
                return;
            }
            let content_len = head.content_length.unwrap_or(0);
            if read_exact_http_body(&mut stream, &mut buf, head.body_start, content_len).is_err() {
                let _ = send_http_response(
                    &stream,
                    400,
                    "Bad Request",
                    "application/json; charset=utf-8",
                    br#"{"error":"incomplete_body"}"#,
                    &shared.expected_host,
                );
                return;
            }
            let body = &buf[head.body_start..head.body_start + content_len];
            let Ok(raw_palettes) = serde_json::from_slice::<Vec<DashboardPalette>>(body) else {
                let _ = send_http_response(
                    &stream,
                    400,
                    "Bad Request",
                    "application/json; charset=utf-8",
                    br#"{"error":"invalid_palettes_json"}"#,
                    &shared.expected_host,
                );
                return;
            };
            if raw_palettes.len() > 100 {
                let _ = send_http_response(
                    &stream,
                    400,
                    "Bad Request",
                    "application/json; charset=utf-8",
                    br#"{"error":"too_many_palettes"}"#,
                    &shared.expected_host,
                );
                return;
            }
            let builtin_ids: std::collections::HashSet<String> = builtin_dashboard_palettes()
                .into_iter()
                .map(|p| p.id)
                .collect();
            let mut seen = std::collections::HashSet::new();
            let mut custom_palettes = Vec::new();
            let mut warnings_map = serde_json::Map::new();
            for mut p in raw_palettes {
                if p.builtin || builtin_ids.contains(&p.id) {
                    continue;
                }
                p.builtin = false;
                if p.validate_and_normalize().is_err() {
                    let _ = send_http_response(
                        &stream,
                        400,
                        "Bad Request",
                        "application/json; charset=utf-8",
                        br#"{"error":"invalid_palette_entry"}"#,
                        &shared.expected_host,
                    );
                    return;
                }
                if seen.insert(p.id.clone()) {
                    let w = check_palette_contrast(&p);
                    if !w.is_empty() {
                        warnings_map.insert(
                            p.id.clone(),
                            serde_json::to_value(&w).unwrap_or(serde_json::Value::Null),
                        );
                    }
                    custom_palettes.push(p);
                }
            }
            let mut all_palettes = builtin_dashboard_palettes();
            all_palettes.extend(custom_palettes.iter().cloned());
            if let Ok(mut guard) = shared.editor_state.lock() {
                if let Some(st) = guard.as_mut() {
                    st.palettes = all_palettes.clone();
                }
            }
            let _ = event_tx.send(DashboardHostEvent::PalettesUpdated {
                palettes: custom_palettes,
            });
            (on_event)();
            let resp = serde_json::json!({
                "ok": true,
                "palettes": all_palettes,
                "warnings": warnings_map,
            });
            if let Ok(json) = serde_json::to_vec(&resp) {
                let _ = send_http_response(
                    &stream,
                    200,
                    "OK",
                    "application/json; charset=utf-8",
                    &json,
                    &shared.expected_host,
                );
            }
        }
        ("POST", "/api/assets/image") => {
            if !check_session_token(&head, shared) {
                let _ = send_http_response(
                    &stream,
                    403,
                    "Forbidden",
                    "application/json; charset=utf-8",
                    br#"{"error":"invalid_session_token"}"#,
                    &shared.expected_host,
                );
                return;
            }
            let content_len = head.content_length.unwrap_or(0);
            if read_exact_http_body(&mut stream, &mut buf, head.body_start, content_len).is_err() {
                let _ = send_http_response(
                    &stream,
                    400,
                    "Bad Request",
                    "application/json; charset=utf-8",
                    br#"{"error":"incomplete_body"}"#,
                    &shared.expected_host,
                );
                return;
            }
            let body = &buf[head.body_start..head.body_start + content_len];
            match crate::image_sanitizer::sanitize_and_encode_image(body) {
                Ok(asset) => {
                    if let Ok(json) = serde_json::to_vec(&asset) {
                        let _ = send_http_response(
                            &stream,
                            200,
                            "OK",
                            "application/json; charset=utf-8",
                            &json,
                            &shared.expected_host,
                        );
                    }
                }
                Err(err) => {
                    let msg = serde_json::json!({ "error": err.to_string() });
                    let _ = send_http_response(
                        &stream,
                        400,
                        "Bad Request",
                        "application/json; charset=utf-8",
                        msg.to_string().as_bytes(),
                        &shared.expected_host,
                    );
                }
            }
        }
        ("POST", "/api/palettes/import-office") => {
            if !check_session_token(&head, shared) {
                let _ = send_http_response(
                    &stream,
                    403,
                    "Forbidden",
                    "application/json; charset=utf-8",
                    br#"{"error":"invalid_session_token"}"#,
                    &shared.expected_host,
                );
                return;
            }
            let content_len = head.content_length.unwrap_or(0);
            if read_exact_http_body(&mut stream, &mut buf, head.body_start, content_len).is_err() {
                let _ = send_http_response(
                    &stream,
                    400,
                    "Bad Request",
                    "application/json; charset=utf-8",
                    br#"{"error":"incomplete_body"}"#,
                    &shared.expected_host,
                );
                return;
            }
            let body = &buf[head.body_start..head.body_start + content_len];
            match crate::office_theme::import_office_theme_palette(body, None) {
                Ok(palette) => {
                    if let Ok(json) = serde_json::to_vec(&palette) {
                        let _ = send_http_response(
                            &stream,
                            200,
                            "OK",
                            "application/json; charset=utf-8",
                            &json,
                            &shared.expected_host,
                        );
                    }
                }
                Err(err) => {
                    let msg = serde_json::json!({ "error": err.to_string() });
                    let _ = send_http_response(
                        &stream,
                        400,
                        "Bad Request",
                        "application/json; charset=utf-8",
                        msg.to_string().as_bytes(),
                        &shared.expected_host,
                    );
                }
            }
        }
        ("POST", "/api/save") => {
            if !check_session_token(&head, shared) {
                let _ = send_http_response(
                    &stream,
                    403,
                    "Forbidden",
                    "application/json; charset=utf-8",
                    br#"{"error":"invalid_session_token"}"#,
                    &shared.expected_host,
                );
                return;
            }
            let _ = event_tx.send(DashboardHostEvent::SaveRequested);
            (on_event)();
            let _ = send_http_response(
                &stream,
                202,
                "Accepted",
                "application/json; charset=utf-8",
                br#"{"ok":true}"#,
                &shared.expected_host,
            );
        }
        ("GET", "/api/export/preflight") => {
            if !check_session_token(&head, shared) {
                let _ = send_http_response(
                    &stream,
                    403,
                    "Forbidden",
                    "application/json; charset=utf-8",
                    br#"{"error":"invalid_session_token"}"#,
                    &shared.expected_host,
                );
                return;
            }
            let pf_opt = shared.preflight.lock().ok().and_then(|g| g.clone());
            let Some(pf) = pf_opt else {
                let _ = send_http_response(
                    &stream,
                    204,
                    "No Content",
                    "application/json; charset=utf-8",
                    b"",
                    &shared.expected_host,
                );
                return;
            };
            if let Ok(json) = serde_json::to_vec(&pf) {
                let _ = send_http_response(
                    &stream,
                    200,
                    "OK",
                    "application/json; charset=utf-8",
                    &json,
                    &shared.expected_host,
                );
            }
        }
        ("POST", "/api/export/html") => {
            if !check_session_token(&head, shared) {
                let _ = send_http_response(
                    &stream,
                    403,
                    "Forbidden",
                    "application/json; charset=utf-8",
                    br#"{"error":"invalid_session_token"}"#,
                    &shared.expected_host,
                );
                return;
            }
            let _ = event_tx.send(DashboardHostEvent::ExportHtmlRequested);
            (on_event)();
            let _ = send_http_response(
                &stream,
                202,
                "Accepted",
                "application/json; charset=utf-8",
                br#"{"ok":true}"#,
                &shared.expected_host,
            );
        }
        ("GET", "/api/ping") => {
            let token_ok = head.nestor_token.as_deref().is_some_and(|tok| {
                constant_time_eq(tok.as_bytes(), shared.session_token.as_bytes())
            });
            if !token_ok {
                let _ = send_http_response(
                    &stream,
                    403,
                    "Forbidden",
                    "application/json; charset=utf-8",
                    br#"{"error":"invalid_session_token"}"#,
                    &shared.expected_host,
                );
                return;
            }
            let ctx = shared.context.lock().map(|g| g.clone()).ok();
            let body = serde_json::json!({
                "ok": true,
                "context": ctx,
            })
            .to_string();
            let _ = send_http_response(
                &stream,
                200,
                "OK",
                "application/json; charset=utf-8",
                body.as_bytes(),
                &shared.expected_host,
            );
        }
        _ => {
            let _ = send_http_response(
                &stream,
                404,
                "Not Found",
                "text/plain; charset=utf-8",
                b"not found",
                &shared.expected_host,
            );
        }
    }
}

fn handle_websocket_upgrade(
    buffered_request: Vec<u8>,
    stream: TcpStream,
    shared: &Arc<SharedServerState>,
    ws_tx: &mpsc::Sender<WebSocket<PrefixedTcpStream>>,
    ws_auth_timeout: Duration,
) {
    let expected_host = shared.expected_host.clone();
    let expected_origin = shared.expected_origin.clone();
    let prefixed = PrefixedTcpStream::new(buffered_request, stream);

    let ws_res = tungstenite::accept_hdr(
        prefixed,
        move |req: &WsRequest, resp: WsResponse| -> Result<WsResponse, ErrorResponse> {
            let host_ok = req
                .headers()
                .get("host")
                .and_then(|v| v.to_str().ok())
                .is_some_and(|v| v.trim() == expected_host);
            let origin_ok = req
                .headers()
                .get("origin")
                .and_then(|v| v.to_str().ok())
                .is_some_and(|v| v.trim() == expected_origin);
            if !host_ok || !origin_ok {
                let mut err = ErrorResponse::new(Some("Forbidden Host or Origin".to_string()));
                *err.status_mut() = tungstenite::http::StatusCode::FORBIDDEN;
                return Err(err);
            }
            Ok(resp)
        },
    );

    let mut ws = match ws_res {
        Ok(ws) => ws,
        Err(_) => return,
    };

    // Primeira mensagem obrigatória: `{ "type": "auth", "token": "<session_token>" }`.
    let _ = ws
        .get_ref()
        .inner_ref()
        .set_read_timeout(Some(ws_auth_timeout));
    let auth_ok = match ws.read() {
        Ok(Message::Text(txt)) => serde_json::from_str::<ClientWsMessage>(txt.as_str())
            .ok()
            .is_some_and(|msg| match msg {
                ClientWsMessage::Auth { token } => {
                    constant_time_eq(token.as_bytes(), shared.session_token.as_bytes())
                }
                _ => false,
            }),
        _ => false,
    };

    if !auth_ok {
        let _ = ws.close(Some(tungstenite::protocol::CloseFrame {
            code: tungstenite::protocol::frame::coding::CloseCode::Policy,
            reason: "unauthorized".into(),
        }));
        let _ = ws.flush();
        return;
    }

    let ctx_snap = shared.context.lock().map(|g| g.clone()).ok();
    let editor_state_snap = shared.editor_state.lock().ok().and_then(|g| g.clone());
    let stale_now = shared.data_stale.load(Ordering::Acquire);
    let strings_snap = ctx_snap
        .as_ref()
        .map(|c| web_strings_json_for_locale(&c.locale));
    let auth_ok_msg = serde_json::json!({
        "type": "auth_ok",
        "context": ctx_snap,
        "state": editor_state_snap,
        "stale": stale_now,
        "strings": strings_snap,
    })
    .to_string();
    if ws.send(Message::Text(auth_ok_msg.into())).is_err() {
        return;
    }

    let _ = ws.get_ref().inner_ref().set_nonblocking(true);
    let _ = ws_tx.send(ws);
}

enum CoordState {
    Starting {
        started_at: Instant,
    },
    WaitingManualOpen {
        since: Instant,
    },
    Connected {
        last_ping: Instant,
        last_pong: Instant,
    },
    GracePeriod {
        since: Instant,
    },
}

fn run_coordinator_loop(
    shared: Arc<SharedServerState>,
    cmd_rx: mpsc::Receiver<HostCommand>,
    ws_rx: mpsc::Receiver<WebSocket<PrefixedTcpStream>>,
    event_tx: mpsc::Sender<DashboardHostEvent>,
    config: DashboardServerConfig,
    on_event: Arc<dyn Fn() + Send + Sync>,
) {
    let mut active_ws: Option<WebSocket<PrefixedTcpStream>> = None;
    let mut state = CoordState::Starting {
        started_at: Instant::now(),
    };

    let emit = |ev: DashboardHostEvent| {
        let _ = event_tx.send(ev);
        (on_event)();
    };

    while !shared.stop_flag.load(Ordering::Acquire) {
        // 1. Aceita nova conexão WebSocket autenticada (inicial ou reconexão de F5).
        while let Ok(new_ws) = ws_rx.try_recv() {
            if let Some(mut old_ws) = active_ws.replace(new_ws) {
                let _ = old_ws.close(None);
                let _ = old_ws.flush();
            }
            let now = Instant::now();
            state = CoordState::Connected {
                last_ping: now,
                last_pong: now,
            };
            emit(DashboardHostEvent::Connected);
        }

        // 2. Processa comandos do Nestor.
        while let Ok(cmd) = cmd_rx.try_recv() {
            match cmd {
                HostCommand::UpdateContext(ctx) => {
                    if let Some(ws) = active_ws.as_mut() {
                        let strings = web_strings_json_for_locale(&ctx.locale);
                        let msg = serde_json::json!({
                            "type": "context_update",
                            "context": ctx,
                            "strings": strings,
                        })
                        .to_string();
                        if ws.send(Message::Text(msg.into())).is_err() {
                            active_ws = None;
                            state = CoordState::GracePeriod {
                                since: Instant::now(),
                            };
                        }
                    }
                }
                HostCommand::UpdateEditorState(st) => {
                    if let Some(ws) = active_ws.as_mut() {
                        let msg = serde_json::json!({
                            "type": "state_update",
                            "state": *st,
                        })
                        .to_string();
                        if ws.send(Message::Text(msg.into())).is_err() {
                            active_ws = None;
                            state = CoordState::GracePeriod {
                                since: Instant::now(),
                            };
                        }
                    }
                }
                HostCommand::SetDataStale(stale) => {
                    if let Some(ws) = active_ws.as_mut() {
                        let msg = serde_json::json!({
                            "type": "data_stale",
                            "stale": stale,
                        })
                        .to_string();
                        if ws.send(Message::Text(msg.into())).is_err() {
                            active_ws = None;
                            state = CoordState::GracePeriod {
                                since: Instant::now(),
                            };
                        }
                    }
                }
                HostCommand::SnapshotReady {
                    revision,
                    stale,
                    preflight,
                } => {
                    if let Some(ws) = active_ws.as_mut() {
                        let msg = serde_json::json!({
                            "type": "snapshot_ready",
                            "revision": revision,
                            "stale": stale,
                            "preflight": preflight,
                        })
                        .to_string();
                        if ws.send(Message::Text(msg.into())).is_err() {
                            active_ws = None;
                            state = CoordState::GracePeriod {
                                since: Instant::now(),
                            };
                        }
                    }
                }
                HostCommand::ActionResult {
                    action,
                    ok,
                    message,
                } => {
                    if let Some(ws) = active_ws.as_mut() {
                        let msg = serde_json::json!({
                            "type": "action_result",
                            "action": action,
                            "ok": ok,
                            "message": message,
                        })
                        .to_string();
                        if ws.send(Message::Text(msg.into())).is_err() {
                            active_ws = None;
                            state = CoordState::GracePeriod {
                                since: Instant::now(),
                            };
                        }
                    }
                }
                HostCommand::SheetDeleted => {
                    if let Some(mut ws) = active_ws.take() {
                        let _ = ws.send(Message::Text(r#"{"type":"sheet_deleted"}"#.into()));
                        let _ = ws.close(None);
                        let _ = ws.flush();
                    }
                    shared.stop_flag.store(true, Ordering::Release);
                    return;
                }
                HostCommand::Focus => {
                    if let Some(ws) = active_ws.as_mut() {
                        let _ = ws.send(Message::Text(r#"{"type":"focus"}"#.into()));
                    }
                }
                HostCommand::Shutdown => {
                    if let Some(mut ws) = active_ws.take() {
                        let _ = ws.send(Message::Text(r#"{"type":"host_closing"}"#.into()));
                        let _ = ws.close(None);
                        let _ = ws.flush();
                    }
                    shared.stop_flag.store(true, Ordering::Release);
                    return;
                }
            }
        }

        // 3. Lê mensagens do WebSocket ativo sem bloquear.
        let mut disconnected = false;
        if let Some(ws) = active_ws.as_mut() {
            loop {
                match ws.read() {
                    Ok(Message::Text(txt)) => {
                        if let Ok(client_msg) =
                            serde_json::from_str::<ClientWsMessage>(txt.as_str())
                        {
                            match client_msg {
                                ClientWsMessage::PingHost { message } => {
                                    let now_ms = SystemTime::now()
                                        .duration_since(UNIX_EPOCH)
                                        .map(|d| d.as_millis() as u64)
                                        .unwrap_or(0);
                                    let pong = serde_json::json!({
                                        "type": "host_pong",
                                        "echo": message,
                                        "server_time_ms": now_ms,
                                    })
                                    .to_string();
                                    if ws.send(Message::Text(pong.into())).is_err() {
                                        disconnected = true;
                                        break;
                                    }
                                    emit(DashboardHostEvent::ClientPing { message });
                                }
                                ClientWsMessage::PageClosing => {
                                    let _ = ws.close(None);
                                    let _ = ws.flush();
                                    disconnected = true;
                                    break;
                                }
                                ClientWsMessage::Auth { .. } => {}
                            }
                        }
                    }
                    Ok(Message::Pong(_)) => {
                        if let CoordState::Connected { last_pong, .. } = &mut state {
                            *last_pong = Instant::now();
                        }
                    }
                    Ok(Message::Ping(payload)) => {
                        if let CoordState::Connected { last_pong, .. } = &mut state {
                            *last_pong = Instant::now();
                        }
                        if ws.send(Message::Pong(payload)).is_err() {
                            disconnected = true;
                            break;
                        }
                    }
                    Ok(Message::Close(_)) => {
                        disconnected = true;
                        break;
                    }
                    Ok(_) => {}
                    Err(tungstenite::Error::Io(ref err))
                        if err.kind() == io::ErrorKind::WouldBlock =>
                    {
                        break;
                    }
                    Err(_) => {
                        disconnected = true;
                        break;
                    }
                }
            }
        }
        if disconnected {
            active_ws = None;
            state = CoordState::GracePeriod {
                since: Instant::now(),
            };
        }

        // 4. Avalia temporizadores (timeout inicial, ping/pong e período de graça de fechamento).
        let now = Instant::now();
        match &mut state {
            CoordState::Starting { started_at } => {
                if now.duration_since(*started_at) >= config.initial_connect_timeout {
                    state = CoordState::WaitingManualOpen { since: now };
                    emit(DashboardHostEvent::ConnectionTimeout);
                }
            }
            CoordState::WaitingManualOpen { since } => {
                if now.duration_since(*since) >= config.manual_open_timeout {
                    shared.stop_flag.store(true, Ordering::Release);
                    emit(DashboardHostEvent::ClosedByClient);
                    return;
                }
            }
            CoordState::Connected {
                last_ping,
                last_pong,
            } => {
                if now.duration_since(*last_pong) >= config.pong_timeout {
                    active_ws = None;
                    state = CoordState::GracePeriod { since: now };
                } else if now.duration_since(*last_ping) >= config.ping_interval {
                    if let Some(ws) = active_ws.as_mut() {
                        if ws.send(Message::Ping(Vec::new().into())).is_err() {
                            active_ws = None;
                            state = CoordState::GracePeriod { since: now };
                        } else {
                            *last_ping = now;
                        }
                    }
                }
            }
            CoordState::GracePeriod { since } => {
                if now.duration_since(*since) >= config.close_grace_period {
                    shared.stop_flag.store(true, Ordering::Release);
                    emit(DashboardHostEvent::ClosedByClient);
                    return;
                }
            }
        }

        thread::sleep(Duration::from_millis(25));
    }
}

fn send_http_response(
    stream: &TcpStream,
    status_code: u16,
    reason: &str,
    content_type: &str,
    body: &[u8],
    expected_host: &str,
) -> io::Result<()> {
    send_http_response_with_encoding(
        stream,
        status_code,
        reason,
        content_type,
        None,
        body,
        expected_host,
    )
}

fn send_http_response_with_encoding(
    mut stream: &TcpStream,
    status_code: u16,
    reason: &str,
    content_type: &str,
    content_encoding: Option<&str>,
    body: &[u8],
    expected_host: &str,
) -> io::Result<()> {
    let csp = format!(
        "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; connect-src 'self' ws://{expected_host}; frame-ancestors 'none'"
    );
    let enc_hdr = match content_encoding {
        Some(enc) => format!("Content-Encoding: {enc}\r\n"),
        None => String::new(),
    };
    let header = format!(
        "HTTP/1.1 {status_code} {reason}\r\n\
         Content-Type: {content_type}\r\n\
         {enc_hdr}\
         Content-Length: {}\r\n\
         Connection: close\r\n\
         Cache-Control: no-store\r\n\
         X-Content-Type-Options: nosniff\r\n\
         Referrer-Policy: no-referrer\r\n\
         Content-Security-Policy: {csp}\r\n\r\n",
        body.len()
    );
    stream.write_all(header.as_bytes())?;
    if !body.is_empty() {
        stream.write_all(body)?;
    }
    stream.flush()
}

fn web_strings_json_for_locale(code: &str) -> serde_json::Value {
    let w = &Locale::from_tag(code)
        .unwrap_or(Locale::En)
        .strings()
        .dashboard
        .web;
    let mut val = serde_json::to_value(w).unwrap_or_else(|_| serde_json::json!({}));
    if let Some(obj) = val.as_object_mut() {
        for (k, v) in &w.catalog {
            obj.insert(k.clone(), serde_json::Value::String(v.clone()));
        }
    }
    val
}

fn render_editor_index_html(locale_code: &str) -> String {
    let loc = Locale::from_tag(locale_code).unwrap_or(Locale::En);
    let i18n_json = web_strings_json_for_locale(loc.code())
        .to_string()
        .replace('<', "\\u003c")
        .replace('>', "\\u003e");
    PROOF_INDEX_HTML
        .replace("__LANG__", loc.code())
        .replace("__EDITOR_I18N_JSON__", &i18n_json)
}

const PROOF_INDEX_HTML: &str = r#"<!doctype html>
<html lang="__LANG__">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <title>Nestor Dashboard</title>
  <link rel="stylesheet" href="/assets/viewer.css">
  <link rel="stylesheet" href="/assets/editor.css">
</head>
<body class="editor-body">
  <header class="editor-bar">
    <div class="editor-brand">
      <strong id="editor-sheet-title">Nestor Dashboard</strong>
      <span id="conn-status" class="editor-badge warn">...</span>
      <span id="stale-badge" class="editor-badge stale hidden" role="status"></span>
    </div>
    <div class="editor-toolbar" role="toolbar">
      <button id="btn-add-kpi" class="editor-btn" type="button">+ KPI</button>
      <button id="btn-add-bar" class="editor-btn" type="button">+ Bars</button>
      <button id="btn-add-table" class="editor-btn" type="button">+ Table</button>
      <button id="btn-add-gantt" class="editor-btn" type="button">+ Gantt</button>
      <div class="editor-menu-wrap">
        <button id="btn-add-catalog" class="editor-btn" type="button">+ More ▾</button>
        <div id="add-catalog-menu" class="editor-dropdown hidden" role="menu"></div>
      </div>
      <span class="editor-sep"></span>
      <button id="btn-undo" class="editor-btn" type="button" disabled title="Ctrl+Z">Undo</button>
      <button id="btn-redo" class="editor-btn" type="button" disabled title="Ctrl+Y">Redo</button>
      <label id="lbl-respect-filter" class="editor-toggle">
        <input id="chk-respect-filter" type="checkbox">
        <span id="txt-respect-filter"></span>
      </label>
      <span class="editor-sep"></span>
      <button id="btn-toggle-decal" class="editor-btn" type="button" data-action="toggle-decal">Patterns</button>
      <button id="btn-palettes" class="editor-btn" type="button">Palettes</button>
      <button id="btn-save-doc" class="editor-btn" type="button">Save (.eda)</button>
      <button id="btn-export-html" class="editor-btn primary" type="button">Export HTML</button>
      <button id="btn-ping-host" class="editor-btn subtle" type="button" disabled>Ping</button>
    </div>
  </header>

  <div id="editor-banner" class="editor-banner" role="alert"></div>

  <div class="editor-workspace">
    <main class="editor-canvas-wrap">
      <div id="viewer-host" class="ndv-root"></div>
    </main>
    <aside id="inspector-panel" class="editor-inspector">
      <h2 id="inspector-title" class="inspector-title">Properties</h2>
      <div id="inspector-body" class="inspector-body"></div>
    </aside>
  </div>

  <div id="export-modal" class="editor-modal hidden" role="dialog" aria-modal="true">
    <div class="editor-modal-card">
      <h3 id="export-modal-title" class="editor-modal-title">Export HTML</h3>
      <div id="export-preflight-body" class="editor-modal-body"></div>
      <div class="editor-modal-actions">
        <button id="btn-export-cancel" class="editor-btn" type="button">Cancel</button>
        <button id="btn-export-confirm" class="editor-btn primary" type="button">Export</button>
      </div>
    </div>
  </div>

  <div id="palette-modal" class="editor-modal hidden" role="dialog" aria-modal="true">
    <div class="editor-modal-card editor-modal-wide">
      <div class="palette-modal-header">
        <h3 id="palette-modal-title" class="editor-modal-title">Color Palettes</h3>
        <button id="btn-palette-close" class="editor-btn" type="button">&times;</button>
      </div>
      <div id="palette-modal-body" class="palette-modal-body"></div>
    </div>
  </div>

  <script type="application/json" id="nestor-editor-i18n">__EDITOR_I18N_JSON__</script>
  <script src="/assets/echarts.min.js"></script>
  <script src="/assets/viewer.js"></script>
  <script src="/assets/editor.js"></script>
</body>
</html>
"#;

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};

    fn test_context() -> DashboardSheetContext {
        DashboardSheetContext {
            sheet_id: SheetId::new(),
            sheet_name: "Pedidos".to_string(),
            doc_title: "Vendas 2026".to_string(),
            data_revision: 1,
            record_count: 42,
            dark_mode: false,
            locale: "pt-BR".to_string(),
        }
    }

    fn fast_config() -> DashboardServerConfig {
        DashboardServerConfig {
            initial_connect_timeout: Duration::from_secs(5),
            manual_open_timeout: Duration::from_secs(10),
            ping_interval: Duration::from_secs(2),
            pong_timeout: Duration::from_secs(5),
            close_grace_period: Duration::from_millis(250),
            ws_auth_timeout: Duration::from_secs(2),
        }
    }

    fn raw_http_request(addr: SocketAddr, req: &str) -> (u16, String) {
        let mut s = TcpStream::connect(addr).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        s.write_all(req.as_bytes()).unwrap();
        let mut reader = BufReader::new(s);
        let mut status_line = String::new();
        reader.read_line(&mut status_line).unwrap();
        let code = status_line
            .split_whitespace()
            .nth(1)
            .and_then(|c| c.parse::<u16>().ok())
            .unwrap_or(0);
        let mut rest = String::new();
        let _ = reader.read_to_string(&mut rest);
        (code, rest)
    }

    fn extract_bootstrap_token(url: &str) -> String {
        url.split("#bootstrap=")
            .nth(1)
            .expect("bootstrap fragment")
            .to_string()
    }

    fn exchange_token(addr: SocketAddr, bootstrap: &str) -> (u16, Option<String>) {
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
        let (code, raw) = raw_http_request(addr, &req);
        let json_body = raw.split("\r\n\r\n").nth(1).unwrap_or("");
        let tok = serde_json::from_str::<serde_json::Value>(json_body)
            .ok()
            .and_then(|v| v.get("session_token")?.as_str().map(str::to_string));
        (code, tok)
    }

    fn connect_ws(
        addr: SocketAddr,
        host: &str,
        origin: &str,
    ) -> Result<WebSocket<TcpStream>, String> {
        let stream = TcpStream::connect(addr).unwrap();
        let req = tungstenite::http::Request::builder()
            .uri(format!("ws://{host}/ws"))
            .header("Host", host)
            .header("Origin", origin)
            .header("Connection", "Upgrade")
            .header("Upgrade", "websocket")
            .header("Sec-WebSocket-Version", "13")
            .header("Sec-WebSocket-Key", "dGhlIHNhbXBsZSBub25jZQ==")
            .body(())
            .unwrap();
        tungstenite::client(req, stream)
            .map(|(ws, _)| ws)
            .map_err(|e| e.to_string())
    }

    #[test]
    fn rejects_invalid_host_and_origin_and_enforces_single_use_bootstrap_token() {
        let srv = DashboardServer::start(test_context(), fast_config(), Arc::new(|| {})).unwrap();
        let addr = srv.local_addr();
        let host = format!("127.0.0.1:{}", addr.port());
        let bootstrap = extract_bootstrap_token(srv.bootstrap_url());

        // Host adulterado (DNS rebinding) -> 403
        let (code, _) = raw_http_request(
            addr,
            "GET / HTTP/1.1\r\nHost: evil.example:1234\r\nConnection: close\r\n\r\n",
        );
        assert_eq!(code, 403);

        // Origin externo em POST -> 403
        let body = serde_json::json!({ "bootstrap_token": bootstrap }).to_string();
        let (code, _) = raw_http_request(
            addr,
            &format!(
                "POST /api/auth/exchange HTTP/1.1\r\nHost: {host}\r\nOrigin: https://attacker.example\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            ),
        );
        assert_eq!(code, 403);

        // Sec-Fetch-Site cross-site em GET -> 403
        let (code, _) = raw_http_request(
            addr,
            &format!(
                "GET / HTTP/1.1\r\nHost: {host}\r\nSec-Fetch-Site: cross-site\r\nConnection: close\r\n\r\n"
            ),
        );
        assert_eq!(code, 403);

        // Origin externo em WebSocket -> rejeitado no handshake
        assert!(connect_ws(addr, &host, "https://attacker.example").is_err());

        // Primeira troca do token único -> 200 e devolve session_token diferente do bootstrap
        let (code1, session_tok) = exchange_token(addr, &bootstrap);
        assert_eq!(code1, 200);
        let session_tok = session_tok.expect("session_token");
        assert_ne!(session_tok, bootstrap);

        // Segunda tentativa com o MESMO bootstrap_token -> 403 (uso único!)
        let (code2, tok2) = exchange_token(addr, &bootstrap);
        assert_eq!(code2, 403);
        assert!(tok2.is_none());

        // GET /api/ping sem token -> 403; com session_token -> 200
        let (code_no_tok, _) = raw_http_request(
            addr,
            &format!("GET /api/ping HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n"),
        );
        assert_eq!(code_no_tok, 403);
        let (code_ok, _) = raw_http_request(
            addr,
            &format!(
                "GET /api/ping HTTP/1.1\r\nHost: {host}\r\nX-Nestor-Token: {session_tok}\r\nConnection: close\r\n\r\n"
            ),
        );
        assert_eq!(code_ok, 200);

        // GET /api/snapshot sem token -> 403; com token antes de publicar -> 204; depois -> 200 gzip!
        let (snap_no_tok, _) = raw_http_request(
            addr,
            &format!("GET /api/snapshot HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n"),
        );
        assert_eq!(snap_no_tok, 403);
        let (snap_empty, _) = raw_http_request(
            addr,
            &format!(
                "GET /api/snapshot HTTP/1.1\r\nHost: {host}\r\nX-Nestor-Token: {session_tok}\r\nConnection: close\r\n\r\n"
            ),
        );
        assert_eq!(snap_empty, 204);

        let (demo_doc, ids) = nestor_core::synthetic::build_demo_document();
        let dash = nestor_core::DashboardDef {
            widgets: vec![nestor_core::DashboardWidget::kpi(
                nestor_core::WidgetId::from_u128(1),
                None,
                nestor_core::GridRect::new(0, 0, 4, 2),
                ids.pag_type,
                Some(ids.pag_val),
                nestor_core::DashboardAggKind::Sum,
            )],
            ..nestor_core::DashboardDef::new_empty()
        };
        let proj = crate::projection::project_dashboard_data(
            &demo_doc,
            &dash,
            None,
            &crate::projection::DashboardProjectionOptions {
                sheet_id: SheetId::new(),
                sheet_name: "Pedidos".into(),
                doc_title: "Demo".into(),
                data_revision: 2,
                locale: nestor_i18n::Locale::PtBr,
                number_locale: nestor_format::NumberLocale::PT_BR,
            },
        );
        let gz = crate::projection::encode_snapshot_gzip(&proj, true).unwrap();
        srv.update_snapshot(gz);
        let (snap_ok, snap_raw) = raw_http_request(
            addr,
            &format!(
                "GET /api/snapshot?rev=2 HTTP/1.1\r\nHost: {host}\r\nX-Nestor-Token: {session_tok}\r\nConnection: close\r\n\r\n"
            ),
        );
        assert_eq!(snap_ok, 200);
        assert!(snap_raw.contains("\"sheet_name\":\"Pedidos\""));

        srv.shutdown();
    }

    #[test]
    fn websocket_survives_f5_reload_and_shuts_down_after_grace_period() {
        let wakes = Arc::new(AtomicUsize::new(0));
        let wakes_cb = Arc::clone(&wakes);
        let srv = DashboardServer::start(
            test_context(),
            fast_config(),
            Arc::new(move || {
                wakes_cb.fetch_add(1, Ordering::Relaxed);
            }),
        )
        .unwrap();
        let addr = srv.local_addr();
        let host = format!("127.0.0.1:{}", addr.port());
        let origin = format!("http://{host}");
        let bootstrap = extract_bootstrap_token(srv.bootstrap_url());
        let (_, session_tok) = exchange_token(addr, &bootstrap);
        let session_tok = session_tok.unwrap();

        // Conexão 1
        let mut ws1 = connect_ws(addr, &host, &origin).unwrap();
        ws1.send(Message::Text(
            serde_json::json!({ "type": "auth", "token": session_tok })
                .to_string()
                .into(),
        ))
        .unwrap();
        let first_msg = ws1.read().unwrap().into_text().unwrap();
        assert!(first_msg.contains("\"auth_ok\""));

        // Push de contexto do Nestor -> cliente recebe atualização ao vivo
        let mut updated = test_context();
        updated.data_revision = 7;
        updated.record_count = 99;
        srv.update_context(updated);
        let upd_msg = ws1.read().unwrap().into_text().unwrap();
        assert!(upd_msg.contains("\"context_update\""));
        assert!(upd_msg.contains("\"data_revision\":7"));

        // Simula F5: fecha ws1 e reconecta dentro do período de graça (250 ms) com o MESMO session_token
        ws1.close(None).unwrap();
        drop(ws1);
        thread::sleep(Duration::from_millis(60));
        assert!(!srv.is_stopped());

        let mut ws2 = connect_ws(addr, &host, &origin).unwrap();
        ws2.send(Message::Text(
            serde_json::json!({ "type": "auth", "token": session_tok })
                .to_string()
                .into(),
        ))
        .unwrap();
        let auth2 = ws2.read().unwrap().into_text().unwrap();
        assert!(auth2.contains("\"auth_ok\""));
        assert!(auth2.contains("\"data_revision\":7"));

        // Testa ida e volta (ping_host -> host_pong + evento no Nestor)
        ws2.send(Message::Text(
            serde_json::json!({ "type": "ping_host", "message": "ola-onda1" })
                .to_string()
                .into(),
        ))
        .unwrap();
        let pong = ws2.read().unwrap().into_text().unwrap();
        assert!(pong.contains("\"host_pong\""));
        assert!(pong.contains("ola-onda1"));

        // Agora fecha de vez e aguarda período de graça expirar -> servidor encerra sozinho!
        ws2.send(Message::Text(r#"{"type":"page_closing"}"#.into()))
            .unwrap();
        drop(ws2);

        let deadline = Instant::now() + Duration::from_secs(2);
        let mut saw_closed = false;
        while Instant::now() < deadline {
            for ev in srv.drain_events() {
                if ev == DashboardHostEvent::ClosedByClient {
                    saw_closed = true;
                }
            }
            if saw_closed && srv.is_stopped() {
                break;
            }
            thread::sleep(Duration::from_millis(25));
        }
        assert!(
            saw_closed,
            "servidor deve emitir ClosedByClient após período de graça"
        );
        assert!(srv.is_stopped());
        assert!(wakes.load(Ordering::Relaxed) >= 2);
    }

    #[test]
    fn emits_connection_timeout_when_no_browser_connects() {
        let mut cfg = fast_config();
        cfg.initial_connect_timeout = Duration::from_millis(120);
        let srv = DashboardServer::start(test_context(), cfg, Arc::new(|| {})).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut saw_timeout = false;
        while Instant::now() < deadline {
            if srv
                .drain_events()
                .contains(&DashboardHostEvent::ConnectionTimeout)
            {
                saw_timeout = true;
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
        assert!(saw_timeout);
        // Servidor permanece ativo em WaitingManualOpen para permitir cópia manual do endereço.
        assert!(!srv.is_stopped());
        srv.shutdown();
    }

    #[test]
    fn unauthorized_websocket_does_not_disconnect_active_session() {
        let srv = DashboardServer::start(test_context(), fast_config(), Arc::new(|| {})).unwrap();
        let addr = srv.local_addr();
        let host = format!("127.0.0.1:{}", addr.port());
        let origin = format!("http://{host}");
        let bootstrap = extract_bootstrap_token(srv.bootstrap_url());
        let (_, session_tok) = exchange_token(addr, &bootstrap);
        let session_tok = session_tok.unwrap();

        let mut ws_legit = connect_ws(addr, &host, &origin).unwrap();
        ws_legit
            .send(Message::Text(
                serde_json::json!({ "type": "auth", "token": session_tok })
                    .to_string()
                    .into(),
            ))
            .unwrap();
        assert!(ws_legit
            .read()
            .unwrap()
            .into_text()
            .unwrap()
            .contains("\"auth_ok\""));

        // Intruso tenta autenticar com token inválido -> servidor rejeita sem afetar ws_legit.
        let mut ws_bad = connect_ws(addr, &host, &origin).unwrap();
        ws_bad
            .send(Message::Text(
                r#"{"type":"auth","token":"0000000000000000"}"#.into(),
            ))
            .unwrap();
        let bad_res = ws_bad.read();
        assert!(matches!(bad_res, Ok(Message::Close(_)) | Err(_)));

        // Sessão legítima continua recebendo atualizações normalmente.
        let mut ctx2 = test_context();
        ctx2.data_revision = 55;
        srv.update_context(ctx2);
        let msg = ws_legit.read().unwrap().into_text().unwrap();
        assert!(msg.contains("\"data_revision\":55"));

        srv.shutdown();
    }

    #[test]
    fn editor_endpoints_enforce_auth_update_dashboard_and_broadcast_stale() {
        let srv = DashboardServer::start(test_context(), fast_config(), Arc::new(|| {})).unwrap();
        let addr = srv.local_addr();
        let host = format!("127.0.0.1:{}", addr.port());
        let origin = format!("http://{host}");
        let bootstrap = extract_bootstrap_token(srv.bootstrap_url());
        let (_, session_tok) = exchange_token(addr, &bootstrap);
        let session_tok = session_tok.unwrap();

        let mut ws = connect_ws(addr, &host, &origin).unwrap();
        ws.send(Message::Text(
            serde_json::json!({ "type": "auth", "token": session_tok })
                .to_string()
                .into(),
        ))
        .unwrap();
        assert!(ws
            .read()
            .unwrap()
            .into_text()
            .unwrap()
            .contains("\"auth_ok\""));

        // Sinaliza dados desatualizados -> navegador recebe `data_stale: true`.
        srv.set_data_stale(true);
        let stale_msg = ws.read().unwrap().into_text().unwrap();
        assert!(stale_msg.contains("\"data_stale\""));
        assert!(stale_msg.contains("\"stale\":true"));

        // POST /api/dashboard sem token -> 403 Forbidden.
        let dash = DashboardDef {
            title: Some("Painel Editado".into()),
            ..DashboardDef::new_empty()
        };
        let dash_json = serde_json::to_string(&dash).unwrap();
        let req_unauth = format!(
            "POST /api/dashboard HTTP/1.1\r\nHost: {host}\r\nOrigin: {origin}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{dash_json}",
            dash_json.len()
        );
        let (st_unauth, _) = raw_http_request(addr, &req_unauth);
        assert_eq!(st_unauth, 403);

        // POST /api/dashboard com Origin externo -> 403 Forbidden.
        let req_bad_origin = format!(
            "POST /api/dashboard HTTP/1.1\r\nHost: {host}\r\nOrigin: https://evil.example\r\nX-Nestor-Token: {session_tok}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{dash_json}",
            dash_json.len()
        );
        let (st_bad_origin, _) = raw_http_request(addr, &req_bad_origin);
        assert_eq!(st_bad_origin, 403);

        // POST /api/dashboard legítimo -> 200 OK e evento DashboardUpdated entregue ao Nestor.
        let req_ok = format!(
            "POST /api/dashboard HTTP/1.1\r\nHost: {host}\r\nOrigin: {origin}\r\nX-Nestor-Token: {session_tok}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{dash_json}",
            dash_json.len()
        );
        let (st_ok, _) = raw_http_request(addr, &req_ok);
        assert_eq!(st_ok, 200);

        let events = srv.drain_events();
        assert!(events.iter().any(|ev| matches!(
            ev,
            DashboardHostEvent::DashboardUpdated { dashboard, .. } if dashboard.title.as_deref() == Some("Painel Editado")
        )));

        // Regressão: payload no formato do editor.js (accepted_kinds em minúsculas e PascalCase)
        let editor_js_payload = serde_json::json!({
            "version": 2,
            "title": "Do Editor JS",
            "grid_columns": 12,
            "respect_sheet_filter": false,
            "palette": DashboardPalette::default_nestor(),
            "widgets": [
                {
                    "id": nestor_core::WidgetId::new(),
                    "widget_type": "kpi",
                    "title": "Soma — Valor",
                    "layout": { "x": 0, "y": 0, "w": 4, "h": 2 },
                    "bindings": [
                        {
                            "slot": "value",
                            "type_id": TypeId::new(),
                            "field_id": FieldId::new(),
                            "accepted_kinds": ["number"]
                        }
                    ],
                    "config": {
                        "agg": "sum",
                        "accent_color": { "mode": "role", "role": "accent" },
                        "subtitle": null
                    }
                },
                {
                    "id": nestor_core::WidgetId::new(),
                    "widget_type": "gantt",
                    "title": "Gantt",
                    "layout": { "x": 0, "y": 2, "w": 12, "h": 5 },
                    "bindings": [
                        {
                            "slot": "start_date",
                            "type_id": TypeId::new(),
                            "field_id": FieldId::new(),
                            "accepted_kinds": ["Date", "Number"]
                        }
                    ],
                    "config": {
                        "done_color": { "mode": "role", "role": "positive" }
                    }
                }
            ]
        })
        .to_string();
        let req_editor_js = format!(
            "POST /api/dashboard HTTP/1.1\r\nHost: {host}\r\nOrigin: {origin}\r\nX-Nestor-Token: {session_tok}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{editor_js_payload}",
            editor_js_payload.len()
        );
        let (st_ej, _) = raw_http_request(addr, &req_editor_js);
        assert_eq!(st_ej, 200);
        let _ = srv.drain_events();

        // POST /api/save e POST /api/export/html disparam eventos correspondentes.
        let req_save = format!(
            "POST /api/save HTTP/1.1\r\nHost: {host}\r\nOrigin: {origin}\r\nX-Nestor-Token: {session_tok}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
        let (st_save, _) = raw_http_request(addr, &req_save);
        assert_eq!(st_save, 202);

        let req_exp = format!(
            "POST /api/export/html HTTP/1.1\r\nHost: {host}\r\nOrigin: {origin}\r\nX-Nestor-Token: {session_tok}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
        let (st_exp, _) = raw_http_request(addr, &req_exp);
        assert_eq!(st_exp, 202);

        let ev2 = srv.drain_events();
        assert!(ev2.contains(&DashboardHostEvent::SaveRequested));
        assert!(ev2.contains(&DashboardHostEvent::ExportHtmlRequested));

        // GET /assets/echarts.min.js serve o bundle modular offline (plain e gzip)
        let req_ec_plain = format!(
            "GET /assets/echarts.min.js HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n"
        );
        let (st_ec_plain, raw_ec_plain) = raw_http_request(addr, &req_ec_plain);
        assert_eq!(st_ec_plain, 200);
        assert!(raw_ec_plain.contains("nestorECharts"));

        {
            let mut s = TcpStream::connect(addr).unwrap();
            s.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            let req_ec_gz = format!(
                "GET /assets/echarts.min.js HTTP/1.1\r\nHost: {host}\r\nAccept-Encoding: gzip\r\nConnection: close\r\n\r\n"
            );
            s.write_all(req_ec_gz.as_bytes()).unwrap();
            let mut bytes = Vec::new();
            let _ = s.read_to_end(&mut bytes);
            let head_end = bytes
                .windows(4)
                .position(|w| w == b"\r\n\r\n")
                .expect("cabeçalho HTTP completo");
            let headers = String::from_utf8_lossy(&bytes[..head_end]).to_ascii_lowercase();
            assert!(headers.starts_with("http/1.1 200 ok"));
            assert!(headers.contains("content-encoding: gzip"));
            let body = &bytes[head_end + 4..];
            assert_eq!(&body[..2], &[0x1f, 0x8b], "corpo deve ser gzip válido");
        }

        // POST /api/palettes persiste paletas customizadas (sem bloquear contraste baixo) e ignora builtins
        let mut custom_pal = DashboardPalette::default_nestor();
        custom_pal.id = "user-pal-low".into();
        custom_pal.name = "Baixo Contraste Teste".into();
        custom_pal.builtin = false;
        custom_pal.light.text = "#CCCCCC".into();
        let pal_body = serde_json::to_string(&vec![
            DashboardPalette::default_nestor(),
            custom_pal.clone(),
        ])
        .unwrap();
        let req_pal = format!(
            "POST /api/palettes HTTP/1.1\r\nHost: {host}\r\nOrigin: {origin}\r\nX-Nestor-Token: {session_tok}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{pal_body}",
            pal_body.len()
        );
        let (st_pal, raw_pal) = raw_http_request(addr, &req_pal);
        assert_eq!(st_pal, 200);
        assert!(raw_pal.contains("user-pal-low"));
        assert!(
            raw_pal.contains("text/surface"),
            "deve retornar aviso de contraste baixo sem bloquear: {raw_pal}"
        );
        let ev3 = srv.drain_events();
        assert!(ev3.iter().any(|ev| matches!(
            ev,
            DashboardHostEvent::PalettesUpdated { palettes }
                if palettes.len() == 1 && palettes[0].id == "user-pal-low"
        )));

        srv.shutdown();
    }
}
