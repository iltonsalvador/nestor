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

use crate::{Store, StoreError, DOCUMENT_MODE_LOCAL, FORMAT_VERSION, SQLITE_APP_ID};
use nestor_core::{
    parse_raw_for_kind, CellAddress, Document, FieldDef, FieldId, FieldKind, Format, RecordId,
    RecordSubtree, ScalarKind, Schema, TypeDef, TypeId, Value,
};
use nestor_view::ViewState;
use rusqlite::{params, Connection, OptionalExtension};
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

    fn write_sqlite_atomic(
        &self,
        path: &Path,
        doc: &Document,
        view: &ViewState,
    ) -> Result<(), StoreError> {
        let mut tmp_os = path.as_os_str().to_os_string();
        tmp_os.push(".tmp");
        let tmp_path = PathBuf::from(tmp_os);
        if tmp_path.exists() {
            let _ = fs::remove_file(&tmp_path);
        }

        let write_result = (|| -> Result<(), StoreError> {
            let mut conn = Connection::open(&tmp_path)?;
            conn.execute_batch(&format!(
                "PRAGMA application_id = {SQLITE_APP_ID};
                 PRAGMA foreign_keys = ON;
                 PRAGMA synchronous = FULL;"
            ))?;
            create_schema_v1(&conn)?;

            let tx = conn.transaction()?;
            tx.execute(
                "INSERT INTO document_meta (id, format_version, mode, title, root_type_id)
                 VALUES (1, ?1, ?2, ?3, ?4)",
                params![
                    FORMAT_VERSION,
                    DOCUMENT_MODE_LOCAL,
                    doc.title,
                    doc.schema.root_type.to_string(),
                ],
            )?;

            // Schema (tipos e campos em ordem)
            for (tid, td) in &doc.schema.types {
                tx.execute(
                    "INSERT INTO record_types (id, name) VALUES (?1, ?2)",
                    params![tid.to_string(), td.name],
                )?;
                for (pos, f) in td.fields.iter().enumerate() {
                    let (kind_tag, scalar_tag, item_type_str) = match f.kind {
                        FieldKind::Scalar(sk) => ("scalar", Some(scalar_to_str(sk)), None),
                        FieldKind::List { item_type } => {
                            ("list", None, Some(item_type.to_string()))
                        }
                    };
                    let fmt_json = serde_json::to_string(&f.format)?;
                    tx.execute(
                        "INSERT INTO fields (id, type_id, position, name, kind, scalar_kind, item_type_id, format_json)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                        params![
                            f.id.to_string(),
                            tid.to_string(),
                            pos as i64,
                            f.name,
                            kind_tag,
                            scalar_tag,
                            item_type_str,
                            fmt_json,
                        ],
                    )?;
                }
            }

            // Registros, relações pai-filho e valores escalares
            {
                let mut stmt_rec = tx.prepare(
                    "INSERT INTO records (id, type_id, parent_id, parent_field_id, position)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                )?;
                let mut stmt_val = tx.prepare(
                    "INSERT INTO scalar_values (record_id, field_id, value_kind, value_text, invalid_target)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                )?;

                for (pos, &root_id) in doc.root_records.iter().enumerate() {
                    write_record_subtree(doc, root_id, None, pos, &mut stmt_rec, &mut stmt_val)?;
                }
            }

            // Exceções de formatação por célula
            {
                let mut stmt_fmt = tx.prepare(
                    "INSERT INTO cell_formats (record_id, field_id, format_json)
                     VALUES (?1, ?2, ?3)",
                )?;
                for (addr, fmt) in &doc.cell_formats {
                    if !fmt.is_empty() {
                        stmt_fmt.execute(params![
                            addr.record_id.to_string(),
                            addr.field_id.to_string(),
                            serde_json::to_string(fmt)?,
                        ])?;
                    }
                }
            }

            // Visão padrão salva
            let view_json = serde_json::to_string(view)?;
            tx.execute(
                "INSERT INTO saved_views (name, view_json) VALUES ('default', ?1)",
                params![view_json],
            )?;

            tx.commit()?;

            let check: String = conn.query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
            if check != "ok" {
                return Err(StoreError::CorruptedDocument(check));
            }
            Ok(())
        })();

        if let Err(err) = write_result {
            let _ = fs::remove_file(&tmp_path);
            return Err(err);
        }

        #[cfg(target_os = "windows")]
        {
            if path.exists() {
                let _ = fs::remove_file(path);
            }
            fs::rename(&tmp_path, path)?;
        }
        #[cfg(not(target_os = "windows"))]
        {
            fs::rename(&tmp_path, path)?;
        }
        Ok(())
    }

    fn read_sqlite(&self, path: &Path) -> Result<(Document, ViewState), StoreError> {
        verify_sqlite_header(path)?;
        let conn = Connection::open(path)?;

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

        let (format_version, _mode, title, root_type_str): (i64, String, String, String) = conn
            .query_row(
                "SELECT format_version, mode, title, root_type_id FROM document_meta WHERE id = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .map_err(|_| StoreError::InvalidFileFormat)?;

        if format_version > FORMAT_VERSION {
            return Err(StoreError::UnsupportedFutureVersion(format_version));
        }

        if format_version < FORMAT_VERSION {
            // Ponto de extensão para migrações futuras (backup .bak + migração transacional).
            let mut bak_os = path.as_os_str().to_os_string();
            bak_os.push(".bak");
            let _ = fs::copy(path, PathBuf::from(bak_os));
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

        {
            let mut stmt = conn.prepare(
                "SELECT id, type_id, name, kind, scalar_kind, item_type_id, format_json
                 FROM fields ORDER BY type_id, position ASC",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, Option<String>>(5)?,
                    r.get::<_, String>(6)?,
                ))
            })?;
            for row in rows {
                let (id_s, tid_s, name, kind_s, sk_s, item_s, fmt_json) = row?;
                let fid = FieldId::parse_str(&id_s)
                    .map_err(|_| StoreError::CorruptedDocument("field_id inválido".into()))?;
                let tid = TypeId::parse_str(&tid_s).map_err(|_| {
                    StoreError::CorruptedDocument("type_id em fields inválido".into())
                })?;
                let format: Format = serde_json::from_str(&fmt_json)?;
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
                if let Some(td) = types.get_mut(&tid) {
                    td.fields.push(FieldDef {
                        id: fid,
                        name,
                        kind,
                        format,
                    });
                }
            }
        }

        let schema = Schema { root_type, types };
        schema
            .validate_strict_tree()
            .map_err(|e| StoreError::CorruptedDocument(e.to_string()))?;

        // Carrega todos os valores escalares agrupados por RecordId.
        let mut values_by_rec: HashMap<RecordId, HashMap<FieldId, Value>> = HashMap::new();
        {
            let mut stmt = conn.prepare(
                "SELECT record_id, field_id, value_kind, value_text, invalid_target FROM scalar_values",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, Option<String>>(4)?,
                ))
            })?;
            for row in rows {
                let (rid_s, fid_s, vkind, vtext, inv_target) = row?;
                let rid = RecordId::parse_str(&rid_s)
                    .map_err(|_| StoreError::CorruptedDocument("record_id inválido".into()))?;
                let fid = FieldId::parse_str(&fid_s)
                    .map_err(|_| StoreError::CorruptedDocument("field_id inválido".into()))?;
                let val = decode_value(&vkind, &vtext, inv_target.as_deref())?;
                values_by_rec.entry(rid).or_default().insert(fid, val);
            }
        }

        struct RawRec {
            id: RecordId,
            type_id: TypeId,
        }
        let mut roots = Vec::new();
        let mut children_map: HashMap<(RecordId, FieldId), Vec<RawRec>> = HashMap::new();

        {
            let mut stmt = conn.prepare(
                "SELECT id, type_id, parent_id, parent_field_id FROM records ORDER BY position ASC",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, Option<String>>(3)?,
                ))
            })?;
            for row in rows {
                let (id_s, tid_s, pid_s, pfid_s) = row?;
                let id = RecordId::parse_str(&id_s)
                    .map_err(|_| StoreError::CorruptedDocument("record id inválido".into()))?;
                let type_id = TypeId::parse_str(&tid_s)
                    .map_err(|_| StoreError::CorruptedDocument("record type_id inválido".into()))?;
                let parent = match (pid_s, pfid_s) {
                    (Some(ps), Some(fs)) => Some((
                        RecordId::parse_str(&ps).map_err(|_| {
                            StoreError::CorruptedDocument("parent_id inválido".into())
                        })?,
                        FieldId::parse_str(&fs).map_err(|_| {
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
                let raw = RawRec { id, type_id };
                if let Some(p) = parent {
                    children_map.entry(p).or_default().push(raw);
                } else {
                    roots.push(raw);
                }
            }
        }

        fn build_subtree(
            raw: RawRec,
            schema: &Schema,
            values_by_rec: &mut HashMap<RecordId, HashMap<FieldId, Value>>,
            children_map: &mut HashMap<(RecordId, FieldId), Vec<RawRec>>,
        ) -> RecordSubtree {
            let mut sub = RecordSubtree::new_empty(raw.id, raw.type_id);
            if let Some(vals) = values_by_rec.remove(&raw.id) {
                sub.scalar_values = vals;
            }
            if let Some(td) = schema.type_def(raw.type_id) {
                for f in td.list_fields() {
                    if let Some(child_raws) = children_map.remove(&(raw.id, f.id)) {
                        let mut subs = Vec::with_capacity(child_raws.len());
                        for ch in child_raws {
                            subs.push(build_subtree(ch, schema, values_by_rec, children_map));
                        }
                        if !subs.is_empty() {
                            sub.children.insert(f.id, subs);
                        }
                    }
                }
            }
            sub
        }

        let mut doc = Document::from_parts(title, schema);
        for (idx, r) in roots.into_iter().enumerate() {
            let sub = build_subtree(r, &doc.schema, &mut values_by_rec, &mut children_map);
            doc.insert_subtree_at(None, idx, sub);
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

        let view_json: Option<String> = conn
            .query_row(
                "SELECT view_json FROM saved_views WHERE name = 'default'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        let view = match view_json {
            Some(j) => serde_json::from_str(&j)?,
            None => ViewState::new(),
        };

        Ok((doc, view))
    }
}

impl Store for SqliteStore {
    fn load(&self, path: &Path) -> Result<(Document, ViewState), StoreError> {
        self.read_sqlite(path)
    }

    fn save(&self, path: &Path, doc: &Document, view: &ViewState) -> Result<(), StoreError> {
        self.write_sqlite_atomic(path, doc, view)
    }

    fn save_recovery(
        &self,
        path: &Path,
        doc: &Document,
        view: &ViewState,
    ) -> Result<(), StoreError> {
        let rec_path = Self::recovery_path_for(path);
        self.write_sqlite_atomic(&rec_path, doc, view)
    }

    fn load_recovery(&self, path: &Path) -> Result<Option<(Document, ViewState)>, StoreError> {
        let rec_path = Self::recovery_path_for(path);
        if !rec_path.exists() {
            return Ok(None);
        }
        self.read_sqlite(&rec_path).map(Some)
    }

    fn clear_recovery(&self, path: &Path) -> Result<(), StoreError> {
        let rec_path = Self::recovery_path_for(path);
        if rec_path.exists() {
            fs::remove_file(rec_path)?;
        }
        Ok(())
    }
}

fn create_schema_v1(conn: &Connection) -> Result<(), StoreError> {
    conn.execute_batch(
        "CREATE TABLE document_meta (
            id INTEGER PRIMARY KEY CHECK (id = 1),
            format_version INTEGER NOT NULL,
            mode TEXT NOT NULL,
            title TEXT NOT NULL,
            root_type_id TEXT NOT NULL
        );
        CREATE TABLE record_types (
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL
        );
        CREATE TABLE fields (
            id TEXT PRIMARY KEY,
            type_id TEXT NOT NULL REFERENCES record_types(id) ON DELETE CASCADE,
            position INTEGER NOT NULL,
            name TEXT NOT NULL,
            kind TEXT NOT NULL,
            scalar_kind TEXT,
            item_type_id TEXT,
            format_json TEXT NOT NULL
        );
        CREATE TABLE records (
            id TEXT PRIMARY KEY,
            type_id TEXT NOT NULL REFERENCES record_types(id),
            parent_id TEXT,
            parent_field_id TEXT,
            position INTEGER NOT NULL
        );
        CREATE INDEX idx_records_parent ON records(parent_id, parent_field_id, position);
        CREATE TABLE scalar_values (
            record_id TEXT NOT NULL REFERENCES records(id) ON DELETE CASCADE,
            field_id TEXT NOT NULL,
            value_kind TEXT NOT NULL,
            value_text TEXT NOT NULL,
            invalid_target TEXT,
            PRIMARY KEY (record_id, field_id)
        );
        CREATE TABLE cell_formats (
            record_id TEXT NOT NULL REFERENCES records(id) ON DELETE CASCADE,
            field_id TEXT NOT NULL,
            format_json TEXT NOT NULL,
            PRIMARY KEY (record_id, field_id)
        );
        CREATE TABLE saved_views (
            name TEXT PRIMARY KEY,
            view_json TEXT NOT NULL
        );",
    )?;
    Ok(())
}

fn write_record_subtree(
    doc: &Document,
    record_id: RecordId,
    parent: Option<(RecordId, FieldId)>,
    pos: usize,
    stmt_rec: &mut rusqlite::Statement<'_>,
    stmt_val: &mut rusqlite::Statement<'_>,
) -> Result<(), StoreError> {
    let Some(rec) = doc.record(record_id) else {
        return Ok(());
    };
    let (pid_s, pfid_s) = match parent {
        Some((p, f)) => (Some(p.to_string()), Some(f.to_string())),
        None => (None, None),
    };
    stmt_rec.execute(params![
        rec.id.to_string(),
        rec.type_id.to_string(),
        pid_s,
        pfid_s,
        pos as i64,
    ])?;

    for (&fid, val) in &rec.scalar_values {
        if val.is_null() {
            continue;
        }
        let (kind, text, inv_target) = encode_value(val);
        stmt_val.execute(params![
            rec.id.to_string(),
            fid.to_string(),
            kind,
            text,
            inv_target,
        ])?;
    }

    for (&fid, children) in &rec.child_lists {
        for (cpos, &cid) in children.iter().enumerate() {
            write_record_subtree(doc, cid, Some((rec.id, fid)), cpos, stmt_rec, stmt_val)?;
        }
    }
    Ok(())
}

fn verify_sqlite_header(path: &Path) -> Result<(), StoreError> {
    let mut f = fs::File::open(path)?;
    let mut header = [0u8; 16];
    if f.read(&mut header)? < 16 || &header != b"SQLite format 3\0" {
        return Err(StoreError::InvalidFileFormat);
    }
    Ok(())
}

fn scalar_to_str(sk: ScalarKind) -> &'static str {
    match sk {
        ScalarKind::Text => "text",
        ScalarKind::Number => "number",
        ScalarKind::Date => "date",
        ScalarKind::Boolean => "boolean",
    }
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

fn encode_value(val: &Value) -> (&'static str, String, Option<&'static str>) {
    match val {
        Value::Null => ("null", String::new(), None),
        Value::Text(s) => ("text", s.clone(), None),
        Value::Number(d) => ("number", d.to_string_canonical(), None),
        Value::Date(d) => ("date", d.format_iso(), None),
        Value::Boolean(b) => ("boolean", if *b { "1" } else { "0" }.to_string(), None),
        Value::Invalid { raw, target } => ("invalid", raw.clone(), Some(scalar_to_str(*target))),
    }
}

fn decode_value(kind: &str, text: &str, inv_target: Option<&str>) -> Result<Value, StoreError> {
    match kind {
        "null" => Ok(Value::Null),
        "text" => Ok(Value::Text(text.to_string())),
        "number" => Ok(parse_raw_for_kind(text, ScalarKind::Number, 2026)),
        "date" => Ok(parse_raw_for_kind(text, ScalarKind::Date, 2026)),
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{is_likely_synced_or_network_path, DocumentLock};
    use nestor_core::synthetic::build_demo_document;
    use nestor_core::{CellAddress, ScalarKind};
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
            conn.execute("UPDATE document_meta SET format_version = 999", [])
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
        assert!(
            is_likely_synced_or_network_path(Path::new("/home/user/OneDrive/doc.eda")).is_some()
        );
        assert!(
            is_likely_synced_or_network_path(Path::new("\\\\server\\share\\doc.eda")).is_some()
        );
        assert!(
            is_likely_synced_or_network_path(Path::new("/home/user/Documentos/doc.eda")).is_none()
        );
    }
}
