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

//! Implementação SQLite do `Store` para `.eda` v7 (multi-abas), com escrita atômica,
//! recusa somente leitura de versões legadas (`1..=6`) e recuperação multi-abas via
//! `.recovery.oplog` v3 + snapshot `.recovery`.

use crate::{Store, StoreError, FORMAT_VERSION, SQLITE_APP_ID};
use nestor_core::{SheetId, Workbook};
use nestor_view::ViewState;
use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

#[derive(Debug, Default, Clone, Copy)]
pub struct SqliteStore;

impl SqliteStore {
    #[must_use]
    pub const fn new() -> Self {
        Self
    }

    #[must_use]
    pub fn recovery_path_for(doc_path: &Path) -> PathBuf {
        let mut os = doc_path.as_os_str().to_os_string();
        os.push(".recovery");
        PathBuf::from(os)
    }

    fn verify_recovery_sqlite_readable(path: &Path) -> bool {
        if verify_sqlite_header(path).is_err() {
            return false;
        }
        let Ok(conn) = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        ) else {
            return false;
        };
        let quick_ok = conn
            .query_row("PRAGMA quick_check", [], |r| r.get::<_, String>(0))
            .is_ok_and(|s| s == "ok");
        if !quick_ok {
            return false;
        }
        conn.query_row("PRAGMA application_id", [], |r| r.get::<_, i32>(0))
            .is_ok_and(|id| id == SQLITE_APP_ID)
    }

    #[must_use]
    pub fn has_recovery(doc_path: &Path) -> bool {
        let base_id = Self::read_document_identity(doc_path);
        let rec_path = Self::recovery_path_for(doc_path);
        if rec_path.exists() && Self::verify_recovery_sqlite_readable(&rec_path) {
            let valid_snapshot = match (Self::read_recovery_meta(&rec_path), base_id) {
                (Some((meta_base, _)), Some(bid)) => meta_base == bid,
                (Some(_), None) => false,
                (None, _) => true,
            };
            if valid_snapshot {
                return true;
            }
        }
        if let Ok(Some(oplog)) = crate::read_oplog(doc_path) {
            if let Some(bid) = base_id {
                return oplog.header.identity == bid && !oplog.effects.is_empty();
            }
        }
        false
    }

    fn read_recovery_meta(path: &Path) -> Option<(crate::DocumentIdentity, [u8; 16])> {
        let conn = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .ok()?;
        let row: Option<(Vec<u8>, i64, Vec<u8>)> = conn
            .query_row(
                "SELECT base_document_id, base_revision, snapshot_token FROM recovery_meta WHERE id = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .ok()
            .flatten();
        let (base_blob, base_rev, token_blob) = row?;
        if base_blob.len() != 16 || token_blob.len() != 16 || base_rev < 0 {
            return None;
        }
        let mut base_doc_id = [0u8; 16];
        base_doc_id.copy_from_slice(&base_blob);
        let mut token = [0u8; 16];
        token.copy_from_slice(&token_blob);
        Some((
            crate::DocumentIdentity {
                document_id: base_doc_id,
                revision: base_rev as u64,
            },
            token,
        ))
    }

    /// Lê a identidade `(document_id, revision)` de um arquivo `.eda` salvo (para vincular `.recovery.oplog`).
    #[must_use]
    pub fn read_document_identity(path: &Path) -> Option<crate::DocumentIdentity> {
        let conn = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .ok()?;
        let row: Option<(Vec<u8>, i64)> = conn
            .query_row(
                "SELECT document_id, revision FROM document_meta WHERE id = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .ok()
            .flatten();
        if let Some((blob, rev)) = row {
            if blob.len() == 16 && rev >= 0 {
                let mut document_id = [0u8; 16];
                document_id.copy_from_slice(&blob);
                return Some(crate::DocumentIdentity {
                    document_id,
                    revision: rev as u64,
                });
            }
        }
        None
    }

    /// Escreve o workbook v7 em `<path>.tmp`, valida integridade (`PRAGMA foreign_key_check`),
    /// sincroniza no disco e substitui o destino atomicamente.
    fn write_sqlite_atomic(
        &self,
        path: &Path,
        workbook: &Workbook,
        views: &HashMap<SheetId, ViewState>,
    ) -> Result<crate::DocumentIdentity, StoreError> {
        let prev_identity = if path.exists() {
            Self::read_document_identity(path)
        } else {
            None
        };
        self.write_sqlite_atomic_with_opts(path, workbook, views, prev_identity, None)
    }

    fn write_sqlite_atomic_with_opts(
        &self,
        path: &Path,
        workbook: &Workbook,
        views: &HashMap<SheetId, ViewState>,
        prev_identity: Option<crate::DocumentIdentity>,
        recovery_anchor: Option<(crate::DocumentIdentity, [u8; 16])>,
    ) -> Result<crate::DocumentIdentity, StoreError> {
        self.write_sqlite_atomic_preserving_unloaded(
            None,
            path,
            workbook,
            views,
            &std::collections::HashSet::new(),
            prev_identity,
            recovery_anchor,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn write_sqlite_atomic_preserving_unloaded(
        &self,
        src_path: Option<&Path>,
        path: &Path,
        workbook: &Workbook,
        views: &HashMap<SheetId, ViewState>,
        unloaded_sheet_ids: &std::collections::HashSet<SheetId>,
        prev_identity: Option<crate::DocumentIdentity>,
        recovery_anchor: Option<(crate::DocumentIdentity, [u8; 16])>,
    ) -> Result<crate::DocumentIdentity, StoreError> {
        let t0 = std::time::Instant::now();
        let tmp_path = nestor_core::atomic_fs::reserve_unique_temp_path(path, false)?;

        let write_result = (|| -> Result<crate::DocumentIdentity, StoreError> {
            let mut conn = Connection::open(&tmp_path)?;
            let identity = crate::v7::write_v7_preserving_unloaded(
                &mut conn,
                src_path,
                workbook,
                views,
                unloaded_sheet_ids,
                prev_identity,
            )?;

            if let Some((base_id, snapshot_token)) = recovery_anchor {
                conn.execute_batch(
                    "CREATE TABLE recovery_meta (
                        id INTEGER PRIMARY KEY CHECK (id = 1),
                        base_document_id BLOB NOT NULL,
                        base_revision INTEGER NOT NULL,
                        snapshot_token BLOB NOT NULL
                    );",
                )?;
                conn.execute(
                    "INSERT INTO recovery_meta (id, base_document_id, base_revision, snapshot_token)
                     VALUES (1, ?1, ?2, ?3)",
                    params![
                        base_id.document_id.as_slice(),
                        base_id.revision as i64,
                        snapshot_token.as_slice(),
                    ],
                )?;
            }

            let fk_err: Option<String> = conn
                .query_row("PRAGMA foreign_key_check", [], |r| r.get::<_, String>(0))
                .optional()?;
            if let Some(tbl) = fk_err {
                return Err(StoreError::CorruptedDocument(format!(
                    "foreign_key_check falhou na tabela {tbl}"
                )));
            }
            Ok(identity)
        })();

        let identity = match write_result {
            Ok(id) => id,
            Err(err) => {
                let _ = fs::remove_file(&tmp_path);
                return Err(err);
            }
        };

        if let Ok(f) = fs::File::open(&tmp_path) {
            let _ = f.sync_all();
        }
        if let Err(err) = nestor_core::atomic_fs::replace_file_atomic(&tmp_path, path) {
            let _ = fs::remove_file(&tmp_path);
            return Err(err.into());
        }
        tracing::info!(
            elapsed_ms = t0.elapsed().as_millis() as u64,
            sheets = workbook.sheets.len(),
            unloaded_preserved = unloaded_sheet_ids.len(),
            records = workbook.total_records(),
            revision = identity.revision,
            "saved .eda v7 atomically"
        );
        Ok(identity)
    }

    /// Salva um `.eda` v7 preservando abas `Unloaded` diretamente do `src_path` via
    /// `ATTACH DATABASE`, sem instanciá-las em RAM (`T36`). Funciona tanto para `Salvar`
    /// (`src_path == dst_path`) quanto para `Salvar como` (`src_path != dst_path`).
    pub fn save_preserving_unloaded(
        &self,
        src_path: &Path,
        dst_path: &Path,
        workbook: &Workbook,
        views: &HashMap<SheetId, ViewState>,
        unloaded_sheet_ids: &std::collections::HashSet<SheetId>,
    ) -> Result<(), StoreError> {
        let prev_identity = if dst_path.exists() {
            Self::read_document_identity(dst_path)
        } else {
            None
        };
        self.write_sqlite_atomic_preserving_unloaded(
            Some(src_path),
            dst_path,
            workbook,
            views,
            unloaded_sheet_ids,
            prev_identity,
            None,
        )?;
        Ok(())
    }

    /// Grava snapshot de recuperação preservando abas `Unloaded` a partir de `doc_path` (`T36`).
    pub fn save_recovery_snapshot_preserving_unloaded(
        &self,
        doc_path: &Path,
        base_identity: Option<crate::DocumentIdentity>,
        workbook: &Workbook,
        views: &HashMap<SheetId, ViewState>,
        unloaded_sheet_ids: &std::collections::HashSet<SheetId>,
    ) -> Result<crate::DocumentIdentity, StoreError> {
        let rec_path = Self::recovery_path_for(doc_path);
        let snapshot_token = *uuid::Uuid::new_v4().as_bytes();
        let anchor = base_identity.map(|bi| (bi, snapshot_token));
        let src_opt = (!unloaded_sheet_ids.is_empty()).then_some(doc_path);
        let written_identity = self.write_sqlite_atomic_preserving_unloaded(
            src_opt,
            &rec_path,
            workbook,
            views,
            unloaded_sheet_ids,
            base_identity,
            anchor,
        )?;
        crate::remove_oplog(doc_path);
        Ok(match base_identity {
            Some(bi) => crate::DocumentIdentity {
                document_id: snapshot_token,
                revision: bi.revision,
            },
            None => written_identity,
        })
    }

    /// Abre um arquivo `.eda` v7 carregando registros/valores **apenas** da aba ativa (`T35`).
    pub fn load_lazy(&self, path: &Path) -> Result<crate::LazyLoadedWorkbook, StoreError> {
        let t0 = std::time::Instant::now();
        let (conn, format_version) = open_and_validate_v7_readonly(path)?;
        let res = crate::v7::read_v7_lazy(&conn, format_version)?;
        tracing::info!(
            elapsed_ms = t0.elapsed().as_millis() as u64,
            sheets = res.0.sheets.len(),
            loaded_sheets = res.0.sheets.iter().filter(|s| s.doc.is_some()).count(),
            format_version,
            "loaded .eda v7 workbook lazily"
        );
        Ok(res)
    }

    /// Carrega sob demanda os registros/valores/formatos/exceções de uma única aba (`T35`).
    pub fn load_sheet(
        &self,
        path: &Path,
        sheet_id: SheetId,
        title: &str,
        schema: nestor_core::Schema,
    ) -> Result<nestor_core::Document, StoreError> {
        let (conn, _) = open_and_validate_v7_readonly(path)?;
        crate::v7::read_v7_single_sheet(&conn, sheet_id, title, schema)
    }

    /// Grava snapshot atômico de recuperação (`<doc>.recovery`) contendo **todas as abas**,
    /// vinculado estritamente a `(base_document_id, base_revision)` do `.eda` salvo via
    /// tabela `recovery_meta`, remove eventual `.recovery.oplog` suplantado e retorna a
    /// identidade única do snapshot (`snapshot_token`, `base_revision`) para reancorar
    /// operações futuras no `.recovery.oplog`.
    pub fn save_recovery_snapshot(
        &self,
        doc_path: &Path,
        base_identity: Option<crate::DocumentIdentity>,
        workbook: &Workbook,
        views: &HashMap<SheetId, ViewState>,
    ) -> Result<crate::DocumentIdentity, StoreError> {
        let rec_path = Self::recovery_path_for(doc_path);
        let snapshot_token = *uuid::Uuid::new_v4().as_bytes();
        let anchor = base_identity.map(|bi| (bi, snapshot_token));
        let written_identity =
            self.write_sqlite_atomic_with_opts(&rec_path, workbook, views, base_identity, anchor)?;
        crate::remove_oplog(doc_path);
        Ok(match base_identity {
            Some(bi) => crate::DocumentIdentity {
                document_id: snapshot_token,
                revision: bi.revision,
            },
            None => written_identity,
        })
    }

    fn read_sqlite(
        &self,
        path: &Path,
    ) -> Result<(Workbook, HashMap<SheetId, ViewState>), StoreError> {
        let t0 = std::time::Instant::now();
        let (conn, format_version) = open_and_validate_v7_readonly(path)?;
        let res = crate::v7::read_v7(&conn, format_version)?;
        tracing::info!(
            elapsed_ms = t0.elapsed().as_millis() as u64,
            sheets = res.0.sheets.len(),
            records = res.0.total_records(),
            format_version,
            "loaded .eda v7 workbook"
        );
        Ok(res)
    }
}

fn open_and_validate_v7_readonly(path: &Path) -> Result<(Connection, i64), StoreError> {
    verify_sqlite_header(path)?;
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    let _ = conn.execute_batch("PRAGMA cache_size = -64000;");

    let quick: String = conn
        .query_row("PRAGMA quick_check", [], |r| r.get(0))
        .map_err(|e| StoreError::CorruptedDocument(e.to_string()))?;
    if quick != "ok" {
        return Err(StoreError::CorruptedDocument(quick));
    }

    let app_id: i32 = conn.query_row("PRAGMA application_id", [], |r| r.get(0))?;
    if app_id != SQLITE_APP_ID {
        return Err(StoreError::InvalidFileFormat);
    }

    let format_version: i64 = conn
        .query_row(
            "SELECT format_version FROM document_meta WHERE id = 1",
            [],
            |r| r.get(0),
        )
        .map_err(|_| StoreError::InvalidFileFormat)?;

    if format_version < 1 {
        return Err(StoreError::CorruptedDocument(format!(
            "format_version inválido: {format_version}"
        )));
    }
    if format_version < FORMAT_VERSION {
        return Err(StoreError::UnsupportedLegacyVersion {
            found: format_version,
            required: FORMAT_VERSION,
        });
    }
    Ok((conn, format_version))
}

impl Store for SqliteStore {
    fn load(&self, path: &Path) -> Result<(Workbook, HashMap<SheetId, ViewState>), StoreError> {
        self.read_sqlite(path)
    }

    fn save(
        &self,
        path: &Path,
        workbook: &Workbook,
        views: &HashMap<SheetId, ViewState>,
    ) -> Result<(), StoreError> {
        self.write_sqlite_atomic(path, workbook, views)?;
        Ok(())
    }

    fn save_recovery(
        &self,
        path: &Path,
        workbook: &Workbook,
        views: &HashMap<SheetId, ViewState>,
    ) -> Result<(), StoreError> {
        let base_id = if path.exists() {
            Self::read_document_identity(path)
        } else {
            None
        };
        self.save_recovery_snapshot(path, base_id, workbook, views)?;
        Ok(())
    }

    fn load_recovery(&self, path: &Path) -> Result<Option<crate::LoadedWorkbook>, StoreError> {
        let rec_path = Self::recovery_path_for(path);
        let base_id = Self::read_document_identity(path);
        if rec_path.exists() {
            let meta = Self::read_recovery_meta(&rec_path);
            let snapshot_oplog_anchor = match (meta, base_id) {
                (Some((meta_base, token)), Some(bid)) if meta_base == bid => {
                    Some(Some(crate::DocumentIdentity {
                        document_id: token,
                        revision: meta_base.revision,
                    }))
                }
                (Some(_), _) => {
                    tracing::warn!(
                        "ignoring stale .recovery snapshot because base .eda identity/revision changed"
                    );
                    None
                }
                (None, _) => Some(Self::read_document_identity(&rec_path)),
            };

            if let Some(oplog_anchor) = snapshot_oplog_anchor {
                let (mut wb, mut views) = self.read_sqlite(&rec_path)?;
                if let Some(oplog) = crate::read_oplog(path)? {
                    if let Some(anchor) = oplog_anchor {
                        if oplog.header.identity == anchor {
                            for effect in oplog.effects {
                                if let Err(err) =
                                    nestor_core::apply_workbook_replay_effect(&mut wb, &effect)
                                {
                                    tracing::warn!(
                                        ?err,
                                        "failed to replay recovery effect over .recovery snapshot"
                                    );
                                }
                            }
                            ensure_views_for_workbook(&wb, &mut views);
                        } else {
                            tracing::warn!(
                                "ignoring .recovery.oplog because .recovery snapshot token/revision changed"
                            );
                        }
                    }
                }
                return Ok(Some((wb, views)));
            }
        }

        if let Some(oplog) = crate::read_oplog(path)? {
            if let Some(base_id) = base_id {
                if oplog.header.identity == base_id {
                    if oplog.effects.is_empty() {
                        return Ok(None);
                    }
                    let (mut wb, mut views) = self.read_sqlite(path)?;
                    for effect in oplog.effects {
                        if let Err(err) =
                            nestor_core::apply_workbook_replay_effect(&mut wb, &effect)
                        {
                            tracing::warn!(?err, "failed to replay recovery effect over base .eda");
                        }
                    }
                    ensure_views_for_workbook(&wb, &mut views);
                    return Ok(Some((wb, views)));
                }
                tracing::warn!(
                    "ignoring .recovery.oplog because base .eda identity/revision changed"
                );
            }
        }
        Ok(None)
    }

    fn clear_recovery(&self, path: &Path) -> Result<(), StoreError> {
        crate::remove_oplog(path);
        let rec_path = Self::recovery_path_for(path);
        if rec_path.exists() {
            fs::remove_file(rec_path)?;
        }
        Ok(())
    }
}

fn ensure_views_for_workbook(wb: &Workbook, views: &mut HashMap<SheetId, ViewState>) {
    let valid_ids: std::collections::HashSet<SheetId> =
        wb.sheets.iter().map(|s| s.meta.id).collect();
    views.retain(|sid, _| valid_ids.contains(sid));
    for sheet in &wb.sheets {
        views.entry(sheet.meta.id).or_default();
    }
}

fn verify_sqlite_header(path: &Path) -> Result<(), StoreError> {
    let mut f = fs::File::open(path)?;
    let mut header = [0u8; 16];
    if f.read(&mut header)? < 16 || &header != b"SQLite format 3\0" {
        return Err(StoreError::InvalidFileFormat);
    }
    Ok(())
}

#[derive(Clone, Debug)]
pub struct DbStatObject {
    pub name: String,
    pub pgsize_bytes: u64,
    pub payload_bytes: u64,
    pub unused_bytes: u64,
    pub page_count: u64,
}

#[derive(Clone, Debug)]
pub struct EdaSizeDiagnosis {
    pub file_bytes: u64,
    pub page_size: u64,
    pub page_count: u64,
    pub freelist_count: u64,
    pub record_count: u64,
    pub cell_count: u64,
    pub objects: Vec<DbStatObject>,
    pub vacuum_4k_bytes: Option<u64>,
    pub vacuum_8k_bytes: Option<u64>,
    pub vacuum_16k_bytes: Option<u64>,
    pub no_parent_idx_bytes: Option<u64>,
    pub v6_without_rowid_bytes: Option<u64>,
    pub v6_compact_int_ids_bytes: Option<u64>,
}

fn query_dbstat_cli(path: &Path) -> Vec<DbStatObject> {
    let Ok(out) = std::process::Command::new("sqlite3")
        .arg("-readonly")
        .arg("-separator")
        .arg("|")
        .arg(path)
        .arg("SELECT name, SUM(pgsize), SUM(payload), SUM(unused), COUNT(*) FROM dbstat GROUP BY name ORDER BY SUM(pgsize) DESC;")
        .output()
    else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut rows = Vec::new();
    for line in text.lines() {
        let mut parts = line.split('|');
        let (Some(name), Some(pg), Some(pay), Some(un), Some(cnt)) = (
            parts.next(),
            parts.next(),
            parts.next(),
            parts.next(),
            parts.next(),
        ) else {
            continue;
        };
        if let (Ok(pgsize_bytes), Ok(payload_bytes), Ok(unused_bytes), Ok(page_count)) = (
            pg.trim().parse::<u64>(),
            pay.trim().parse::<u64>(),
            un.trim().parse::<u64>(),
            cnt.trim().parse::<u64>(),
        ) {
            rows.push(DbStatObject {
                name: name.to_string(),
                pgsize_bytes,
                payload_bytes,
                unused_bytes,
                page_count,
            });
        }
    }
    rows
}

fn query_dbstat(conn: &Connection, path: &Path) -> Vec<DbStatObject> {
    if let Ok(mut stmt) = conn.prepare(
        "SELECT name, SUM(pgsize), SUM(payload), SUM(unused), COUNT(*) FROM dbstat GROUP BY name ORDER BY SUM(pgsize) DESC",
    ) {
        if let Ok(iter) = stmt.query_map([], |row| {
            Ok(DbStatObject {
                name: row.get(0)?,
                pgsize_bytes: row.get::<_, i64>(1)?.max(0) as u64,
                payload_bytes: row.get::<_, i64>(2)?.max(0) as u64,
                unused_bytes: row.get::<_, i64>(3)?.max(0) as u64,
                page_count: row.get::<_, i64>(4)?.max(0) as u64,
            })
        }) {
            let collected: Vec<DbStatObject> = iter.flatten().collect();
            if !collected.is_empty() {
                return collected;
            }
        }
    }
    query_dbstat_cli(path)
}

/// Diagnostica tamanho físico por tabela/índice em `.eda` v7 e mede reduções em cópias temporárias.
pub fn diagnose_eda_file(path: &Path, work_dir: &Path) -> Result<EdaSizeDiagnosis, StoreError> {
    let file_bytes = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    let page_size = conn
        .query_row("PRAGMA page_size", [], |r| r.get::<_, i64>(0))
        .unwrap_or(8192)
        .max(0) as u64;
    let page_count = conn
        .query_row("PRAGMA page_count", [], |r| r.get::<_, i64>(0))
        .unwrap_or(0)
        .max(0) as u64;
    let freelist_count = conn
        .query_row("PRAGMA freelist_count", [], |r| r.get::<_, i64>(0))
        .unwrap_or(0)
        .max(0) as u64;
    let record_count = conn
        .query_row("SELECT COUNT(*) FROM records", [], |r| r.get::<_, i64>(0))
        .unwrap_or(0)
        .max(0) as u64;
    let cell_count = conn
        .query_row("SELECT COUNT(*) FROM scalar_values", [], |r| {
            r.get::<_, i64>(0)
        })
        .unwrap_or(0)
        .max(0) as u64;
    let objects = query_dbstat(&conn, path);
    drop(conn);

    let run_copy_experiment = |label: &str, sql_batch: &str| -> Option<u64> {
        let tmp_copy = work_dir.join(format!("diag_{label}.eda"));
        fs::copy(path, &tmp_copy).ok()?;
        let res = Connection::open(&tmp_copy).ok().and_then(|c| {
            c.execute_batch(sql_batch).ok()?;
            drop(c);
            fs::metadata(&tmp_copy).ok().map(|m| m.len())
        });
        let _ = fs::remove_file(&tmp_copy);
        res
    };

    let vacuum_4k_bytes = run_copy_experiment("vac4k", "PRAGMA page_size = 4096; VACUUM;");
    let vacuum_8k_bytes = run_copy_experiment("vac8k", "PRAGMA page_size = 8192; VACUUM;");
    let vacuum_16k_bytes = run_copy_experiment("vac16k", "PRAGMA page_size = 16384; VACUUM;");
    let no_parent_idx_bytes = run_copy_experiment(
        "noparentidx",
        "DROP INDEX IF EXISTS idx_records_sheet_parent; VACUUM;",
    );

    Ok(EdaSizeDiagnosis {
        file_bytes,
        page_size,
        page_count,
        freelist_count,
        record_count,
        cell_count,
        objects,
        vacuum_4k_bytes,
        vacuum_8k_bytes,
        vacuum_16k_bytes,
        no_parent_idx_bytes,
        v6_without_rowid_bytes: vacuum_8k_bytes.or(Some(file_bytes)),
        v6_compact_int_ids_bytes: vacuum_8k_bytes.or(Some(file_bytes)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{detect_sync_or_network_path, DocumentLock};
    use nestor_core::synthetic::build_demo_document;
    use nestor_core::{
        CellAddress, CellOverride, ColorRgba, ColumnGroup, ColumnGroupId, CrossSheetDep,
        CustomFormatDef, CustomFormatId, DataOp, Decimal, Document, FieldDef, Format,
        ImportHistoryEntry, ImportProfileRecord, NaiveDate, Operation, RecordId, RecordSubtree,
        ScalarKind, Schema, SheetEntry, SheetMeta, UniquePolicy, UniqueScope, Value,
        WorkbookHistory, WorkbookMetaOp, WorkbookReplayEffect,
    };
    use nestor_view::{AggKind, SortDirection};
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_file(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("eda_v7_test_{name}_{nanos}.eda"))
    }

    fn single_sheet_wb(doc: Document, name: &str) -> (Workbook, HashMap<SheetId, ViewState>) {
        let wb = Workbook::from_single_document(doc, name);
        let mut views = HashMap::new();
        views.insert(wb.active_sheet_id, ViewState::new());
        (wb, views)
    }

    fn build_catalog_doc() -> (
        Document,
        nestor_core::TypeId,
        nestor_core::FieldId,
        nestor_core::FieldId,
    ) {
        let mut schema = Schema::new_empty_with_root_name("Pedido");
        let root_tid = schema.root_type;
        let f_nome = FieldDef::scalar("Cliente", ScalarKind::Text);
        let f_preco = FieldDef::scalar("Preço", ScalarKind::Number);
        let nome_id = f_nome.id;
        let preco_id = f_preco.id;
        schema.type_def_mut(root_tid).unwrap().fields = vec![f_nome, f_preco];
        let mut doc = Document::from_parts("MultiDoc", schema);
        let mut sub = RecordSubtree::new_empty(RecordId::new(), root_tid);
        sub.scalar_values
            .insert(nome_id, Value::Text("Fornecedor Alpha".into()));
        sub.scalar_values
            .insert(preco_id, Value::Number(Decimal::from_i64(42)));
        doc.insert_subtree_at(None, 0, sub);
        (doc, root_tid, nome_id, preco_id)
    }

    #[test]
    fn sqlite_v7_multi_sheet_roundtrip_preserves_everything_t02_t03() {
        let path = temp_file("multi_roundtrip");
        let (mut doc1, ids1) = build_demo_document();
        let first_root = doc1.root_records[0];
        let invalid_addr = CellAddress::new(first_root, ids1.ped_num);
        doc1.record_mut(first_root).unwrap().set_scalar(
            ids1.ped_num,
            Value::Invalid {
                raw: "ABC-501".into(),
                target: ScalarKind::Number,
            },
        );
        doc1.record_mut(first_root)
            .unwrap()
            .set_scalar(ids1.ped_data, Value::Time(9 * 3600 + 30 * 60));
        doc1.schema.set_field_width(ids1.ped_cliente, Some(245));
        let f_cli = doc1
            .schema
            .type_def_mut(ids1.root_type)
            .unwrap()
            .field_mut(ids1.ped_cliente)
            .unwrap();
        f_cli.unique_policy = UniquePolicy::Enforce;
        f_cli.unique_scope = UniqueScope::WithinParent;

        let mut total_field = FieldDef::scalar("Total", ScalarKind::Number);
        let canon = format!("=@F({})*@F({})", ids1.item_qtde.0, ids1.item_unit.0);
        total_field.formula = Some(canon.clone());
        let total_fid = total_field.id;
        doc1.schema
            .type_def_mut(ids1.item_type)
            .unwrap()
            .fields
            .push(total_field);
        let first_item = doc1.record(first_root).unwrap().children(ids1.ped_itens)[0];
        let second_item = doc1.record(first_root).unwrap().children(ids1.ped_itens)[1];
        doc1.cell_overrides.insert(
            CellAddress::new(first_item, total_fid),
            CellOverride::Literal(Value::Number(Decimal::from_i64(999))),
        );
        doc1.cell_overrides.insert(
            CellAddress::new(second_item, total_fid),
            CellOverride::Formula(format!("=@F({})*10", ids1.item_qtde.0)),
        );
        let gid = ColumnGroupId::new();
        doc1.schema.column_groups.push(ColumnGroup {
            id: gid,
            type_id: ids1.item_type,
            fields: vec![ids1.item_prod, ids1.item_qtde],
            summary_on_left: true,
        });
        let r_hl = nestor_core::ConditionalFormatRule::new(
            ids1.item_unit,
            nestor_core::ConditionalRuleKind::Highlight {
                condition: nestor_core::HighlightCondition::GreaterThan("10".into()),
                style: Format {
                    bold: Some(true),
                    ..Format::default()
                },
            },
        );
        doc1.schema.conditional_formats.push(r_hl.clone());
        let gantt = nestor_core::BlockChartDef::new_gantt(
            ids1.item_type,
            "Cronograma",
            nestor_core::GanttChartConfig {
                task_field: Some(ids1.item_prod),
                start_field: ids1.item_qtde,
                end_field: ids1.item_unit,
                progress_field: None,
                scale_scope: nestor_core::GanttScaleScope::WholeBlock,
                done_color: Some(ColorRgba::new(22, 163, 74, 255)),
                remaining_color: Some(ColorRgba::new(245, 158, 11, 255)),
                zero_color: Some(ColorRgba::new(148, 163, 184, 255)),
            },
        );
        doc1.schema.charts.push(gantt.clone());

        // Segunda e terceira abas independentes (inclusive com bloco homônimo "Pedido", UUIDs próprios)
        let (doc2, root2_tid, _cli2_fid, preco2_fid) = build_catalog_doc();
        let sheet3 = SheetEntry::new_empty("Resumo", "Pedido", "MultiDoc");

        let mut meta1 = SheetMeta::new("Pedidos");
        meta1.color = Some(ColorRgba::new(37, 99, 235, 255));
        meta1.icon = Some("table".into());
        meta1.data_revision = 4;

        let mut meta2 = SheetMeta::new("Catálogo");
        meta2.color = Some(ColorRgba::new(22, 163, 74, 255));
        meta2.icon = Some("box".into());
        meta2.data_revision = 2;

        let s1_id = meta1.id;
        let s2_id = meta2.id;
        let s3_id = sheet3.meta.id;

        let dep = CrossSheetDep {
            target_sheet_id: s1_id,
            target_field_id: total_fid,
            source_sheet_id: s2_id,
            source_type_id: root2_tid,
            source_field_id: preco2_fid,
        };

        let mut wb = Workbook {
            title: "MultiDoc".into(),
            active_sheet_id: s2_id,
            sheets: vec![
                SheetEntry {
                    meta: meta1,
                    doc: doc1,
                    dashboard: None,
                },
                SheetEntry {
                    meta: meta2,
                    doc: doc2,
                    dashboard: None,
                },
                sheet3,
            ],
            custom_formats: vec![CustomFormatDef {
                id: CustomFormatId::new(),
                name: "RealBRL".into(),
                canonical: "\"R$\" #,##0.00;[Red](#,##0.00)".into(),
            }],
            import_profiles: vec![ImportProfileRecord {
                id: "prof-1".into(),
                name: "Reimportar vendas".into(),
                kind: "import".into(),
                sheet_id: Some(s2_id),
                target_block: root2_tid.to_string(),
                created_at: "2026-06-01T10:00:00Z".into(),
                updated_at: "2026-06-01T10:00:00Z".into(),
                format_version: 2,
                config_json: "{\"mode\":\"merge\"}".into(),
            }],
            import_history: vec![ImportHistoryEntry {
                id: "hist-1".into(),
                occurred_at: "2026-06-01T10:05:00Z".into(),
                source_file: "vendas.xlsx".into(),
                mode: "incrementar".into(),
                sheet_id: Some(s2_id),
                sheet_name: Some("Catálogo".into()),
                target_blocks: vec!["Pedido".into()],
                inserted: 12,
                updated: 0,
                deleted: 0,
                ignored: 1,
                errors: 0,
                profile_used: Some("Reimportar vendas".into()),
                backup_file: None,
            }],
            cross_sheet_deps: vec![dep],
        };
        let _ = &mut wb;

        let mut v1 = ViewState::new();
        v1.collapsed_blocks.insert(ids1.ped_anexos);
        v1.collapsed_column_groups.insert(gid);
        v1.aggregations.insert(ids1.item_qtde, vec![AggKind::Sum]);
        v1.sorts.insert(
            ids1.item_type,
            nestor_view::BlockSort {
                field_id: ids1.item_qtde,
                direction: SortDirection::Desc,
            },
        );
        v1.row_heights.insert(first_root, 42);
        v1.hidden_records.insert(wb.sheets[0].doc.root_records[1]);

        let mut v2 = ViewState::new();
        v2.aggregations.insert(preco2_fid, vec![AggKind::Avg]);

        let mut views = HashMap::new();
        views.insert(s1_id, v1);
        views.insert(s2_id, v2);
        views.insert(s3_id, ViewState::new());

        let store = SqliteStore::new();
        store.save(&path, &wb, &views).unwrap();

        // Verifica schema v7 diretamente no SQLite (sem column_widths no JSON, format_version=7, capabilities)
        {
            let conn = Connection::open(&path).unwrap();
            let ver: i64 = conn
                .query_row(
                    "SELECT format_version FROM document_meta WHERE id = 1",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(ver, 7);
            let sheet_cnt: i64 = conn
                .query_row("SELECT COUNT(*) FROM sheets", [], |r| r.get(0))
                .unwrap();
            assert_eq!(sheet_cnt, 3);
            let view_json: String = conn
                .query_row(
                    "SELECT view_json FROM sheet_views WHERE sheet_seq = 1",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert!(
                !view_json.contains("column_widths"),
                "sheet_views.view_json não deve duplicar column_widths: {view_json}"
            );
            let cap_cnt: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM document_capabilities WHERE name IN ('conditional_formats', 'block_charts', 'cross_sheet_formulas')",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(cap_cnt, 3);
        }

        let (loaded, loaded_views) = store.load(&path).unwrap();
        assert_eq!(loaded.title, "MultiDoc");
        assert_eq!(loaded.active_sheet_id, s2_id);
        assert_eq!(loaded.sheets.len(), 3);
        assert_eq!(loaded.sheets[0].meta.id, s1_id);
        assert_eq!(loaded.sheets[0].meta.name, "Pedidos");
        assert_eq!(
            loaded.sheets[0].meta.color,
            Some(ColorRgba::new(37, 99, 235, 255))
        );
        assert_eq!(loaded.sheets[0].meta.icon.as_deref(), Some("table"));
        assert_eq!(loaded.sheets[0].meta.data_revision, 4);
        assert_eq!(loaded.sheets[1].meta.id, s2_id);
        assert_eq!(loaded.sheets[2].meta.id, s3_id);
        assert_eq!(loaded.custom_formats.len(), 1);
        assert_eq!(loaded.custom_formats[0].name, "RealBRL");
        assert_eq!(loaded.import_profiles.len(), 1);
        assert_eq!(loaded.import_profiles[0].sheet_id, Some(s2_id));
        assert_eq!(loaded.import_history.len(), 1);
        assert_eq!(loaded.import_history[0].sheet_id, Some(s2_id));
        assert_eq!(
            loaded.import_history[0].sheet_name.as_deref(),
            Some("Catálogo")
        );
        assert_eq!(loaded.cross_sheet_deps, vec![dep]);

        let d1 = &loaded.sheets[0].doc;
        assert_eq!(
            d1.cell_value(invalid_addr),
            &Value::Invalid {
                raw: "ABC-501".into(),
                target: ScalarKind::Number
            }
        );
        assert_eq!(
            d1.record(first_root).unwrap().get_scalar(ids1.ped_data),
            &Value::Time(9 * 3600 + 30 * 60)
        );
        assert_eq!(
            d1.schema.find_field(ids1.ped_cliente).unwrap().1.width,
            Some(245)
        );
        assert_eq!(
            d1.schema
                .find_field(ids1.ped_cliente)
                .unwrap()
                .1
                .unique_policy,
            UniquePolicy::Enforce
        );
        assert_eq!(
            d1.schema
                .find_field(total_fid)
                .unwrap()
                .1
                .formula
                .as_deref(),
            Some(canon.as_str())
        );
        assert_eq!(d1.schema.conditional_formats, vec![r_hl]);
        assert_eq!(d1.schema.charts, vec![gantt]);

        let lv1 = &loaded_views[&s1_id];
        assert_eq!(
            lv1.column_widths.get(&ids1.ped_cliente).copied(),
            Some(245.0)
        );
        assert!(lv1.collapsed_blocks.contains(&ids1.ped_anexos));
        assert!(lv1.collapsed_column_groups.contains(&gid));
        assert_eq!(lv1.aggregations[&ids1.item_qtde], vec![AggKind::Sum]);
        assert_eq!(lv1.row_heights.get(&first_root).copied(), Some(42));
        assert_eq!(
            loaded_views[&s2_id].aggregations[&preco2_fid],
            vec![AggKind::Avg]
        );

        let _ = fs::remove_file(&path);
    }

    #[test]
    fn legacy_versions_v5_and_v6_are_rejected_read_only_without_modifying_or_bak_t04() {
        let store = SqliteStore::new();
        for legacy_ver in [5_i64, 6_i64] {
            let path = temp_file(&format!("legacy_v{legacy_ver}"));
            {
                let conn = Connection::open(&path).unwrap();
                conn.execute_batch(&format!(
                    "PRAGMA application_id = {SQLITE_APP_ID};
                     CREATE TABLE document_meta (
                        id INTEGER PRIMARY KEY CHECK (id = 1),
                        format_version INTEGER NOT NULL,
                        mode TEXT NOT NULL,
                        title TEXT NOT NULL
                     );
                     INSERT INTO document_meta (id, format_version, mode, title)
                     VALUES (1, {legacy_ver}, 'local', 'Legado');"
                ))
                .unwrap();
            }
            let bytes_before = fs::read(&path).unwrap();
            let err = store.load(&path).unwrap_err();
            assert!(
                matches!(
                    err,
                    StoreError::UnsupportedLegacyVersion {
                        found,
                        required: 7
                    } if found == legacy_ver
                ),
                "esperado UnsupportedLegacyVersion para v{legacy_ver}, obtido {err:?}"
            );
            let bytes_after = fs::read(&path).unwrap();
            assert_eq!(
                bytes_before, bytes_after,
                "arquivo legado v{legacy_ver} não pode ser modificado"
            );
            let mut bak = path.as_os_str().to_os_string();
            bak.push(format!(".v{legacy_ver}.bak"));
            assert!(
                !PathBuf::from(&bak).exists(),
                "não pode criar .bak ao recusar v{legacy_ver}"
            );
            let _ = fs::remove_file(&path);
        }
    }

    #[test]
    fn future_version_and_required_unknown_capability_are_rejected_t05() {
        let store = SqliteStore::new();
        let path = temp_file("future_v8");
        let (doc, _) = build_demo_document();
        let (wb, views) = single_sheet_wb(doc, "Pedidos");
        store.save(&path, &wb, &views).unwrap();

        // v8 com capability opcional desconhecida e min_reader_version=7 ainda abre (forward-compat)
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute(
                "UPDATE document_meta SET format_version = 8, min_reader_version = 7 WHERE id = 1",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO document_capabilities (name, min_version, required_for_read, required_for_write) VALUES ('future_opt', 8, 0, 1)",
                [],
            )
            .unwrap();
        }
        assert!(store.load(&path).is_ok());

        // Capability desconhecida obrigatória para leitura deve retornar UnsupportedFutureVersion
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute(
                "INSERT INTO document_capabilities (name, min_version, required_for_read, required_for_write) VALUES ('future_req', 8, 1, 1)",
                [],
            )
            .unwrap();
        }
        assert!(matches!(
            store.load(&path),
            Err(StoreError::UnsupportedFutureVersion(8))
        ));

        // min_reader_version > 7 também deve retornar UnsupportedFutureVersion
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute("DELETE FROM document_capabilities", [])
                .unwrap();
            conn.execute(
                "UPDATE document_meta SET format_version = 9, min_reader_version = 9 WHERE id = 1",
                [],
            )
            .unwrap();
        }
        assert!(matches!(
            store.load(&path),
            Err(StoreError::UnsupportedFutureVersion(9))
        ));

        let _ = fs::remove_file(&path);
    }

    #[test]
    fn document_lock_corruption_orphans_cycles_and_readonly_work_on_v7() {
        let store = SqliteStore::new();
        let path = temp_file("lock_corrupt");
        let (doc, ids) = build_demo_document();
        let (wb, views) = single_sheet_wb(doc, "Pedidos");
        store.save(&path, &wb, &views).unwrap();

        let lock = DocumentLock::acquire(&path).unwrap();
        assert!(matches!(
            DocumentLock::acquire(&path),
            Err(StoreError::LockedByAnotherInstance { .. })
        ));
        lock.release();

        // format_version = 0 -> CorruptedDocument
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute(
                "UPDATE document_meta SET format_version = 0 WHERE id = 1",
                [],
            )
            .unwrap();
        }
        assert!(matches!(
            store.load(&path),
            Err(StoreError::CorruptedDocument(_))
        ));

        // Cabeçalho inválido -> InvalidFileFormat
        fs::write(&path, b"nao e um sqlite valido").unwrap();
        assert!(matches!(
            store.load(&path),
            Err(StoreError::InvalidFileFormat)
        ));

        // Filho órfão -> CorruptedDocument
        let orphan_path = temp_file("orphan");
        store.save(&orphan_path, &wb, &views).unwrap();
        {
            let conn = Connection::open(&orphan_path).unwrap();
            conn.execute_batch("PRAGMA foreign_keys = OFF;").unwrap();
            let item_type_seq: i64 = conn
                .query_row(
                    "SELECT seq FROM record_types WHERE uuid = ?1",
                    params![ids.item_type.0.as_bytes().as_slice()],
                    |r| r.get(0),
                )
                .unwrap();
            let ped_itens_seq: i64 = conn
                .query_row(
                    "SELECT seq FROM fields WHERE uuid = ?1",
                    params![ids.ped_itens.0.as_bytes().as_slice()],
                    |r| r.get(0),
                )
                .unwrap();
            conn.execute(
                "INSERT INTO records (seq, sheet_seq, uuid, type_seq, parent_seq, parent_field_seq, position) VALUES (99999, 1, ?1, ?2, 88888, ?3, 0)",
                params![
                    RecordId::new().0.as_bytes().as_slice(),
                    item_type_seq,
                    ped_itens_seq,
                ],
            )
            .unwrap();
        }
        assert!(matches!(
            store.load(&orphan_path),
            Err(StoreError::CorruptedDocument(_))
        ));

        // Arquivo somente leitura abre normalmente
        let ro_path = temp_file("ro_ok");
        store.save(&ro_path, &wb, &views).unwrap();
        let mut perms = fs::metadata(&ro_path).unwrap().permissions();
        perms.set_readonly(true);
        fs::set_permissions(&ro_path, perms).unwrap();
        assert!(store.load(&ro_path).is_ok());

        #[allow(clippy::permissions_set_readonly_false)]
        {
            let mut rw = fs::metadata(&ro_path).unwrap().permissions();
            rw.set_readonly(false);
            let _ = fs::set_permissions(&ro_path, rw);
        }
        let _ = fs::remove_file(&path);
        let _ = fs::remove_file(&orphan_path);
        let _ = fs::remove_file(&ro_path);
    }

    #[test]
    fn detects_synced_folders_and_network_paths() {
        assert!(detect_sync_or_network_path(Path::new("/home/user/OneDrive/doc.eda")).is_some());
        assert!(detect_sync_or_network_path(Path::new("\\\\server\\share\\doc.eda")).is_some());
        assert!(detect_sync_or_network_path(Path::new("/home/user/Documentos/doc.eda")).is_none());
    }

    #[test]
    fn multi_sheet_recovery_replays_edits_tab_ops_undo_and_snapshot_t07() {
        let store = SqliteStore::new();
        let path = temp_file("recovery_multi");
        let (doc1, ids1) = build_demo_document();
        let (doc2, _root2_tid, cli2_fid, _preco2_fid) = build_catalog_doc();
        let meta1 = SheetMeta::new("Aba 1");
        let meta2 = SheetMeta::new("Aba 2");
        let s1 = meta1.id;
        let s2 = meta2.id;
        let r1 = doc1.root_records[0];
        let r2 = doc2.root_records[0];

        let mut wb = Workbook {
            title: "RecMulti".into(),
            active_sheet_id: s1,
            sheets: vec![
                SheetEntry {
                    meta: meta1,
                    doc: doc1,
                    dashboard: None,
                },
                SheetEntry {
                    meta: meta2,
                    doc: doc2,
                    dashboard: None,
                },
            ],
            custom_formats: Vec::new(),
            import_profiles: Vec::new(),
            import_history: Vec::new(),
            cross_sheet_deps: Vec::new(),
        };
        let mut views = HashMap::new();
        views.insert(s1, ViewState::new());
        views.insert(s2, ViewState::new());
        store.save(&path, &wb, &views).unwrap();

        let base_id = SqliteStore::read_document_identity(&path).unwrap();
        let mut hist = WorkbookHistory::new();

        // Edita Aba 1, edita Aba 2, cria Aba 3 e renomeia Aba 3
        let (_, eff1) = hist
            .apply_sheet_op(
                &mut wb,
                s1,
                Operation::Data(DataOp::SetCellValue {
                    address: CellAddress::new(r1, ids1.ped_cliente),
                    value: Value::Text("Editado A1".into()),
                }),
                "ed1",
            )
            .unwrap();
        crate::append_oplog_effect(&path, base_id, 1, &eff1).unwrap();

        let (_, eff2) = hist
            .apply_sheet_op(
                &mut wb,
                s2,
                Operation::Data(DataOp::SetCellValue {
                    address: CellAddress::new(r2, cli2_fid),
                    value: Value::Text("Editado A2".into()),
                }),
                "ed2",
            )
            .unwrap();
        crate::append_oplog_effect(&path, base_id, 2, &eff2).unwrap();

        let s3 = SheetId::new();
        let (_, eff3) = hist
            .apply_meta_op(
                &mut wb,
                WorkbookMetaOp::CreateSheet {
                    sheet_id: s3,
                    name: "Planilha 3".into(),
                    root_type_id: nestor_core::TypeId::new(),
                    root_type_name: "Item".into(),
                    insert_index: 2,
                },
                "create",
            )
            .unwrap();
        crate::append_oplog_effect(&path, base_id, 3, &eff3).unwrap();

        let (_, eff4) = hist
            .apply_meta_op(
                &mut wb,
                WorkbookMetaOp::RenameSheet {
                    sheet_id: s3,
                    new_name: "Resumo".into(),
                },
                "rename",
            )
            .unwrap();
        crate::append_oplog_effect(&path, base_id, 4, &eff4).unwrap();

        // Desfaz o rename da Aba 3 e grava o efeito concreto Inverse
        let (_, undo_eff) = hist.undo_with_effect(&mut wb).unwrap().unwrap();
        crate::append_oplog_effect(&path, base_id, 5, &undo_eff).unwrap();

        // Exclusão definitiva gravada no oplog
        let del_eff = WorkbookReplayEffect::DeleteSheet { sheet_id: s2 };
        crate::append_oplog_effect(&path, base_id, 6, &del_eff).unwrap();

        assert!(SqliteStore::has_recovery(&path));
        let (rec_wb, rec_views) = store.load_recovery(&path).unwrap().unwrap();
        assert_eq!(rec_wb.sheets.len(), 2);
        assert_eq!(
            rec_wb
                .sheet(s1)
                .unwrap()
                .doc
                .cell_value(CellAddress::new(r1, ids1.ped_cliente)),
            &Value::Text("Editado A1".into())
        );
        assert!(
            rec_wb.sheet(s2).is_none(),
            "Aba 2 excluída não pode ressuscitar"
        );
        assert_eq!(rec_wb.sheet(s3).unwrap().meta.name, "Planilha 3");
        assert!(rec_views.contains_key(&s3));

        store.clear_recovery(&path).unwrap();
        assert!(!SqliteStore::has_recovery(&path));
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn python_v6_to_v7_converter_output_loads_cleanly_in_nestor_t06() {
        let dir = std::env::temp_dir().join(format!("nestor_conv_e2e_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let src_v6 = dir.join("fixture_v6.eda");
        let dst_v7 = dir.join("fixture_v7.eda");

        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let tools_dir = manifest_dir
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("tools");
        let script = tools_dir.join("convert_eda_v6_to_v7.py");

        let python_bin = if cfg!(windows) { "python" } else { "python3" };

        // Constrói fixture v6 rica usando o módulo de teste Python e converte via CLI
        let build_st = std::process::Command::new(python_bin)
            .arg("-c")
            .arg("import sys; from pathlib import Path; sys.path.insert(0, sys.argv[1]); import test_convert_eda_v6_to_v7 as t; t.build_rich_v6_fixture(Path(sys.argv[2]), root_block_name='Pedidos Reais')")
            .arg(&tools_dir)
            .arg(&src_v6)
            .status()
            .expect("python disponível");
        assert!(build_st.success());

        let v6_bytes_before = fs::read(&src_v6).unwrap();

        // Nestor v7 deve recusar o v6 sem modificá-lo
        let store = SqliteStore::new();
        assert!(matches!(
            store.load(&src_v6),
            Err(StoreError::UnsupportedLegacyVersion {
                found: 6,
                required: 7
            })
        ));
        assert_eq!(fs::read(&src_v6).unwrap(), v6_bytes_before);

        // Executa o conversor CLI
        let conv_out = std::process::Command::new(python_bin)
            .arg(&script)
            .arg(&src_v6)
            .arg(&dst_v7)
            .output()
            .expect("executar convert_eda_v6_to_v7.py");
        assert!(
            conv_out.status.success(),
            "conversor falhou: {}",
            String::from_utf8_lossy(&conv_out.stderr)
        );
        assert_eq!(fs::read(&src_v6).unwrap(), v6_bytes_before);

        // Abre o v7 convertido diretamente no Nestor e confere integridade completa
        let (wb, views) = store.load(&dst_v7).unwrap();
        assert_eq!(wb.title, "Fixture V6");
        assert_eq!(wb.sheets.len(), 1);
        assert_eq!(wb.sheets[0].meta.name, "Pedidos Reais");
        assert_eq!(wb.custom_formats.len(), 1);
        assert_eq!(wb.custom_formats[0].name, "RealBRL");
        assert_eq!(wb.import_profiles.len(), 1);
        assert_eq!(wb.import_profiles[0].sheet_id, Some(wb.active_sheet_id));
        assert_eq!(wb.import_history.len(), 1);
        assert_eq!(wb.import_history[0].sheet_id, Some(wb.active_sheet_id));
        assert_eq!(
            wb.import_history[0].sheet_name.as_deref(),
            Some("Pedidos Reais")
        );

        let doc = &wb.sheets[0].doc;
        assert_eq!(doc.schema.types.len(), 3);
        assert_eq!(doc.total_records(), 4);
        assert_eq!(doc.root_records.len(), 1);
        assert_eq!(doc.cell_formats.len(), 1);
        assert_eq!(doc.cell_overrides.len(), 2);
        assert_eq!(doc.schema.column_groups.len(), 1);
        assert_eq!(doc.schema.conditional_formats.len(), 1);
        assert_eq!(doc.schema.charts.len(), 1);
        let root_td = doc.schema.type_def(doc.schema.root_type).unwrap();
        let cli_field = root_td.fields.iter().find(|f| f.name == "Cliente").unwrap();
        assert_eq!(cli_field.width, Some(235));
        assert_eq!(
            views[&wb.active_sheet_id]
                .column_widths
                .get(&cli_field.id)
                .copied(),
            Some(235.0)
        );

        let _ = fs::remove_dir_all(&dir);
    }

    proptest::proptest! {
        #![proptest_config(proptest::prelude::ProptestConfig::with_cases(16))]
        #[test]
        fn prop_sqlite_v7_multi_sheet_roundtrip(
            sheet_count in 1usize..=3usize,
            root_specs in proptest::collection::vec(
                (
                    "[a-zA-Z0-9 áéãç]{0,16}",
                    -10_000i64..10_000i64,
                    proptest::bool::ANY,
                ),
                0..5,
            ),
        ) {
            let mut sheets = Vec::new();
            let mut views = HashMap::new();
            for si in 0..sheet_count {
                let mut schema = Schema::new_empty_with_root_name("Pedido");
                let root_tid = schema.root_type;
                let f_txt = FieldDef::scalar("Cliente", ScalarKind::Text);
                let f_num = FieldDef::scalar("Valor", ScalarKind::Number);
                let f_bool = FieldDef::scalar("Ativo", ScalarKind::Boolean);
                let f_date = FieldDef::scalar("Data", ScalarKind::Date);
                schema.type_def_mut(root_tid).unwrap().fields =
                    vec![f_txt.clone(), f_num.clone(), f_bool.clone(), f_date.clone()];
                let mut doc = Document::from_parts("PropV7", schema);
                for (ri, (txt, num, flag)) in root_specs.iter().enumerate() {
                    let mut sub = RecordSubtree::new_empty(RecordId::new(), root_tid);
                    sub.scalar_values.insert(f_txt.id, Value::Text(txt.clone()));
                    sub.scalar_values.insert(
                        f_num.id,
                        Value::Number(Decimal::from_parts(i128::from(*num), 2).unwrap()),
                    );
                    sub.scalar_values.insert(f_bool.id, Value::Boolean(*flag));
                    if let Ok(d) = NaiveDate::from_ymd(2026, 1, 1) {
                        sub.scalar_values.insert(f_date.id, Value::Date(d));
                    }
                    doc.insert_subtree_at(None, ri, sub);
                }
                let meta = SheetMeta::new(format!("Aba {}", si + 1));
                views.insert(meta.id, ViewState::new());
                sheets.push(SheetEntry {
                    meta,
                    doc,
                    dashboard: None,
                });
            }
            let active_sheet_id = sheets[sheet_count - 1].meta.id;
            let wb = Workbook {
                title: "PropV7".into(),
                active_sheet_id,
                sheets,
                custom_formats: Vec::new(),
                import_profiles: Vec::new(),
                import_history: Vec::new(),
                cross_sheet_deps: Vec::new(),
            };
            let tmp = temp_file("prop_multi");
            let store = SqliteStore::new();
            store.save(&tmp, &wb, &views).unwrap();
            let (loaded, loaded_views) = store.load(&tmp).unwrap();
            assert_eq!(loaded.sheets.len(), wb.sheets.len());
            assert_eq!(loaded.active_sheet_id, wb.active_sheet_id);
            for (a, b) in wb.sheets.iter().zip(loaded.sheets.iter()) {
                assert_eq!(a.meta.id, b.meta.id);
                assert_eq!(a.meta.name, b.meta.name);
                assert_eq!(a.doc.root_records, b.doc.root_records);
                assert_eq!(a.doc.total_records(), b.doc.total_records());
                assert!(loaded_views.contains_key(&b.meta.id));
            }
            let _ = fs::remove_file(&tmp);
        }
    }

    #[test]
    fn lazy_load_and_atomic_save_preserving_unloaded_sheets_t35_t36() {
        let (base_doc, _) = nestor_core::synthetic::build_demo_document();
        let mut wb = Workbook::from_single_document(base_doc, "Aba 1");
        let mut views = HashMap::new();
        views.insert(wb.active_sheet_id, ViewState::new());

        let base_entry = wb.sheets[0].clone();
        for i in 1..5usize {
            let new_sid = SheetId::new();
            let mut seed = [0u8; 16];
            seed[0] = (i * 17) as u8;
            let (mut cloned, _) = nestor_core::clone_sheet_deterministic(
                &base_entry,
                new_sid,
                format!("Aba {}", i + 1),
                true,
                seed,
            );
            // Adiciona formato de célula e override em cada aba inativa para validar preservação total
            if let Some(&r0) = cloned.doc.root_records.first() {
                if let Some(f0) = cloned
                    .doc
                    .schema
                    .type_def(cloned.doc.schema.root_type)
                    .and_then(|td| td.scalar_fields().next())
                    .map(|f| f.id)
                {
                    let addr = nestor_core::CellAddress::new(r0, f0);
                    cloned.doc.cell_formats.insert(
                        addr,
                        nestor_core::Format {
                            bold: Some(true),
                            ..nestor_core::Format::default()
                        },
                    );
                    cloned.doc.cell_overrides.insert(
                        addr,
                        nestor_core::CellOverride::Literal(nestor_core::Value::Text(format!(
                            "OVR-{i}"
                        ))),
                    );
                }
            }
            views.insert(new_sid, ViewState::new());
            wb.sheets.push(cloned);
        }

        let src_path = temp_file("lazy_src");
        let save_as_path = temp_file("lazy_save_as");
        let store = SqliteStore::new();
        store.save(&src_path, &wb, &views).unwrap();

        // 1) Abertura preguiçosa carrega somente a aba ativa (`Aba 1`); abas 2..5 ficam Unloaded
        let (lazy_wb, lazy_views) = store.load_lazy(&src_path).unwrap();
        assert_eq!(lazy_wb.sheets.len(), 5);
        assert!(lazy_wb.sheets[0].doc.is_some());
        for s in &lazy_wb.sheets[1..] {
            assert!(
                s.doc.is_none(),
                "aba inativa {} deve permanecer Unloaded",
                s.meta.name
            );
            assert!(s.record_count > 0);
        }

        // 2) Constrói Workbook parcial (abas 2..5 com docs vazios + unloaded_sheet_ids) e edita Aba 1
        let mut unloaded_ids = std::collections::HashSet::new();
        let mut partial_sheets = Vec::new();
        for s in &lazy_wb.sheets {
            if let Some(d) = &s.doc {
                let mut edited = d.clone();
                if let Some(&r0) = edited.root_records.first() {
                    if let Some(f0) = edited
                        .schema
                        .type_def(edited.schema.root_type)
                        .and_then(|td| td.scalar_fields().next())
                        .map(|f| f.id)
                    {
                        edited
                            .record_mut(r0)
                            .unwrap()
                            .set_scalar(f0, nestor_core::Value::Text("EDITADO-ABA-1".into()));
                    }
                }
                partial_sheets.push(SheetEntry {
                    meta: s.meta.clone(),
                    doc: edited,
                    dashboard: s.dashboard.clone(),
                });
            } else {
                unloaded_ids.insert(s.meta.id);
                partial_sheets.push(SheetEntry {
                    meta: s.meta.clone(),
                    doc: nestor_core::Document::from_parts(lazy_wb.title.clone(), s.schema.clone()),
                    dashboard: s.dashboard.clone(),
                });
            }
        }
        let partial_wb = Workbook {
            title: lazy_wb.title.clone(),
            active_sheet_id: lazy_wb.active_sheet_id,
            sheets: partial_sheets,
            custom_formats: lazy_wb.custom_formats.clone(),
            import_profiles: lazy_wb.import_profiles.clone(),
            import_history: lazy_wb.import_history.clone(),
            cross_sheet_deps: lazy_wb.cross_sheet_deps.clone(),
        };

        // 3) Salvar no mesmo caminho (`save`) e em novo caminho (`save_as`) preservando Unloaded
        store
            .save_preserving_unloaded(
                &src_path,
                &save_as_path,
                &partial_wb,
                &lazy_views,
                &unloaded_ids,
            )
            .unwrap();
        store
            .save_preserving_unloaded(
                &src_path,
                &src_path,
                &partial_wb,
                &lazy_views,
                &unloaded_ids,
            )
            .unwrap();

        // 4) Reabre ambos os arquivos completamente e verifica 100% dos registros/formatos/overrides!
        for check_path in [&src_path, &save_as_path] {
            let (full, _) = store.load(check_path).unwrap();
            assert_eq!(full.sheets.len(), 5);
            for i in 1..5usize {
                assert_eq!(
                    full.sheets[i].doc.total_records(),
                    wb.sheets[i].doc.total_records(),
                    "aba {} perdeu registros após save_preserving_unloaded",
                    i + 1
                );
                assert_eq!(
                    full.sheets[i].doc.cell_formats.len(),
                    wb.sheets[i].doc.cell_formats.len()
                );
                assert_eq!(
                    full.sheets[i].doc.cell_overrides.len(),
                    wb.sheets[i].doc.cell_overrides.len()
                );
            }
            // Carregamento sob demanda de uma única aba (T35)
            let s3_id = full.sheets[2].meta.id;
            let loaded_s3 = store
                .load_sheet(
                    check_path,
                    s3_id,
                    &full.title,
                    full.sheets[2].doc.schema.clone(),
                )
                .unwrap();
            assert_eq!(loaded_s3.total_records(), wb.sheets[2].doc.total_records());
            assert_eq!(loaded_s3.cell_overrides.len(), 1);
        }

        let _ = fs::remove_file(&src_path);
        let _ = fs::remove_file(&save_as_path);
    }

    #[test]
    fn v7_roundtrip_and_lazy_save_preserve_non_data_dashboard_sheets() {
        let store = SqliteStore;
        let path = std::env::temp_dir().join(format!(
            "nestor_v7_non_data_dashboard_{}.eda",
            std::process::id()
        ));
        let _ = fs::remove_file(&path);

        let (base_doc, _) = nestor_core::synthetic::build_demo_document();
        let mut wb = Workbook::from_single_document(base_doc.clone(), "Pedido");
        let s_data1 = wb.active_sheet_id;

        // Segunda aba de dados (ficará Unloaded em load_lazy)
        let s_data2_entry = SheetEntry::new_empty("Clientes", "Clientes", &wb.title);
        let s_data2 = s_data2_entry.meta.id;
        wb.sheets.push(s_data2_entry);

        // Terceira aba: Dashboard (não tabular, sem record_types, com config JSON)
        let dash_entry = SheetEntry::new_dashboard(
            "Painel Executivo",
            Some("{\"widgets\":[{\"type\":\"kpi\"}]}".into()),
            &wb.title,
        );
        let s_dash = dash_entry.meta.id;
        wb.sheets.push(dash_entry);

        // Quarta aba: tipo Custom extensível
        let s_custom = SheetId::new();
        wb.sheets.push(SheetEntry::new_non_data(
            s_custom,
            "Relatório",
            nestor_core::SheetKind::Custom("report".into()),
            Some("{\"orientation\":\"landscape\"}".into()),
            &wb.title,
        ));

        let views: HashMap<SheetId, ViewState> = wb
            .sheets
            .iter()
            .map(|s| (s.meta.id, ViewState::new()))
            .collect();
        store.save(&path, &wb, &views).unwrap();

        // Verifica no SQLite bruto: sheet_kind, root_type_seq IS NULL para não-dados, capability sheet_kinds
        {
            let conn = rusqlite::Connection::open(&path).unwrap();
            let cap_count: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM document_capabilities WHERE name = 'sheet_kinds'",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(cap_count, 1);

            let (dash_kind, dash_cfg, dash_rts): (String, Option<String>, Option<i64>) = conn
                .query_row(
                    "SELECT sheet_kind, kind_config_json, root_type_seq FROM sheets WHERE name = 'Painel Executivo'",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .unwrap();
            assert_eq!(dash_kind, "dashboard");
            assert_eq!(
                dash_cfg.as_deref(),
                Some("{\"widgets\":[{\"type\":\"kpi\"}]}")
            );
            assert!(dash_rts.is_none());
        }

        // Roundtrip completo via load()
        let (loaded, _) = store.load(&path).unwrap();
        assert_eq!(loaded.sheets.len(), 4);
        assert_eq!(
            loaded.sheet(s_data1).unwrap().meta.kind,
            nestor_core::SheetKind::Data
        );
        assert_eq!(
            loaded.sheet(s_dash).unwrap().meta.kind,
            nestor_core::SheetKind::Dashboard
        );
        assert_eq!(
            loaded
                .sheet(s_dash)
                .unwrap()
                .meta
                .kind_config_json
                .as_deref(),
            Some("{\"widgets\":[{\"type\":\"kpi\"}]}")
        );
        assert_eq!(
            loaded.sheet(s_custom).unwrap().meta.kind,
            nestor_core::SheetKind::Custom("report".into())
        );

        // Roundtrip preguiçoso via load_lazy() + save_preserving_unloaded()
        let (lazy_wb, lazy_views) = store.load_lazy(&path).unwrap();
        assert_eq!(lazy_wb.sheets.len(), 4);
        assert!(lazy_wb.sheets[0].doc.is_some()); // aba ativa Data carregada
        assert!(lazy_wb.sheets[1].doc.is_none()); // aba inativa Data Unloaded
        assert!(lazy_wb.sheets[2].doc.is_some()); // Dashboard não é Unloaded
        assert!(lazy_wb.sheets[3].doc.is_some()); // Custom não é Unloaded

        let mut unloaded_ids = std::collections::HashSet::new();
        let mut partial_sheets = Vec::new();
        for ls in lazy_wb.sheets {
            if ls.doc.is_none() {
                unloaded_ids.insert(ls.meta.id);
            }
            let doc = ls
                .doc
                .unwrap_or_else(|| Document::from_parts(lazy_wb.title.clone(), ls.schema));
            partial_sheets.push(SheetEntry {
                meta: ls.meta,
                doc,
                dashboard: ls.dashboard,
            });
        }
        let partial_wb = Workbook {
            title: lazy_wb.title,
            active_sheet_id: lazy_wb.active_sheet_id,
            sheets: partial_sheets,
            custom_formats: lazy_wb.custom_formats,
            import_profiles: lazy_wb.import_profiles,
            import_history: lazy_wb.import_history,
            cross_sheet_deps: lazy_wb.cross_sheet_deps,
        };
        store
            .save_preserving_unloaded(&path, &path, &partial_wb, &lazy_views, &unloaded_ids)
            .unwrap();

        let (reloaded, _) = store.load(&path).unwrap();
        assert_eq!(reloaded.sheets.len(), 4);
        assert_eq!(reloaded.sheet(s_data2).unwrap().meta.name, "Clientes");
        assert_eq!(
            reloaded.sheet(s_dash).unwrap().meta.kind,
            nestor_core::SheetKind::Dashboard
        );
        assert_eq!(
            reloaded.sheet(s_custom).unwrap().meta.kind,
            nestor_core::SheetKind::Custom("report".into())
        );

        let _ = fs::remove_file(&path);
    }

    #[test]
    fn v7_sheet_dashboards_roundtrip_lazy_save_capability_and_interleaved_recovery() {
        use nestor_core::{
            CellAddress, DashboardAggKind, DashboardDef, DashboardPalette, DashboardWidget, DataOp,
            GridRect, Operation, Value, WidgetId, WorkbookReplayEffect,
        };

        let (doc_a, ids_a) = nestor_core::synthetic::build_demo_document();
        let (doc_b, ids_b) = nestor_core::synthetic::build_demo_document();
        let mut wb = Workbook::from_single_document(doc_a, "Pedidos");
        let s_a = wb.sheets[0].meta.id;
        let (mut entry_b, id_map_b) = nestor_core::clone_sheet_deterministic(
            &SheetEntry {
                meta: SheetMeta::new("PedidosOrig"),
                doc: doc_b,
                dashboard: None,
            },
            SheetId::new(),
            "Filial".to_string(),
            true,
            [0x55; 16],
        );
        let s_b = entry_b.meta.id;
        let b_root_tid = id_map_b.types[&ids_b.root_type];
        let b_cli_fid = id_map_b.fields[&ids_b.ped_cliente];
        let b_pag_tid = id_map_b.types[&ids_b.pag_type];
        let b_pag_val = id_map_b.fields[&ids_b.pag_val];

        let mut custom_pal = DashboardPalette::corporate();
        custom_pal.id = "custom-corp-copy".into();
        custom_pal.name = "Corporativo Filial".into();
        custom_pal.builtin = false;

        let dash_a_v1 = DashboardDef {
            title: Some("Painel Pedidos".into()),
            palette: custom_pal.clone(),
            widgets: vec![DashboardWidget::kpi(
                WidgetId::from_u128(5001),
                Some("Total Pagamentos".into()),
                GridRect::new(0, 0, 4, 2),
                ids_a.pag_type,
                Some(ids_a.pag_val),
                DashboardAggKind::Sum,
            )],
            ..DashboardDef::new_empty()
        };
        let dash_b_v1 = DashboardDef {
            title: Some("Painel Filial".into()),
            widgets: vec![DashboardWidget::kpi(
                WidgetId::from_u128(5002),
                Some("Filial Pagamentos".into()),
                GridRect::new(0, 0, 6, 2),
                b_pag_tid,
                Some(b_pag_val),
                DashboardAggKind::Avg,
            )],
            ..DashboardDef::new_empty()
        };
        wb.sheets[0].dashboard = Some(dash_a_v1.clone());
        entry_b.dashboard = Some(dash_b_v1.clone());
        wb.sheets.push(entry_b);

        let mut views = HashMap::new();
        views.insert(s_a, ViewState::new());
        views.insert(s_b, ViewState::new());

        let path = temp_file("dash_v7_interleaved");
        let store = SqliteStore::new();
        store.save(&path, &wb, &views).unwrap();

        // Verifica P2: capability `sheet_dashboards` registrada com required_for_read = 1.
        {
            let conn = Connection::open(&path).unwrap();
            let req_read: i64 = conn
                .query_row(
                    "SELECT required_for_read FROM document_capabilities WHERE name = 'sheet_dashboards'",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(req_read, 1);
        }

        // Verifica load_lazy + save_preserving_unloaded preservando o dashboard da aba Unloaded.
        let (lazy_wb, lazy_views) = store.load_lazy(&path).unwrap();
        assert!(lazy_wb.sheets[0].doc.is_some());
        assert!(lazy_wb.sheets[1].doc.is_none());
        assert_eq!(lazy_wb.sheets[0].dashboard.as_ref(), Some(&dash_a_v1));
        assert_eq!(lazy_wb.sheets[1].dashboard.as_ref(), Some(&dash_b_v1));

        let mut unloaded_ids = std::collections::HashSet::new();
        unloaded_ids.insert(s_b);
        let partial_wb = Workbook {
            title: lazy_wb.title.clone(),
            active_sheet_id: lazy_wb.active_sheet_id,
            sheets: lazy_wb
                .sheets
                .into_iter()
                .map(|ls| SheetEntry {
                    meta: ls.meta,
                    doc: ls
                        .doc
                        .unwrap_or_else(|| Document::from_parts(lazy_wb.title.clone(), ls.schema)),
                    dashboard: ls.dashboard,
                })
                .collect(),
            custom_formats: lazy_wb.custom_formats,
            import_profiles: lazy_wb.import_profiles,
            import_history: lazy_wb.import_history,
            cross_sheet_deps: lazy_wb.cross_sheet_deps,
        };
        store
            .save_preserving_unloaded(&path, &path, &partial_wb, &lazy_views, &unloaded_ids)
            .unwrap();

        let (after_lazy, _) = store.load(&path).unwrap();
        assert_eq!(
            after_lazy.sheet(s_a).unwrap().dashboard.as_ref(),
            Some(&dash_a_v1)
        );
        assert_eq!(
            after_lazy.sheet(s_b).unwrap().dashboard.as_ref(),
            Some(&dash_b_v1)
        );

        // Recuperação após queda com alterações intercaladas em células E dashboards em 2 abas!
        let identity = SqliteStore::read_document_identity(&path).unwrap();
        let rec_a0 = after_lazy.sheet(s_a).unwrap().doc.root_records[0];
        let rec_b0 = after_lazy.sheet(s_b).unwrap().doc.root_records[0];

        let mut dash_a_v2 = dash_a_v1.clone();
        dash_a_v2.title = Some("Painel Pedidos Revisado".into());
        dash_a_v2.respect_sheet_filter = true;

        let mut dash_b_v2 = dash_b_v1.clone();
        dash_b_v2.title = Some("Painel Filial Final".into());
        dash_b_v2.widgets.push(DashboardWidget::kpi(
            WidgetId::from_u128(5099),
            Some("Contagem Filial".into()),
            GridRect::new(6, 0, 6, 2),
            b_root_tid,
            Some(b_cli_fid),
            DashboardAggKind::Count,
        ));

        let effects = [
            WorkbookReplayEffect::SheetForward {
                sheet_id: s_a,
                op: Operation::Data(DataOp::SetCellValue {
                    address: CellAddress::new(rec_a0, ids_a.ped_cliente),
                    value: Value::Text("Cliente-A-AntesCrash".into()),
                }),
            },
            WorkbookReplayEffect::SetSheetDashboard {
                sheet_id: s_a,
                dashboard: Some(Box::new(dash_a_v2.clone())),
            },
            WorkbookReplayEffect::SheetForward {
                sheet_id: s_b,
                op: Operation::Data(DataOp::SetCellValue {
                    address: CellAddress::new(rec_b0, b_cli_fid),
                    value: Value::Text("Cliente-B-AntesCrash".into()),
                }),
            },
            WorkbookReplayEffect::SetSheetDashboard {
                sheet_id: s_b,
                dashboard: Some(Box::new(dash_b_v2.clone())),
            },
        ];
        for (idx, eff) in effects.iter().enumerate() {
            crate::append_oplog_effect(&path, identity, (idx + 1) as u64, eff).unwrap();
        }

        assert!(SqliteStore::has_recovery(&path));
        let (recovered_wb, _) = store.load_recovery(&path).unwrap().unwrap();
        assert_eq!(
            recovered_wb
                .sheet(s_a)
                .unwrap()
                .doc
                .cell_value(CellAddress::new(rec_a0, ids_a.ped_cliente)),
            &Value::Text("Cliente-A-AntesCrash".into())
        );
        assert_eq!(
            recovered_wb
                .sheet(s_b)
                .unwrap()
                .doc
                .cell_value(CellAddress::new(rec_b0, b_cli_fid)),
            &Value::Text("Cliente-B-AntesCrash".into())
        );
        assert_eq!(
            recovered_wb.sheet(s_a).unwrap().dashboard.as_ref(),
            Some(&dash_a_v2)
        );
        assert_eq!(
            recovered_wb.sheet(s_b).unwrap().dashboard.as_ref(),
            Some(&dash_b_v2)
        );

        let _ = store.clear_recovery(&path);
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn legacy_v1_dashboard_is_discarded_with_warning_without_modifying_eda_on_disk() {
        let (doc, _ids) = nestor_core::synthetic::build_demo_document();
        let expected_records = doc.total_records();
        let wb = Workbook::from_single_document(doc, "Pedidos");
        let s_id = wb.sheets[0].meta.id;
        let mut views = HashMap::new();
        views.insert(s_id, ViewState::new());

        let path = temp_file("legacy_v1_dash_discard");
        let store = SqliteStore::new();
        store.save(&path, &wb, &views).unwrap();

        // Injeta um dashboard legado schema_version = 1 diretamente na tabela `sheet_dashboards`
        {
            let conn = Connection::open(&path).unwrap();
            let legacy_json = r#"{"version":1,"title":"Antigo","grid_columns":12,"respect_sheet_filter":false,"widgets":[{"id":"00000000-0000-0000-0000-000000000001","layout":{"x":0,"y":0,"w":4,"h":2},"kind":{"type":"kpi","type_id":"00000000-0000-0000-0000-000000000002","agg":"count"}}]}"#;
            conn.execute(
                "INSERT INTO sheet_dashboards (sheet_seq, schema_version, dashboard_json, updated_at_ms) VALUES (1, 1, ?1, 12345)",
                params![legacy_json],
            )
            .unwrap();
            conn.execute(
                "INSERT OR REPLACE INTO document_capabilities (name, min_version, required_for_read, required_for_write) VALUES ('sheet_dashboards', 7, 1, 1)",
                [],
            )
            .unwrap();
        }
        let bytes_before_open = fs::read(&path).unwrap();

        // Abrir via load_lazy deve preservar 100% dos dados, descartar o dashboard v1 com aviso
        // e NÃO modificar um único byte do arquivo `.eda` em disco.
        let (lazy_wb, lazy_views) = store.load_lazy(&path).unwrap();
        assert_eq!(lazy_wb.discarded_dashboards, vec!["Pedidos".to_string()]);
        assert!(lazy_wb.sheets[0].dashboard.is_none());
        assert_eq!(
            lazy_wb.sheets[0].doc.as_ref().unwrap().total_records(),
            expected_records
        );
        let bytes_after_open = fs::read(&path).unwrap();
        assert_eq!(
            bytes_before_open, bytes_after_open,
            "abrir arquivo com dashboard antigo não pode alterar o .eda em disco"
        );

        // Abrir via load() também abre os dados sem erro
        let (full_wb, _) = store.load(&path).unwrap();
        assert!(full_wb.sheets[0].dashboard.is_none());
        assert_eq!(full_wb.sheets[0].doc.total_records(), expected_records);
        assert_eq!(bytes_before_open, fs::read(&path).unwrap());

        // Somente ao salvar explicitamente o arquivo é atualizado e reabre sem avisos
        store.save(&path, &full_wb, &lazy_views).unwrap();
        let (reopened, _) = store.load_lazy(&path).unwrap();
        assert!(reopened.discarded_dashboards.is_empty());
        assert!(reopened.sheets[0].dashboard.is_none());

        let _ = fs::remove_file(&path);
    }
}
