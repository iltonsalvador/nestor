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

//! Implementação SQLite do `Store` com esquema normalizado, escrita atômica e recuperação.
//!
//! Persiste schema, registros, valores escalares, `cell_formats`, `cell_overrides` e
//! `saved_views` em arquivo `.eda` (v4). Valores calculados de colunas com fórmula não
//! são gravados em `scalar_values` e são recalculados na abertura (`docs/05-persistencia-e-intercambio.md`,
//! `docs/07-formulas.md`).

use crate::{Store, StoreError, FORMAT_VERSION, SQLITE_APP_ID};
use nestor_core::{
    parse_duration_seconds, parse_time_seconds, CellAddress, CellOverride, ColumnGroup,
    ColumnGroupId, CustomFormatDef, CustomFormatId, Decimal, Document, FieldDef, FieldId,
    FieldKind, Format, ListOption, NaiveDate, Record, RecordId, ScalarKind, Schema, TypeDef,
    TypeId, UniquePolicy, UniqueScope, Value,
};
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

    #[must_use]
    pub fn has_recovery(doc_path: &Path) -> bool {
        crate::oplog_path_for(doc_path).exists() || Self::recovery_path_for(doc_path).exists()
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

    /// Escreve o documento em `<path>.tmp` com pragmas otimizados, valida integridade
    /// (`PRAGMA foreign_key_check`), sincroniza no disco e substitui o destino atomicamente.
    fn write_sqlite_atomic(
        &self,
        path: &Path,
        doc: &Document,
        view: &ViewState,
    ) -> Result<crate::DocumentIdentity, StoreError> {
        let t0 = std::time::Instant::now();
        let prev_identity = if path.exists() {
            Self::read_document_identity(path)
        } else {
            None
        };
        let tmp_path = nestor_core::atomic_fs::reserve_unique_temp_path(path, false)?;

        let write_result = (|| -> Result<crate::DocumentIdentity, StoreError> {
            let mut conn = Connection::open(&tmp_path)?;
            let identity = crate::v6::write_v6(&mut conn, doc, view, prev_identity)?;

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
            records = doc.total_records(),
            revision = identity.revision,
            "saved .eda v6 atomically"
        );
        Ok(identity)
    }

    fn read_sqlite(&self, path: &Path) -> Result<(Document, ViewState), StoreError> {
        let t0 = std::time::Instant::now();
        // Verifica assinatura mágica SQLite + `application_id` antes de consultar tabelas
        // para rejeitar arquivos arbitrários ou de outros aplicativos com falha clara.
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
        if format_version >= 6 {
            let res = crate::v6::read_v6(&conn, format_version)?;
            tracing::info!(
                elapsed_ms = t0.elapsed().as_millis() as u64,
                records = res.0.total_records(),
                format_version,
                "loaded .eda document"
            );
            return Ok(res);
        }

        let (_mode, title, root_type_str): (String, String, String) = conn
            .query_row(
                "SELECT mode, title, root_type_id FROM document_meta WHERE id = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .map_err(|_| StoreError::InvalidFileFormat)?;

        if format_version < FORMAT_VERSION {
            // Backup versionado antes de migrar, sem sobrescrever backups anteriores e propagando erro.
            create_version_backup(path, format_version)?;
        }

        let root_type = TypeId::parse_str(&root_type_str)
            .map_err(|_| StoreError::CorruptedDocument("root_type_id inválido".into()))?;

        let mut types: HashMap<TypeId, TypeDef> = HashMap::new();
        {
            let mut stmt = conn.prepare("SELECT id, name FROM record_types")?;
            let rows =
                stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
            for row in rows {
                let (id_s, name) = row?;
                let tid = TypeId::parse_str(&id_s)
                    .map_err(|_| StoreError::CorruptedDocument("type_id inválido".into()))?;
                types.insert(
                    tid,
                    TypeDef {
                        id: tid,
                        name,
                        fields: Vec::new(),
                    },
                );
            }
        }

        let has_width_col = fields_has_column(&conn, "width")?;
        let has_list_opts_col = fields_has_column(&conn, "list_options_json")?;
        let has_formula_col = fields_has_column(&conn, "formula_canonical")?;
        let has_unique_policy_col = fields_has_column(&conn, "unique_policy")?;
        let has_unique_scope_col = fields_has_column(&conn, "unique_scope")?;
        {
            let width_expr = if has_width_col { "width" } else { "NULL" };
            let opts_expr = if has_list_opts_col {
                "list_options_json"
            } else {
                "NULL"
            };
            let formula_expr = if has_formula_col {
                "formula_canonical"
            } else {
                "NULL"
            };
            let uniq_pol_expr = if has_unique_policy_col {
                "unique_policy"
            } else {
                "NULL"
            };
            let uniq_scope_expr = if has_unique_scope_col {
                "unique_scope"
            } else {
                "NULL"
            };
            let sql = format!(
                "SELECT id, type_id, name, kind, scalar_kind, item_type_id, format_json, {width_expr}, {opts_expr}, {formula_expr}, {uniq_pol_expr}, {uniq_scope_expr}
                 FROM fields ORDER BY type_id, position ASC"
            );
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, Option<String>>(5)?,
                    r.get::<_, String>(6)?,
                    r.get::<_, Option<f64>>(7)?,
                    r.get::<_, Option<String>>(8)?,
                    r.get::<_, Option<String>>(9)?,
                    r.get::<_, Option<String>>(10)?,
                    r.get::<_, Option<String>>(11)?,
                ))
            })?;
            for row in rows {
                let (
                    id_s,
                    tid_s,
                    name,
                    kind_s,
                    sk_s,
                    item_s,
                    fmt_json,
                    width_opt,
                    list_opts_json_opt,
                    formula_opt,
                    uniq_pol_opt,
                    uniq_scope_opt,
                ) = row?;
                let fid = FieldId::parse_str(&id_s)
                    .map_err(|_| StoreError::CorruptedDocument("field_id inválido".into()))?;
                let tid = TypeId::parse_str(&tid_s).map_err(|_| {
                    StoreError::CorruptedDocument("type_id em fields inválido".into())
                })?;
                let format: Format = serde_json::from_str(&fmt_json)?;
                let list_options: Vec<ListOption> = match list_opts_json_opt {
                    Some(raw) if !raw.trim().is_empty() => serde_json::from_str(&raw)?,
                    _ => Vec::new(),
                };
                let kind = match kind_s.as_str() {
                    "scalar" => {
                        let sk = str_to_scalar(sk_s.as_deref().unwrap_or("text"))?;
                        FieldKind::Scalar(sk)
                    }
                    "list" => {
                        let item_tid = TypeId::parse_str(item_s.as_deref().ok_or_else(|| {
                            StoreError::CorruptedDocument("item_type_id ausente".into())
                        })?)
                        .map_err(|_| {
                            StoreError::CorruptedDocument("item_type_id inválido".into())
                        })?;
                        FieldKind::List {
                            item_type: item_tid,
                        }
                    }
                    _ => return Err(StoreError::CorruptedDocument("kind inválido".into())),
                };
                let width = width_opt
                    .filter(|w| w.is_finite() && *w > 0.0)
                    .map(|w| w.round().clamp(48.0, 600.0) as u32);
                let formula = formula_opt.filter(|s| !s.trim().is_empty());
                let unique_policy = str_to_unique_policy(uniq_pol_opt.as_deref());
                let unique_scope = str_to_unique_scope(uniq_scope_opt.as_deref());
                if let Some(td) = types.get_mut(&tid) {
                    td.fields.push(FieldDef {
                        id: fid,
                        name,
                        kind,
                        format,
                        width,
                        list_options,
                        formula,
                        unique_policy,
                        unique_scope,
                    });
                }
            }
        }

        let mut schema = Schema::from_types(root_type, types);
        if table_exists(&conn, "column_groups")? {
            let mut stmt = conn
                .prepare("SELECT id, type_id, fields_json, summary_on_left FROM column_groups")?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i64>(3)?,
                ))
            })?;
            for row in rows {
                let (id_s, tid_s, fjson, sol) = row?;
                let gid = ColumnGroupId::parse_str(&id_s).map_err(|_| {
                    StoreError::CorruptedDocument("column_group_id inválido".into())
                })?;
                let tid = TypeId::parse_str(&tid_s).map_err(|_| {
                    StoreError::CorruptedDocument("type_id em column_groups inválido".into())
                })?;
                let raw_fids: Vec<String> = serde_json::from_str(&fjson)?;
                let mut fids = Vec::with_capacity(raw_fids.len());
                for s in raw_fids {
                    if let Ok(fid) = FieldId::parse_str(&s) {
                        fids.push(fid);
                    }
                }
                schema.column_groups.push(ColumnGroup {
                    id: gid,
                    type_id: tid,
                    fields: fids,
                    summary_on_left: sol != 0,
                });
            }
        }
        if table_exists(&conn, "custom_formats")? {
            let mut stmt = conn.prepare("SELECT id, name, canonical FROM custom_formats")?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })?;
            for row in rows {
                let (id_s, name, canonical) = row?;
                let cid = CustomFormatId::parse_str(&id_s).map_err(|_| {
                    StoreError::CorruptedDocument("custom_format_id inválido".into())
                })?;
                schema.custom_formats.push(CustomFormatDef {
                    id: cid,
                    name,
                    canonical,
                });
            }
        }
        schema
            .validate_strict_tree()
            .map_err(|e| StoreError::CorruptedDocument(e.to_string()))?;

        struct RawRec {
            id: RecordId,
            type_id: TypeId,
        }
        let mut roots = Vec::new();
        let mut children_map: HashMap<(RecordId, FieldId), Vec<RawRec>> = HashMap::new();
        let mut total_rec_count = 0usize;

        {
            let mut stmt = conn.prepare(
                "SELECT id, type_id, parent_id, parent_field_id FROM records ORDER BY position ASC",
            )?;
            let mut rows = stmt.query([])?;
            while let Some(r) = rows.next()? {
                let id = RecordId::parse_str(row_str(r, 0)?)
                    .map_err(|_| StoreError::CorruptedDocument("record id inválido".into()))?;
                let type_id = TypeId::parse_str(row_str(r, 1)?)
                    .map_err(|_| StoreError::CorruptedDocument("record type_id inválido".into()))?;
                let parent = match (row_opt_str(r, 2)?, row_opt_str(r, 3)?) {
                    (Some(ps), Some(fs)) => Some((
                        RecordId::parse_str(ps).map_err(|_| {
                            StoreError::CorruptedDocument("parent_id inválido".into())
                        })?,
                        FieldId::parse_str(fs).map_err(|_| {
                            StoreError::CorruptedDocument("parent_field_id inválido".into())
                        })?,
                    )),
                    (None, None) => None,
                    _ => {
                        return Err(StoreError::CorruptedDocument(
                            "parent parcial inválido".into(),
                        ))
                    }
                };
                total_rec_count += 1;
                let raw = RawRec { id, type_id };
                if let Some(p) = parent {
                    children_map.entry(p).or_default().push(raw);
                } else {
                    roots.push(raw);
                }
            }
        }

        let list_fields_by_type: HashMap<TypeId, Vec<FieldId>> = schema
            .types
            .iter()
            .map(|(&tid, td)| (tid, td.list_fields().map(|f| f.id).collect()))
            .collect();
        let scalar_count_by_type: HashMap<TypeId, usize> = schema
            .types
            .iter()
            .map(|(&tid, td)| {
                let cnt = td.scalar_fields().filter(|f| f.formula.is_none()).count();
                (tid, cnt.min(4))
            })
            .collect();

        fn insert_loaded_subtree(
            doc: &mut Document,
            list_fields_by_type: &HashMap<TypeId, Vec<FieldId>>,
            scalar_count_by_type: &HashMap<TypeId, usize>,
            raw: RawRec,
            parent: Option<(RecordId, FieldId)>,
            sibling_index: usize,
            children_map: &mut HashMap<(RecordId, FieldId), Vec<RawRec>>,
        ) -> Result<(), StoreError> {
            let mut rec = Record::new(raw.id, raw.type_id, parent);
            if let Some(&cap) = scalar_count_by_type.get(&raw.type_id) {
                rec.scalar_values = nestor_core::FieldMap::with_capacity(cap);
            }
            let mut pending_children: Vec<(FieldId, Vec<RawRec>)> = Vec::new();
            if let Some(list_fids) = list_fields_by_type.get(&raw.type_id) {
                for &fid in list_fids {
                    if let Some(child_raws) = children_map.remove(&(raw.id, fid)) {
                        let ids: Vec<RecordId> = child_raws.iter().map(|c| c.id).collect();
                        rec.child_lists.insert(fid, ids);
                        pending_children.push((fid, child_raws));
                    }
                }
            }
            if !doc.insert_loaded_record(rec, sibling_index) {
                return Err(StoreError::CorruptedDocument(format!(
                    "ciclo ou RecordId duplicado em records: {}",
                    raw.id
                )));
            }
            for (fid, child_raws) in pending_children {
                for (c_idx, ch) in child_raws.into_iter().enumerate() {
                    insert_loaded_subtree(
                        doc,
                        list_fields_by_type,
                        scalar_count_by_type,
                        ch,
                        Some((raw.id, fid)),
                        c_idx,
                        children_map,
                    )?;
                }
            }
            Ok(())
        }

        let mut doc = Document::from_parts(title, schema);
        doc.reserve_records(total_rec_count);
        doc.root_records.reserve(roots.len());
        for (idx, r) in roots.into_iter().enumerate() {
            let rid = r.id;
            insert_loaded_subtree(
                &mut doc,
                &list_fields_by_type,
                &scalar_count_by_type,
                r,
                None,
                idx,
                &mut children_map,
            )?;
            doc.root_records.push(rid);
        }
        if !children_map.is_empty() {
            return Err(StoreError::CorruptedDocument(format!(
                "registros filhos órfãos ou ciclo detectado ({} grupo(s) sem raiz)",
                children_map.len()
            )));
        }
        drop(children_map);

        // Carrega todos os valores escalares em streaming direto no `Record` sem mapa intermediário.
        {
            let mut stmt = conn.prepare(
                "SELECT record_id, field_id, value_kind, value_text, invalid_target FROM scalar_values",
            )?;
            let mut rows = stmt.query([])?;
            while let Some(r) = rows.next()? {
                let rid = RecordId::parse_str(row_str(r, 0)?)
                    .map_err(|_| StoreError::CorruptedDocument("record_id inválido".into()))?;
                let fid = FieldId::parse_str(row_str(r, 1)?)
                    .map_err(|_| StoreError::CorruptedDocument("field_id inválido".into()))?;
                let vkind = row_str(r, 2)?;
                let vtext = row_str(r, 3)?;
                let inv_target = row_opt_str(r, 4)?;
                let val = decode_value(vkind, vtext, inv_target)?;
                let Some(rec) = doc.record_mut(rid) else {
                    return Err(StoreError::CorruptedDocument(
                        "valores escalares órfãos detectados (registro inexistente)".into(),
                    ));
                };
                rec.set_scalar(fid, val);
            }
        }

        // Formatos de célula
        {
            let mut stmt =
                conn.prepare("SELECT record_id, field_id, format_json FROM cell_formats")?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })?;
            for row in rows {
                let (rid_s, fid_s, fmt_json) = row?;
                let rid = RecordId::parse_str(&rid_s)
                    .map_err(|_| StoreError::CorruptedDocument("cell_format record_id".into()))?;
                let fid = FieldId::parse_str(&fid_s)
                    .map_err(|_| StoreError::CorruptedDocument("cell_format field_id".into()))?;
                let fmt: Format = serde_json::from_str(&fmt_json)?;
                doc.cell_formats.insert(CellAddress::new(rid, fid), fmt);
            }
        }

        // Exceções de célula em colunas calculadas (v4)
        if table_exists(&conn, "cell_overrides")? {
            let mut stmt = conn.prepare(
                "SELECT record_id, field_id, override_kind, value_kind, value_text, invalid_target
                 FROM cell_overrides",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, Option<String>>(5)?,
                ))
            })?;
            for row in rows {
                let (rid_s, fid_s, okind, vkind, vtext, inv_target) = row?;
                let rid = RecordId::parse_str(&rid_s)
                    .map_err(|_| StoreError::CorruptedDocument("cell_override record_id".into()))?;
                let fid = FieldId::parse_str(&fid_s)
                    .map_err(|_| StoreError::CorruptedDocument("cell_override field_id".into()))?;
                let ovr = match okind.as_str() {
                    "literal" => {
                        let val = decode_value(
                            vkind.as_deref().unwrap_or("null"),
                            &vtext,
                            inv_target.as_deref(),
                        )?;
                        CellOverride::Literal(val)
                    }
                    "formula" => CellOverride::Formula(vtext),
                    _ => {
                        return Err(StoreError::CorruptedDocument(
                            "override_kind inválido".into(),
                        ))
                    }
                };
                doc.cell_overrides.insert(CellAddress::new(rid, fid), ovr);
            }
        }

        // Perfis e histórico de importação (v5)
        if table_exists(&conn, "perfis_importacao")? {
            let mut stmt = conn.prepare(
                "SELECT id, nome, tipo, bloco_destino, criado_em, atualizado_em, versao_formato, config
                 FROM perfis_importacao ORDER BY nome ASC",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok(nestor_core::ImportProfileRecord {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    kind: r.get(2)?,
                    target_block: r.get(3)?,
                    created_at: r.get(4)?,
                    updated_at: r.get(5)?,
                    format_version: r.get::<_, i64>(6)?.max(1) as u32,
                    config_json: r.get(7)?,
                })
            })?;
            for row in rows {
                doc.import_profiles.push(row?);
            }
        }

        if table_exists(&conn, "historico_importacoes")? {
            let mut stmt = conn.prepare(
                "SELECT id, ocorrido_em, arquivo_origem, modo, blocos_destino, novos, atualizados, excluidos, ignorados, erros, perfil_usado, backup_arquivo
                 FROM historico_importacoes ORDER BY ocorrido_em DESC",
            )?;
            let rows = stmt.query_map([], |r| {
                let blocks_raw: String = r.get(4)?;
                let target_blocks: Vec<String> =
                    serde_json::from_str(&blocks_raw).unwrap_or_default();
                Ok(nestor_core::ImportHistoryEntry {
                    id: r.get(0)?,
                    occurred_at: r.get(1)?,
                    source_file: r.get(2)?,
                    mode: r.get(3)?,
                    target_blocks,
                    inserted: r.get::<_, i64>(5)?.max(0) as usize,
                    updated: r.get::<_, i64>(6)?.max(0) as usize,
                    deleted: r.get::<_, i64>(7)?.max(0) as usize,
                    ignored: r.get::<_, i64>(8)?.max(0) as usize,
                    errors: r.get::<_, i64>(9)?.max(0) as usize,
                    profile_used: r.get(10)?,
                    backup_file: r.get(11)?,
                })
            })?;
            for row in rows {
                doc.import_history.push(row?);
            }
        }

        let view_json: Option<String> = conn
            .query_row(
                "SELECT view_json FROM saved_views WHERE name = 'default'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        let mut view = match view_json {
            Some(j) => serde_json::from_str(&j)?,
            None => ViewState::new(),
        };

        // Sincroniza larguras entre `fields.width` (v2) e `view.column_widths` (inclusive migração v1).
        for td in doc.schema.types.values_mut() {
            for f in &mut td.fields {
                if let Some(w) = f.width {
                    view.column_widths.insert(f.id, w as f32);
                } else if let Some(&vw) = view.column_widths.get(&f.id) {
                    if vw.is_finite() && vw > 0.0 {
                        f.width = Some(vw.round().clamp(48.0, 600.0) as u32);
                    }
                }
            }
        }

        Ok((doc, view))
    }
}

