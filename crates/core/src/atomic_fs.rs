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

//! Utilitários centralizados de gravação e substituição atômica de arquivos.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static TEMP_NONCE: AtomicU64 = AtomicU64::new(1);

/// Gera caminho temporário único no mesmo diretório de `dest`:
/// `.{nome}.{pid}.{nonce}.tmp`.
#[must_use]
pub fn unique_temp_path(dest: &Path) -> PathBuf {
    let parent = dest
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let file_name = dest
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("data");
    let pid = std::process::id();
    let nonce = TEMP_NONCE.fetch_add(1, Ordering::Relaxed);
    parent.join(format!(".{file_name}.{pid}.{nonce}.tmp"))
}

/// Cria exclusivamente um arquivo temporário único via `OpenOptions::create_new(true)`.
///
/// Em Unix com `private_unix_mode == true`, aplica modo `0o600` diretamente na criação
/// para evitar janela de exposição com umask padrão.
pub fn create_unique_temp_file(
    dest: &Path,
    private_unix_mode: bool,
) -> io::Result<(PathBuf, File)> {
    for _ in 0..16 {
        let tmp_path = unique_temp_path(dest);
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        if private_unix_mode {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        #[cfg(not(unix))]
        let _ = private_unix_mode;
        match opts.open(&tmp_path) {
            Ok(file) => return Ok((tmp_path, file)),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "unable to allocate unique temporary file",
    ))
}

/// Reserva exclusivamente um arquivo temporário único e fecha o handle para uso por
/// bibliotecas que abrem por caminho (SQLite, `rust_xlsxwriter`).
pub fn reserve_unique_temp_path(dest: &Path, private_unix_mode: bool) -> io::Result<PathBuf> {
    let (path, file) = create_unique_temp_file(dest, private_unix_mode)?;
    drop(file);
    Ok(path)
}

/// Substitui `dest_path` por `tmp_path` sem apagar o destino antes.
///
/// `std::fs::rename` substitui destinos existentes atomicamente em POSIX e via
/// `MoveFileExW(..., MOVEFILE_REPLACE_EXISTING)` no Windows (`std::fs::rename` docs).
/// Em Unix, sincroniza também o diretório pai.
pub fn replace_file_atomic(tmp_path: &Path, dest_path: &Path) -> io::Result<()> {
    fs::rename(tmp_path, dest_path)?;
    #[cfg(unix)]
    if let Some(parent) = dest_path.parent().filter(|p| !p.as_os_str().is_empty()) {
        if let Ok(dir) = File::open(parent) {
            let _ = dir.sync_all();
        }
    }
    Ok(())
}

/// Grava `bytes` em arquivo temporário exclusivo, chama `sync_all()` e substitui `dest_path`.
/// Remove o temporário automaticamente em caso de falha antes ou durante a troca.
pub fn write_bytes_atomic(
    dest_path: &Path,
    bytes: &[u8],
    private_unix_mode: bool,
) -> io::Result<()> {
    let (tmp_path, mut file) = create_unique_temp_file(dest_path, private_unix_mode)?;
    let write_res = (|| -> io::Result<()> {
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(())
    })();
    drop(file);

    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    if let Err(err) = replace_file_atomic(&tmp_path, dest_path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_dir(tag: &str) -> PathBuf {
        static TEST_SEQ: AtomicU64 = AtomicU64::new(1);
        let id = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "nestor_atomic_fs_test_{tag}_{}_{id}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn unique_temp_reservations_never_collide() {
        let dir = test_dir("unique");
        let target = dir.join("doc.eda");
        let mut paths = Vec::new();
        for _ in 0..32 {
            paths.push(reserve_unique_temp_path(&target, false).unwrap());
        }
        let unique: std::collections::HashSet<_> = paths.iter().collect();
        assert_eq!(unique.len(), 32);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn simulated_failure_before_replace_preserves_original_destination() {
        let dir = test_dir("preserve");
        let target = dir.join("doc.eda");
        fs::write(&target, b"original-intact").unwrap();

        let (tmp_path, mut f) = create_unique_temp_file(&target, true).unwrap();
        f.write_all(b"partial-uncommitted").unwrap();
        drop(f);
        // Simula falha antes de replace_file_atomic limpando o temporário
        let _ = fs::remove_file(&tmp_path);

        assert_eq!(fs::read(&target).unwrap(), b"original-intact");

        // E substituição bem-sucedida sobrescreve destino existente mantendo atomicidade
        write_bytes_atomic(&target, b"updated-content", true).unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"updated-content");

        let _ = fs::remove_dir_all(&dir);
    }
}
