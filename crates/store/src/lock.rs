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
use nestor_core::RecordId;
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Metadados gravados em JSON no arquivo `<doc>.lock`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LockMetadata {
    pub token: String,
    pub pid: u32,
    pub hostname: String,
    pub started_at: u64,
    #[serde(default)]
    pub heartbeat_at_ms: u64,
    #[serde(default)]
    pub app_version: String,
}

fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[derive(Debug)]
pub struct DocumentLock {
    lock_path: PathBuf,
    token: String,
}

impl DocumentLock {
    /// Adquire trava exclusiva criando `<arquivo>.lock` atomicamente.
    ///
    /// Usa `create_new(true)` (`O_EXCL`) para evitar condição de corrida entre duas
    /// instâncias locais; a remoção no `Drop` valida se o token ainda pertence a esta trava.
    pub fn acquire(doc_path: &Path) -> Result<Self, StoreError> {
        let lock_path = lock_path_for(doc_path);
        let now_ms = now_epoch_ms();
        let meta = LockMetadata {
            token: RecordId::new().to_string(),
            pid: std::process::id(),
            hostname: current_hostname(),
            started_at: now_ms / 1000,
            heartbeat_at_ms: now_ms,
            app_version: env!("CARGO_PKG_VERSION").to_string(),
        };
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&lock_path)
        {
            Ok(mut file) => {
                if let Ok(json) = serde_json::to_string(&meta) {
                    let _ = file.write_all(json.as_bytes());
                } else {
                    let _ = writeln!(file, "pid={}", meta.pid);
                }
                Ok(Self {
                    lock_path,
                    token: meta.token,
                })
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                let detail = match read_lock_metadata(&lock_path) {
                    Some(existing) => format!("pid={}, host={}", existing.pid, existing.hostname),
                    None => fs::read_to_string(&lock_path)
                        .ok()
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| "lock ativo".to_string()),
                };
                Err(StoreError::LockedByAnotherInstance { detail })
            }
            Err(e) => Err(StoreError::Io(e)),
        }
    }

    /// Verifica se há uma trava obsoleta (de processo já encerrado no mesmo host).
    #[must_use]
    pub fn inspect_stale_lock(doc_path: &Path) -> Option<LockMetadata> {
        let lock_path = lock_path_for(doc_path);
        let meta = read_lock_metadata(&lock_path)?;
        if meta.hostname != current_hostname() || meta.pid == 0 {
            return None;
        }
        match is_process_alive(meta.pid) {
            Some(false) => Some(meta),
            _ => None,
        }
    }

    /// Assume uma trava obsoleta validando que o token em disco não mudou antes de removê-la.
    pub fn acquire_replacing_stale(doc_path: &Path) -> Result<Self, StoreError> {
        let Some(stale) = Self::inspect_stale_lock(doc_path) else {
            return Self::acquire(doc_path);
        };
        let lock_path = lock_path_for(doc_path);
        if read_lock_metadata(&lock_path).is_some_and(|cur| cur.token == stale.token) {
            let _ = fs::remove_file(&lock_path);
        }
        Self::acquire(doc_path)
    }

    #[must_use]
    pub fn lock_path(&self) -> &Path {
        &self.lock_path
    }

    #[must_use]
    pub fn token(&self) -> &str {
        &self.token
    }

    /// Atualiza `heartbeat_at_ms` no `.lock` somente se o token em disco ainda pertence a esta instância.
    pub fn refresh_heartbeat(&self) {
        let Some(mut meta) = read_lock_metadata(&self.lock_path) else {
            return;
        };
        if meta.token != self.token {
            return;
        }
        meta.heartbeat_at_ms = now_epoch_ms();
        if let Ok(json) = serde_json::to_string(&meta) {
            let _ =
                nestor_core::atomic_fs::write_bytes_atomic(&self.lock_path, json.as_bytes(), false);
        }
    }

    pub fn release(self) {
        drop(self);
    }
}

impl Drop for DocumentLock {
    fn drop(&mut self) {
        let matches_token =
            read_lock_metadata(&self.lock_path).is_some_and(|meta| meta.token == self.token);
        if matches_token {
            let _ = fs::remove_file(&self.lock_path);
        }
    }
}

fn read_lock_metadata(lock_path: &Path) -> Option<LockMetadata> {
    let raw = fs::read_to_string(lock_path).ok()?;
    serde_json::from_str::<LockMetadata>(raw.trim()).ok()
}

fn current_hostname() -> String {
    if let Ok(h) = std::env::var("HOSTNAME").or_else(|_| std::env::var("COMPUTERNAME")) {
        let t = h.trim();
        if !t.is_empty() {
            return t.to_string();
        }
    }
    #[cfg(unix)]
    if let Ok(h) = fs::read_to_string("/etc/hostname") {
        let t = h.trim();
        if !t.is_empty() {
            return t.to_string();
        }
    }
    "unknown".to_string()
}

fn is_process_alive(pid: u32) -> Option<bool> {
    #[cfg(target_os = "linux")]
    {
        Some(Path::new(&format!("/proc/{pid}")).exists())
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
        use windows_sys::Win32::System::Threading::{
            GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        };
        // SAFETY: `OpenProcess`/`GetExitCodeProcess`/`CloseHandle` são chamadas Win32 padrão
        // sobre um PID inteiro e handle validado antes do uso.
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if handle.is_null() {
                return Some(false);
            }
            let mut exit_code: u32 = 0;
            let ok = GetExitCodeProcess(handle, &mut exit_code);
            CloseHandle(handle);
            if ok != 0 {
                Some(exit_code == STILL_ACTIVE as u32)
            } else {
                None
            }
        }
    }
    #[cfg(all(not(target_os = "linux"), not(windows)))]
    {
        let _ = pid;
        None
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

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_doc(name: &str) -> PathBuf {
        let ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("nestor_lock_test_{name}_{ns}.eda"))
    }

    #[test]
    fn drop_does_not_remove_foreign_token_lock() {
        let doc = temp_doc("foreign_token");
        let lock_a = DocumentLock::acquire(&doc).unwrap();
        let lp = lock_a.lock_path().to_path_buf();

        // Sobrescreve o arquivo com token pertencente a outra instância
        let foreign = LockMetadata {
            token: "foreign-owner-token".to_string(),
            pid: std::process::id(),
            hostname: current_hostname(),
            started_at: 1,
            heartbeat_at_ms: 1000,
            app_version: "0.4.0".to_string(),
        };
        fs::write(&lp, serde_json::to_string(&foreign).unwrap()).unwrap();

        drop(lock_a);
        assert!(
            lp.exists(),
            "Drop de lock antigo não deve remover trava de outro token"
        );
        let _ = fs::remove_file(&lp);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn stale_lock_from_dead_pid_is_detected_and_assumed() {
        let doc = temp_doc("stale_dead");
        let lp = lock_path_for(&doc);
        let stale = LockMetadata {
            token: "dead-proc-token".to_string(),
            pid: u32::MAX - 1,
            hostname: current_hostname(),
            started_at: 1,
            heartbeat_at_ms: 1000,
            app_version: "0.4.0".to_string(),
        };
        fs::write(&lp, serde_json::to_string(&stale).unwrap()).unwrap();

        assert!(matches!(
            DocumentLock::acquire(&doc),
            Err(StoreError::LockedByAnotherInstance { .. })
        ));
        assert!(DocumentLock::inspect_stale_lock(&doc).is_some());

        let new_lock = DocumentLock::acquire_replacing_stale(&doc).unwrap();
        assert_ne!(new_lock.token(), "dead-proc-token");
        new_lock.release();
        assert!(!lp.exists());
    }
}
