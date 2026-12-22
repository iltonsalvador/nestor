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

//! Persistência local em SQLite, gravação atômica, recuperação, migrações e trava de arquivo.
//!
//! Serializa o modelo `nestor_core::Document` e o estado persistível de visão
//! (`nestor_view::ViewState`) para o formato compacto `.eda` v6 (com migração automática
//! de arquivos v1–v5 e backup `.v<N>.bak`). Histórico de undo/redo, caches de
//! avaliação/visão e seleção ativa permanecem apenas em memória
//! (`docs/05-persistencia-e-intercambio.md`, `docs/08-evolucao-persistencia.md`).

pub mod lock;
pub mod oplog;
pub mod sqlite;
mod v6;

pub use lock::{detect_sync_or_network_path, DocumentLock, LockMetadata, SyncWarningKind};
pub use oplog::{
    append_oplog_operation, oplog_path_for, read_oplog, remove_oplog, DocumentIdentity,
    OplogHeader, OplogReadResult,
};
pub use sqlite::{diagnose_eda_file, DbStatObject, EdaSizeDiagnosis, SqliteStore};

use nestor_core::Document;
use nestor_view::ViewState;
use std::path::Path;
use thiserror::Error;

pub const DOCUMENT_EXTENSION: &str = "eda";
pub const FORMAT_VERSION: i64 = 6;
pub const DOCUMENT_MODE_LOCAL: &str = "local";
/// Número mágico SQLite (`"EDA1"` = 0x45444131).
pub const SQLITE_APP_ID: i32 = 0x4544_4131;

#[derive(Debug, Error)]
pub enum StoreError {
    #[error("o arquivo já está aberto para escrita por outra instância ({detail})")]
    LockedByAnotherInstance { detail: String },
    #[error("este documento foi criado por uma versão mais nova (formato v{0}); atualize o aplicativo para editá-lo")]
    UnsupportedFutureVersion(i64),
    #[error("arquivo inválido ou incompatível com o nestor")]
    InvalidFileFormat,
    #[error("corrupção detectada no arquivo SQLite: {0}")]
    CorruptedDocument(String),
    #[error("erro de entrada/saída: {0}")]
    Io(#[from] std::io::Error),
    #[error("erro no banco SQLite: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("erro de serialização: {0}")]
    Serde(#[from] serde_json::Error),
}

/// Interface de armazenamento (abstração para preparar futura sincronização na v2).
///
/// Desacopla a aplicação do backend SQLite para permitir testes e futura camada
/// colaborativa sem reescrever o estado do editor (`docs/05-persistencia-e-intercambio.md`).
pub trait Store {
    fn load(&self, path: &Path) -> Result<(Document, ViewState), StoreError>;
    fn save(&self, path: &Path, doc: &Document, view: &ViewState) -> Result<(), StoreError>;
    fn save_recovery(
        &self,
        path: &Path,
        doc: &Document,
        view: &ViewState,
    ) -> Result<(), StoreError>;
    fn load_recovery(&self, path: &Path) -> Result<Option<(Document, ViewState)>, StoreError>;
    fn clear_recovery(&self, path: &Path) -> Result<(), StoreError>;
}
