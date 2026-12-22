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

//! Leitura e escrita do formato compacto `.eda` v6 (`FORMAT_VERSION = 6`).
//!
//! Utiliza chaves surrogate inteiras (`seq INTEGER PRIMARY KEY`), `UUID BLOB(16)`,
//! tabelas densas `WITHOUT ROWID`, `format_pool` deduplicado, codificação binária de
//! valores escalares, `document_capabilities` para *forward compatibility* e tabela
//! dedicada `conditional_formats` (`docs/08-evolucao-persistencia.md`).

use crate::{StoreError, DOCUMENT_MODE_LOCAL, FORMAT_VERSION, SQLITE_APP_ID};
use nestor_core::{
    BlockChartDef, CellAddress, CellOverride, ChartId, ChartKind, ColumnGroup, ColumnGroupId,
    ConditionalFormatId, ConditionalFormatRule, ConditionalRuleKind, CustomFormatDef,
    CustomFormatId, Decimal, Document, FieldDef, FieldId, FieldKind, FieldMap, Format, ListOption,
    NaiveDate, Record, RecordId, ScalarKind, Schema, TypeDef, TypeId, UniquePolicy, UniqueScope,
    Value,
};
use nestor_view::ViewState;
use rusqlite::{params, Connection, OptionalExtension, Row};
use std::collections::{HashMap, HashSet};
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

const VK_TEXT: i64 = 1;
const VK_NUMBER: i64 = 2;
const VK_DATE: i64 = 3;
const VK_TIME: i64 = 4;
const VK_DATETIME: i64 = 5;
const VK_DURATION: i64 = 6;
const VK_BOOLEAN: i64 = 7;
const VK_INVALID: i64 = 8;

const OVR_LITERAL: i64 = 0;
const OVR_FORMULA: i64 = 1;

const KIND_SCALAR: i64 = 0;
const KIND_LIST: i64 = 1;

const KNOWN_CAPABILITIES: &[&str] = &["conditional_formats", "block_charts"];

pub(crate) fn create_schema_v6(conn: &Connection) -> Result<(), StoreError> {
    // O arquivo gravado é um `.tmp` exclusivo que recebe `File::sync_all()` +
    // `replace_file_atomic` ao final; pragmas agressivos eliminam fsyncs intermediários
    // sem comprometer durabilidade (Onda 1 de M7).
    conn.execute_batch(&format!(
        "PRAGMA application_id = {SQLITE_APP_ID};
         PRAGMA page_size = 8192;
         PRAGMA journal_mode = OFF;
         PRAGMA synchronous = OFF;
         PRAGMA temp_store = MEMORY;
         PRAGMA foreign_keys = ON;"
    ))?;
    conn.execute_batch(
        "CREATE TABLE document_meta (
            id INTEGER PRIMARY KEY CHECK (id = 1),
            document_id BLOB NOT NULL,
            format_version INTEGER NOT NULL,
            min_reader_version INTEGER NOT NULL,
            min_writer_version INTEGER NOT NULL,
            revision INTEGER NOT NULL DEFAULT 1,
            mode TEXT NOT NULL,
            title TEXT NOT NULL,
            root_type_seq INTEGER NOT NULL,
            created_at_ms INTEGER NOT NULL,
            updated_at_ms INTEGER NOT NULL
        );
        CREATE TABLE document_capabilities (
            name TEXT PRIMARY KEY,
            min_version INTEGER NOT NULL,
            required_for_read INTEGER NOT NULL,
            required_for_write INTEGER NOT NULL
        );
        CREATE TABLE format_pool (
            id INTEGER PRIMARY KEY,
            format_json TEXT NOT NULL UNIQUE
        );
        CREATE TABLE record_types (
            seq INTEGER PRIMARY KEY,
            uuid BLOB NOT NULL UNIQUE,
            name TEXT NOT NULL
        );
        CREATE TABLE fields (
            seq INTEGER PRIMARY KEY,
            uuid BLOB NOT NULL UNIQUE,
            type_seq INTEGER NOT NULL REFERENCES record_types(seq) ON DELETE CASCADE,
            position INTEGER NOT NULL,
            name TEXT NOT NULL,
            kind INTEGER NOT NULL,
            scalar_kind INTEGER,
            item_type_seq INTEGER REFERENCES record_types(seq),
            format_id INTEGER REFERENCES format_pool(id),
            width REAL,
            list_options_json TEXT,
            formula_canonical TEXT,
            unique_policy TEXT,
            unique_scope TEXT
        );
        CREATE TABLE column_groups (
            seq INTEGER PRIMARY KEY,
            uuid BLOB NOT NULL UNIQUE,
            type_seq INTEGER NOT NULL REFERENCES record_types(seq) ON DELETE CASCADE,
            fields_seq_json TEXT NOT NULL,
            summary_on_left INTEGER NOT NULL DEFAULT 0
        );
        CREATE TABLE custom_formats (
            seq INTEGER PRIMARY KEY,
            uuid BLOB NOT NULL UNIQUE,
            name TEXT NOT NULL,
            canonical TEXT NOT NULL
        );
        CREATE TABLE conditional_formats (
            id BLOB PRIMARY KEY,
            field_seq INTEGER NOT NULL REFERENCES fields(seq) ON DELETE CASCADE,
            priority INTEGER NOT NULL,
            enabled INTEGER NOT NULL DEFAULT 1,
            stop_if_true INTEGER NOT NULL DEFAULT 0,
            scope TEXT NOT NULL DEFAULT 'block',
            respect_filter INTEGER NOT NULL DEFAULT 1,
            rule_json TEXT NOT NULL
        );
        CREATE TABLE block_charts (
            id BLOB PRIMARY KEY,
            type_seq INTEGER NOT NULL REFERENCES record_types(seq) ON DELETE CASCADE,
            position INTEGER NOT NULL,
            title TEXT NOT NULL,
            enabled INTEGER NOT NULL DEFAULT 1,
            width_px INTEGER NOT NULL DEFAULT 220,
            kind_json TEXT NOT NULL
        );
        CREATE TABLE records (
            seq INTEGER PRIMARY KEY,
            uuid BLOB NOT NULL UNIQUE,
            type_seq INTEGER NOT NULL REFERENCES record_types(seq),
            parent_seq INTEGER REFERENCES records(seq) ON DELETE CASCADE,
            parent_field_seq INTEGER REFERENCES fields(seq),
            position INTEGER NOT NULL,
            updated_rev INTEGER NOT NULL DEFAULT 1
        );
        CREATE TABLE scalar_values (
            rec_seq INTEGER NOT NULL REFERENCES records(seq) ON DELETE CASCADE,
            field_seq INTEGER NOT NULL REFERENCES fields(seq) ON DELETE CASCADE,
            value_kind INTEGER NOT NULL,
            int_val INTEGER,
            blob_val BLOB,
            text_val TEXT,
            invalid_target INTEGER,
            PRIMARY KEY (rec_seq, field_seq)
        ) WITHOUT ROWID;
        CREATE TABLE cell_formats (
            rec_seq INTEGER NOT NULL REFERENCES records(seq) ON DELETE CASCADE,
            field_seq INTEGER NOT NULL REFERENCES fields(seq) ON DELETE CASCADE,
            format_id INTEGER NOT NULL REFERENCES format_pool(id),
            PRIMARY KEY (rec_seq, field_seq)
        ) WITHOUT ROWID;
        CREATE TABLE cell_overrides (
            rec_seq INTEGER NOT NULL REFERENCES records(seq) ON DELETE CASCADE,
            field_seq INTEGER NOT NULL REFERENCES fields(seq) ON DELETE CASCADE,
            override_kind INTEGER NOT NULL,
            value_kind INTEGER,
            int_val INTEGER,
            blob_val BLOB,
            text_val TEXT,
            invalid_target INTEGER,
            PRIMARY KEY (rec_seq, field_seq)
        ) WITHOUT ROWID;
        CREATE TABLE saved_views (
            id BLOB PRIMARY KEY,
            name TEXT NOT NULL UNIQUE,
            position INTEGER NOT NULL,
            is_default INTEGER NOT NULL DEFAULT 0,
            view_json TEXT NOT NULL,
            updated_at_ms INTEGER NOT NULL
        );
        CREATE TABLE perfis_importacao (
            id TEXT PRIMARY KEY,
            nome TEXT NOT NULL,
            tipo TEXT NOT NULL,
            bloco_destino TEXT NOT NULL,
            criado_em TEXT NOT NULL,
            atualizado_em TEXT NOT NULL,
            versao_formato INTEGER NOT NULL,
            config TEXT NOT NULL
        );
        CREATE TABLE historico_importacoes (
            id TEXT PRIMARY KEY,
            ocorrido_em TEXT NOT NULL,
            arquivo_origem TEXT NOT NULL,
            modo TEXT NOT NULL,
            blocos_destino TEXT NOT NULL,
            novos INTEGER NOT NULL,
            atualizados INTEGER NOT NULL,
            excluidos INTEGER NOT NULL,
            ignorados INTEGER NOT NULL,
            erros INTEGER NOT NULL,
            perfil_usado TEXT,
            backup_arquivo TEXT
        );",
    )?;
    Ok(())
}

