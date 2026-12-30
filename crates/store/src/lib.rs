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

//! Persistência local em SQLite (`.eda` v7 multi-abas), gravação atômica, recuperação
//! multi-abas (`.recovery.oplog` v3 + snapshot `.recovery`) e trava de arquivo.
//!
//! Arquivos legados `.eda` v1–v6 são recusados em modo somente leitura sem modificação
//! (`StoreError::UnsupportedLegacyVersion`) e podem ser convertidos offline por
//! `tools/convert_eda_v6_to_v7.py` (`proposta-abas.md` §2.4).

pub mod lock;
pub mod oplog;
pub mod sqlite;
mod v7;

pub use lock::{detect_sync_or_network_path, DocumentLock, LockMetadata, SyncWarningKind};
pub use oplog::{
    append_oplog_effect, append_oplog_operation, oplog_path_for, read_oplog, remove_oplog,
    DocumentIdentity, OplogHeader, OplogReadResult, MAX_FRAME_PAYLOAD_BYTES,
};
pub use sqlite::{diagnose_eda_file, DbStatObject, EdaSizeDiagnosis, SqliteStore};
pub use v7::{LazyLoadedWorkbook, LazySheetEntry, LazyWorkbook};

use nestor_core::{SheetId, Workbook};
use nestor_view::ViewState;
use std::collections::HashMap;
use std::path::Path;
use thiserror::Error;

pub const DOCUMENT_EXTENSION: &str = "eda";
pub const FORMAT_VERSION: i64 = 7;
pub const DOCUMENT_MODE_LOCAL: &str = "local";
/// Número mágico SQLite (`"EDA1"` = 0x45444131).
pub const SQLITE_APP_ID: i32 = 0x4544_4131;

#[derive(Debug, Error)]
pub enum StoreError {
    #[error("o arquivo já está aberto para escrita por outra instância ({detail})")]
    LockedByAnotherInstance { detail: String },
    #[error("este arquivo está no formato antigo v{found} (o Nestor requer v{required}); o arquivo original não foi alterado — converta uma cópia usando tools/convert_eda_v6_to_v7.py")]
    UnsupportedLegacyVersion { found: i64, required: i64 },
    #[error("este documento foi criado por uma versão mais nova (formato v{0}); atualize o aplicativo para editá-lo")]
    UnsupportedFutureVersion(i64),
    #[error("arquivo inválido ou incompatível com o nestor")]
    InvalidFileFormat,
    #[error("corrupção detectada no arquivo SQLite: {0}")]
    CorruptedDocument(String),
    #[error("quadro do journal de recuperação ({bytes} bytes) excede o limite de {limit} bytes")]
    OplogFrameTooLarge { bytes: usize, limit: usize },
    #[error("erro de entrada/saída: {0}")]
    Io(#[from] std::io::Error),
    #[error("erro no banco SQLite: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("erro de serialização: {0}")]
    Serde(#[from] serde_json::Error),
}

/// Mapa de estados de visualização persistíveis por aba (`sheet_views`).
pub type SheetViews = HashMap<SheetId, ViewState>;

/// Par retornado ao abrir ou recuperar um arquivo `.eda` v7 completo.
pub type LoadedWorkbook = (Workbook, SheetViews);

/// Interface de armazenamento (abstração para preparar futura sincronização na v2).
pub trait Store {
    fn load(&self, path: &Path) -> Result<LoadedWorkbook, StoreError>;
    fn save(&self, path: &Path, workbook: &Workbook, views: &SheetViews) -> Result<(), StoreError>;
    fn save_recovery(
        &self,
        path: &Path,
        workbook: &Workbook,
        views: &SheetViews,
    ) -> Result<(), StoreError>;
    fn load_recovery(&self, path: &Path) -> Result<Option<LoadedWorkbook>, StoreError>;
    fn clear_recovery(&self, path: &Path) -> Result<(), StoreError>;
}