fn row_str<'a>(r: &'a rusqlite::Row<'_>, idx: usize) -> Result<&'a str, rusqlite::Error> {
    r.get_ref(idx)?.as_str().map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(idx, rusqlite::types::Type::Text, Box::new(e))
    })
}

fn row_opt_str<'a>(
    r: &'a rusqlite::Row<'_>,
    idx: usize,
) -> Result<Option<&'a str>, rusqlite::Error> {
    r.get_ref(idx)?.as_str_or_null().map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(idx, rusqlite::types::Type::Text, Box::new(e))
    })
}

impl Store for SqliteStore {
    fn load(&self, path: &Path) -> Result<(Document, ViewState), StoreError> {
        self.read_sqlite(path)
    }

    fn save(&self, path: &Path, doc: &Document, view: &ViewState) -> Result<(), StoreError> {
        self.write_sqlite_atomic(path, doc, view)?;
        Ok(())
    }

    fn save_recovery(
        &self,
        path: &Path,
        doc: &Document,
        view: &ViewState,
    ) -> Result<(), StoreError> {
        let rec_path = Self::recovery_path_for(path);
        self.write_sqlite_atomic(&rec_path, doc, view)?;
        Ok(())
    }

    fn load_recovery(&self, path: &Path) -> Result<Option<(Document, ViewState)>, StoreError> {
        if let Some(oplog) = crate::read_oplog(path)? {
            if let Some(base_id) = Self::read_document_identity(path) {
                if oplog.header.identity == base_id {
                    let (mut doc, view) = self.read_sqlite(path)?;
                    let mut history = nestor_core::UndoHistory::new();
                    for op in oplog.operations {
                        let _ = history.apply(&mut doc, op, "recovery");
                    }
                    return Ok(Some((doc, view)));
                }
                tracing::warn!(
                    "ignoring .recovery.oplog because base .eda identity/revision changed"
                );
            }
        }
        let rec_path = Self::recovery_path_for(path);
        if !rec_path.exists() {
            return Ok(None);
        }
        self.read_sqlite(&rec_path).map(Some)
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

fn fields_has_column(conn: &Connection, col: &str) -> Result<bool, StoreError> {
    let mut stmt = conn.prepare("PRAGMA table_info(fields)")?;
    let rows = stmt.query_map([], |r| r.get::<_, String>(1))?;
    for row in rows {
        if row? == col {
            return Ok(true);
        }
    }
    Ok(false)
}

fn table_exists(conn: &Connection, table: &str) -> Result<bool, StoreError> {
    let exists: Option<i64> = conn
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1 LIMIT 1",
            params![table],
            |r| r.get(0),
        )
        .optional()?;
    Ok(exists.is_some())
}

fn str_to_unique_policy(raw: Option<&str>) -> UniquePolicy {
    match raw.unwrap_or("none") {
        "warn" => UniquePolicy::Warn,
        "enforce" => UniquePolicy::Enforce,
        _ => UniquePolicy::None,
    }
}

fn str_to_unique_scope(raw: Option<&str>) -> UniqueScope {
    match raw.unwrap_or("block") {
        "within_parent" => UniqueScope::WithinParent,
        _ => UniqueScope::Block,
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

fn str_to_scalar(s: &str) -> Result<ScalarKind, StoreError> {
    match s {
        "text" => Ok(ScalarKind::Text),
        "number" => Ok(ScalarKind::Number),
        "date" => Ok(ScalarKind::Date),
        "boolean" => Ok(ScalarKind::Boolean),
        _ => Err(StoreError::CorruptedDocument(format!(
            "scalar_kind desconhecido: {s}"
        ))),
    }
}

fn decode_value(kind: &str, text: &str, inv_target: Option<&str>) -> Result<Value, StoreError> {
    match kind {
        "null" => Ok(Value::Null),
        "text" => Ok(Value::Text(text.to_string())),
        "number" => Ok(Decimal::parse_canonical(text)
            .map(Value::Number)
            .unwrap_or_else(|_| Value::Invalid {
                raw: text.to_string(),
                target: ScalarKind::Number,
            })),
        "date" => Ok(NaiveDate::parse_iso(text)
            .map(Value::Date)
            .unwrap_or_else(|_| Value::Invalid {
                raw: text.to_string(),
                target: ScalarKind::Date,
            })),
        "time" => Ok(parse_time_seconds(text)
            .map(Value::Time)
            .unwrap_or_else(|| Value::Invalid {
                raw: text.to_string(),
                target: ScalarKind::Date,
            })),
        "datetime" => Ok(parse_iso_datetime_strict(text)
            .map(|(date, seconds)| Value::DateTime { date, seconds })
            .unwrap_or_else(|| Value::Invalid {
                raw: text.to_string(),
                target: ScalarKind::Date,
            })),
        "duration" => Ok(parse_duration_seconds(text)
            .map(Value::Duration)
            .unwrap_or_else(|| Value::Invalid {
                raw: text.to_string(),
                target: ScalarKind::Date,
            })),
        "boolean" => Ok(Value::Boolean(text == "1" || text == "true")),
        "invalid" => Ok(Value::Invalid {
            raw: text.to_string(),
            target: str_to_scalar(inv_target.unwrap_or("text"))?,
        }),
        _ => Err(StoreError::CorruptedDocument(format!(
            "value_kind desconhecido: {kind}"
        ))),
    }
}

fn parse_iso_datetime_strict(raw: &str) -> Option<(NaiveDate, u32)> {
    let s = raw.trim();
    let (d_str, t_str) = s.split_once('T').or_else(|| s.split_once(' '))?;
    let date = NaiveDate::parse_iso(d_str.trim()).ok()?;
    let seconds = parse_time_seconds(t_str.trim())?;
    Some((date, seconds))
}

fn create_version_backup(path: &Path, format_version: i64) -> Result<PathBuf, StoreError> {
    let mut src = fs::File::open(path)?;
    for idx in 0..=999usize {
        let suffix = if idx == 0 {
            format!(".v{format_version}.bak")
        } else {
            format!(".v{format_version}-{idx}.bak")
        };
        let mut os = path.as_os_str().to_os_string();
        os.push(&suffix);
        let cand = PathBuf::from(os);
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&cand)
        {
            Ok(mut dst) => {
                std::io::copy(&mut src, &mut dst)?;
                let _ = dst.sync_all();
                return Ok(cand);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(StoreError::Io(e)),
        }
    }
    Err(StoreError::Io(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "não foi possível alocar nome único para backup de migração",
    )))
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

/// Diagnostica tamanho físico por tabela/índice em `.eda` e mede reduções em cópias temporárias
/// (lista sem mudança de formato e lista v6, sem alterar `FORMAT_VERSION`) (`[E06]`).
pub fn diagnose_eda_file(path: &Path, work_dir: &Path) -> Result<EdaSizeDiagnosis, StoreError> {
    let file_bytes = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    let page_size = conn
        .query_row("PRAGMA page_size", [], |r| r.get::<_, i64>(0))
        .unwrap_or(4096)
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
    let format_ver = conn
        .query_row(
            "SELECT format_version FROM document_meta WHERE id = 1",
            [],
            |r| r.get::<_, i64>(0),
        )
        .unwrap_or(5);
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
        "DROP INDEX IF EXISTS idx_records_parent; VACUUM;",
    );
    let v6_without_rowid_bytes = if format_ver >= 6 {
        vacuum_8k_bytes.or(Some(file_bytes))
    } else {
        run_copy_experiment(
            "v6_wor",
            "PRAGMA foreign_keys = OFF;
        CREATE TABLE scalar_values_v6 (
            record_id TEXT NOT NULL,
            field_id TEXT NOT NULL,
            value_kind TEXT NOT NULL,
            value_text TEXT,
            invalid_target TEXT,
            PRIMARY KEY (record_id, field_id)
        ) WITHOUT ROWID;
        INSERT INTO scalar_values_v6 SELECT record_id, field_id, value_kind, value_text, invalid_target FROM scalar_values;
        DROP TABLE scalar_values;
        ALTER TABLE scalar_values_v6 RENAME TO scalar_values;
        DROP INDEX IF EXISTS idx_records_parent;
        VACUUM;",
        )
    };
    let v6_compact_int_ids_bytes = if format_ver >= 6 {
        vacuum_8k_bytes.or(Some(file_bytes))
    } else {
        run_copy_experiment(
            "v6_int",
            "PRAGMA foreign_keys = OFF;
        CREATE TABLE rec_map (uuid TEXT PRIMARY KEY, rid INTEGER NOT NULL) WITHOUT ROWID;
        INSERT INTO rec_map SELECT id, rowid FROM records;
        CREATE TABLE fld_map (uuid TEXT PRIMARY KEY, fid INTEGER NOT NULL) WITHOUT ROWID;
        INSERT INTO fld_map SELECT field_id, MIN(rowid) FROM scalar_values GROUP BY field_id;
        CREATE TABLE records_v6 (
            rid INTEGER PRIMARY KEY,
            type_id INTEGER NOT NULL,
            parent_id INTEGER,
            parent_field_id INTEGER,
            sort_order INTEGER NOT NULL
        );
        INSERT INTO records_v6
        SELECT rm.rid, 0, prm.rid, NULL, r.position
        FROM records r
        JOIN rec_map rm ON rm.uuid = r.id
        LEFT JOIN rec_map prm ON prm.uuid = r.parent_id;
        CREATE TABLE scalar_values_v6 (
            rid INTEGER NOT NULL,
            fid INTEGER NOT NULL,
            vk INTEGER NOT NULL,
            val TEXT,
            PRIMARY KEY (rid, fid)
        ) WITHOUT ROWID;
        INSERT INTO scalar_values_v6
        SELECT rm.rid, fm.fid, 0, s.value_text
        FROM scalar_values s
        JOIN rec_map rm ON rm.uuid = s.record_id
        JOIN fld_map fm ON fm.uuid = s.field_id;
        DROP TABLE scalar_values;
        DROP TABLE records;
        DROP TABLE rec_map;
        DROP TABLE fld_map;
        VACUUM;",
        )
    };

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
        v6_without_rowid_bytes,
        v6_compact_int_ids_bytes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{detect_sync_or_network_path, DocumentLock};
    use nestor_core::synthetic::build_demo_document;
    use nestor_core::{
        CellAddress, CellOverride, DataOp, Operation, RecordSubtree, ScalarKind, UndoHistory,
    };
    use nestor_view::{AggKind, SortDirection};
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_file(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("eda_test_{name}_{nanos}.eda"))
    }

    #[test]
    fn sqlite_roundtrip_preserves_invalid_formats_and_view() {
        let path = temp_file("roundtrip");
        let (mut doc, ids) = build_demo_document();
        let first_root = doc.root_records[0];
        let invalid_addr = CellAddress::new(first_root, ids.ped_num);
        doc.record_mut(first_root).unwrap().set_scalar(
            ids.ped_num,
            Value::Invalid {
                raw: "ABC-501".into(),
                target: ScalarKind::Number,
            },
        );

        let mut view = ViewState::new();
        view.collapsed_blocks.insert(ids.ped_anexos);
        view.aggregations.insert(ids.item_qtde, vec![AggKind::Sum]);
        view.sorts.insert(
            ids.item_type,
            nestor_view::BlockSort {
                field_id: ids.item_qtde,
                direction: SortDirection::Desc,
            },
        );
        view.row_heights.insert(first_root, 42);
        view.hidden_records.insert(doc.root_records[1]);

        let store = SqliteStore::new();
        store.save(&path, &doc, &view).unwrap();
        let (loaded_doc, loaded_view) = store.load(&path).unwrap();

        assert_eq!(loaded_doc.total_records(), doc.total_records());
        assert_eq!(
            loaded_doc.cell_value(invalid_addr),
            &Value::Invalid {
                raw: "ABC-501".into(),
                target: ScalarKind::Number
            }
        );
        assert_eq!(loaded_doc.cell_formats.len(), doc.cell_formats.len());
        assert!(loaded_view.collapsed_blocks.contains(&ids.ped_anexos));
        assert_eq!(loaded_view.aggregations[&ids.item_qtde], vec![AggKind::Sum]);
        assert_eq!(loaded_view.row_heights.get(&first_root).copied(), Some(42));
        assert!(loaded_view.hidden_records.contains(&doc.root_records[1]));

        // Garante compatibilidade retroativa com ViewState JSON antigo sem row_heights/hidden_records.
        let legacy_json = r#"{"collapsed_blocks":[],"filters":{},"sorts":{},"aggregations":{},"column_widths":{},"include_filtered_in_totals":false}"#;
        let legacy_view: ViewState = serde_json::from_str(legacy_json).unwrap();
        assert!(legacy_view.row_heights.is_empty());
        assert!(legacy_view.hidden_records.is_empty());

        let _ = fs::remove_file(&path);
    }

    #[test]
    fn document_lock_prevents_concurrent_open_and_detects_corruption() {
        let path = temp_file("lock_corrupt");
        let (doc, _) = build_demo_document();
        let view = ViewState::new();
        let store = SqliteStore::new();
        store.save(&path, &doc, &view).unwrap();

        let lock = DocumentLock::acquire(&path).unwrap();
        assert!(matches!(
            DocumentLock::acquire(&path),
            Err(StoreError::LockedByAnotherInstance { .. })
        ));
        lock.release();
        let lock2 = DocumentLock::acquire(&path).unwrap();
        lock2.release();

        // Versão futura deve falhar com UnsupportedFutureVersion.
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute(
                "UPDATE document_meta SET format_version = 999, min_reader_version = 999",
                [],
            )
            .unwrap();
        }
        assert!(matches!(
            store.load(&path),
            Err(StoreError::UnsupportedFutureVersion(999))
        ));

        // Corrupção de cabeçalho deve falhar.
        fs::write(&path, b"nao e um sqlite valido").unwrap();
        assert!(matches!(
            store.load(&path),
            Err(StoreError::InvalidFileFormat)
        ));

        let _ = fs::remove_file(&path);
    }