struct FormatPoolWriter<'a> {
    cache: HashMap<String, i64>,
    next_id: i64,
    stmt: rusqlite::Statement<'a>,
}

impl<'a> FormatPoolWriter<'a> {
    fn new(tx: &'a rusqlite::Transaction<'_>) -> Result<Self, StoreError> {
        let stmt = tx.prepare("INSERT INTO format_pool (id, format_json) VALUES (?1, ?2)")?;
        Ok(Self {
            cache: HashMap::new(),
            next_id: 1,
            stmt,
        })
    }

    fn intern(&mut self, fmt: &Format) -> Result<Option<i64>, StoreError> {
        if fmt.is_empty() {
            return Ok(None);
        }
        let json = serde_json::to_string(fmt)?;
        if let Some(&id) = self.cache.get(&json) {
            return Ok(Some(id));
        }
        let id = self.next_id;
        self.next_id += 1;
        self.stmt.execute(params![id, &json])?;
        self.cache.insert(json, id);
        Ok(Some(id))
    }
}

pub(crate) fn write_v6(
    conn: &mut Connection,
    doc: &Document,
    view: &ViewState,
    prev_identity: Option<crate::DocumentIdentity>,
) -> Result<crate::DocumentIdentity, StoreError> {
    create_schema_v6(conn)?;
    let tx = conn.transaction()?;
    let now_ms = now_epoch_ms();

    // 1. Atribui surrogates inteiros para tipos em ordem determinística (raiz primeiro, depois preorder).
    let mut type_seqs: HashMap<TypeId, i64> = HashMap::with_capacity(doc.schema.types.len());
    let mut ordered_tids: Vec<TypeId> = Vec::with_capacity(doc.schema.types.len());
    for (tid, _) in doc.schema.preorder_types() {
        if let std::collections::hash_map::Entry::Vacant(e) = type_seqs.entry(tid) {
            let seq = (ordered_tids.len() + 1) as i64;
            e.insert(seq);
            ordered_tids.push(tid);
        }
    }
    for &tid in doc.schema.types.keys() {
        if let std::collections::hash_map::Entry::Vacant(e) = type_seqs.entry(tid) {
            let seq = (ordered_tids.len() + 1) as i64;
            e.insert(seq);
            ordered_tids.push(tid);
        }
    }

    let root_type_seq = *type_seqs
        .get(&doc.schema.root_type)
        .ok_or_else(|| StoreError::CorruptedDocument("root_type ausente no schema".into()))?;

    let next_identity = match prev_identity {
        Some(prev) => crate::DocumentIdentity {
            document_id: prev.document_id,
            revision: prev.revision.saturating_add(1),
        },
        None => crate::DocumentIdentity {
            document_id: *Uuid::new_v4().as_bytes(),
            revision: 1,
        },
    };
    tx.execute(
        "INSERT INTO document_meta (id, document_id, format_version, min_reader_version, min_writer_version, revision, mode, title, root_type_seq, created_at_ms, updated_at_ms)
         VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![
            next_identity.document_id.as_slice(),
            FORMAT_VERSION,
            FORMAT_VERSION,
            FORMAT_VERSION,
            next_identity.revision as i64,
            DOCUMENT_MODE_LOCAL,
            doc.title,
            root_type_seq,
            now_ms,
            now_ms,
        ],
    )?;

    if !doc.schema.conditional_formats.is_empty() {
        tx.execute(
            "INSERT INTO document_capabilities (name, min_version, required_for_read, required_for_write)
             VALUES ('conditional_formats', 6, 0, 1)",
            [],
        )?;
    }
    if !doc.schema.charts.is_empty() {
        tx.execute(
            "INSERT INTO document_capabilities (name, min_version, required_for_read, required_for_write)
             VALUES ('block_charts', 6, 0, 1)",
            [],
        )?;
    }

    // 2. Tipos e campos
    let mut field_seqs: HashMap<FieldId, i64> = HashMap::new();
    let mut calc_fields: HashSet<FieldId> = HashSet::new();
    {
        let mut stmt_type =
            tx.prepare("INSERT INTO record_types (seq, uuid, name) VALUES (?1, ?2, ?3)")?;
        for &tid in &ordered_tids {
            let td = &doc.schema.types[&tid];
            let seq = type_seqs[&tid];
            stmt_type.execute(params![seq, tid.0.as_bytes().as_slice(), td.name])?;
        }
    }

    let mut fmt_pool = FormatPoolWriter::new(&tx)?;
    {
        let mut stmt_field = tx.prepare(
            "INSERT INTO fields (seq, uuid, type_seq, position, name, kind, scalar_kind, item_type_seq, format_id, width, list_options_json, formula_canonical, unique_policy, unique_scope)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
        )?;
        let mut next_field_seq = 1_i64;
        for &tid in &ordered_tids {
            let td = &doc.schema.types[&tid];
            let tseq = type_seqs[&tid];
            for (pos, f) in td.fields.iter().enumerate() {
                let fseq = next_field_seq;
                next_field_seq += 1;
                field_seqs.insert(f.id, fseq);
                if f.is_calculated() {
                    calc_fields.insert(f.id);
                }
                let (kind_i, scalar_i, item_tseq) = match f.kind {
                    FieldKind::Scalar(sk) => (KIND_SCALAR, Some(scalar_to_int(sk)), None),
                    FieldKind::List { item_type } => (
                        KIND_LIST,
                        None,
                        Some(*type_seqs.get(&item_type).ok_or_else(|| {
                            StoreError::CorruptedDocument("item_type ausente no schema".into())
                        })?),
                    ),
                };
                let format_id = fmt_pool.intern(&f.format)?;
                let list_opts_json = if f.list_options.is_empty() {
                    None
                } else {
                    Some(serde_json::to_string(&f.list_options)?)
                };
                let width_val: Option<f64> = f
                    .width
                    .map(f64::from)
                    .or_else(|| view.column_widths.get(&f.id).map(|w| f64::from(*w)));
                stmt_field.execute(params![
                    fseq,
                    f.id.0.as_bytes().as_slice(),
                    tseq,
                    pos as i64,
                    f.name,
                    kind_i,
                    scalar_i,
                    item_tseq,
                    format_id,
                    width_val,
                    list_opts_json,
                    f.formula.as_deref(),
                    unique_policy_to_str(f.unique_policy),
                    unique_scope_to_str(f.unique_scope),
                ])?;
            }
        }
    }

    // 3. Grupos de colunas, formatos personalizados e regras condicionais
    for (idx, g) in doc.schema.column_groups.iter().enumerate() {
        let Some(&tseq) = type_seqs.get(&g.type_id) else {
            continue;
        };
        let fseqs: Vec<i64> = g
            .fields
            .iter()
            .filter_map(|fid| field_seqs.get(fid).copied())
            .collect();
        tx.execute(
            "INSERT INTO column_groups (seq, uuid, type_seq, fields_seq_json, summary_on_left)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                (idx + 1) as i64,
                g.id.0.as_bytes().as_slice(),
                tseq,
                serde_json::to_string(&fseqs)?,
                i64::from(g.summary_on_left),
            ],
        )?;
    }

    for (idx, cf) in doc.schema.custom_formats.iter().enumerate() {
        tx.execute(
            "INSERT INTO custom_formats (seq, uuid, name, canonical) VALUES (?1, ?2, ?3, ?4)",
            params![
                (idx + 1) as i64,
                cf.id.0.as_bytes().as_slice(),
                cf.name,
                cf.canonical,
            ],
        )?;
    }

    for (prio, rule) in doc.schema.conditional_formats.iter().enumerate() {
        let Some(&fseq) = field_seqs.get(&rule.field_id) else {
            continue;
        };
        let rule_json = serde_json::to_string(&rule.kind)?;
        tx.execute(
            "INSERT INTO conditional_formats (id, field_seq, priority, enabled, stop_if_true, scope, respect_filter, rule_json)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                rule.id.0.as_bytes().as_slice(),
                fseq,
                prio as i64,
                i64::from(rule.enabled),
                i64::from(rule.stop_if_true),
                unique_scope_to_str(rule.scope),
                i64::from(rule.respect_filter),
                rule_json,
            ],
        )?;
    }

    for (pos, chart) in doc.schema.charts.iter().enumerate() {
        let Some(&tseq) = type_seqs.get(&chart.type_id) else {
            continue;
        };
        let kind_json = serde_json::to_string(&chart.kind)?;
        tx.execute(
            "INSERT INTO block_charts (id, type_seq, position, title, enabled, width_px, kind_json)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                chart.id.0.as_bytes().as_slice(),
                tseq,
                pos as i64,
                chart.title,
                i64::from(chart.enabled),
                i64::from(chart.width_px),
                kind_json,
            ],
        )?;
    }

    // 4. Registros e valores escalares em ordem DFS (B-tree quase sequencial em WITHOUT ROWID)
    let track_rec_seqs = !doc.cell_formats.is_empty() || !doc.cell_overrides.is_empty();
    let mut rec_seqs: HashMap<RecordId, i64> = if track_rec_seqs {
        HashMap::with_capacity(doc.total_records())
    } else {
        HashMap::new()
    };
    {
        let mut stmt_rec = tx.prepare(
            "INSERT INTO records (seq, uuid, type_seq, parent_seq, parent_field_seq, position, updated_rev)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1)",
        )?;
        let mut stmt_val = tx.prepare(
            "INSERT INTO scalar_values (rec_seq, field_seq, value_kind, int_val, blob_val, text_val, invalid_target)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        )?;
        let mut next_rec_seq = 1_i64;
        for (pos, &root_id) in doc.root_records.iter().enumerate() {
            write_subtree_v6(
                doc,
                &type_seqs,
                &field_seqs,
                &calc_fields,
                root_id,
                None,
                pos,
                &mut next_rec_seq,
                track_rec_seqs,
                &mut rec_seqs,
                &mut stmt_rec,
                &mut stmt_val,
            )?;
        }
    }
    tx.execute_batch(
        "CREATE INDEX IF NOT EXISTS idx_records_parent ON records(parent_seq, parent_field_seq, position);",
    )?;

    // 5. Formatos de célula (deduplicados no format_pool)
    if !doc.cell_formats.is_empty() {
        let mut stmt_cf = tx.prepare(
            "INSERT INTO cell_formats (rec_seq, field_seq, format_id) VALUES (?1, ?2, ?3)",
        )?;
        for (addr, fmt) in &doc.cell_formats {
            if let Some(fid_pool) = fmt_pool.intern(fmt)? {
                if let (Some(&rseq), Some(&fseq)) = (
                    rec_seqs.get(&addr.record_id),
                    field_seqs.get(&addr.field_id),
                ) {
                    stmt_cf.execute(params![rseq, fseq, fid_pool])?;
                }
            }
        }
    }
    drop(fmt_pool);

    // 6. Exceções de célula em colunas calculadas
    if !doc.cell_overrides.is_empty() {
        let mut stmt_ovr = tx.prepare(
            "INSERT INTO cell_overrides (rec_seq, field_seq, override_kind, value_kind, int_val, blob_val, text_val, invalid_target)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        )?;
        for (addr, ovr) in &doc.cell_overrides {
            let (Some(&rseq), Some(&fseq)) = (
                rec_seqs.get(&addr.record_id),
                field_seqs.get(&addr.field_id),
            ) else {
                continue;
            };
            match ovr {
                CellOverride::Literal(val) => {
                    let enc = encode_value_v6(val);
                    stmt_ovr.execute(params![
                        rseq,
                        fseq,
                        OVR_LITERAL,
                        enc.kind,
                        enc.int_val,
                        enc.blob_val.as_deref(),
                        enc.text_val,
                        enc.invalid_target,
                    ])?;
                }
                CellOverride::Formula(canon) => {
                    stmt_ovr.execute(params![
                        rseq,
                        fseq,
                        OVR_FORMULA,
                        Option::<i64>::None,
                        Option::<i64>::None,
                        Option::<&[u8]>::None,
                        Some(canon.as_str()),
                        Option::<i64>::None,
                    ])?;
                }
            }
        }
    }

    // 7. Visão padrão salva
    let view_uuid = Uuid::new_v4();
    let view_json = serde_json::to_string(view)?;
    tx.execute(
        "INSERT INTO saved_views (id, name, position, is_default, view_json, updated_at_ms)
         VALUES (?1, 'default', 0, 1, ?2, ?3)",
        params![view_uuid.as_bytes().as_slice(), view_json, now_ms],
    )?;

    // 8. Perfis e histórico de importação
    for p in &doc.import_profiles {
        tx.execute(
            "INSERT INTO perfis_importacao (id, nome, tipo, bloco_destino, criado_em, atualizado_em, versao_formato, config)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                p.id,
                p.name,
                p.kind,
                p.target_block,
                p.created_at,
                p.updated_at,
                i64::from(p.format_version),
                p.config_json,
            ],
        )?;
    }
    for h in &doc.import_history {
        let blocks_json = serde_json::to_string(&h.target_blocks)?;
        tx.execute(
            "INSERT INTO historico_importacoes (id, ocorrido_em, arquivo_origem, modo, blocos_destino, novos, atualizados, excluidos, ignorados, erros, perfil_usado, backup_arquivo)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                h.id,
                h.occurred_at,
                h.source_file,
                h.mode,
                blocks_json,
                h.inserted as i64,
                h.updated as i64,
                h.deleted as i64,
                h.ignored as i64,
                h.errors as i64,
                h.profile_used.as_deref(),
                h.backup_file.as_deref(),
            ],
        )?;
    }

    tx.commit()?;
    Ok(next_identity)
}

