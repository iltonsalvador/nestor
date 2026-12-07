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

//! Trava de arquivo por documento e detecção preventiva de pastas sincronizadas/rede.
//!
//! O `.eda` usa SQLite com gravação em `.tmp` e rename; manter um arquivo aberto
//! simultaneamente em duas instâncias ou em pastas sincronizadas (OneDrive/Dropbox)
//! pode gerar conflitos ou corrupção, daí a trava cooperativa e o aviso não bloqueante
//! (`docs/05-persistencia-e-intercambio.md`).

use crate::StoreError;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Debug)]
pub struct DocumentLock {
    lock_path: PathBuf,
}

impl DocumentLock {
    /// Adquire trava exclusiva criando `<arquivo>.lock` atomicamente.
    ///
    /// Usa `create_new(true)` (`O_EXCL`) para evitar condição de corrida entre duas
    /// instâncias locais; a remoção ocorre automaticamente no `Drop`.
    pub fn acquire(doc_path: &Path) -> Result<Self, StoreError> {
        let lock_path = lock_path_for(doc_path);
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&lock_path)
        {
            Ok(mut file) => {
                let _ = writeln!(file, "pid={}", std::process::id());
                Ok(Self { lock_path })
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                let detail = fs::read_to_string(&lock_path)
                    .ok()
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "lock ativo".to_string());
                Err(StoreError::LockedByAnotherInstance { detail })
            }
            Err(e) => Err(StoreError::Io(e)),
        }
    }

    #[must_use]
    pub fn lock_path(&self) -> &Path {
        &self.lock_path
    }

    pub fn release(self) {
        drop(self);
    }
}

impl Drop for DocumentLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.lock_path);
    }
}

#[must_use]
pub fn lock_path_for(doc_path: &Path) -> PathBuf {
    let mut os = doc_path.as_os_str().to_os_string();
    os.push(".lock");
    PathBuf::from(os)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SyncWarningKind {
    NetworkShare,
    SyncedFolder(String),
    RemoteMount,
}

/// Detecta se o caminho sugere pasta sincronizada, compartilhamento de rede ou montagem remota.
#[must_use]
pub fn detect_sync_or_network_path(path: &Path) -> Option<SyncWarningKind> {
    let s = path.to_string_lossy();
    let lower = s.to_lowercase();
    if s.starts_with("\\\\") || s.starts_with("//") {
        return Some(SyncWarningKind::NetworkShare);
    }
    let synced_markers = [
        "onedrive",
        "sharepoint",
        "dropbox",
        "google drive",
        "googledrive",
        "nextcloud",
        "owncloud",
        "icloud",
    ];
    for marker in synced_markers {
        if lower.contains(marker) {
            return Some(SyncWarningKind::SyncedFolder(marker.to_string()));
        }
    }
    if lower.contains("/gvfs/") || lower.starts_with("/net/") {
        return Some(SyncWarningKind::RemoteMount);
    }
    None
}

/// Emite aviso preventivo (não bloqueante) se o caminho sugerir pasta sincronizada ou rede.
#[must_use]
pub fn is_likely_synced_or_network_path(path: &Path) -> Option<String> {
    match detect_sync_or_network_path(path)? {
        SyncWarningKind::NetworkShare => Some(
            "O arquivo parece estar em um compartilhamento de rede. Evite manter documentos SQLite ativos diretamente na rede.".to_string(),
        ),
        SyncWarningKind::SyncedFolder(marker) => Some(format!(
            "O caminho parece estar em uma pasta sincronizada ({marker}). Recomenda-se editar em pasta local e copiar depois."
        )),
        SyncWarningKind::RemoteMount => Some(
            "O arquivo parece estar em sistema de arquivos remoto montado. Prefira trabalhar em disco local.".to_string(),
        ),
    }
}