    #[test]
    fn detects_synced_folders_and_network_paths() {
        assert!(detect_sync_or_network_path(Path::new("/home/user/OneDrive/doc.eda")).is_some());
        assert!(detect_sync_or_network_path(Path::new("\\\\server\\share\\doc.eda")).is_some());
        assert!(detect_sync_or_network_path(Path::new("/home/user/Documentos/doc.eda")).is_none());
    }

    #[test]
    fn sqlite_v2_persists_field_widths_and_migrates_v1() {
        let path = temp_file("v2_widths");
        let (mut doc, ids) = build_demo_document();
        doc.schema.set_field_width(ids.ped_cliente, Some(245));
        let view = ViewState::new();
        let store = SqliteStore::new();
        store.save(&path, &doc, &view).unwrap();

        let (loaded_doc, loaded_view) = store.load(&path).unwrap();
        assert_eq!(
            loaded_doc
                .schema
                .find_field(ids.ped_cliente)
                .and_then(|(_, f)| f.width),
            Some(245)
        );
        assert_eq!(
            loaded_view.column_widths.get(&ids.ped_cliente).copied(),
            Some(245.0)
        );

        // Simula banco v1 sem coluna `width` na tabela `fields`, com largura salva em `saved_views`.
        let v1_path = temp_file("v1_migrate");
        {
            let conn = Connection::open(&v1_path).unwrap();
            conn.execute_batch(&format!(
                "PRAGMA application_id = {SQLITE_APP_ID};
                 CREATE TABLE document_meta (id INTEGER PRIMARY KEY CHECK (id = 1), format_version INTEGER NOT NULL, mode TEXT NOT NULL, title TEXT NOT NULL, root_type_id TEXT NOT NULL);
                 CREATE TABLE record_types (id TEXT PRIMARY KEY, name TEXT NOT NULL);
                 CREATE TABLE fields (id TEXT PRIMARY KEY, type_id TEXT NOT NULL, position INTEGER NOT NULL, name TEXT NOT NULL, kind TEXT NOT NULL, scalar_kind TEXT, item_type_id TEXT, format_json TEXT NOT NULL);
                 CREATE TABLE records (id TEXT PRIMARY KEY, type_id TEXT NOT NULL, parent_id TEXT, parent_field_id TEXT, position INTEGER NOT NULL);
                 CREATE TABLE scalar_values (record_id TEXT NOT NULL, field_id TEXT NOT NULL, value_kind TEXT NOT NULL, value_text TEXT NOT NULL, invalid_target TEXT, PRIMARY KEY (record_id, field_id));
                 CREATE TABLE cell_formats (record_id TEXT NOT NULL, field_id TEXT NOT NULL, format_json TEXT NOT NULL, PRIMARY KEY (record_id, field_id));
                 CREATE TABLE saved_views (name TEXT PRIMARY KEY, view_json TEXT NOT NULL);"
            ))
            .unwrap();
            conn.execute(
                "INSERT INTO document_meta (id, format_version, mode, title, root_type_id) VALUES (1, 1, 'local', 'V1', ?1)",
                params![ids.root_type.to_string()],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO record_types (id, name) VALUES (?1, 'Pedido')",
                params![ids.root_type.to_string()],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO fields (id, type_id, position, name, kind, scalar_kind, item_type_id, format_json) VALUES (?1, ?2, 0, 'Cliente', 'scalar', 'text', NULL, '{}')",
                params![ids.ped_cliente.to_string(), ids.root_type.to_string()],
            )
            .unwrap();
            let mut v1_view = ViewState::new();
            v1_view.column_widths.insert(ids.ped_cliente, 198.0);
            conn.execute(
                "INSERT INTO saved_views (name, view_json) VALUES ('default', ?1)",
                params![serde_json::to_string(&v1_view).unwrap()],
            )
            .unwrap();
        }

        let (migrated_doc, migrated_view) = store.load(&v1_path).unwrap();
        assert_eq!(
            migrated_doc
                .schema
                .find_field(ids.ped_cliente)
                .and_then(|(_, f)| f.width),
            Some(198)
        );
        assert_eq!(
            migrated_view.column_widths.get(&ids.ped_cliente).copied(),
            Some(198.0)
        );

        let mut bak = v1_path.as_os_str().to_os_string();
        bak.push(".v1.bak");
        let _ = fs::remove_file(&path);
        let _ = fs::remove_file(&v1_path);
        let _ = fs::remove_file(PathBuf::from(bak));
    }