#[allow(clippy::too_many_arguments)]
fn write_subtree_v6(
    doc: &Document,
    type_seqs: &HashMap<TypeId, i64>,
    field_seqs: &HashMap<FieldId, i64>,
    calc_fields: &HashSet<FieldId>,
    record_id: RecordId,
    parent: Option<(i64, i64)>,
    pos: usize,
    next_rec_seq: &mut i64,
    track_rec_seqs: bool,
    rec_seqs: &mut HashMap<RecordId, i64>,
    stmt_rec: &mut rusqlite::Statement<'_>,
    stmt_val: &mut rusqlite::Statement<'_>,
) -> Result<(), StoreError> {
    let Some(rec) = doc.record(record_id) else {
        return Ok(());
    };
    let rseq = *next_rec_seq;
    *next_rec_seq += 1;
    if track_rec_seqs {
        rec_seqs.insert(record_id, rseq);
    }
    let tseq = *type_seqs
        .get(&rec.type_id)
        .ok_or_else(|| StoreError::CorruptedDocument("type_id do registro ausente".into()))?;
    let (pseq, pfseq) = match parent {
        Some((p, f)) => (Some(p), Some(f)),
        None => (None, None),
    };
    stmt_rec.execute(params![
        rseq,
        rec.id.0.as_bytes().as_slice(),
        tseq,
        pseq,
        pfseq,
        pos as i64,
    ])?;

    for (&fid, val) in &rec.scalar_values {
        if val.is_null() || calc_fields.contains(&fid) {
            continue;
        }
        let Some(&fseq) = field_seqs.get(&fid) else {
            continue;
        };
        let enc = encode_value_v6(val);
        stmt_val.execute(params![
            rseq,
            fseq,
            enc.kind,
            enc.int_val,
            enc.blob_val.as_deref(),
            enc.text_val,
            enc.invalid_target,
        ])?;
    }

    for (&fid, children) in &rec.child_lists {
        let Some(&pfseq_child) = field_seqs.get(&fid) else {
            continue;
        };
        for (cpos, &cid) in children.iter().enumerate() {
            write_subtree_v6(
                doc,
                type_seqs,
                field_seqs,
                calc_fields,
                cid,
                Some((rseq, pfseq_child)),
                cpos,
                next_rec_seq,
                track_rec_seqs,
                rec_seqs,
                stmt_rec,
                stmt_val,
            )?;
        }
    }
    Ok(())
}

pub(crate) fn read_v6(
    conn: &Connection,
    format_version: i64,
) -> Result<(Document, ViewState), StoreError> {
    let (min_reader_version, title, root_type_seq): (i64, String, i64) = conn
        .query_row(
            "SELECT min_reader_version, title, root_type_seq FROM document_meta WHERE id = 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .map_err(|_| StoreError::InvalidFileFormat)?;

    if min_reader_version > FORMAT_VERSION {
        return Err(StoreError::UnsupportedFutureVersion(format_version));
    }

    // Validação de forward-compatibility via `document_capabilities`
    if table_exists(conn, "document_capabilities")? {
        let mut stmt =
            conn.prepare("SELECT name, min_version, required_for_read FROM document_capabilities")?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })?;
        for row in rows {
            let (name, min_ver, req_read) = row?;
            if req_read != 0
                && (min_ver > FORMAT_VERSION || !KNOWN_CAPABILITIES.contains(&name.as_str()))
            {
                return Err(StoreError::UnsupportedFutureVersion(format_version));
            }
        }
    }

    // 1. Pool de formatos
    let mut format_pool: Vec<Option<Format>> = Vec::new();
    {
        let mut stmt = conn.prepare("SELECT id, format_json FROM format_pool")?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let id = r.get::<_, i64>(0)?;
            if id < 0 {
                return Err(StoreError::CorruptedDocument(
                    "format_pool id negativo".into(),
                ));
            }
            let idx = id as usize;
            if format_pool.len() <= idx {
                format_pool.resize(idx + 1, None);
            }
            let json = row_str(r, 1)?;
            let fmt: Format = serde_json::from_str(json)?;
            format_pool[idx] = Some(fmt);
        }
    }

    // 2. Tipos
    let mut types: HashMap<TypeId, TypeDef> = HashMap::new();
    let mut seq_to_tid: Vec<Option<TypeId>> = Vec::new();
    {
        let mut stmt = conn.prepare("SELECT seq, uuid, name FROM record_types")?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let seq = r.get::<_, i64>(0)?;
            let uuid = parse_uuid_blob(r, 1, "record_types.uuid")?;
            let name = r.get::<_, String>(2)?;
            let tid = TypeId::from_uuid(uuid);
            set_seq_slot(&mut seq_to_tid, seq, tid, "record_types.seq")?;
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

    let root_type = get_seq_slot(&seq_to_tid, root_type_seq)
        .ok_or_else(|| StoreError::CorruptedDocument("root_type_seq inválido".into()))?;

    // 3. Campos
    let mut seq_to_fid: Vec<Option<FieldId>> = Vec::new();
    {
        let mut stmt = conn.prepare(
            "SELECT seq, uuid, type_seq, name, kind, scalar_kind, item_type_seq, format_id, width, list_options_json, formula_canonical, unique_policy, unique_scope
             FROM fields ORDER BY type_seq, position ASC",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let seq = r.get::<_, i64>(0)?;
            let fid = FieldId::from_uuid(parse_uuid_blob(r, 1, "fields.uuid")?);
            let tseq = r.get::<_, i64>(2)?;
            let tid = get_seq_slot(&seq_to_tid, tseq)
                .ok_or_else(|| StoreError::CorruptedDocument("fields.type_seq inválido".into()))?;
            let name = r.get::<_, String>(3)?;
            let kind_i = r.get::<_, i64>(4)?;
            let scalar_i: Option<i64> = r.get(5)?;
            let item_tseq: Option<i64> = r.get(6)?;
            let format_id: Option<i64> = r.get(7)?;
            let width_opt: Option<f64> = r.get(8)?;
            let list_opts_json: Option<String> = r.get(9)?;
            let formula_opt: Option<String> = r.get(10)?;
            let uniq_pol_opt: Option<String> = r.get(11)?;
            let uniq_scope_opt: Option<String> = r.get(12)?;

            let kind = match kind_i {
                KIND_SCALAR => FieldKind::Scalar(int_to_scalar(scalar_i.unwrap_or(0))?),
                KIND_LIST => {
                    let itseq = item_tseq.ok_or_else(|| {
                        StoreError::CorruptedDocument("fields.item_type_seq ausente".into())
                    })?;
                    let item_type = get_seq_slot(&seq_to_tid, itseq).ok_or_else(|| {
                        StoreError::CorruptedDocument("fields.item_type_seq inválido".into())
                    })?;
                    FieldKind::List { item_type }
                }
                _ => return Err(StoreError::CorruptedDocument("fields.kind inválido".into())),
            };

            let format = match format_id {
                Some(fid_pool) => get_seq_slot(&format_pool, fid_pool)
                    .ok_or_else(|| {
                        StoreError::CorruptedDocument(
                            "fields.format_id ausente em format_pool".into(),
                        )
                    })?
                    .clone(),
                None => Format::default(),
            };
            let list_options: Vec<ListOption> = match list_opts_json {
                Some(raw) if !raw.trim().is_empty() => serde_json::from_str(&raw)?,
                _ => Vec::new(),
            };
            let width = width_opt
                .filter(|w| w.is_finite() && *w > 0.0)
                .map(|w| w.round().clamp(48.0, 600.0) as u32);
            let formula = formula_opt.filter(|s| !s.trim().is_empty());
            let unique_policy = str_to_unique_policy(uniq_pol_opt.as_deref());
            let unique_scope = str_to_unique_scope(uniq_scope_opt.as_deref());

            set_seq_slot(&mut seq_to_fid, seq, fid, "fields.seq")?;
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

    // 4. Grupos de colunas, formatos personalizados e formatação condicional
    if table_exists(conn, "column_groups")? {
        let mut stmt = conn.prepare(
            "SELECT uuid, type_seq, fields_seq_json, summary_on_left FROM column_groups ORDER BY seq ASC",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let gid = ColumnGroupId::from_uuid(parse_uuid_blob(r, 0, "column_groups.uuid")?);
            let tseq = r.get::<_, i64>(1)?;
            let tid = get_seq_slot(&seq_to_tid, tseq).ok_or_else(|| {
                StoreError::CorruptedDocument("column_groups.type_seq inválido".into())
            })?;
            let fseqs: Vec<i64> = serde_json::from_str(row_str(r, 2)?)?;
            let fields: Vec<FieldId> = fseqs
                .into_iter()
                .filter_map(|s| get_seq_slot(&seq_to_fid, s))
                .collect();
            let sol = r.get::<_, i64>(3)? != 0;
            schema.column_groups.push(ColumnGroup {
                id: gid,
                type_id: tid,
                fields,
                summary_on_left: sol,
            });
        }
    }

    if table_exists(conn, "custom_formats")? {
        let mut stmt =
            conn.prepare("SELECT uuid, name, canonical FROM custom_formats ORDER BY seq ASC")?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let cid = CustomFormatId::from_uuid(parse_uuid_blob(r, 0, "custom_formats.uuid")?);
            let name = r.get::<_, String>(1)?;
            let canonical = r.get::<_, String>(2)?;
            schema.custom_formats.push(CustomFormatDef {
                id: cid,
                name,
                canonical,
            });
        }
    }

    if table_exists(conn, "conditional_formats")? {
        let mut stmt = conn.prepare(
            "SELECT id, field_seq, enabled, stop_if_true, scope, respect_filter, rule_json
             FROM conditional_formats ORDER BY priority ASC",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let id =
                ConditionalFormatId::from_uuid(parse_uuid_blob(r, 0, "conditional_formats.id")?);
            let fseq = r.get::<_, i64>(1)?;
            let Some(field_id) = get_seq_slot(&seq_to_fid, fseq) else {
                continue;
            };
            let enabled = r.get::<_, i64>(2)? != 0;
            let stop_if_true = r.get::<_, i64>(3)? != 0;
            let scope = str_to_unique_scope(r.get::<_, Option<String>>(4)?.as_deref());
            let respect_filter = r.get::<_, i64>(5)? != 0;
            let kind: ConditionalRuleKind = serde_json::from_str(row_str(r, 6)?)?;
            schema.conditional_formats.push(ConditionalFormatRule {
                id,
                field_id,
                enabled,
                stop_if_true,
                scope,
                respect_filter,
                kind,
            });
        }
    }

    if table_exists(conn, "block_charts")? {
        let mut stmt = conn.prepare(
            "SELECT id, type_seq, title, enabled, width_px, kind_json
             FROM block_charts ORDER BY position ASC",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let id = ChartId::from_uuid(parse_uuid_blob(r, 0, "block_charts.id")?);
            let tseq = r.get::<_, i64>(1)?;
            let Some(type_id) = get_seq_slot(&seq_to_tid, tseq) else {
                continue;
            };
            let title = r.get::<_, String>(2)?;
            let enabled = r.get::<_, i64>(3)? != 0;
            let raw_w = r.get::<_, i64>(4)?;
            let width_px = (raw_w.clamp(
                i64::from(BlockChartDef::MIN_WIDTH_PX),
                i64::from(BlockChartDef::MAX_WIDTH_PX),
            )) as u16;
            let kind: ChartKind = serde_json::from_str(row_str(r, 5)?)?;
            schema.charts.push(BlockChartDef {
                id,
                type_id,
                title,
                enabled,
                width_px,
                kind,
            });
        }
    }

    schema
        .validate_strict_tree()
        .map_err(|e| StoreError::CorruptedDocument(e.to_string()))?;

    // 5. Registros (com lookup O(1) por seq)
    struct RawRecV6 {
        seq: i64,
        id: RecordId,
        type_id: TypeId,
    }
    let mut seq_to_rid: Vec<Option<RecordId>> = Vec::new();
    let mut roots: Vec<RawRecV6> = Vec::new();
    let mut children_map: HashMap<(i64, FieldId), Vec<RawRecV6>> = HashMap::new();
    let mut total_rec_count = 0usize;

    {
        let mut stmt = conn.prepare(
            "SELECT seq, uuid, type_seq, parent_seq, parent_field_seq FROM records ORDER BY position ASC",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let seq = r.get::<_, i64>(0)?;
            let id = RecordId::from_uuid(parse_uuid_blob(r, 1, "records.uuid")?);
            let tseq = r.get::<_, i64>(2)?;
            let type_id = get_seq_slot(&seq_to_tid, tseq)
                .ok_or_else(|| StoreError::CorruptedDocument("records.type_seq inválido".into()))?;
            let pseq: Option<i64> = r.get(3)?;
            let pfseq: Option<i64> = r.get(4)?;
            set_seq_slot(&mut seq_to_rid, seq, id, "records.seq")?;
            total_rec_count += 1;

            let raw = RawRecV6 { seq, id, type_id };
            match (pseq, pfseq) {
                (Some(ps), Some(pfs)) => {
                    let pfid = get_seq_slot(&seq_to_fid, pfs).ok_or_else(|| {
                        StoreError::CorruptedDocument("records.parent_field_seq inválido".into())
                    })?;
                    children_map.entry((ps, pfid)).or_default().push(raw);
                }
                (None, None) => roots.push(raw),
                _ => {
                    return Err(StoreError::CorruptedDocument(
                        "parent parcial inválido em records".into(),
                    ))
                }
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

    fn insert_subtree_v6(
        doc: &mut Document,
        list_fields_by_type: &HashMap<TypeId, Vec<FieldId>>,
        scalar_count_by_type: &HashMap<TypeId, usize>,
        raw: RawRecV6,
        parent: Option<(RecordId, FieldId)>,
        sibling_index: usize,
        children_map: &mut HashMap<(i64, FieldId), Vec<RawRecV6>>,
    ) -> Result<(), StoreError> {
        let mut rec = Record::new(raw.id, raw.type_id, parent);
        if let Some(&cap) = scalar_count_by_type.get(&raw.type_id) {
            rec.scalar_values = FieldMap::with_capacity(cap);
        }
        let mut pending_children: Vec<(FieldId, Vec<RawRecV6>)> = Vec::new();
        if let Some(list_fids) = list_fields_by_type.get(&raw.type_id) {
            for &fid in list_fids {
                if let Some(child_raws) = children_map.remove(&(raw.seq, fid)) {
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
                insert_subtree_v6(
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
        insert_subtree_v6(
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

    // 6. Streaming de valores escalares com lookup O(1) por seq (zero parse de UUID!)
    {
        let mut stmt = conn.prepare(
            "SELECT rec_seq, field_seq, value_kind, int_val, blob_val, text_val, invalid_target FROM scalar_values",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let rseq = r.get::<_, i64>(0)?;
            let fseq = r.get::<_, i64>(1)?;
            let rid = get_seq_slot(&seq_to_rid, rseq).ok_or_else(|| {
                StoreError::CorruptedDocument(
                    "valores escalares órfãos detectados (rec_seq inexistente)".into(),
                )
            })?;
            let fid = get_seq_slot(&seq_to_fid, fseq).ok_or_else(|| {
                StoreError::CorruptedDocument("scalar_values.field_seq inválido".into())
            })?;
            let val = decode_value_v6_row(r, 2)?;
            let Some(rec) = doc.record_mut(rid) else {
                return Err(StoreError::CorruptedDocument(
                    "valores escalares órfãos detectados (registro inexistente)".into(),
                ));
            };
            rec.set_scalar(fid, val);
        }
    }

    // 7. Formatos de célula
    {
        let mut stmt = conn.prepare("SELECT rec_seq, field_seq, format_id FROM cell_formats")?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let rseq = r.get::<_, i64>(0)?;
            let fseq = r.get::<_, i64>(1)?;
            let fmt_id = r.get::<_, i64>(2)?;
            let rid = get_seq_slot(&seq_to_rid, rseq).ok_or_else(|| {
                StoreError::CorruptedDocument("cell_formats.rec_seq inválido".into())
            })?;
            let fid = get_seq_slot(&seq_to_fid, fseq).ok_or_else(|| {
                StoreError::CorruptedDocument("cell_formats.field_seq inválido".into())
            })?;
            let fmt = get_seq_slot(&format_pool, fmt_id)
                .ok_or_else(|| {
                    StoreError::CorruptedDocument("cell_formats.format_id inválido".into())
                })?
                .clone();
            doc.cell_formats.insert(CellAddress::new(rid, fid), fmt);
        }
    }

    // 8. Exceções de célula em colunas calculadas
    if table_exists(conn, "cell_overrides")? {
        let mut stmt = conn.prepare(
            "SELECT rec_seq, field_seq, override_kind, value_kind, int_val, blob_val, text_val, invalid_target
             FROM cell_overrides",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let rseq = r.get::<_, i64>(0)?;
            let fseq = r.get::<_, i64>(1)?;
            let rid = get_seq_slot(&seq_to_rid, rseq).ok_or_else(|| {
                StoreError::CorruptedDocument("cell_overrides.rec_seq inválido".into())
            })?;
            let fid = get_seq_slot(&seq_to_fid, fseq).ok_or_else(|| {
                StoreError::CorruptedDocument("cell_overrides.field_seq inválido".into())
            })?;
            let okind = r.get::<_, i64>(2)?;
            let ovr = match okind {
                OVR_LITERAL => CellOverride::Literal(decode_value_v6_row(r, 3)?),
                OVR_FORMULA => {
                    let canon = r.get::<_, Option<String>>(6)?.unwrap_or_default();
                    CellOverride::Formula(canon)
                }
                _ => {
                    return Err(StoreError::CorruptedDocument(
                        "cell_overrides.override_kind inválido".into(),
                    ))
                }
            };
            doc.cell_overrides.insert(CellAddress::new(rid, fid), ovr);
        }
    }

    // 9. Perfis e histórico de importação
    if table_exists(conn, "perfis_importacao")? {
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

    if table_exists(conn, "historico_importacoes")? {
        let mut stmt = conn.prepare(
            "SELECT id, ocorrido_em, arquivo_origem, modo, blocos_destino, novos, atualizados, excluidos, ignorados, erros, perfil_usado, backup_arquivo
             FROM historico_importacoes ORDER BY ocorrido_em DESC",
        )?;
        let rows = stmt.query_map([], |r| {
            let blocks_raw: String = r.get(4)?;
            let target_blocks: Vec<String> = serde_json::from_str(&blocks_raw).unwrap_or_default();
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

    // 10. Visão padrão
    let view_json: Option<String> = conn
        .query_row(
            "SELECT view_json FROM saved_views WHERE is_default = 1 OR name = 'default' ORDER BY is_default DESC LIMIT 1",
            [],
            |r| r.get(0),
        )
        .optional()?;
    let mut view = match view_json {
        Some(j) => serde_json::from_str(&j)?,
        None => ViewState::new(),
    };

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

struct EncodedValueV6<'a> {
    kind: i64,
    int_val: Option<i64>,
    blob_val: Option<Vec<u8>>,
    text_val: Option<&'a str>,
    invalid_target: Option<i64>,
}

fn encode_value_v6(val: &Value) -> EncodedValueV6<'_> {
    match val {
        Value::Null => EncodedValueV6 {
            kind: 0,
            int_val: None,
            blob_val: None,
            text_val: None,
            invalid_target: None,
        },
        Value::Text(s) => EncodedValueV6 {
            kind: VK_TEXT,
            int_val: None,
            blob_val: None,
            text_val: Some(s.as_str()),
            invalid_target: None,
        },
        Value::Number(d) => {
            if d.scale() == 0 {
                if let Ok(iv) = i64::try_from(d.mantissa()) {
                    return EncodedValueV6 {
                        kind: VK_NUMBER,
                        int_val: Some(iv),
                        blob_val: None,
                        text_val: None,
                        invalid_target: None,
                    };
                }
            }
            let mut buf = Vec::with_capacity(17);
            buf.push(d.scale());
            buf.extend_from_slice(&d.mantissa().to_le_bytes());
            EncodedValueV6 {
                kind: VK_NUMBER,
                int_val: None,
                blob_val: Some(buf),
                text_val: None,
                invalid_target: None,
            }
        }
        Value::Date(d) => EncodedValueV6 {
            kind: VK_DATE,
            int_val: Some(d.to_epoch_days()),
            blob_val: None,
            text_val: None,
            invalid_target: None,
        },
        Value::Time(secs) => EncodedValueV6 {
            kind: VK_TIME,
            int_val: Some(i64::from(*secs)),
            blob_val: None,
            text_val: None,
            invalid_target: None,
        },
        Value::DateTime { date, seconds } => {
            let mut buf = Vec::with_capacity(12);
            buf.extend_from_slice(&date.to_epoch_days().to_le_bytes());
            buf.extend_from_slice(&seconds.to_le_bytes());
            EncodedValueV6 {
                kind: VK_DATETIME,
                int_val: None,
                blob_val: Some(buf),
                text_val: None,
                invalid_target: None,
            }
        }
        Value::Duration(secs) => EncodedValueV6 {
            kind: VK_DURATION,
            int_val: Some(*secs),
            blob_val: None,
            text_val: None,
            invalid_target: None,
        },
        Value::Boolean(b) => EncodedValueV6 {
            kind: VK_BOOLEAN,
            int_val: Some(i64::from(*b)),
            blob_val: None,
            text_val: None,
            invalid_target: None,
        },
        Value::Invalid { raw, target } => EncodedValueV6 {
            kind: VK_INVALID,
            int_val: None,
            blob_val: None,
            text_val: Some(raw.as_str()),
            invalid_target: Some(scalar_to_int(*target)),
        },
    }
}

fn decode_value_v6_row(r: &Row<'_>, kind_col: usize) -> Result<Value, StoreError> {
    let kind: i64 = r.get(kind_col)?;
    match kind {
        0 => Ok(Value::Null),
        VK_TEXT => Ok(Value::Text(
            r.get_ref(kind_col + 3)?
                .as_str_or_null()
                .map_err(|e| StoreError::CorruptedDocument(e.to_string()))?
                .unwrap_or("")
                .to_string(),
        )),
        VK_NUMBER => {
            if let Some(iv) = r
                .get_ref(kind_col + 1)?
                .as_i64_or_null()
                .map_err(|e| StoreError::CorruptedDocument(e.to_string()))?
            {
                return Ok(Value::Number(Decimal::from_i64(iv)));
            }
            let blob = r
                .get_ref(kind_col + 2)?
                .as_blob_or_null()
                .map_err(|e| StoreError::CorruptedDocument(e.to_string()))?
                .ok_or_else(|| {
                    StoreError::CorruptedDocument("number v6 sem int nem blob".into())
                })?;
            if blob.len() != 17 {
                return Err(StoreError::CorruptedDocument(
                    "blob decimal v6 com tamanho inválido".into(),
                ));
            }
            let scale = blob[0];
            let mut mbytes = [0u8; 16];
            mbytes.copy_from_slice(&blob[1..17]);
            let mantissa = i128::from_le_bytes(mbytes);
            let dec = Decimal::from_parts(mantissa, scale)
                .map_err(|e| StoreError::CorruptedDocument(e.to_string()))?;
            Ok(Value::Number(dec))
        }
        VK_DATE => {
            let days: i64 = r.get(kind_col + 1)?;
            let d = NaiveDate::from_epoch_days(days)
                .map_err(|e| StoreError::CorruptedDocument(e.to_string()))?;
            Ok(Value::Date(d))
        }
        VK_TIME => {
            let secs: i64 = r.get(kind_col + 1)?;
            if !(0..86_400).contains(&secs) {
                return Err(StoreError::CorruptedDocument(
                    "time v6 fora da faixa".into(),
                ));
            }
            Ok(Value::Time(secs as u32))
        }
        VK_DATETIME => {
            let blob = r
                .get_ref(kind_col + 2)?
                .as_blob_or_null()
                .map_err(|e| StoreError::CorruptedDocument(e.to_string()))?
                .ok_or_else(|| StoreError::CorruptedDocument("datetime v6 sem blob".into()))?;
            if blob.len() != 12 {
                return Err(StoreError::CorruptedDocument(
                    "datetime v6 com tamanho inválido".into(),
                ));
            }
            let mut dbytes = [0u8; 8];
            dbytes.copy_from_slice(&blob[0..8]);
            let mut sbytes = [0u8; 4];
            sbytes.copy_from_slice(&blob[8..12]);
            let days = i64::from_le_bytes(dbytes);
            let seconds = u32::from_le_bytes(sbytes);
            let date = NaiveDate::from_epoch_days(days)
                .map_err(|e| StoreError::CorruptedDocument(e.to_string()))?;
            Ok(Value::DateTime { date, seconds })
        }
        VK_DURATION => Ok(Value::Duration(r.get(kind_col + 1)?)),
        VK_BOOLEAN => Ok(Value::Boolean(r.get::<_, i64>(kind_col + 1)? != 0)),
        VK_INVALID => {
            let raw = r
                .get_ref(kind_col + 3)?
                .as_str_or_null()
                .map_err(|e| StoreError::CorruptedDocument(e.to_string()))?
                .unwrap_or("")
                .to_string();
            let target_i = r.get::<_, Option<i64>>(kind_col + 4)?.unwrap_or(0);
            Ok(Value::Invalid {
                raw,
                target: int_to_scalar(target_i)?,
            })
        }
        other => Err(StoreError::CorruptedDocument(format!(
            "value_kind v6 desconhecido: {other}"
        ))),
    }
}

const fn scalar_to_int(sk: ScalarKind) -> i64 {
    match sk {
        ScalarKind::Text => 0,
        ScalarKind::Number => 1,
        ScalarKind::Date => 2,
        ScalarKind::Boolean => 3,
    }
}

fn int_to_scalar(v: i64) -> Result<ScalarKind, StoreError> {
    match v {
        0 => Ok(ScalarKind::Text),
        1 => Ok(ScalarKind::Number),
        2 => Ok(ScalarKind::Date),
        3 => Ok(ScalarKind::Boolean),
        _ => Err(StoreError::CorruptedDocument(format!(
            "scalar_kind inteiro inválido: {v}"
        ))),
    }
}

const fn unique_policy_to_str(policy: UniquePolicy) -> &'static str {
    match policy {
        UniquePolicy::None => "none",
        UniquePolicy::Warn => "warn",
        UniquePolicy::Enforce => "enforce",
    }
}

fn str_to_unique_policy(raw: Option<&str>) -> UniquePolicy {
    match raw.unwrap_or("none") {
        "warn" => UniquePolicy::Warn,
        "enforce" => UniquePolicy::Enforce,
        _ => UniquePolicy::None,
    }
}

const fn unique_scope_to_str(scope: UniqueScope) -> &'static str {
    match scope {
        UniqueScope::Block => "block",
        UniqueScope::WithinParent => "within_parent",
    }
}

fn str_to_unique_scope(raw: Option<&str>) -> UniqueScope {
    match raw.unwrap_or("block") {
        "within_parent" => UniqueScope::WithinParent,
        _ => UniqueScope::Block,
    }
}

fn parse_uuid_blob(r: &Row<'_>, idx: usize, label: &str) -> Result<Uuid, StoreError> {
    let bytes = r
        .get_ref(idx)?
        .as_blob()
        .map_err(|_| StoreError::CorruptedDocument(format!("{label} não é BLOB")))?;
    Uuid::from_slice(bytes)
        .map_err(|_| StoreError::CorruptedDocument(format!("{label} com tamanho inválido")))
}

fn set_seq_slot<T: Clone>(
    vec: &mut Vec<Option<T>>,
    seq: i64,
    val: T,
    label: &str,
) -> Result<(), StoreError> {
    if seq < 0 {
        return Err(StoreError::CorruptedDocument(format!("{label} negativo")));
    }
    let idx = seq as usize;
    if vec.len() <= idx {
        vec.resize(idx + 1, None);
    }
    vec[idx] = Some(val);
    Ok(())
}

fn get_seq_slot<T: Clone>(vec: &[Option<T>], seq: i64) -> Option<T> {
    if seq < 0 {
        return None;
    }
    vec.get(seq as usize).and_then(Clone::clone)
}

fn row_str<'a>(r: &'a Row<'_>, idx: usize) -> Result<&'a str, rusqlite::Error> {
    r.get_ref(idx)?.as_str().map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(idx, rusqlite::types::Type::Text, Box::new(e))
    })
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

fn now_epoch_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}