    #[test]
    fn sqlite_v3_persists_column_groups_custom_formats_and_temporal_values() {
        let store = SqliteStore;
        let path = temp_file("v3_groups_formats");
        let (mut doc, ids) = build_demo_document();
        let gid = ColumnGroupId::new();
        doc.schema.column_groups.push(ColumnGroup {
            id: gid,
            type_id: ids.item_type,
            fields: vec![ids.item_prod, ids.item_qtde],
            summary_on_left: true,
        });
        doc.schema.custom_formats.push(CustomFormatDef {
            id: CustomFormatId::new(),
            name: "RealBRL".into(),
            canonical: "\"R$\" #,##0.00;[Red](#,##0.00)".into(),
        });
        let first_root = doc.root_records[0];
        doc.record_mut(first_root)
            .unwrap()
            .set_scalar(ids.ped_data, Value::Time(9 * 3600 + 30 * 60));

        let mut view = ViewState::new();
        view.collapsed_column_groups.insert(gid);
        store.save(&path, &doc, &view).unwrap();

        let (loaded_doc, loaded_view) = store.load(&path).unwrap();
        assert_eq!(loaded_doc.schema.column_groups.len(), 1);
        assert!(loaded_doc.schema.column_groups[0].summary_on_left);
        assert_eq!(loaded_doc.schema.custom_formats.len(), 1);
        assert_eq!(loaded_doc.schema.custom_formats[0].name, "RealBRL");
        assert!(loaded_view.collapsed_column_groups.contains(&gid));
        assert_eq!(
            loaded_doc
                .record(first_root)
                .unwrap()
                .get_scalar(ids.ped_data),
            &Value::Time(9 * 3600 + 30 * 60)
        );

        let _ = fs::remove_file(&path);
    }

    #[test]
    fn sqlite_v4_persists_formulas_overrides_and_migrates_v3() {
        let store = SqliteStore;
        let path = temp_file("v4_formulas");
        let (mut doc, ids) = build_demo_document();
        let mut total_field = FieldDef::scalar("Total", ScalarKind::Number);
        let canon = format!("=@F({})*@F({})", ids.item_qtde.0, ids.item_unit.0);
        total_field.formula = Some(canon.clone());
        let total_fid = total_field.id;
        doc.schema
            .type_def_mut(ids.item_type)
            .unwrap()
            .fields
            .push(total_field);

        let first_root = doc.root_records[0];
        let first_item = doc.record(first_root).unwrap().children(ids.ped_itens)[0];
        let second_item = doc.record(first_root).unwrap().children(ids.ped_itens)[1];
        doc.cell_overrides.insert(
            CellAddress::new(first_item, total_fid),
            CellOverride::Literal(Value::Number(nestor_core::Decimal::from_i64(999))),
        );
        doc.cell_overrides.insert(
            CellAddress::new(second_item, total_fid),
            CellOverride::Formula(format!("=@F({})*10", ids.item_qtde.0)),
        );

        let view = ViewState::new();
        store.save(&path, &doc, &view).unwrap();

        let (loaded_doc, _) = store.load(&path).unwrap();
        let loaded_field = loaded_doc
            .schema
            .type_def(ids.item_type)
            .unwrap()
            .field(total_fid)
            .unwrap();
        assert_eq!(loaded_field.formula.as_deref(), Some(canon.as_str()));
        assert_eq!(
            loaded_doc
                .cell_overrides
                .get(&CellAddress::new(first_item, total_fid)),
            Some(&CellOverride::Literal(Value::Number(
                nestor_core::Decimal::from_i64(999)
            )))
        );
        assert_eq!(
            loaded_doc
                .cell_overrides
                .get(&CellAddress::new(second_item, total_fid)),
            Some(&CellOverride::Formula(format!(
                "=@F({})*10",
                ids.item_qtde.0
            )))
        );

        // Simula banco v3 sem `formula_canonical` nem tabela `cell_overrides`.
        let v3_path = temp_file("v3_migrate");
        {
            let conn = Connection::open(&v3_path).unwrap();
            conn.execute_batch(&format!(
                "PRAGMA application_id = {SQLITE_APP_ID};
                 CREATE TABLE document_meta (id INTEGER PRIMARY KEY CHECK (id = 1), format_version INTEGER NOT NULL, mode TEXT NOT NULL, title TEXT NOT NULL, root_type_id TEXT NOT NULL);
                 CREATE TABLE record_types (id TEXT PRIMARY KEY, name TEXT NOT NULL);
                 CREATE TABLE fields (id TEXT PRIMARY KEY, type_id TEXT NOT NULL, position INTEGER NOT NULL, name TEXT NOT NULL, kind TEXT NOT NULL, scalar_kind TEXT, item_type_id TEXT, format_json TEXT NOT NULL, width REAL, list_options_json TEXT);
                 CREATE TABLE records (id TEXT PRIMARY KEY, type_id TEXT NOT NULL, parent_id TEXT, parent_field_id TEXT, position INTEGER NOT NULL);
                 CREATE TABLE scalar_values (record_id TEXT NOT NULL, field_id TEXT NOT NULL, value_kind TEXT NOT NULL, value_text TEXT NOT NULL, invalid_target TEXT, PRIMARY KEY (record_id, field_id));
                 CREATE TABLE cell_formats (record_id TEXT NOT NULL, field_id TEXT NOT NULL, format_json TEXT NOT NULL, PRIMARY KEY (record_id, field_id));
                 CREATE TABLE saved_views (name TEXT PRIMARY KEY, view_json TEXT NOT NULL);"
            ))
            .unwrap();
            conn.execute(
                "INSERT INTO document_meta (id, format_version, mode, title, root_type_id) VALUES (1, 3, 'local', 'V3', ?1)",
                params![ids.root_type.to_string()],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO record_types (id, name) VALUES (?1, 'Pedido')",
                params![ids.root_type.to_string()],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO fields (id, type_id, position, name, kind, scalar_kind, item_type_id, format_json, width, list_options_json) VALUES (?1, ?2, 0, 'Cliente', 'scalar', 'text', NULL, '{}', 160.0, NULL)",
                params![ids.ped_cliente.to_string(), ids.root_type.to_string()],
            )
            .unwrap();
        }
        let (migrated_doc, _) = store.load(&v3_path).unwrap();
        assert_eq!(migrated_doc.title, "V3");
        assert!(migrated_doc.cell_overrides.is_empty());

        let mut bak = v3_path.as_os_str().to_os_string();
        bak.push(".v3.bak");
        let _ = fs::remove_file(&path);
        let _ = fs::remove_file(&v3_path);
        let _ = fs::remove_file(PathBuf::from(bak));
    }

    #[test]
    fn sqlite_v5_persists_uniqueness_profiles_history_and_migrates_v4() {
        let store = SqliteStore;
        let path = temp_file("v5_roundtrip");
        let (mut doc, ids) = build_demo_document();
        {
            let f = doc
                .schema
                .type_def_mut(ids.root_type)
                .unwrap()
                .field_mut(ids.ped_cliente)
                .unwrap();
            f.unique_policy = UniquePolicy::Enforce;
            f.unique_scope = UniqueScope::WithinParent;
        }
        doc.import_profiles.push(nestor_core::ImportProfileRecord {
            id: "prof-1".into(),
            name: "Reimportar vendas".into(),
            kind: "import".into(),
            target_block: ids.root_type.to_string(),
            created_at: "2026-06-01T10:00:00Z".into(),
            updated_at: "2026-06-01T10:00:00Z".into(),
            format_version: 1,
            config_json: "{\"mode\":\"merge\"}".into(),
        });
        doc.import_history.push(nestor_core::ImportHistoryEntry {
            id: "hist-1".into(),
            occurred_at: "2026-06-01T10:05:00Z".into(),
            source_file: "vendas.xlsx".into(),
            mode: "incrementar".into(),
            target_blocks: vec!["Pedido".into()],
            inserted: 12,
            updated: 0,
            deleted: 0,
            ignored: 1,
            errors: 0,
            profile_used: Some("Reimportar vendas".into()),
            backup_file: None,
        });

        let view = ViewState::new();
        store.save(&path, &doc, &view).unwrap();
        let (loaded, _) = store.load(&path).unwrap();
        let lf = loaded.schema.find_field(ids.ped_cliente).unwrap().1;
        assert_eq!(lf.unique_policy, UniquePolicy::Enforce);
        assert_eq!(lf.unique_scope, UniqueScope::WithinParent);
        assert_eq!(loaded.import_profiles.len(), 1);
        assert_eq!(loaded.import_profiles[0].name, "Reimportar vendas");
        assert_eq!(loaded.import_history.len(), 1);
        assert_eq!(loaded.import_history[0].inserted, 12);

        // Simula banco v4 sem colunas unique_* nem tabelas v5.
        let v4_path = temp_file("v4_migrate");
        {
            let conn = Connection::open(&v4_path).unwrap();
            conn.execute_batch(&format!(
                "PRAGMA application_id = {SQLITE_APP_ID};
                 CREATE TABLE document_meta (id INTEGER PRIMARY KEY CHECK (id = 1), format_version INTEGER NOT NULL, mode TEXT NOT NULL, title TEXT NOT NULL, root_type_id TEXT NOT NULL);
                 CREATE TABLE record_types (id TEXT PRIMARY KEY, name TEXT NOT NULL);
                 CREATE TABLE fields (id TEXT PRIMARY KEY, type_id TEXT NOT NULL, position INTEGER NOT NULL, name TEXT NOT NULL, kind TEXT NOT NULL, scalar_kind TEXT, item_type_id TEXT, format_json TEXT NOT NULL, width REAL, list_options_json TEXT, formula_canonical TEXT);
                 CREATE TABLE records (id TEXT PRIMARY KEY, type_id TEXT NOT NULL, parent_id TEXT, parent_field_id TEXT, position INTEGER NOT NULL);
                 CREATE TABLE scalar_values (record_id TEXT NOT NULL, field_id TEXT NOT NULL, value_kind TEXT NOT NULL, value_text TEXT NOT NULL, invalid_target TEXT, PRIMARY KEY (record_id, field_id));
                 CREATE TABLE cell_formats (record_id TEXT NOT NULL, field_id TEXT NOT NULL, format_json TEXT NOT NULL, PRIMARY KEY (record_id, field_id));
                 CREATE TABLE cell_overrides (record_id TEXT NOT NULL, field_id TEXT NOT NULL, override_kind TEXT NOT NULL, value_kind TEXT, value_text TEXT NOT NULL, invalid_target TEXT, PRIMARY KEY (record_id, field_id));
                 CREATE TABLE saved_views (name TEXT PRIMARY KEY, view_json TEXT NOT NULL);"
            ))
            .unwrap();
            conn.execute(
                "INSERT INTO document_meta (id, format_version, mode, title, root_type_id) VALUES (1, 4, 'local', 'V4', ?1)",
                params![ids.root_type.to_string()],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO record_types (id, name) VALUES (?1, 'Pedido')",
                params![ids.root_type.to_string()],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO fields (id, type_id, position, name, kind, scalar_kind, item_type_id, format_json, width, list_options_json, formula_canonical) VALUES (?1, ?2, 0, 'Cliente', 'scalar', 'text', NULL, '{}', 160.0, NULL, NULL)",
                params![ids.ped_cliente.to_string(), ids.root_type.to_string()],
            )
            .unwrap();
        }
        let (migrated_v4, _) = store.load(&v4_path).unwrap();
        assert_eq!(migrated_v4.title, "V4");
        assert!(migrated_v4.import_profiles.is_empty());
        assert!(migrated_v4.import_history.is_empty());
        let mut bak = v4_path.as_os_str().to_os_string();
        bak.push(".v4.bak");
        assert!(PathBuf::from(&bak).exists());
        // Segunda abertura em v4 cria .v4-1.bak sem sobrescrever .v4.bak.
        fs::write(&bak, b"keep-existing-backup").unwrap();
        let _ = store.load(&v4_path).unwrap();
        assert_eq!(fs::read(&bak).unwrap(), b"keep-existing-backup");
        let mut bak_next = v4_path.as_os_str().to_os_string();
        bak_next.push(".v4-1.bak");
        assert!(PathBuf::from(&bak_next).exists());

        let _ = fs::remove_file(&path);
        let _ = fs::remove_file(&v4_path);
        let _ = fs::remove_file(PathBuf::from(bak));
        let _ = fs::remove_file(PathBuf::from(bak_next));
    }

    #[test]
    fn rejects_version_zero_orphans_and_decodes_strictly_without_2026_i05() {
        let store = SqliteStore;
        let path = temp_file("v0_bad");
        let (doc, ids) = build_demo_document();
        store.save(&path, &doc, &ViewState::new()).unwrap();

        // 1. format_version = 0 deve retornar erro claro (CorruptedDocument)
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute(
                "UPDATE document_meta SET format_version = 0 WHERE id = 1",
                [],
            )
            .unwrap();
        }
        assert!(
            matches!(store.load(&path), Err(StoreError::CorruptedDocument(_))),
            "format_version = 0 deveria falhar"
        );

        // 2. Filho órfão (parent_id inexistente) deve retornar CorruptedDocument em vez de descartar silenciosamente
        let orphan_path = temp_file("orphan_bad");
        store.save(&orphan_path, &doc, &ViewState::new()).unwrap();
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
                "INSERT INTO records (seq, uuid, type_seq, parent_seq, parent_field_seq, position) VALUES (99999, ?1, ?2, 88888, ?3, 0)",
                params![
                    RecordId::new().0.as_bytes().as_slice(),
                    item_type_seq,
                    ped_itens_seq,
                ],
            )
            .unwrap();
        }
        assert!(
            matches!(
                store.load(&orphan_path),
                Err(StoreError::CorruptedDocument(_))
            ),
            "filho órfão deveria falhar"
        );

        // 2b. Ciclo de parent_seq (A <-> B) também deve retornar CorruptedDocument
        let cycle_path = temp_file("cycle_bad");
        store.save(&cycle_path, &doc, &ViewState::new()).unwrap();
        {
            let conn = Connection::open(&cycle_path).unwrap();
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
                "INSERT INTO records (seq, uuid, type_seq, parent_seq, parent_field_seq, position) VALUES (99991, ?1, ?2, 99992, ?3, 0)",
                params![
                    RecordId::new().0.as_bytes().as_slice(),
                    item_type_seq,
                    ped_itens_seq,
                ],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO records (seq, uuid, type_seq, parent_seq, parent_field_seq, position) VALUES (99992, ?1, ?2, 99991, ?3, 0)",
                params![
                    RecordId::new().0.as_bytes().as_slice(),
                    item_type_seq,
                    ped_itens_seq,
                ],
            )
            .unwrap();
        }
        assert!(
            matches!(
                store.load(&cycle_path),
                Err(StoreError::CorruptedDocument(_))
            ),
            "ciclo entre registros deveria falhar"
        );
        let _ = fs::remove_file(&cycle_path);

        // 3. decode_value não deve assumir ano fixo 2026 nem parsear moeda humana em tipo canônico
        let d_short = decode_value("date", "05/11", None).unwrap();
        assert!(matches!(d_short, Value::Invalid { .. }));
        let d_iso = decode_value("date", "2024-02-29", None).unwrap();
        assert_eq!(
            d_iso,
            Value::Date(nestor_core::NaiveDate::from_ymd(2024, 2, 29).unwrap())
        );

        // 4. Arquivo somente leitura deve abrir com sucesso
        let ro_path = temp_file("readonly_ok");
        store.save(&ro_path, &doc, &ViewState::new()).unwrap();
        let mut perms = fs::metadata(&ro_path).unwrap().permissions();
        perms.set_readonly(true);
        fs::set_permissions(&ro_path, perms.clone()).unwrap();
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
    fn bulk_write_with_cached_ids_skips_calc_fields_and_preserves_parent_index_d07() {
        let (mut doc, ids) = nestor_core::synthetic::build_giant_band_benchmark(20, 8);
        let mut calc_f = nestor_core::FieldDef::scalar("CalcD07", ScalarKind::Number);
        let calc_fid = calc_f.id;
        calc_f.formula = Some(format!("=@F({}) * 2", ids.item_qtde.0));
        doc.schema
            .type_def_mut(ids.item_type)
            .unwrap()
            .fields
            .push(calc_f);
        // Injeta valor residual em scalar_values da coluna calculada para garantir que save ignora-o
        let r0 = doc.root_records[0];
        let c0 = doc.record(r0).unwrap().children(ids.ped_itens)[0];
        doc.record_mut(c0)
            .unwrap()
            .set_scalar(calc_fid, Value::Number(nestor_core::Decimal::from_i64(999)));

        let store = SqliteStore::new();
        let path = std::env::temp_dir().join(format!("nestor_d07_bulk_{}.eda", std::process::id()));
        let _ = fs::remove_file(&path);
        store.save(&path, &doc, &ViewState::new()).unwrap();

        let conn = Connection::open(&path).unwrap();
        let has_idx: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name = 'idx_records_parent'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(has_idx, 1);
        let calc_rows: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM scalar_values sv JOIN fields f ON f.seq = sv.field_seq WHERE f.uuid = ?1",
                params![calc_fid.0.as_bytes().as_slice()],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(calc_rows, 0);

        let (loaded, _) = store.load(&path).unwrap();
        assert_eq!(loaded.total_records(), doc.total_records());
        let _ = fs::remove_file(&path);
    }

    proptest::proptest! {
        #![proptest_config(proptest::prelude::ProptestConfig::with_cases(24))]
        #[test]
        fn prop_sqlite_eda_roundtrip_preserves_random_trees_values_formats_and_view_l07(
            root_specs in proptest::collection::vec(
                (
                    "[a-zA-Z0-9 áéãç]{0,20}",
                    -100_000i64..100_000i64,
                    proptest::bool::ANY,
                    0u32..500u32,
                    proptest::collection::vec(
                        ("[A-Za-z0-9_ ]{1,16}", 1i64..200i64, proptest::bool::ANY),
                        0..4,
                    ),
                ),
                0..6,
            ),
            collapse_items in proptest::bool::ANY,
            sort_asc in proptest::bool::ANY,
        ) {
            let mut schema = Schema::new_empty_with_root_name("Pedido");
            let root_tid = schema.root_type;
            let f_txt = FieldDef::scalar("Cliente", ScalarKind::Text);
            let f_num = FieldDef::scalar("Valor", ScalarKind::Number);
            let f_bool = FieldDef::scalar("Ativo", ScalarKind::Boolean);
            let f_date = FieldDef::scalar("Data", ScalarKind::Date);

            let c_txt = FieldDef::scalar("Item", ScalarKind::Text);
            let c_qty = FieldDef::scalar("Qtde", ScalarKind::Number);
            let c_inv = FieldDef::scalar("Nota", ScalarKind::Number);
            let item_td = TypeDef::new("Itens", vec![c_txt.clone(), c_qty.clone(), c_inv.clone()]);
            let item_tid = item_td.id;
            schema.types.insert(item_tid, item_td);

            let list_f = FieldDef::list("Itens", item_tid);
            let list_fid = list_f.id;
            schema.type_def_mut(root_tid).unwrap().fields = vec![
                f_txt.clone(),
                f_num.clone(),
                f_bool.clone(),
                f_date.clone(),
                list_f,
            ];

            let mut doc = Document::from_parts("PropRoundtrip", schema);
            let mut hist = UndoHistory::new();
            let mut view = ViewState::new();
            if collapse_items {
                view.collapsed_blocks.insert(list_fid);
            }
            view.sorts.insert(
                root_tid,
                nestor_view::BlockSort {
                    field_id: f_txt.id,
                    direction: if sort_asc {
                        nestor_view::SortDirection::Asc
                    } else {
                        nestor_view::SortDirection::Desc
                    },
                },
            );

            for (ri, (txt, num, flag, day_off, children)) in root_specs.iter().enumerate() {
                let mut r_sub = RecordSubtree::new_empty(RecordId::new(), root_tid);
                r_sub.scalar_values.insert(f_txt.id, Value::Text(txt.clone()));
                r_sub.scalar_values.insert(
                    f_num.id,
                    Value::Number(Decimal::from_parts(i128::from(*num), 2).unwrap()),
                );
                r_sub.scalar_values.insert(f_bool.id, Value::Boolean(*flag));
                if let Ok(d) = NaiveDate::from_ymd(2026, 1, 1) {
                    let _ = day_off;
                    r_sub.scalar_values.insert(f_date.id, Value::Date(d));
                }
                let mut child_subs = Vec::new();
                for (ctext, qty, mark_invalid) in children {
                    let mut c_sub = RecordSubtree::new_empty(RecordId::new(), item_tid);
                    c_sub.scalar_values.insert(c_txt.id, Value::Text(ctext.clone()));
                    c_sub.scalar_values.insert(c_qty.id, Value::Number(Decimal::from_i64(*qty)));
                    c_sub.scalar_values.insert(
                        c_inv.id,
                        if *mark_invalid {
                            Value::Invalid {
                                raw: "abc".into(),
                                target: ScalarKind::Number,
                            }
                        } else {
                            Value::Null
                        },
                    );
                    child_subs.push(c_sub);
                }
                if !child_subs.is_empty() {
                    r_sub.children.insert(list_fid, child_subs);
                }
                let rid = r_sub.id;
                hist.apply(&mut doc, Operation::Data(DataOp::InsertRecord { record: r_sub, index: ri }), "ins").unwrap();
                if *flag {
                    doc.cell_formats.insert(
                        CellAddress::new(rid, f_num.id),
                        Format { bold: Some(true), ..Format::default() },
                    );
                    doc.cell_overrides.insert(
                        CellAddress::new(rid, f_txt.id),
                        CellOverride::Literal(Value::Text("OV".into())),
                    );
                }
            }

            let tmp = std::env::temp_dir().join(format!(
                "nestor_l07_prop_{}_{}.eda",
                std::process::id(),
                RecordId::new()
            ));
            let _ = fs::remove_file(&tmp);
            let store = SqliteStore::new();
            store.save(&tmp, &doc, &view).unwrap();
            let (loaded, loaded_view) = store.load(&tmp).unwrap();

            assert_eq!(loaded.title, doc.title);
            assert_eq!(loaded.root_records, doc.root_records);
            assert_eq!(loaded.total_records(), doc.total_records());
            assert_eq!(loaded.cell_formats, doc.cell_formats);
            assert_eq!(loaded.cell_overrides, doc.cell_overrides);
            assert_eq!(loaded_view.collapsed_blocks, view.collapsed_blocks);
            for rid in &doc.root_records {
                let a = doc.record(*rid).unwrap();
                let b = loaded.record(*rid).unwrap();
                assert_eq!(a.scalar_values, b.scalar_values);
                assert_eq!(a.children(list_fid), b.children(list_fid));
            }
            let _ = fs::remove_file(&tmp);
        }
    }

    #[test]
    fn sqlite_v6_persists_extended_font_conditional_formats_charts_and_capabilities() {
        let (mut doc, ids) = build_demo_document();
        let mut hist = UndoHistory::new();
        let root0 = doc.root_records[0];

        let rich_fmt = Format {
            font_family: Some("Inter".into()),
            font_size: Some(145),
            bold: Some(true),
            italic: Some(true),
            underline: Some(nestor_core::UnderlineStyle::Double),
            strikethrough: Some(true),
            script: Some(nestor_core::TextScript::Superscript),
            ignore_data_bar: Some(true),
            ..Format::default()
        };
        hist.apply(
            &mut doc,
            Operation::Format(nestor_core::FormatOp::SetColumnFormat {
                type_id: ids.root_type,
                field_id: ids.ped_cliente,
                format: rich_fmt.clone(),
            }),
            "col fmt",
        )
        .unwrap();
        hist.apply(
            &mut doc,
            Operation::Format(nestor_core::FormatOp::SetCellFormat {
                address: CellAddress::new(root0, ids.ped_cliente),
                format: rich_fmt.clone(),
            }),
            "cell fmt",
        )
        .unwrap();

        let r_hl = nestor_core::ConditionalFormatRule::new(
            ids.item_unit,
            nestor_core::ConditionalRuleKind::Highlight {
                condition: nestor_core::HighlightCondition::GreaterThan("10".into()),
                style: Format {
                    bold: Some(true),
                    ..Format::default()
                },
            },
        );
        let gantt = nestor_core::BlockChartDef::new_gantt(
            ids.item_type,
            "Cronograma",
            nestor_core::GanttChartConfig {
                task_field: Some(ids.item_prod),
                start_field: ids.item_qtde,
                end_field: ids.item_unit,
                progress_field: None,
                scale_scope: nestor_core::GanttScaleScope::WholeBlock,
                done_color: Some(nestor_core::ColorRgba::new(22, 163, 74, 255)),
                remaining_color: Some(nestor_core::ColorRgba::new(245, 158, 11, 255)),
                zero_color: Some(nestor_core::ColorRgba::new(148, 163, 184, 255)),
            },
        );
        hist.apply(
            &mut doc,
            Operation::Format(nestor_core::FormatOp::SetConditionalFormats {
                rules: vec![r_hl.clone()],
            }),
            "cf",
        )
        .unwrap();
        hist.apply(
            &mut doc,
            Operation::Format(nestor_core::FormatOp::SetCharts {
                charts: vec![gantt.clone()],
            }),
            "chart",
        )
        .unwrap();

        let path = temp_file("v6_full");
        let store = SqliteStore::new();
        store.save(&path, &doc, &ViewState::new()).unwrap();

        {
            let conn = Connection::open(&path).unwrap();
            let ver: i64 = conn
                .query_row(
                    "SELECT format_version FROM document_meta WHERE id = 1",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(ver, 6);
            let cap_cnt: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM document_capabilities WHERE name IN ('conditional_formats', 'block_charts')",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(cap_cnt, 2);
        }

        let (loaded, _) = store.load(&path).unwrap();
        assert_eq!(
            loaded.schema.find_field(ids.ped_cliente).unwrap().1.format,
            rich_fmt
        );
        assert_eq!(loaded.schema.conditional_formats, vec![r_hl]);
        assert_eq!(loaded.schema.charts, vec![gantt]);

        // Forward compatibility: documento v7 com capability desconhecida opcional abre normalmente
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute(
                "UPDATE document_meta SET format_version = 7, min_reader_version = 6 WHERE id = 1",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO document_capabilities (name, min_version, required_for_read, required_for_write) VALUES ('charts', 7, 0, 1)",
                [],
            )
            .unwrap();
        }
        assert!(store.load(&path).is_ok());

        // Capability futura obrigatória para leitura deve retornar UnsupportedFutureVersion(7)
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute(
                "UPDATE document_capabilities SET required_for_read = 1 WHERE name = 'charts'",
                [],
            )
            .unwrap();
        }
        assert!(matches!(
            store.load(&path),
            Err(StoreError::UnsupportedFutureVersion(7))
        ));

        let _ = fs::remove_file(&path);
    }
}
