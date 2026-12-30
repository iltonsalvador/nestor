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

//! Leitura e escrita do formato compacto multi-abas `.eda` v7 (`FORMAT_VERSION = 7`).
//!
//! Cada arquivo `.eda` v7 armazena 1 ou mais abas independentes (`sheets`), cada qual com
//! sua própria árvore estrita (`record_types`, `fields`, `records`, `scalar_values`,
//! `cell_formats`, `cell_overrides`, `column_groups`, `conditional_formats`, `block_charts`,
//! `sheet_views`), compartilhando no nível do arquivo `format_pool`, `custom_formats`,
//! `cross_sheet_deps`, `perfis_importacao` e `historico_importacoes` (`proposta-abas.md` §2.4.2).

use crate::{StoreError, DOCUMENT_MODE_LOCAL, FORMAT_VERSION, SQLITE_APP_ID};
use nestor_core::{
    BlockChartDef, CellAddress, CellOverride, ChartId, ChartKind, ColorRgba, ColumnGroup,
    ColumnGroupId, ConditionalFormatId, ConditionalFormatRule, ConditionalRuleKind, CrossSheetDep,
    CustomFormatDef, CustomFormatId, DashboardDef, Decimal, Document, FieldDef, FieldId, FieldKind,
    FieldMap, Format, ImportHistoryEntry, ImportProfileRecord, ListOption, NaiveDate, Record,
    RecordId, ScalarKind, Schema, SheetEntry, SheetId, SheetKind, SheetMeta, TypeDef, TypeId,
    UniquePolicy, UniqueScope, Value, Workbook, DASHBOARD_SCHEMA_VERSION,
};
use nestor_view::ViewState;
use rusqlite::{params, Connection, OptionalExtension, Row};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

/// Aba carregada de forma preguiçosa (`T35`): metadados e schema sempre em RAM;
/// `doc = Some(...)` apenas para abas materializadas, `None` para abas `Unloaded`.
#[derive(Clone, Debug)]
pub struct LazySheetEntry {
    pub meta: SheetMeta,
    pub schema: Schema,
    pub doc: Option<Document>,
    pub record_count: usize,
    pub dashboard: Option<DashboardDef>,
}

/// Workbook carregado de forma preguiçosa (`T35`), com dados completos apenas da aba ativa.
#[derive(Clone, Debug)]
pub struct LazyWorkbook {
    pub title: String,
    pub active_sheet_id: SheetId,
    pub sheets: Vec<LazySheetEntry>,
    pub custom_formats: Vec<CustomFormatDef>,
    pub import_profiles: Vec<ImportProfileRecord>,
    pub import_history: Vec<ImportHistoryEntry>,
    pub cross_sheet_deps: Vec<CrossSheetDep>,
    /// Nomes das abas cujos dashboards de formato antigo/incompatível foram descartados na abertura
    /// sem alterar o arquivo `.eda` em disco até que o usuário salve (`D28`).
    pub discarded_dashboards: Vec<String>,
}

/// Faz o parse estrito de uma linha `sheet_dashboards` no formato v2 (`DASHBOARD_SCHEMA_VERSION = 2`).
/// Retorna `None` para dashboards v1 legados ou JSON incompatível, permitindo que o `.eda` abra
/// normalmente com aviso ao usuário sem alterar o arquivo em disco.
fn parse_v2_dashboard_row(schema_version: i64, raw_json: &str) -> Option<DashboardDef> {
    if schema_version != i64::from(DASHBOARD_SCHEMA_VERSION) {
        return None;
    }
    let mut dash: DashboardDef = serde_json::from_str(raw_json).ok()?;
    if dash.version != DASHBOARD_SCHEMA_VERSION {
        return None;
    }
    if dash.palette.validate_and_normalize().is_err() {
        dash.palette = nestor_core::DashboardPalette::default_nestor();
    }
    Some(dash)
}

/// Resultado de `SqliteStore::load_lazy` (`T35`).
pub type LazyLoadedWorkbook = (LazyWorkbook, crate::SheetViews);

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

const KNOWN_CAPABILITIES: &[&str] = &[
    "conditional_formats",
    "block_charts",
    "cross_sheet_formulas",
    "sheet_kinds",
    "sheet_dashboards",
];

pub(crate) fn create_schema_v7(conn: &Connection) -> Result<(), StoreError> {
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
            active_sheet_seq INTEGER NOT NULL,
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
        CREATE TABLE custom_formats (
            seq INTEGER PRIMARY KEY,
            uuid BLOB NOT NULL UNIQUE,
            name TEXT NOT NULL,
            canonical TEXT NOT NULL
        );
        CREATE TABLE sheets (
            seq INTEGER PRIMARY KEY,
            uuid BLOB NOT NULL UNIQUE,
            name TEXT NOT NULL,
            position INTEGER NOT NULL,
            sheet_kind TEXT NOT NULL DEFAULT 'data',
            kind_config_json TEXT,
            color_rgba INTEGER,
            icon_key TEXT,
            root_type_seq INTEGER,
            record_count INTEGER NOT NULL DEFAULT 0,
            data_revision INTEGER NOT NULL DEFAULT 1,
            created_at_ms INTEGER NOT NULL,
            updated_at_ms INTEGER NOT NULL
        );
        CREATE TABLE record_types (
            seq INTEGER PRIMARY KEY,
            sheet_seq INTEGER NOT NULL REFERENCES sheets(seq) ON DELETE CASCADE,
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
        CREATE TABLE cross_sheet_deps (
            target_sheet_seq INTEGER NOT NULL REFERENCES sheets(seq) ON DELETE CASCADE,
            target_field_seq INTEGER NOT NULL REFERENCES fields(seq) ON DELETE CASCADE,
            source_sheet_seq INTEGER NOT NULL REFERENCES sheets(seq) ON DELETE CASCADE,
            source_type_seq INTEGER NOT NULL REFERENCES record_types(seq) ON DELETE CASCADE,
            source_field_seq INTEGER NOT NULL REFERENCES fields(seq) ON DELETE CASCADE,
            PRIMARY KEY (target_sheet_seq, target_field_seq, source_sheet_seq, source_type_seq, source_field_seq)
        ) WITHOUT ROWID;
        CREATE TABLE records (
            seq INTEGER PRIMARY KEY,
            sheet_seq INTEGER NOT NULL REFERENCES sheets(seq) ON DELETE CASCADE,
            uuid BLOB NOT NULL UNIQUE,
            type_seq INTEGER NOT NULL REFERENCES record_types(seq),
            parent_seq INTEGER REFERENCES records(seq) ON DELETE CASCADE,
            parent_field_seq INTEGER REFERENCES fields(seq),
            position INTEGER NOT NULL,
            updated_rev INTEGER NOT NULL DEFAULT 1
        );
        CREATE TABLE scalar_values (
            sheet_seq INTEGER NOT NULL REFERENCES sheets(seq) ON DELETE CASCADE,
            rec_seq INTEGER NOT NULL REFERENCES records(seq) ON DELETE CASCADE,
            field_seq INTEGER NOT NULL REFERENCES fields(seq) ON DELETE CASCADE,
            value_kind INTEGER NOT NULL,
            int_val INTEGER,
            blob_val BLOB,
            text_val TEXT,
            invalid_target INTEGER,
            PRIMARY KEY (sheet_seq, rec_seq, field_seq)
        ) WITHOUT ROWID;
        CREATE TABLE cell_formats (
            sheet_seq INTEGER NOT NULL REFERENCES sheets(seq) ON DELETE CASCADE,
            rec_seq INTEGER NOT NULL REFERENCES records(seq) ON DELETE CASCADE,
            field_seq INTEGER NOT NULL REFERENCES fields(seq) ON DELETE CASCADE,
            format_id INTEGER NOT NULL REFERENCES format_pool(id),
            PRIMARY KEY (sheet_seq, rec_seq, field_seq)
        ) WITHOUT ROWID;
        CREATE TABLE cell_overrides (
            sheet_seq INTEGER NOT NULL REFERENCES sheets(seq) ON DELETE CASCADE,
            rec_seq INTEGER NOT NULL REFERENCES records(seq) ON DELETE CASCADE,
            field_seq INTEGER NOT NULL REFERENCES fields(seq) ON DELETE CASCADE,
            override_kind INTEGER NOT NULL,
            value_kind INTEGER,
            int_val INTEGER,
            blob_val BLOB,
            text_val TEXT,
            invalid_target INTEGER,
            PRIMARY KEY (sheet_seq, rec_seq, field_seq)
        ) WITHOUT ROWID;
        CREATE TABLE sheet_views (
            id BLOB PRIMARY KEY,
            sheet_seq INTEGER NOT NULL REFERENCES sheets(seq) ON DELETE CASCADE,
            name TEXT NOT NULL,
            position INTEGER NOT NULL,
            is_default INTEGER NOT NULL DEFAULT 0,
            view_json TEXT NOT NULL,
            updated_at_ms INTEGER NOT NULL,
            UNIQUE (sheet_seq, name)
        );
        CREATE TABLE sheet_dashboards (
            sheet_seq INTEGER PRIMARY KEY REFERENCES sheets(seq) ON DELETE CASCADE,
            schema_version INTEGER NOT NULL DEFAULT 1,
            dashboard_json TEXT NOT NULL,
            updated_at_ms INTEGER NOT NULL
        );
        CREATE TABLE perfis_importacao (
            id TEXT PRIMARY KEY,
            nome TEXT NOT NULL UNIQUE,
            tipo TEXT NOT NULL,
            sheet_uuid BLOB,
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
            sheet_uuid BLOB,
            sheet_name TEXT,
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

/// Escreve um `.eda` v7 preservando registros/valores/formatos/exceções de abas `Unloaded`
/// diretamente do arquivo de origem via `ATTACH DATABASE` sem instanciá-las em RAM (`T36`).
pub(crate) fn write_v7_preserving_unloaded(
    conn: &mut Connection,
    src_path: Option<&Path>,
    workbook: &Workbook,
    views: &HashMap<SheetId, ViewState>,
    unloaded_sheet_ids: &HashSet<SheetId>,
    prev_identity: Option<crate::DocumentIdentity>,
) -> Result<crate::DocumentIdentity, StoreError> {
    if workbook.sheets.is_empty() {
        return Err(StoreError::CorruptedDocument(
            "workbook sem nenhuma aba não pode ser gravado".into(),
        ));
    }

    create_schema_v7(conn)?;

    let attach_src = !unloaded_sheet_ids.is_empty() && src_path.is_some();
    if attach_src {
        let p = src_path.unwrap();
        conn.execute(
            "ATTACH DATABASE ?1 AS old_db",
            params![p.to_string_lossy().as_ref()],
        )?;
    }

    let write_res = (|| -> Result<crate::DocumentIdentity, StoreError> {
        let tx = conn.transaction()?;
        let now_ms = now_epoch_ms();

        // 1. Pré-aloca `sheet_seq` e `type_seq` em ordem determinística (preorder por aba)
        let mut sheet_seqs: HashMap<SheetId, i64> = HashMap::with_capacity(workbook.sheets.len());
        let mut type_seqs: HashMap<(SheetId, TypeId), i64> = HashMap::new();
        let mut ordered_tids_per_sheet: Vec<Vec<TypeId>> =
            Vec::with_capacity(workbook.sheets.len());
        let mut root_type_seq_per_sheet: Vec<Option<i64>> =
            Vec::with_capacity(workbook.sheets.len());
        let mut seen_type_uuids: HashSet<TypeId> = HashSet::new();
        let mut next_type_seq = 1_i64;

        for (idx, sheet) in workbook.sheets.iter().enumerate() {
            let sseq = (idx + 1) as i64;
            sheet_seqs.insert(sheet.meta.id, sseq);

            if !sheet.meta.kind.is_data() {
                root_type_seq_per_sheet.push(None);
                ordered_tids_per_sheet.push(Vec::new());
                continue;
            }

            let mut ordered_tids: Vec<TypeId> = Vec::with_capacity(sheet.doc.schema.types.len());
            for (tid, _) in sheet.doc.schema.preorder_types() {
                if let std::collections::hash_map::Entry::Vacant(e) =
                    type_seqs.entry((sheet.meta.id, tid))
                {
                    if !seen_type_uuids.insert(tid) {
                        return Err(StoreError::CorruptedDocument(format!(
                            "TypeId duplicado entre abas: {tid}"
                        )));
                    }
                    e.insert(next_type_seq);
                    next_type_seq += 1;
                    ordered_tids.push(tid);
                }
            }
            for &tid in sheet.doc.schema.types.keys() {
                if let std::collections::hash_map::Entry::Vacant(e) =
                    type_seqs.entry((sheet.meta.id, tid))
                {
                    if !seen_type_uuids.insert(tid) {
                        return Err(StoreError::CorruptedDocument(format!(
                            "TypeId duplicado entre abas: {tid}"
                        )));
                    }
                    e.insert(next_type_seq);
                    next_type_seq += 1;
                    ordered_tids.push(tid);
                }
            }
            let root_tseq = *type_seqs
                .get(&(sheet.meta.id, sheet.doc.schema.root_type))
                .ok_or_else(|| {
                    StoreError::CorruptedDocument(format!(
                        "root_type ausente no schema da aba '{}'",
                        sheet.meta.name
                    ))
                })?;
            root_type_seq_per_sheet.push(Some(root_tseq));
            ordered_tids_per_sheet.push(ordered_tids);
        }

        let active_sheet_seq = sheet_seqs
            .get(&workbook.active_sheet_id)
            .copied()
            .unwrap_or(1);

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
        "INSERT INTO document_meta (id, document_id, format_version, min_reader_version, min_writer_version, revision, mode, title, active_sheet_seq, created_at_ms, updated_at_ms)
         VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![
            next_identity.document_id.as_slice(),
            FORMAT_VERSION,
            FORMAT_VERSION,
            FORMAT_VERSION,
            next_identity.revision as i64,
            DOCUMENT_MODE_LOCAL,
            workbook.title,
            active_sheet_seq,
            now_ms,
            now_ms,
        ],
    )?;

        // Capabilities no nível do arquivo
        let has_cf = workbook
            .sheets
            .iter()
            .any(|s| s.meta.kind.is_data() && !s.doc.schema.conditional_formats.is_empty());
        let has_charts = workbook
            .sheets
            .iter()
            .any(|s| s.meta.kind.is_data() && !s.doc.schema.charts.is_empty());
        let has_cross_deps = !workbook.cross_sheet_deps.is_empty();
        let has_non_data_sheets = workbook.sheets.iter().any(|s| !s.meta.kind.is_data());
        let has_sheet_dashboards = workbook.sheets.iter().any(|s| {
            (s.meta.kind.is_data() || matches!(s.meta.kind, SheetKind::Dashboard))
                && s.dashboard.is_some()
        });

        if has_cf {
            tx.execute(
            "INSERT INTO document_capabilities (name, min_version, required_for_read, required_for_write)
             VALUES ('conditional_formats', 7, 0, 1)",
            [],
        )?;
        }
        if has_charts {
            tx.execute(
            "INSERT INTO document_capabilities (name, min_version, required_for_read, required_for_write)
             VALUES ('block_charts', 7, 0, 1)",
            [],
        )?;
        }
        if has_cross_deps {
            tx.execute(
            "INSERT INTO document_capabilities (name, min_version, required_for_read, required_for_write)
             VALUES ('cross_sheet_formulas', 7, 0, 1)",
            [],
        )?;
        }
        if has_non_data_sheets {
            tx.execute(
            "INSERT INTO document_capabilities (name, min_version, required_for_read, required_for_write)
             VALUES ('sheet_kinds', 7, 0, 1)",
            [],
        )?;
        }
        if has_sheet_dashboards {
            // Decisão P2: required_for_read = 1 evita que binários 0.5.0 anteriores abram e apaguem o dashboard ao re-salvar.
            tx.execute(
            "INSERT INTO document_capabilities (name, min_version, required_for_read, required_for_write)
             VALUES ('sheet_dashboards', 7, 1, 1)",
            [],
        )?;
        }

        // 2. Abas (`sheets`)
        {
            let mut stmt_sheet = tx.prepare(
            "INSERT INTO sheets (seq, uuid, name, position, sheet_kind, kind_config_json, color_rgba, icon_key, root_type_seq, record_count, data_revision, created_at_ms, updated_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
        )?;
            for (idx, sheet) in workbook.sheets.iter().enumerate() {
                let sseq = (idx + 1) as i64;
                let color_i64 = sheet.meta.color.map(|c| i64::from(u32::from_be_bytes(c.0)));
                let rec_cnt: i64 = if !sheet.meta.kind.is_data() {
                    0
                } else if attach_src && unloaded_sheet_ids.contains(&sheet.meta.id) {
                    tx.query_row(
                        "SELECT record_count FROM old_db.sheets WHERE uuid = ?1",
                        params![sheet.meta.id.0.as_bytes().as_slice()],
                        |r| r.get::<_, i64>(0),
                    )
                    .optional()?
                    .unwrap_or(sheet.doc.total_records() as i64)
                } else {
                    sheet.doc.total_records() as i64
                };
                stmt_sheet.execute(params![
                    sseq,
                    sheet.meta.id.0.as_bytes().as_slice(),
                    sheet.meta.name,
                    idx as i64,
                    sheet.meta.kind.as_storage_str(),
                    sheet.meta.kind_config_json.as_deref(),
                    color_i64,
                    sheet.meta.icon.as_deref(),
                    root_type_seq_per_sheet[idx],
                    rec_cnt,
                    sheet.meta.data_revision.max(1) as i64,
                    now_ms,
                    now_ms,
                ])?;
            }
        }

        // 3. Formatos personalizados no nível do arquivo (`custom_formats`)
        for (idx, cf) in workbook.custom_formats.iter().enumerate() {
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

        // 4. Tipos e campos de todas as abas (com `format_pool` compartilhado)
        let mut field_seqs: HashMap<FieldId, i64> = HashMap::new();
        let mut calc_fields: HashSet<FieldId> = HashSet::new();
        {
            let mut stmt_type = tx.prepare(
                "INSERT INTO record_types (seq, sheet_seq, uuid, name) VALUES (?1, ?2, ?3, ?4)",
            )?;
            for (idx, sheet) in workbook.sheets.iter().enumerate() {
                let sseq = (idx + 1) as i64;
                for &tid in &ordered_tids_per_sheet[idx] {
                    let td = &sheet.doc.schema.types[&tid];
                    let tseq = type_seqs[&(sheet.meta.id, tid)];
                    stmt_type.execute(params![tseq, sseq, tid.0.as_bytes().as_slice(), td.name])?;
                }
            }
        }

        let mut fmt_pool = FormatPoolWriter::new(&tx)?;
        {
            let mut stmt_field = tx.prepare(
            "INSERT INTO fields (seq, uuid, type_seq, position, name, kind, scalar_kind, item_type_seq, format_id, width, list_options_json, formula_canonical, unique_policy, unique_scope)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
        )?;
            let mut next_field_seq = 1_i64;
            for (idx, sheet) in workbook.sheets.iter().enumerate() {
                let sheet_view = views.get(&sheet.meta.id);
                for &tid in &ordered_tids_per_sheet[idx] {
                    let td = &sheet.doc.schema.types[&tid];
                    let tseq = type_seqs[&(sheet.meta.id, tid)];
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
                                Some(*type_seqs.get(&(sheet.meta.id, item_type)).ok_or_else(
                                    || {
                                        StoreError::CorruptedDocument(
                                            "item_type ausente no schema".into(),
                                        )
                                    },
                                )?),
                            ),
                        };
                        let format_id = fmt_pool.intern(&f.format)?;
                        let list_opts_json = if f.list_options.is_empty() {
                            None
                        } else {
                            Some(serde_json::to_string(&f.list_options)?)
                        };
                        let width_val: Option<f64> = f.width.map(f64::from).or_else(|| {
                            sheet_view
                                .and_then(|v| v.column_widths.get(&f.id))
                                .map(|w| f64::from(*w))
                        });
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
        }

        // 5. Grupos de colunas, regras condicionais e gráficos por aba
        let mut next_group_seq = 1_i64;
        for sheet in &workbook.sheets {
            if !sheet.meta.kind.is_data() {
                continue;
            }
            for g in &sheet.doc.schema.column_groups {
                let Some(&tseq) = type_seqs.get(&(sheet.meta.id, g.type_id)) else {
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
                    next_group_seq,
                    g.id.0.as_bytes().as_slice(),
                    tseq,
                    serde_json::to_string(&fseqs)?,
                    i64::from(g.summary_on_left),
                ],
            )?;
                next_group_seq += 1;
            }

            for (prio, rule) in sheet.doc.schema.conditional_formats.iter().enumerate() {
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

            for (pos, chart) in sheet.doc.schema.charts.iter().enumerate() {
                let Some(&tseq) = type_seqs.get(&(sheet.meta.id, chart.type_id)) else {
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
        }

        // 6. Arestas de dependências entre abas (`cross_sheet_deps`)
        if !workbook.cross_sheet_deps.is_empty() {
            let mut stmt_dep = tx.prepare(
            "INSERT OR IGNORE INTO cross_sheet_deps (target_sheet_seq, target_field_seq, source_sheet_seq, source_type_seq, source_field_seq)
             VALUES (?1, ?2, ?3, ?4, ?5)",
        )?;
            for dep in &workbook.cross_sheet_deps {
                if let (Some(&ts), Some(&tf), Some(&ss), Some(&st), Some(&sf)) = (
                    sheet_seqs.get(&dep.target_sheet_id),
                    field_seqs.get(&dep.target_field_id),
                    sheet_seqs.get(&dep.source_sheet_id),
                    type_seqs.get(&(dep.source_sheet_id, dep.source_type_id)),
                    field_seqs.get(&dep.source_field_id),
                ) {
                    stmt_dep.execute(params![ts, tf, ss, st, sf])?;
                }
            }
        }

        // 7. Registros, valores escalares, formatos de célula e exceções por aba (DFS sequencial)
        let mut next_rec_seq = 1_i64;
        let mut stmt_rec = tx.prepare(
        "INSERT INTO records (seq, sheet_seq, uuid, type_seq, parent_seq, parent_field_seq, position, updated_rev)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 1)",
    )?;
        let mut stmt_val = tx.prepare(
        "INSERT INTO scalar_values (sheet_seq, rec_seq, field_seq, value_kind, int_val, blob_val, text_val, invalid_target)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
    )?;
        let mut stmt_cf = tx.prepare(
        "INSERT INTO cell_formats (sheet_seq, rec_seq, field_seq, format_id) VALUES (?1, ?2, ?3, ?4)",
    )?;
        let mut stmt_ovr = tx.prepare(
        "INSERT INTO cell_overrides (sheet_seq, rec_seq, field_seq, override_kind, value_kind, int_val, blob_val, text_val, invalid_target)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
    )?;

        for (idx, sheet) in workbook.sheets.iter().enumerate() {
            if !sheet.meta.kind.is_data() {
                continue;
            }
            let sseq = (idx + 1) as i64;
            if attach_src && unloaded_sheet_ids.contains(&sheet.meta.id) {
                copy_unloaded_sheet_data_from_attached(
                    &tx,
                    sheet.meta.id,
                    sseq,
                    &type_seqs,
                    &field_seqs,
                    &mut fmt_pool,
                    &mut next_rec_seq,
                    &mut stmt_rec,
                    &mut stmt_val,
                    &mut stmt_cf,
                    &mut stmt_ovr,
                )?;
                continue;
            }
            let doc = &sheet.doc;
            let track_rec_seqs = !doc.cell_formats.is_empty() || !doc.cell_overrides.is_empty();
            let mut rec_seqs: HashMap<RecordId, i64> = if track_rec_seqs {
                HashMap::with_capacity(doc.total_records())
            } else {
                HashMap::new()
            };

            for (pos, &root_id) in doc.root_records.iter().enumerate() {
                write_subtree_v7(
                    sseq,
                    sheet.meta.id,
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

            if !doc.cell_formats.is_empty() {
                for (addr, fmt) in &doc.cell_formats {
                    if let Some(fid_pool) = fmt_pool.intern(fmt)? {
                        if let (Some(&rseq), Some(&fseq)) = (
                            rec_seqs.get(&addr.record_id),
                            field_seqs.get(&addr.field_id),
                        ) {
                            stmt_cf.execute(params![sseq, rseq, fseq, fid_pool])?;
                        }
                    }
                }
            }

            if !doc.cell_overrides.is_empty() {
                for (addr, ovr) in &doc.cell_overrides {
                    let (Some(&rseq), Some(&fseq)) = (
                        rec_seqs.get(&addr.record_id),
                        field_seqs.get(&addr.field_id),
                    ) else {
                        continue;
                    };
                    match ovr {
                        CellOverride::Literal(val) => {
                            let enc = encode_value_v7(val);
                            stmt_ovr.execute(params![
                                sseq,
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
                                sseq,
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
        }

        drop(stmt_rec);
        drop(stmt_val);
        drop(stmt_cf);
        drop(stmt_ovr);
        drop(fmt_pool);

        // 8. Índices secundários (criados após carga em massa para maior velocidade)
        tx.execute_batch(
        "CREATE INDEX idx_sheets_position ON sheets(position);
         CREATE INDEX idx_record_types_sheet ON record_types(sheet_seq);
         CREATE INDEX idx_fields_type ON fields(type_seq, position);
         CREATE INDEX idx_cross_deps_source ON cross_sheet_deps(source_sheet_seq, source_field_seq);
         CREATE INDEX idx_records_sheet_parent ON records(sheet_seq, parent_seq, parent_field_seq, position);",
    )?;

        // 9. Visões por aba (`sheet_views`, sem `column_widths` no JSON graças a `#[serde(skip)]`)
        {
            let mut stmt_view = tx.prepare(
            "INSERT INTO sheet_views (id, sheet_seq, name, position, is_default, view_json, updated_at_ms)
             VALUES (?1, ?2, 'default', 0, 1, ?3, ?4)",
        )?;
            let empty_view = ViewState::new();
            for (idx, sheet) in workbook.sheets.iter().enumerate() {
                let sseq = (idx + 1) as i64;
                let view = views.get(&sheet.meta.id).unwrap_or(&empty_view);
                let view_uuid = Uuid::new_v4();
                let view_json = serde_json::to_string(view)?;
                stmt_view.execute(params![
                    view_uuid.as_bytes().as_slice(),
                    sseq,
                    view_json,
                    now_ms,
                ])?;
            }
        }

        // 9b. Dashboards por aba de dados ou aba Dashboard (`sheet_dashboards`, Onda 2 / Parte 3)
        {
            let mut stmt_dash = tx.prepare(
                "INSERT INTO sheet_dashboards (sheet_seq, schema_version, dashboard_json, updated_at_ms)
                 VALUES (?1, ?2, ?3, ?4)",
            )?;
            for (idx, sheet) in workbook.sheets.iter().enumerate() {
                if !sheet.meta.kind.is_data() && !matches!(sheet.meta.kind, SheetKind::Dashboard) {
                    continue;
                }
                if let Some(dash) = &sheet.dashboard {
                    let sseq = (idx + 1) as i64;
                    let json = serde_json::to_string(dash)?;
                    stmt_dash.execute(params![sseq, i64::from(dash.version), json, now_ms])?;
                }
            }
        }

        // 10. Perfis e histórico de importação (nível do arquivo)
        for p in &workbook.import_profiles {
            let sheet_blob = p.sheet_id.map(|id| id.0.as_bytes().to_vec());
            tx.execute(
            "INSERT INTO perfis_importacao (id, nome, tipo, sheet_uuid, bloco_destino, criado_em, atualizado_em, versao_formato, config)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                p.id,
                p.name,
                p.kind,
                sheet_blob.as_deref(),
                p.target_block,
                p.created_at,
                p.updated_at,
                i64::from(p.format_version),
                p.config_json,
            ],
        )?;
        }

        for h in &workbook.import_history {
            let blocks_json = serde_json::to_string(&h.target_blocks)?;
            let sheet_blob = h.sheet_id.map(|id| id.0.as_bytes().to_vec());
            tx.execute(
            "INSERT INTO historico_importacoes (id, ocorrido_em, arquivo_origem, modo, sheet_uuid, sheet_name, blocos_destino, novos, atualizados, excluidos, ignorados, erros, perfil_usado, backup_arquivo)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
            params![
                h.id,
                h.occurred_at,
                h.source_file,
                h.mode,
                sheet_blob.as_deref(),
                h.sheet_name.as_deref(),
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
    })();

    if attach_src {
        let _ = conn.execute_batch("DETACH DATABASE old_db;");
    }
    write_res
}

#[allow(clippy::too_many_arguments)]
fn copy_unloaded_sheet_data_from_attached(
    tx: &rusqlite::Transaction<'_>,
    sheet_id: SheetId,
    new_sseq: i64,
    type_seqs: &HashMap<(SheetId, TypeId), i64>,
    field_seqs: &HashMap<FieldId, i64>,
    fmt_pool: &mut FormatPoolWriter<'_>,
    next_rec_seq: &mut i64,
    stmt_rec: &mut rusqlite::Statement<'_>,
    stmt_val: &mut rusqlite::Statement<'_>,
    stmt_cf: &mut rusqlite::Statement<'_>,
    stmt_ovr: &mut rusqlite::Statement<'_>,
) -> Result<(), StoreError> {
    let Some(old_sseq): Option<i64> = tx
        .query_row(
            "SELECT seq FROM old_db.sheets WHERE uuid = ?1",
            params![sheet_id.0.as_bytes().as_slice()],
            |r| r.get(0),
        )
        .optional()?
    else {
        return Err(StoreError::CorruptedDocument(format!(
            "aba não carregada '{sheet_id}' não encontrada no arquivo de origem"
        )));
    };

    // Mapeia old_type_seq -> new_type_seq para esta aba
    let mut old_to_new_type: HashMap<i64, i64> = HashMap::new();
    {
        let mut st =
            tx.prepare("SELECT seq, uuid FROM old_db.record_types WHERE sheet_seq = ?1")?;
        let mut rows = st.query(params![old_sseq])?;
        while let Some(r) = rows.next()? {
            let old_tseq: i64 = r.get(0)?;
            let tid = TypeId::from_uuid(parse_uuid_blob(r, 1, "old_db.record_types.uuid")?);
            if let Some(&new_tseq) = type_seqs.get(&(sheet_id, tid)) {
                old_to_new_type.insert(old_tseq, new_tseq);
            }
        }
    }

    // Mapeia old_field_seq -> new_field_seq para esta aba
    let mut old_to_new_field: HashMap<i64, i64> = HashMap::new();
    {
        let mut st = tx.prepare(
            "SELECT f.seq, f.uuid
             FROM old_db.fields f
             JOIN old_db.record_types rt ON rt.seq = f.type_seq
             WHERE rt.sheet_seq = ?1",
        )?;
        let mut rows = st.query(params![old_sseq])?;
        while let Some(r) = rows.next()? {
            let old_fseq: i64 = r.get(0)?;
            let fid = FieldId::from_uuid(parse_uuid_blob(r, 1, "old_db.fields.uuid")?);
            if let Some(&new_fseq) = field_seqs.get(&fid) {
                old_to_new_field.insert(old_fseq, new_fseq);
            }
        }
    }

    // Carrega e remapeia registros em ordem topológica (pais antes dos filhos para FK válida)
    struct RawAttachedRec {
        old_seq: i64,
        uuid: Vec<u8>,
        new_tseq: i64,
        old_parent_seq: Option<i64>,
        new_parent_fseq: Option<i64>,
        position: i64,
    }
    let mut raw_recs: Vec<RawAttachedRec> = Vec::new();
    let mut by_old_parent: HashMap<Option<i64>, Vec<usize>> = HashMap::new();
    {
        let mut st = tx.prepare(
            "SELECT seq, uuid, type_seq, parent_seq, parent_field_seq, position
             FROM old_db.records WHERE sheet_seq = ?1 ORDER BY position ASC, seq ASC",
        )?;
        let mut rows = st.query(params![old_sseq])?;
        while let Some(r) = rows.next()? {
            let old_seq: i64 = r.get(0)?;
            let uuid: Vec<u8> = r.get(1)?;
            let old_tseq: i64 = r.get(2)?;
            let old_parent_seq: Option<i64> = r.get(3)?;
            let old_pfseq: Option<i64> = r.get(4)?;
            let position: i64 = r.get(5)?;
            let new_tseq = *old_to_new_type.get(&old_tseq).ok_or_else(|| {
                StoreError::CorruptedDocument("old_db.records.type_seq sem correspondência".into())
            })?;
            let new_parent_fseq = match old_pfseq {
                Some(opf) => Some(*old_to_new_field.get(&opf).ok_or_else(|| {
                    StoreError::CorruptedDocument(
                        "old_db.records.parent_field_seq sem correspondência".into(),
                    )
                })?),
                None => None,
            };
            let idx = raw_recs.len();
            raw_recs.push(RawAttachedRec {
                old_seq,
                uuid,
                new_tseq,
                old_parent_seq,
                new_parent_fseq,
                position,
            });
            by_old_parent.entry(old_parent_seq).or_default().push(idx);
        }
    }

    let mut old_to_new_rec: HashMap<i64, i64> = HashMap::with_capacity(raw_recs.len());
    let mut queue: VecDeque<usize> = VecDeque::new();
    if let Some(roots) = by_old_parent.get(&None) {
        for &idx in roots {
            queue.push_back(idx);
        }
    }
    while let Some(idx) = queue.pop_front() {
        let rr = &raw_recs[idx];
        let new_rseq = *next_rec_seq;
        *next_rec_seq += 1;
        let new_pseq = match rr.old_parent_seq {
            Some(op) => Some(*old_to_new_rec.get(&op).ok_or_else(|| {
                StoreError::CorruptedDocument("pai ausente ao copiar aba não carregada".into())
            })?),
            None => None,
        };
        stmt_rec.execute(params![
            new_rseq,
            new_sseq,
            rr.uuid.as_slice(),
            rr.new_tseq,
            new_pseq,
            rr.new_parent_fseq,
            rr.position,
        ])?;
        old_to_new_rec.insert(rr.old_seq, new_rseq);
        if let Some(children) = by_old_parent.get(&Some(rr.old_seq)) {
            for &cidx in children {
                queue.push_back(cidx);
            }
        }
    }
    if old_to_new_rec.len() != raw_recs.len() {
        return Err(StoreError::CorruptedDocument(
            "registros órfãos ou ciclo detectado ao copiar aba não carregada".into(),
        ));
    }

    // Copia scalar_values diretamente sem instanciar Value
    {
        let mut st = tx.prepare(
            "SELECT rec_seq, field_seq, value_kind, int_val, blob_val, text_val, invalid_target
             FROM old_db.scalar_values WHERE sheet_seq = ?1",
        )?;
        let mut rows = st.query(params![old_sseq])?;
        while let Some(r) = rows.next()? {
            let old_rseq: i64 = r.get(0)?;
            let old_fseq: i64 = r.get(1)?;
            let (Some(&new_rseq), Some(&new_fseq)) = (
                old_to_new_rec.get(&old_rseq),
                old_to_new_field.get(&old_fseq),
            ) else {
                continue;
            };
            let vk: i64 = r.get(2)?;
            let iv: Option<i64> = r.get(3)?;
            let bv: Option<Vec<u8>> = r.get(4)?;
            let tv: Option<String> = r.get(5)?;
            let it: Option<i64> = r.get(6)?;
            stmt_val.execute(params![
                new_sseq,
                new_rseq,
                new_fseq,
                vk,
                iv,
                bv.as_deref(),
                tv.as_deref(),
                it,
            ])?;
        }
    }

    // Copia cell_formats remapeando format_pool sob demanda
    {
        let mut old_fmt_map: HashMap<i64, Option<i64>> = HashMap::new();
        let mut st = tx.prepare(
            "SELECT cf.rec_seq, cf.field_seq, cf.format_id, fp.format_json
             FROM old_db.cell_formats cf
             JOIN old_db.format_pool fp ON fp.id = cf.format_id
             WHERE cf.sheet_seq = ?1",
        )?;
        let mut rows = st.query(params![old_sseq])?;
        while let Some(r) = rows.next()? {
            let old_rseq: i64 = r.get(0)?;
            let old_fseq: i64 = r.get(1)?;
            let old_fid: i64 = r.get(2)?;
            let (Some(&new_rseq), Some(&new_fseq)) = (
                old_to_new_rec.get(&old_rseq),
                old_to_new_field.get(&old_fseq),
            ) else {
                continue;
            };
            let new_fmt_opt = if let Some(&cached) = old_fmt_map.get(&old_fid) {
                cached
            } else {
                let fmt: Format = serde_json::from_str(row_str(r, 3)?)?;
                let interned = fmt_pool.intern(&fmt)?;
                old_fmt_map.insert(old_fid, interned);
                interned
            };
            if let Some(new_fmt_id) = new_fmt_opt {
                stmt_cf.execute(params![new_sseq, new_rseq, new_fseq, new_fmt_id])?;
            }
        }
    }

    // Copia cell_overrides diretamente
    {
        let mut st = tx.prepare(
            "SELECT rec_seq, field_seq, override_kind, value_kind, int_val, blob_val, text_val, invalid_target
             FROM old_db.cell_overrides WHERE sheet_seq = ?1",
        )?;
        let mut rows = st.query(params![old_sseq])?;
        while let Some(r) = rows.next()? {
            let old_rseq: i64 = r.get(0)?;
            let old_fseq: i64 = r.get(1)?;
            let (Some(&new_rseq), Some(&new_fseq)) = (
                old_to_new_rec.get(&old_rseq),
                old_to_new_field.get(&old_fseq),
            ) else {
                continue;
            };
            let ok: i64 = r.get(2)?;
            let vk: Option<i64> = r.get(3)?;
            let iv: Option<i64> = r.get(4)?;
            let bv: Option<Vec<u8>> = r.get(5)?;
            let tv: Option<String> = r.get(6)?;
            let it: Option<i64> = r.get(7)?;
            stmt_ovr.execute(params![
                new_sseq,
                new_rseq,
                new_fseq,
                ok,
                vk,
                iv,
                bv.as_deref(),
                tv.as_deref(),
                it,
            ])?;
        }
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn write_subtree_v7(
    sheet_seq: i64,
    sheet_id: SheetId,
    doc: &Document,
    type_seqs: &HashMap<(SheetId, TypeId), i64>,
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
        .get(&(sheet_id, rec.type_id))
        .ok_or_else(|| StoreError::CorruptedDocument("type_id do registro ausente".into()))?;
    let (pseq, pfseq) = match parent {
        Some((p, f)) => (Some(p), Some(f)),
        None => (None, None),
    };
    stmt_rec.execute(params![
        rseq,
        sheet_seq,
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
        let enc = encode_value_v7(val);
        stmt_val.execute(params![
            sheet_seq,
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
            write_subtree_v7(
                sheet_seq,
                sheet_id,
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

pub(crate) fn read_v7(
    conn: &Connection,
    format_version: i64,
) -> Result<(Workbook, HashMap<SheetId, ViewState>), StoreError> {
    let (min_reader_version, title, active_sheet_seq): (i64, String, i64) = conn
        .query_row(
            "SELECT min_reader_version, title, active_sheet_seq FROM document_meta WHERE id = 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .map_err(|_| StoreError::InvalidFileFormat)?;

    if min_reader_version > FORMAT_VERSION {
        return Err(StoreError::UnsupportedFutureVersion(format_version));
    }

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

    // 1. Pool de formatos compartilhado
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

    // 2. Formatos personalizados no nível do arquivo
    let mut custom_formats = Vec::new();
    if table_exists(conn, "custom_formats")? {
        let mut stmt =
            conn.prepare("SELECT uuid, name, canonical FROM custom_formats ORDER BY seq ASC")?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let cid = CustomFormatId::from_uuid(parse_uuid_blob(r, 0, "custom_formats.uuid")?);
            let name = r.get::<_, String>(1)?;
            let canonical = r.get::<_, String>(2)?;
            custom_formats.push(CustomFormatDef {
                id: cid,
                name,
                canonical,
            });
        }
    }

    // 3. Abas (`sheets`) em ordem visual (`position ASC`)
    struct RawSheet {
        seq: i64,
        meta: SheetMeta,
        root_type_seq: Option<i64>,
        types: HashMap<TypeId, TypeDef>,
        column_groups: Vec<ColumnGroup>,
        conditional_formats: Vec<ConditionalFormatRule>,
        charts: Vec<BlockChartDef>,
        dashboard: Option<DashboardDef>,
    }

    let has_kind_cols = sheets_has_kind_columns(conn)?;
    let mut raw_sheets: Vec<RawSheet> = Vec::new();
    let mut sheet_seq_to_idx: Vec<Option<usize>> = Vec::new();
    let mut sheet_seq_to_id: Vec<Option<SheetId>> = Vec::new();
    {
        let sql = if has_kind_cols {
            "SELECT seq, uuid, name, color_rgba, icon_key, root_type_seq, data_revision, sheet_kind, kind_config_json
             FROM sheets ORDER BY position ASC, seq ASC"
        } else {
            "SELECT seq, uuid, name, color_rgba, icon_key, root_type_seq, data_revision, 'data', NULL
             FROM sheets ORDER BY position ASC, seq ASC"
        };
        let mut stmt = conn.prepare(sql)?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let seq = r.get::<_, i64>(0)?;
            let id = SheetId::from_uuid(parse_uuid_blob(r, 1, "sheets.uuid")?);
            let name = r.get::<_, String>(2)?;
            let color_opt: Option<i64> = r.get(3)?;
            let color =
                color_opt.and_then(|v| u32::try_from(v).ok().map(|u| ColorRgba(u.to_be_bytes())));
            let icon: Option<String> = r.get(4)?;
            let root_type_seq: Option<i64> = r.get(5)?;
            let data_revision = r.get::<_, i64>(6)?.max(1) as u64;
            let kind_str: String = r.get::<_, Option<String>>(7)?.unwrap_or_default();
            let kind = SheetKind::from_storage_str(&kind_str);
            let kind_config_json: Option<String> = r.get(8)?;
            let idx = raw_sheets.len();
            set_seq_slot(&mut sheet_seq_to_idx, seq, idx, "sheets.seq")?;
            set_seq_slot(&mut sheet_seq_to_id, seq, id, "sheets.seq")?;
            raw_sheets.push(RawSheet {
                seq,
                meta: SheetMeta {
                    id,
                    name,
                    kind,
                    kind_config_json,
                    color,
                    icon,
                    data_revision,
                },
                root_type_seq,
                types: HashMap::new(),
                column_groups: Vec::new(),
                conditional_formats: Vec::new(),
                charts: Vec::new(),
                dashboard: None,
            });
        }
    }

    if raw_sheets.is_empty() {
        return Err(StoreError::CorruptedDocument(
            "arquivo .eda v7 sem nenhuma aba em sheets".into(),
        ));
    }

    let active_sheet_id =
        get_seq_slot(&sheet_seq_to_id, active_sheet_seq).unwrap_or_else(|| raw_sheets[0].meta.id);

    // 4. Tipos (`record_types`) atribuídos a cada aba
    let mut seq_to_tid: Vec<Option<(usize, TypeId)>> = Vec::new();
    {
        let mut stmt = conn.prepare("SELECT seq, sheet_seq, uuid, name FROM record_types")?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let seq = r.get::<_, i64>(0)?;
            let sseq = r.get::<_, i64>(1)?;
            let sheet_idx = get_seq_slot(&sheet_seq_to_idx, sseq).ok_or_else(|| {
                StoreError::CorruptedDocument("record_types.sheet_seq inválido".into())
            })?;
            let tid = TypeId::from_uuid(parse_uuid_blob(r, 2, "record_types.uuid")?);
            let name = r.get::<_, String>(3)?;
            set_seq_slot(&mut seq_to_tid, seq, (sheet_idx, tid), "record_types.seq")?;
            raw_sheets[sheet_idx].types.insert(
                tid,
                TypeDef {
                    id: tid,
                    name,
                    fields: Vec::new(),
                },
            );
        }
    }

    // 5. Campos (`fields`)
    let mut seq_to_fid: Vec<Option<(usize, FieldId)>> = Vec::new();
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
            let (sheet_idx, tid) = get_seq_slot(&seq_to_tid, tseq)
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
                    let (item_sheet_idx, item_type) =
                        get_seq_slot(&seq_to_tid, itseq).ok_or_else(|| {
                            StoreError::CorruptedDocument("fields.item_type_seq inválido".into())
                        })?;
                    if item_sheet_idx != sheet_idx {
                        return Err(StoreError::CorruptedDocument(
                            "campo lista referencia record_type de outra aba".into(),
                        ));
                    }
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

            set_seq_slot(&mut seq_to_fid, seq, (sheet_idx, fid), "fields.seq")?;
            if let Some(td) = raw_sheets[sheet_idx].types.get_mut(&tid) {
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

    // 6. Grupos de colunas, regras condicionais e gráficos por aba
    if table_exists(conn, "column_groups")? {
        let mut stmt = conn.prepare(
            "SELECT uuid, type_seq, fields_seq_json, summary_on_left FROM column_groups ORDER BY seq ASC",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let gid = ColumnGroupId::from_uuid(parse_uuid_blob(r, 0, "column_groups.uuid")?);
            let tseq = r.get::<_, i64>(1)?;
            let (sheet_idx, tid) = get_seq_slot(&seq_to_tid, tseq).ok_or_else(|| {
                StoreError::CorruptedDocument("column_groups.type_seq inválido".into())
            })?;
            let fseqs: Vec<i64> = serde_json::from_str(row_str(r, 2)?)?;
            let fields: Vec<FieldId> = fseqs
                .into_iter()
                .filter_map(|s| get_seq_slot(&seq_to_fid, s))
                .filter(|(sidx, _)| *sidx == sheet_idx)
                .map(|(_, fid)| fid)
                .collect();
            let sol = r.get::<_, i64>(3)? != 0;
            raw_sheets[sheet_idx].column_groups.push(ColumnGroup {
                id: gid,
                type_id: tid,
                fields,
                summary_on_left: sol,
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
            let Some((sheet_idx, field_id)) = get_seq_slot(&seq_to_fid, fseq) else {
                continue;
            };
            let enabled = r.get::<_, i64>(2)? != 0;
            let stop_if_true = r.get::<_, i64>(3)? != 0;
            let scope = str_to_unique_scope(r.get::<_, Option<String>>(4)?.as_deref());
            let respect_filter = r.get::<_, i64>(5)? != 0;
            let kind: ConditionalRuleKind = serde_json::from_str(row_str(r, 6)?)?;
            raw_sheets[sheet_idx]
                .conditional_formats
                .push(ConditionalFormatRule {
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
            let Some((sheet_idx, type_id)) = get_seq_slot(&seq_to_tid, tseq) else {
                continue;
            };
            let title_c = r.get::<_, String>(2)?;
            let enabled = r.get::<_, i64>(3)? != 0;
            let raw_w = r.get::<_, i64>(4)?;
            let width_px = (raw_w.clamp(
                i64::from(BlockChartDef::MIN_WIDTH_PX),
                i64::from(BlockChartDef::MAX_WIDTH_PX),
            )) as u16;
            let kind: ChartKind = serde_json::from_str(row_str(r, 5)?)?;
            raw_sheets[sheet_idx].charts.push(BlockChartDef {
                id,
                type_id,
                title: title_c,
                enabled,
                width_px,
                kind,
            });
        }
    }

    if table_exists(conn, "sheet_dashboards")? {
        let mut stmt =
            conn.prepare("SELECT sheet_seq, schema_version, dashboard_json FROM sheet_dashboards")?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let sseq = r.get::<_, i64>(0)?;
            let Some(sheet_idx) = get_seq_slot(&sheet_seq_to_idx, sseq) else {
                continue;
            };
            let schema_ver = r.get::<_, i64>(1)?;
            let raw_json = row_str(r, 2)?;
            match parse_v2_dashboard_row(schema_ver, raw_json) {
                Some(dash) => {
                    raw_sheets[sheet_idx].dashboard = Some(dash);
                }
                None => {
                    tracing::warn!(
                        sheet = %raw_sheets[sheet_idx].meta.name,
                        found_version = schema_ver,
                        expected_version = DASHBOARD_SCHEMA_VERSION,
                        "discarded legacy/incompatible dashboard on load without modifying file"
                    );
                }
            }
        }
    }

    // Constrói e valida o schema estrito de cada aba independentemente
    let mut sheet_entries: Vec<SheetEntry> = Vec::with_capacity(raw_sheets.len());
    let mut sheet_seqs_ordered: Vec<i64> = Vec::with_capacity(raw_sheets.len());
    for raw in raw_sheets {
        if !raw.meta.kind.is_data() {
            let dash = if matches!(raw.meta.kind, SheetKind::Dashboard) {
                raw.dashboard
            } else {
                None
            };
            sheet_seqs_ordered.push(raw.seq);
            sheet_entries.push(SheetEntry {
                meta: raw.meta,
                doc: Document::new_empty(title.clone()),
                dashboard: dash,
            });
            continue;
        }
        let rts = raw.root_type_seq.ok_or_else(|| {
            StoreError::CorruptedDocument("sheets.root_type_seq ausente em aba de dados".into())
        })?;
        let (root_sidx, root_type) = get_seq_slot(&seq_to_tid, rts)
            .ok_or_else(|| StoreError::CorruptedDocument("sheets.root_type_seq inválido".into()))?;
        let expected_sidx = sheet_entries.len();
        if root_sidx != expected_sidx {
            return Err(StoreError::CorruptedDocument(
                "sheets.root_type_seq pertence a outra aba".into(),
            ));
        }
        let mut schema = Schema::from_types(root_type, raw.types);
        schema.column_groups = raw.column_groups;
        schema.conditional_formats = raw.conditional_formats;
        schema.charts = raw.charts;
        schema
            .validate_strict_tree()
            .map_err(|e| StoreError::CorruptedDocument(e.to_string()))?;
        sheet_seqs_ordered.push(raw.seq);
        sheet_entries.push(SheetEntry {
            meta: raw.meta,
            doc: Document::from_parts(title.clone(), schema),
            dashboard: raw.dashboard,
        });
    }

    // 7. Dependências entre abas (`cross_sheet_deps`)
    let mut cross_sheet_deps = Vec::new();
    if table_exists(conn, "cross_sheet_deps")? {
        let mut stmt = conn.prepare(
            "SELECT target_sheet_seq, target_field_seq, source_sheet_seq, source_type_seq, source_field_seq
             FROM cross_sheet_deps",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let ts = r.get::<_, i64>(0)?;
            let tf = r.get::<_, i64>(1)?;
            let ss = r.get::<_, i64>(2)?;
            let st = r.get::<_, i64>(3)?;
            let sf = r.get::<_, i64>(4)?;
            if let (
                Some(target_sheet_id),
                Some((_, target_field_id)),
                Some(source_sheet_id),
                Some((_, source_type_id)),
                Some((_, source_field_id)),
            ) = (
                get_seq_slot(&sheet_seq_to_id, ts),
                get_seq_slot(&seq_to_fid, tf),
                get_seq_slot(&sheet_seq_to_id, ss),
                get_seq_slot(&seq_to_tid, st),
                get_seq_slot(&seq_to_fid, sf),
            ) {
                cross_sheet_deps.push(CrossSheetDep {
                    target_sheet_id,
                    target_field_id,
                    source_sheet_id,
                    source_type_id,
                    source_field_id,
                });
            }
        }
    }

    // 8. Registros por aba
    struct RawRecV7 {
        seq: i64,
        id: RecordId,
        type_id: TypeId,
    }
    let sheet_count = sheet_entries.len();
    let mut seq_to_rid: Vec<Option<(usize, RecordId)>> = Vec::new();
    let mut roots_per_sheet: Vec<Vec<RawRecV7>> = (0..sheet_count).map(|_| Vec::new()).collect();
    let mut children_per_sheet: Vec<HashMap<(i64, FieldId), Vec<RawRecV7>>> =
        (0..sheet_count).map(|_| HashMap::new()).collect();
    let mut rec_count_per_sheet: Vec<usize> = vec![0; sheet_count];

    {
        let mut stmt = conn.prepare(
            "SELECT seq, sheet_seq, uuid, type_seq, parent_seq, parent_field_seq
             FROM records ORDER BY sheet_seq ASC, position ASC",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let seq = r.get::<_, i64>(0)?;
            let sseq = r.get::<_, i64>(1)?;
            let sheet_idx = get_seq_slot(&sheet_seq_to_idx, sseq).ok_or_else(|| {
                StoreError::CorruptedDocument("records.sheet_seq inválido".into())
            })?;
            let id = RecordId::from_uuid(parse_uuid_blob(r, 2, "records.uuid")?);
            let tseq = r.get::<_, i64>(3)?;
            let (type_sidx, type_id) = get_seq_slot(&seq_to_tid, tseq)
                .ok_or_else(|| StoreError::CorruptedDocument("records.type_seq inválido".into()))?;
            if type_sidx != sheet_idx {
                return Err(StoreError::CorruptedDocument(
                    "registro referencia record_type de outra aba".into(),
                ));
            }
            let pseq: Option<i64> = r.get(4)?;
            let pfseq: Option<i64> = r.get(5)?;
            set_seq_slot(&mut seq_to_rid, seq, (sheet_idx, id), "records.seq")?;
            rec_count_per_sheet[sheet_idx] += 1;

            let raw = RawRecV7 { seq, id, type_id };
            match (pseq, pfseq) {
                (Some(ps), Some(pfs)) => {
                    let (f_sidx, pfid) = get_seq_slot(&seq_to_fid, pfs).ok_or_else(|| {
                        StoreError::CorruptedDocument("records.parent_field_seq inválido".into())
                    })?;
                    if f_sidx != sheet_idx {
                        return Err(StoreError::CorruptedDocument(
                            "registro referencia parent_field_seq de outra aba".into(),
                        ));
                    }
                    children_per_sheet[sheet_idx]
                        .entry((ps, pfid))
                        .or_default()
                        .push(raw);
                }
                (None, None) => roots_per_sheet[sheet_idx].push(raw),
                _ => {
                    return Err(StoreError::CorruptedDocument(
                        "parent parcial inválido em records".into(),
                    ))
                }
            }
        }
    }

    fn insert_subtree_v7(
        doc: &mut Document,
        list_fields_by_type: &HashMap<TypeId, Vec<FieldId>>,
        scalar_count_by_type: &HashMap<TypeId, usize>,
        raw: RawRecV7,
        parent: Option<(RecordId, FieldId)>,
        sibling_index: usize,
        children_map: &mut HashMap<(i64, FieldId), Vec<RawRecV7>>,
    ) -> Result<(), StoreError> {
        let mut rec = Record::new(raw.id, raw.type_id, parent);
        if let Some(&cap) = scalar_count_by_type.get(&raw.type_id) {
            rec.scalar_values = FieldMap::with_capacity(cap);
        }
        let mut pending_children: Vec<(FieldId, Vec<RawRecV7>)> = Vec::new();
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
                insert_subtree_v7(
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

    for sheet_idx in 0..sheet_count {
        let doc = &mut sheet_entries[sheet_idx].doc;
        let list_fields_by_type: HashMap<TypeId, Vec<FieldId>> = doc
            .schema
            .types
            .iter()
            .map(|(&tid, td)| (tid, td.list_fields().map(|f| f.id).collect()))
            .collect();
        let scalar_count_by_type: HashMap<TypeId, usize> = doc
            .schema
            .types
            .iter()
            .map(|(&tid, td)| {
                let cnt = td.scalar_fields().filter(|f| f.formula.is_none()).count();
                (tid, cnt.min(4))
            })
            .collect();

        doc.reserve_records(rec_count_per_sheet[sheet_idx]);
        let roots = std::mem::take(&mut roots_per_sheet[sheet_idx]);
        let children_map = &mut children_per_sheet[sheet_idx];
        doc.root_records.reserve(roots.len());
        for (idx, r) in roots.into_iter().enumerate() {
            let rid = r.id;
            insert_subtree_v7(
                doc,
                &list_fields_by_type,
                &scalar_count_by_type,
                r,
                None,
                idx,
                children_map,
            )?;
            doc.root_records.push(rid);
        }
        if !children_map.is_empty() {
            return Err(StoreError::CorruptedDocument(format!(
                "registros filhos órfãos ou ciclo detectado na aba '{}' ({} grupo(s) sem raiz)",
                sheet_entries[sheet_idx].meta.name,
                children_map.len()
            )));
        }
    }
    drop(children_per_sheet);

    // 9. Streaming de valores escalares
    {
        let mut stmt = conn.prepare(
            "SELECT sheet_seq, rec_seq, field_seq, value_kind, int_val, blob_val, text_val, invalid_target
             FROM scalar_values",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let sseq = r.get::<_, i64>(0)?;
            let rseq = r.get::<_, i64>(1)?;
            let fseq = r.get::<_, i64>(2)?;
            let sheet_idx = get_seq_slot(&sheet_seq_to_idx, sseq).ok_or_else(|| {
                StoreError::CorruptedDocument("scalar_values.sheet_seq inválido".into())
            })?;
            let (rec_sidx, rid) = get_seq_slot(&seq_to_rid, rseq).ok_or_else(|| {
                StoreError::CorruptedDocument(
                    "valores escalares órfãos detectados (rec_seq inexistente)".into(),
                )
            })?;
            let (fld_sidx, fid) = get_seq_slot(&seq_to_fid, fseq).ok_or_else(|| {
                StoreError::CorruptedDocument("scalar_values.field_seq inválido".into())
            })?;
            if rec_sidx != sheet_idx || fld_sidx != sheet_idx {
                return Err(StoreError::CorruptedDocument(
                    "scalar_values referencia registro ou campo de outra aba".into(),
                ));
            }
            let val = decode_value_v7_row(r, 3)?;
            let Some(rec) = sheet_entries[sheet_idx].doc.record_mut(rid) else {
                return Err(StoreError::CorruptedDocument(
                    "valores escalares órfãos detectados (registro inexistente)".into(),
                ));
            };
            rec.set_scalar(fid, val);
        }
    }

    // 10. Formatos de célula
    {
        let mut stmt =
            conn.prepare("SELECT sheet_seq, rec_seq, field_seq, format_id FROM cell_formats")?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let sseq = r.get::<_, i64>(0)?;
            let rseq = r.get::<_, i64>(1)?;
            let fseq = r.get::<_, i64>(2)?;
            let fmt_id = r.get::<_, i64>(3)?;
            let sheet_idx = get_seq_slot(&sheet_seq_to_idx, sseq).ok_or_else(|| {
                StoreError::CorruptedDocument("cell_formats.sheet_seq inválido".into())
            })?;
            let (rec_sidx, rid) = get_seq_slot(&seq_to_rid, rseq).ok_or_else(|| {
                StoreError::CorruptedDocument("cell_formats.rec_seq inválido".into())
            })?;
            let (fld_sidx, fid) = get_seq_slot(&seq_to_fid, fseq).ok_or_else(|| {
                StoreError::CorruptedDocument("cell_formats.field_seq inválido".into())
            })?;
            if rec_sidx != sheet_idx || fld_sidx != sheet_idx {
                return Err(StoreError::CorruptedDocument(
                    "cell_formats referencia registro ou campo de outra aba".into(),
                ));
            }
            let fmt = get_seq_slot(&format_pool, fmt_id)
                .ok_or_else(|| {
                    StoreError::CorruptedDocument("cell_formats.format_id inválido".into())
                })?
                .clone();
            sheet_entries[sheet_idx]
                .doc
                .cell_formats
                .insert(CellAddress::new(rid, fid), fmt);
        }
    }

    // 11. Exceções de célula
    if table_exists(conn, "cell_overrides")? {
        let mut stmt = conn.prepare(
            "SELECT sheet_seq, rec_seq, field_seq, override_kind, value_kind, int_val, blob_val, text_val, invalid_target
             FROM cell_overrides",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let sseq = r.get::<_, i64>(0)?;
            let rseq = r.get::<_, i64>(1)?;
            let fseq = r.get::<_, i64>(2)?;
            let sheet_idx = get_seq_slot(&sheet_seq_to_idx, sseq).ok_or_else(|| {
                StoreError::CorruptedDocument("cell_overrides.sheet_seq inválido".into())
            })?;
            let (rec_sidx, rid) = get_seq_slot(&seq_to_rid, rseq).ok_or_else(|| {
                StoreError::CorruptedDocument("cell_overrides.rec_seq inválido".into())
            })?;
            let (fld_sidx, fid) = get_seq_slot(&seq_to_fid, fseq).ok_or_else(|| {
                StoreError::CorruptedDocument("cell_overrides.field_seq inválido".into())
            })?;
            if rec_sidx != sheet_idx || fld_sidx != sheet_idx {
                return Err(StoreError::CorruptedDocument(
                    "cell_overrides referencia registro ou campo de outra aba".into(),
                ));
            }
            let okind = r.get::<_, i64>(3)?;
            let ovr = match okind {
                OVR_LITERAL => CellOverride::Literal(decode_value_v7_row(r, 4)?),
                OVR_FORMULA => {
                    let canon = r.get::<_, Option<String>>(7)?.unwrap_or_default();
                    CellOverride::Formula(canon)
                }
                _ => {
                    return Err(StoreError::CorruptedDocument(
                        "cell_overrides.override_kind inválido".into(),
                    ))
                }
            };
            sheet_entries[sheet_idx]
                .doc
                .cell_overrides
                .insert(CellAddress::new(rid, fid), ovr);
        }
    }

    // 12. Perfis e histórico de importação (nível do arquivo)
    let mut import_profiles = Vec::new();
    if table_exists(conn, "perfis_importacao")? {
        let mut stmt = conn.prepare(
            "SELECT id, nome, tipo, sheet_uuid, bloco_destino, criado_em, atualizado_em, versao_formato, config
             FROM perfis_importacao ORDER BY nome ASC",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let sheet_id =
                parse_opt_uuid_blob(r, 3, "perfis_importacao.sheet_uuid")?.map(SheetId::from_uuid);
            import_profiles.push(ImportProfileRecord {
                id: r.get(0)?,
                name: r.get(1)?,
                kind: r.get(2)?,
                sheet_id,
                target_block: r.get(4)?,
                created_at: r.get(5)?,
                updated_at: r.get(6)?,
                format_version: r.get::<_, i64>(7)?.max(1) as u32,
                config_json: r.get(8)?,
            });
        }
    }

    let mut import_history = Vec::new();
    if table_exists(conn, "historico_importacoes")? {
        let mut stmt = conn.prepare(
            "SELECT id, ocorrido_em, arquivo_origem, modo, sheet_uuid, sheet_name, blocos_destino, novos, atualizados, excluidos, ignorados, erros, perfil_usado, backup_arquivo
             FROM historico_importacoes ORDER BY ocorrido_em DESC",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let sheet_id = parse_opt_uuid_blob(r, 4, "historico_importacoes.sheet_uuid")?
                .map(SheetId::from_uuid);
            let blocks_raw: String = r.get(6)?;
            let target_blocks: Vec<String> = serde_json::from_str(&blocks_raw).unwrap_or_default();
            import_history.push(ImportHistoryEntry {
                id: r.get(0)?,
                occurred_at: r.get(1)?,
                source_file: r.get(2)?,
                mode: r.get(3)?,
                sheet_id,
                sheet_name: r.get(5)?,
                target_blocks,
                inserted: r.get::<_, i64>(7)?.max(0) as usize,
                updated: r.get::<_, i64>(8)?.max(0) as usize,
                deleted: r.get::<_, i64>(9)?.max(0) as usize,
                ignored: r.get::<_, i64>(10)?.max(0) as usize,
                errors: r.get::<_, i64>(11)?.max(0) as usize,
                profile_used: r.get(12)?,
                backup_file: r.get(13)?,
            });
        }
    }

    // 13. Visões por aba (`sheet_views`) + projeção de `fields.width` em `view.column_widths`
    let mut views: HashMap<SheetId, ViewState> = HashMap::with_capacity(sheet_entries.len());
    let mut view_json_by_sheet_seq: HashMap<i64, String> = HashMap::new();
    if table_exists(conn, "sheet_views")? {
        let mut stmt = conn.prepare(
            "SELECT sheet_seq, view_json FROM sheet_views
             WHERE is_default = 1 OR name = 'default'
             ORDER BY is_default DESC, position ASC",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let sseq = r.get::<_, i64>(0)?;
            let json = r.get::<_, String>(1)?;
            view_json_by_sheet_seq.entry(sseq).or_insert(json);
        }
    }

    for (idx, sheet) in sheet_entries.iter_mut().enumerate() {
        let sseq = sheet_seqs_ordered[idx];
        let mut view = match view_json_by_sheet_seq.get(&sseq) {
            Some(j) => serde_json::from_str(j)?,
            None => ViewState::new(),
        };
        for td in sheet.doc.schema.types.values() {
            for f in &td.fields {
                if let Some(w) = f.width {
                    view.column_widths.insert(f.id, w as f32);
                }
            }
        }
        views.insert(sheet.meta.id, view);
    }

    let workbook = Workbook {
        title,
        active_sheet_id,
        sheets: sheet_entries,
        custom_formats,
        import_profiles,
        import_history,
        cross_sheet_deps,
    };

    Ok((workbook, views))
}

/// Carrega um `.eda` v7 de forma preguiçosa (`T35`): metadados, schemas e `sheet_views` de
/// todas as abas entram em memória, mas `records`/`scalar_values`/`cell_formats`/`cell_overrides`
/// são lidos **exclusivamente** para a aba ativa (`WHERE sheet_seq = ?`).
pub(crate) fn read_v7_lazy(
    conn: &Connection,
    format_version: i64,
) -> Result<crate::LazyLoadedWorkbook, StoreError> {
    let (min_reader_version, title, active_sheet_seq): (i64, String, i64) = conn
        .query_row(
            "SELECT min_reader_version, title, active_sheet_seq FROM document_meta WHERE id = 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .map_err(|_| StoreError::InvalidFileFormat)?;

    if min_reader_version > FORMAT_VERSION {
        return Err(StoreError::UnsupportedFutureVersion(format_version));
    }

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

    // 1. Pool de formatos compartilhado
    let format_pool = load_format_pool_v7(conn)?;

    // 2. Formatos personalizados no nível do arquivo
    let mut custom_formats = Vec::new();
    if table_exists(conn, "custom_formats")? {
        let mut stmt =
            conn.prepare("SELECT uuid, name, canonical FROM custom_formats ORDER BY seq ASC")?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let cid = CustomFormatId::from_uuid(parse_uuid_blob(r, 0, "custom_formats.uuid")?);
            let name = r.get::<_, String>(1)?;
            let canonical = r.get::<_, String>(2)?;
            custom_formats.push(CustomFormatDef {
                id: cid,
                name,
                canonical,
            });
        }
    }

    // 3. Abas (`sheets`) em ordem visual (`position ASC`)
    struct RawLazySheet {
        seq: i64,
        meta: SheetMeta,
        root_type_seq: Option<i64>,
        record_count: usize,
        types: HashMap<TypeId, TypeDef>,
        column_groups: Vec<ColumnGroup>,
        conditional_formats: Vec<ConditionalFormatRule>,
        charts: Vec<BlockChartDef>,
        dashboard: Option<DashboardDef>,
    }

    let has_kind_cols = sheets_has_kind_columns(conn)?;
    let mut raw_sheets: Vec<RawLazySheet> = Vec::new();
    let mut sheet_seq_to_idx: Vec<Option<usize>> = Vec::new();
    let mut sheet_seq_to_id: Vec<Option<SheetId>> = Vec::new();
    {
        let sql = if has_kind_cols {
            "SELECT seq, uuid, name, color_rgba, icon_key, root_type_seq, record_count, data_revision, sheet_kind, kind_config_json
             FROM sheets ORDER BY position ASC, seq ASC"
        } else {
            "SELECT seq, uuid, name, color_rgba, icon_key, root_type_seq, record_count, data_revision, 'data', NULL
             FROM sheets ORDER BY position ASC, seq ASC"
        };
        let mut stmt = conn.prepare(sql)?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let seq = r.get::<_, i64>(0)?;
            let id = SheetId::from_uuid(parse_uuid_blob(r, 1, "sheets.uuid")?);
            let name = r.get::<_, String>(2)?;
            let color_opt: Option<i64> = r.get(3)?;
            let color =
                color_opt.and_then(|v| u32::try_from(v).ok().map(|u| ColorRgba(u.to_be_bytes())));
            let icon: Option<String> = r.get(4)?;
            let root_type_seq: Option<i64> = r.get(5)?;
            let record_count = r.get::<_, i64>(6)?.max(0) as usize;
            let data_revision = r.get::<_, i64>(7)?.max(1) as u64;
            let kind_str: String = r.get::<_, Option<String>>(8)?.unwrap_or_default();
            let kind = SheetKind::from_storage_str(&kind_str);
            let kind_config_json: Option<String> = r.get(9)?;
            let idx = raw_sheets.len();
            set_seq_slot(&mut sheet_seq_to_idx, seq, idx, "sheets.seq")?;
            set_seq_slot(&mut sheet_seq_to_id, seq, id, "sheets.seq")?;
            raw_sheets.push(RawLazySheet {
                seq,
                meta: SheetMeta {
                    id,
                    name,
                    kind,
                    kind_config_json,
                    color,
                    icon,
                    data_revision,
                },
                root_type_seq,
                record_count,
                types: HashMap::new(),
                column_groups: Vec::new(),
                conditional_formats: Vec::new(),
                charts: Vec::new(),
                dashboard: None,
            });
        }
    }

    if raw_sheets.is_empty() {
        return Err(StoreError::CorruptedDocument(
            "arquivo .eda v7 sem nenhuma aba em sheets".into(),
        ));
    }

    let active_sheet_id =
        get_seq_slot(&sheet_seq_to_id, active_sheet_seq).unwrap_or_else(|| raw_sheets[0].meta.id);

    // 4. Tipos (`record_types`) e campos (`fields`)
    let mut seq_to_tid: Vec<Option<(usize, TypeId)>> = Vec::new();
    {
        let mut stmt = conn.prepare("SELECT seq, sheet_seq, uuid, name FROM record_types")?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let seq = r.get::<_, i64>(0)?;
            let sseq = r.get::<_, i64>(1)?;
            let sheet_idx = get_seq_slot(&sheet_seq_to_idx, sseq).ok_or_else(|| {
                StoreError::CorruptedDocument("record_types.sheet_seq inválido".into())
            })?;
            let tid = TypeId::from_uuid(parse_uuid_blob(r, 2, "record_types.uuid")?);
            let name = r.get::<_, String>(3)?;
            set_seq_slot(&mut seq_to_tid, seq, (sheet_idx, tid), "record_types.seq")?;
            raw_sheets[sheet_idx].types.insert(
                tid,
                TypeDef {
                    id: tid,
                    name,
                    fields: Vec::new(),
                },
            );
        }
    }

    let mut seq_to_fid: Vec<Option<(usize, FieldId)>> = Vec::new();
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
            let (sheet_idx, tid) = get_seq_slot(&seq_to_tid, tseq)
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
                    let (item_sheet_idx, item_type) =
                        get_seq_slot(&seq_to_tid, itseq).ok_or_else(|| {
                            StoreError::CorruptedDocument("fields.item_type_seq inválido".into())
                        })?;
                    if item_sheet_idx != sheet_idx {
                        return Err(StoreError::CorruptedDocument(
                            "campo lista referencia record_type de outra aba".into(),
                        ));
                    }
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

            set_seq_slot(&mut seq_to_fid, seq, (sheet_idx, fid), "fields.seq")?;
            if let Some(td) = raw_sheets[sheet_idx].types.get_mut(&tid) {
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

    // 5. Grupos, condicionais e gráficos por aba
    if table_exists(conn, "column_groups")? {
        let mut stmt = conn.prepare(
            "SELECT uuid, type_seq, fields_seq_json, summary_on_left FROM column_groups ORDER BY seq ASC",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let gid = ColumnGroupId::from_uuid(parse_uuid_blob(r, 0, "column_groups.uuid")?);
            let tseq = r.get::<_, i64>(1)?;
            let (sheet_idx, tid) = get_seq_slot(&seq_to_tid, tseq).ok_or_else(|| {
                StoreError::CorruptedDocument("column_groups.type_seq inválido".into())
            })?;
            let fseqs: Vec<i64> = serde_json::from_str(row_str(r, 2)?)?;
            let fields: Vec<FieldId> = fseqs
                .into_iter()
                .filter_map(|s| get_seq_slot(&seq_to_fid, s))
                .filter(|(sidx, _)| *sidx == sheet_idx)
                .map(|(_, fid)| fid)
                .collect();
            let sol = r.get::<_, i64>(3)? != 0;
            raw_sheets[sheet_idx].column_groups.push(ColumnGroup {
                id: gid,
                type_id: tid,
                fields,
                summary_on_left: sol,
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
            let Some((sheet_idx, field_id)) = get_seq_slot(&seq_to_fid, fseq) else {
                continue;
            };
            let enabled = r.get::<_, i64>(2)? != 0;
            let stop_if_true = r.get::<_, i64>(3)? != 0;
            let scope = str_to_unique_scope(r.get::<_, Option<String>>(4)?.as_deref());
            let respect_filter = r.get::<_, i64>(5)? != 0;
            let kind: ConditionalRuleKind = serde_json::from_str(row_str(r, 6)?)?;
            raw_sheets[sheet_idx]
                .conditional_formats
                .push(ConditionalFormatRule {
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
            let Some((sheet_idx, type_id)) = get_seq_slot(&seq_to_tid, tseq) else {
                continue;
            };
            let title_c = r.get::<_, String>(2)?;
            let enabled = r.get::<_, i64>(3)? != 0;
            let raw_w = r.get::<_, i64>(4)?;
            let width_px = (raw_w.clamp(
                i64::from(BlockChartDef::MIN_WIDTH_PX),
                i64::from(BlockChartDef::MAX_WIDTH_PX),
            )) as u16;
            let kind: ChartKind = serde_json::from_str(row_str(r, 5)?)?;
            raw_sheets[sheet_idx].charts.push(BlockChartDef {
                id,
                type_id,
                title: title_c,
                enabled,
                width_px,
                kind,
            });
        }
    }

    let mut discarded_dashboards: Vec<String> = Vec::new();
    if table_exists(conn, "sheet_dashboards")? {
        let mut stmt =
            conn.prepare("SELECT sheet_seq, schema_version, dashboard_json FROM sheet_dashboards")?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let sseq = r.get::<_, i64>(0)?;
            let Some(sheet_idx) = get_seq_slot(&sheet_seq_to_idx, sseq) else {
                continue;
            };
            let schema_ver = r.get::<_, i64>(1)?;
            let raw_json = row_str(r, 2)?;
            match parse_v2_dashboard_row(schema_ver, raw_json) {
                Some(dash) => {
                    raw_sheets[sheet_idx].dashboard = Some(dash);
                }
                None => {
                    tracing::warn!(
                        sheet = %raw_sheets[sheet_idx].meta.name,
                        found_version = schema_ver,
                        expected_version = DASHBOARD_SCHEMA_VERSION,
                        "discarded legacy/incompatible dashboard on lazy load without modifying file"
                    );
                    discarded_dashboards.push(raw_sheets[sheet_idx].meta.name.clone());
                }
            }
        }
    }

    // 6. Valida schemas e constrói LazySheetEntry (somente a aba ativa recebe `doc = Some(...)`)
    let mut lazy_sheets: Vec<LazySheetEntry> = Vec::with_capacity(raw_sheets.len());
    let mut sheet_seqs_ordered: Vec<i64> = Vec::with_capacity(raw_sheets.len());
    for raw in raw_sheets {
        if !raw.meta.kind.is_data() {
            let placeholder = Document::new_empty(title.clone());
            let schema = placeholder.schema.clone();
            let dash = if matches!(raw.meta.kind, SheetKind::Dashboard) {
                raw.dashboard
            } else {
                None
            };
            sheet_seqs_ordered.push(raw.seq);
            lazy_sheets.push(LazySheetEntry {
                meta: raw.meta,
                schema,
                doc: Some(placeholder),
                record_count: 0,
                dashboard: dash,
            });
            continue;
        }
        let rts = raw.root_type_seq.ok_or_else(|| {
            StoreError::CorruptedDocument("sheets.root_type_seq ausente em aba de dados".into())
        })?;
        let (root_sidx, root_type) = get_seq_slot(&seq_to_tid, rts)
            .ok_or_else(|| StoreError::CorruptedDocument("sheets.root_type_seq inválido".into()))?;
        let expected_sidx = lazy_sheets.len();
        if root_sidx != expected_sidx {
            return Err(StoreError::CorruptedDocument(
                "sheets.root_type_seq pertence a outra aba".into(),
            ));
        }
        let mut schema = Schema::from_types(root_type, raw.types);
        schema.column_groups = raw.column_groups;
        schema.conditional_formats = raw.conditional_formats;
        schema.charts = raw.charts;
        schema
            .validate_strict_tree()
            .map_err(|e| StoreError::CorruptedDocument(e.to_string()))?;

        let doc_opt = if raw.meta.id == active_sheet_id {
            let loaded_doc =
                read_sheet_records_by_seq_v7(conn, raw.seq, &title, schema.clone(), &format_pool)?;
            Some(loaded_doc)
        } else {
            None
        };
        let rec_cnt = doc_opt
            .as_ref()
            .map(Document::total_records)
            .unwrap_or(raw.record_count);
        sheet_seqs_ordered.push(raw.seq);
        lazy_sheets.push(LazySheetEntry {
            meta: raw.meta,
            schema,
            doc: doc_opt,
            record_count: rec_cnt,
            dashboard: raw.dashboard,
        });
    }

    // 7. Dependências entre abas (`cross_sheet_deps`)
    let mut cross_sheet_deps = Vec::new();
    if table_exists(conn, "cross_sheet_deps")? {
        let mut stmt = conn.prepare(
            "SELECT target_sheet_seq, target_field_seq, source_sheet_seq, source_type_seq, source_field_seq
             FROM cross_sheet_deps",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let ts = r.get::<_, i64>(0)?;
            let tf = r.get::<_, i64>(1)?;
            let ss = r.get::<_, i64>(2)?;
            let st = r.get::<_, i64>(3)?;
            let sf = r.get::<_, i64>(4)?;
            if let (
                Some(target_sheet_id),
                Some((_, target_field_id)),
                Some(source_sheet_id),
                Some((_, source_type_id)),
                Some((_, source_field_id)),
            ) = (
                get_seq_slot(&sheet_seq_to_id, ts),
                get_seq_slot(&seq_to_fid, tf),
                get_seq_slot(&sheet_seq_to_id, ss),
                get_seq_slot(&seq_to_tid, st),
                get_seq_slot(&seq_to_fid, sf),
            ) {
                cross_sheet_deps.push(CrossSheetDep {
                    target_sheet_id,
                    target_field_id,
                    source_sheet_id,
                    source_type_id,
                    source_field_id,
                });
            }
        }
    }

    // 8. Perfis e histórico de importação
    let mut import_profiles = Vec::new();
    if table_exists(conn, "perfis_importacao")? {
        let mut stmt = conn.prepare(
            "SELECT id, nome, tipo, sheet_uuid, bloco_destino, criado_em, atualizado_em, versao_formato, config
             FROM perfis_importacao ORDER BY nome ASC",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let sheet_id =
                parse_opt_uuid_blob(r, 3, "perfis_importacao.sheet_uuid")?.map(SheetId::from_uuid);
            import_profiles.push(ImportProfileRecord {
                id: r.get(0)?,
                name: r.get(1)?,
                kind: r.get(2)?,
                sheet_id,
                target_block: r.get(4)?,
                created_at: r.get(5)?,
                updated_at: r.get(6)?,
                format_version: r.get::<_, i64>(7)?.max(1) as u32,
                config_json: r.get(8)?,
            });
        }
    }

    let mut import_history = Vec::new();
    if table_exists(conn, "historico_importacoes")? {
        let mut stmt = conn.prepare(
            "SELECT id, ocorrido_em, arquivo_origem, modo, sheet_uuid, sheet_name, blocos_destino, novos, atualizados, excluidos, ignorados, erros, perfil_usado, backup_arquivo
             FROM historico_importacoes ORDER BY ocorrido_em DESC",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let sheet_id = parse_opt_uuid_blob(r, 4, "historico_importacoes.sheet_uuid")?
                .map(SheetId::from_uuid);
            let blocks_raw: String = r.get(6)?;
            let target_blocks: Vec<String> = serde_json::from_str(&blocks_raw).unwrap_or_default();
            import_history.push(ImportHistoryEntry {
                id: r.get(0)?,
                occurred_at: r.get(1)?,
                source_file: r.get(2)?,
                mode: r.get(3)?,
                sheet_id,
                sheet_name: r.get(5)?,
                target_blocks,
                inserted: r.get::<_, i64>(7)?.max(0) as usize,
                updated: r.get::<_, i64>(8)?.max(0) as usize,
                deleted: r.get::<_, i64>(9)?.max(0) as usize,
                ignored: r.get::<_, i64>(10)?.max(0) as usize,
                errors: r.get::<_, i64>(11)?.max(0) as usize,
                profile_used: r.get(12)?,
                backup_file: r.get(13)?,
            });
        }
    }

    // 9. Visões por aba (`sheet_views`) + projeção de `fields.width`
    let mut views: HashMap<SheetId, ViewState> = HashMap::with_capacity(lazy_sheets.len());
    let mut view_json_by_sheet_seq: HashMap<i64, String> = HashMap::new();
    if table_exists(conn, "sheet_views")? {
        let mut stmt = conn.prepare(
            "SELECT sheet_seq, view_json FROM sheet_views
             WHERE is_default = 1 OR name = 'default'
             ORDER BY is_default DESC, position ASC",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let sseq = r.get::<_, i64>(0)?;
            let json = r.get::<_, String>(1)?;
            view_json_by_sheet_seq.entry(sseq).or_insert(json);
        }
    }

    for (idx, sheet) in lazy_sheets.iter().enumerate() {
        let sseq = sheet_seqs_ordered[idx];
        let mut view = match view_json_by_sheet_seq.get(&sseq) {
            Some(j) => serde_json::from_str(j)?,
            None => ViewState::new(),
        };
        for td in sheet.schema.types.values() {
            for f in &td.fields {
                if let Some(w) = f.width {
                    view.column_widths.insert(f.id, w as f32);
                }
            }
        }
        views.insert(sheet.meta.id, view);
    }

    let wb = LazyWorkbook {
        title,
        active_sheet_id,
        sheets: lazy_sheets,
        custom_formats,
        import_profiles,
        import_history,
        cross_sheet_deps,
        discarded_dashboards,
    };
    Ok((wb, views))
}

/// Carrega sob demanda apenas os registros/valores/formatos/exceções de uma única aba (`T35`),
/// filtrando por `WHERE sheet_seq = ?` para aproveitar a PK `(sheet_seq, rec_seq, field_seq)`.
pub(crate) fn read_v7_single_sheet(
    conn: &Connection,
    sheet_id: SheetId,
    title: &str,
    schema: Schema,
) -> Result<Document, StoreError> {
    let Some(sheet_seq): Option<i64> = conn
        .query_row(
            "SELECT seq FROM sheets WHERE uuid = ?1",
            params![sheet_id.0.as_bytes().as_slice()],
            |r| r.get(0),
        )
        .optional()?
    else {
        return Err(StoreError::CorruptedDocument(format!(
            "aba '{sheet_id}' não encontrada em sheets"
        )));
    };
    let format_pool = load_format_pool_v7(conn)?;
    read_sheet_records_by_seq_v7(conn, sheet_seq, title, schema, &format_pool)
}

fn load_format_pool_v7(conn: &Connection) -> Result<Vec<Option<Format>>, StoreError> {
    let mut format_pool: Vec<Option<Format>> = Vec::new();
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
    Ok(format_pool)
}

fn read_sheet_records_by_seq_v7(
    conn: &Connection,
    sheet_seq: i64,
    title: &str,
    schema: Schema,
    format_pool: &[Option<Format>],
) -> Result<Document, StoreError> {
    let mut seq_to_tid: HashMap<i64, TypeId> = HashMap::new();
    {
        let mut st = conn.prepare("SELECT seq, uuid FROM record_types WHERE sheet_seq = ?1")?;
        let mut rows = st.query(params![sheet_seq])?;
        while let Some(r) = rows.next()? {
            let seq = r.get::<_, i64>(0)?;
            let tid = TypeId::from_uuid(parse_uuid_blob(r, 1, "record_types.uuid")?);
            seq_to_tid.insert(seq, tid);
        }
    }
    let mut seq_to_fid: HashMap<i64, FieldId> = HashMap::new();
    {
        let mut st = conn.prepare(
            "SELECT f.seq, f.uuid
             FROM fields f
             JOIN record_types rt ON rt.seq = f.type_seq
             WHERE rt.sheet_seq = ?1",
        )?;
        let mut rows = st.query(params![sheet_seq])?;
        while let Some(r) = rows.next()? {
            let seq = r.get::<_, i64>(0)?;
            let fid = FieldId::from_uuid(parse_uuid_blob(r, 1, "fields.uuid")?);
            seq_to_fid.insert(seq, fid);
        }
    }

    struct RawRecOne {
        seq: i64,
        id: RecordId,
        type_id: TypeId,
    }
    let mut seq_to_rid: HashMap<i64, RecordId> = HashMap::new();
    let mut roots: Vec<RawRecOne> = Vec::new();
    let mut children_map: HashMap<(i64, FieldId), Vec<RawRecOne>> = HashMap::new();
    let mut rec_count = 0usize;
    {
        let mut st = conn.prepare(
            "SELECT seq, uuid, type_seq, parent_seq, parent_field_seq
             FROM records WHERE sheet_seq = ?1 ORDER BY position ASC",
        )?;
        let mut rows = st.query(params![sheet_seq])?;
        while let Some(r) = rows.next()? {
            let seq = r.get::<_, i64>(0)?;
            let id = RecordId::from_uuid(parse_uuid_blob(r, 1, "records.uuid")?);
            let tseq = r.get::<_, i64>(2)?;
            let type_id = *seq_to_tid
                .get(&tseq)
                .ok_or_else(|| StoreError::CorruptedDocument("records.type_seq inválido".into()))?;
            let pseq: Option<i64> = r.get(3)?;
            let pfseq: Option<i64> = r.get(4)?;
            seq_to_rid.insert(seq, id);
            rec_count += 1;
            let raw = RawRecOne { seq, id, type_id };
            match (pseq, pfseq) {
                (Some(ps), Some(pfs)) => {
                    let pfid = *seq_to_fid.get(&pfs).ok_or_else(|| {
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

    fn insert_one(
        doc: &mut Document,
        list_fields_by_type: &HashMap<TypeId, Vec<FieldId>>,
        scalar_count_by_type: &HashMap<TypeId, usize>,
        raw: RawRecOne,
        parent: Option<(RecordId, FieldId)>,
        sibling_index: usize,
        children_map: &mut HashMap<(i64, FieldId), Vec<RawRecOne>>,
    ) -> Result<(), StoreError> {
        let mut rec = Record::new(raw.id, raw.type_id, parent);
        if let Some(&cap) = scalar_count_by_type.get(&raw.type_id) {
            rec.scalar_values = FieldMap::with_capacity(cap);
        }
        let mut pending = Vec::new();
        if let Some(lfids) = list_fields_by_type.get(&raw.type_id) {
            for &fid in lfids {
                if let Some(child_raws) = children_map.remove(&(raw.seq, fid)) {
                    let ids: Vec<RecordId> = child_raws.iter().map(|c| c.id).collect();
                    rec.child_lists.insert(fid, ids);
                    pending.push((fid, child_raws));
                }
            }
        }
        if !doc.insert_loaded_record(rec, sibling_index) {
            return Err(StoreError::CorruptedDocument(format!(
                "ciclo ou RecordId duplicado em records: {}",
                raw.id
            )));
        }
        for (fid, child_raws) in pending {
            for (c_idx, ch) in child_raws.into_iter().enumerate() {
                insert_one(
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

    let mut doc = Document::from_parts(title.to_string(), schema);
    let list_fields_by_type: HashMap<TypeId, Vec<FieldId>> = doc
        .schema
        .types
        .iter()
        .map(|(&tid, td)| (tid, td.list_fields().map(|f| f.id).collect()))
        .collect();
    let scalar_count_by_type: HashMap<TypeId, usize> = doc
        .schema
        .types
        .iter()
        .map(|(&tid, td)| {
            let cnt = td.scalar_fields().filter(|f| f.formula.is_none()).count();
            (tid, cnt.min(4))
        })
        .collect();
    doc.reserve_records(rec_count);
    doc.root_records.reserve(roots.len());
    for (idx, r) in roots.into_iter().enumerate() {
        let rid = r.id;
        insert_one(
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
        return Err(StoreError::CorruptedDocument(
            "registros filhos órfãos ou ciclo detectado ao carregar aba sob demanda".into(),
        ));
    }

    // Valores escalares filtrados estritamente pela PK (sheet_seq, rec_seq, field_seq)
    {
        let mut st = conn.prepare(
            "SELECT rec_seq, field_seq, value_kind, int_val, blob_val, text_val, invalid_target
             FROM scalar_values WHERE sheet_seq = ?1",
        )?;
        let mut rows = st.query(params![sheet_seq])?;
        while let Some(r) = rows.next()? {
            let rseq = r.get::<_, i64>(0)?;
            let fseq = r.get::<_, i64>(1)?;
            let rid = *seq_to_rid.get(&rseq).ok_or_else(|| {
                StoreError::CorruptedDocument("scalar_values.rec_seq inexistente".into())
            })?;
            let fid = *seq_to_fid.get(&fseq).ok_or_else(|| {
                StoreError::CorruptedDocument("scalar_values.field_seq inexistente".into())
            })?;
            let val = decode_value_v7_row(r, 2)?;
            if let Some(rec) = doc.record_mut(rid) {
                rec.set_scalar(fid, val);
            }
        }
    }

    // Formatos de célula da aba
    {
        let mut st = conn.prepare(
            "SELECT rec_seq, field_seq, format_id FROM cell_formats WHERE sheet_seq = ?1",
        )?;
        let mut rows = st.query(params![sheet_seq])?;
        while let Some(r) = rows.next()? {
            let rseq = r.get::<_, i64>(0)?;
            let fseq = r.get::<_, i64>(1)?;
            let fmt_id = r.get::<_, i64>(2)?;
            let rid = *seq_to_rid.get(&rseq).ok_or_else(|| {
                StoreError::CorruptedDocument("cell_formats.rec_seq inexistente".into())
            })?;
            let fid = *seq_to_fid.get(&fseq).ok_or_else(|| {
                StoreError::CorruptedDocument("cell_formats.field_seq inexistente".into())
            })?;
            let fmt = get_seq_slot(format_pool, fmt_id)
                .ok_or_else(|| {
                    StoreError::CorruptedDocument("cell_formats.format_id inválido".into())
                })?
                .clone();
            doc.cell_formats.insert(CellAddress::new(rid, fid), fmt);
        }
    }

    // Exceções de célula da aba
    if table_exists(conn, "cell_overrides")? {
        let mut st = conn.prepare(
            "SELECT rec_seq, field_seq, override_kind, value_kind, int_val, blob_val, text_val, invalid_target
             FROM cell_overrides WHERE sheet_seq = ?1",
        )?;
        let mut rows = st.query(params![sheet_seq])?;
        while let Some(r) = rows.next()? {
            let rseq = r.get::<_, i64>(0)?;
            let fseq = r.get::<_, i64>(1)?;
            let rid = *seq_to_rid.get(&rseq).ok_or_else(|| {
                StoreError::CorruptedDocument("cell_overrides.rec_seq inexistente".into())
            })?;
            let fid = *seq_to_fid.get(&fseq).ok_or_else(|| {
                StoreError::CorruptedDocument("cell_overrides.field_seq inexistente".into())
            })?;
            let okind = r.get::<_, i64>(2)?;
            let ovr = match okind {
                OVR_LITERAL => CellOverride::Literal(decode_value_v7_row(r, 3)?),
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

    Ok(doc)
}

struct EncodedValueV7<'a> {
    kind: i64,
    int_val: Option<i64>,
    blob_val: Option<Vec<u8>>,
    text_val: Option<&'a str>,
    invalid_target: Option<i64>,
}

fn encode_value_v7(val: &Value) -> EncodedValueV7<'_> {
    match val {
        Value::Null => EncodedValueV7 {
            kind: 0,
            int_val: None,
            blob_val: None,
            text_val: None,
            invalid_target: None,
        },
        Value::Text(s) => EncodedValueV7 {
            kind: VK_TEXT,
            int_val: None,
            blob_val: None,
            text_val: Some(s.as_str()),
            invalid_target: None,
        },
        Value::Number(d) => {
            if d.scale() == 0 {
                if let Ok(iv) = i64::try_from(d.mantissa()) {
                    return EncodedValueV7 {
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
            EncodedValueV7 {
                kind: VK_NUMBER,
                int_val: None,
                blob_val: Some(buf),
                text_val: None,
                invalid_target: None,
            }
        }
        Value::Date(d) => EncodedValueV7 {
            kind: VK_DATE,
            int_val: Some(d.to_epoch_days()),
            blob_val: None,
            text_val: None,
            invalid_target: None,
        },
        Value::Time(secs) => EncodedValueV7 {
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
            EncodedValueV7 {
                kind: VK_DATETIME,
                int_val: None,
                blob_val: Some(buf),
                text_val: None,
                invalid_target: None,
            }
        }
        Value::Duration(secs) => EncodedValueV7 {
            kind: VK_DURATION,
            int_val: Some(*secs),
            blob_val: None,
            text_val: None,
            invalid_target: None,
        },
        Value::Boolean(b) => EncodedValueV7 {
            kind: VK_BOOLEAN,
            int_val: Some(i64::from(*b)),
            blob_val: None,
            text_val: None,
            invalid_target: None,
        },
        Value::Invalid { raw, target } => EncodedValueV7 {
            kind: VK_INVALID,
            int_val: None,
            blob_val: None,
            text_val: Some(raw.as_str()),
            invalid_target: Some(scalar_to_int(*target)),
        },
    }
}

fn decode_value_v7_row(r: &Row<'_>, kind_col: usize) -> Result<Value, StoreError> {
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
                    StoreError::CorruptedDocument("number v7 sem int nem blob".into())
                })?;
            if blob.len() != 17 {
                return Err(StoreError::CorruptedDocument(
                    "blob decimal v7 com tamanho inválido".into(),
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
                    "time v7 fora da faixa".into(),
                ));
            }
            Ok(Value::Time(secs as u32))
        }
        VK_DATETIME => {
            let blob = r
                .get_ref(kind_col + 2)?
                .as_blob_or_null()
                .map_err(|e| StoreError::CorruptedDocument(e.to_string()))?
                .ok_or_else(|| StoreError::CorruptedDocument("datetime v7 sem blob".into()))?;
            if blob.len() != 12 {
                return Err(StoreError::CorruptedDocument(
                    "datetime v7 com tamanho inválido".into(),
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
            "value_kind v7 desconhecido: {other}"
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

fn parse_opt_uuid_blob(r: &Row<'_>, idx: usize, label: &str) -> Result<Option<Uuid>, StoreError> {
    let opt = r
        .get_ref(idx)?
        .as_blob_or_null()
        .map_err(|_| StoreError::CorruptedDocument(format!("{label} não é BLOB/NULL")))?;
    match opt {
        Some(bytes) => Uuid::from_slice(bytes)
            .map(Some)
            .map_err(|_| StoreError::CorruptedDocument(format!("{label} com tamanho inválido"))),
        None => Ok(None),
    }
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

fn sheets_has_kind_columns(conn: &Connection) -> Result<bool, StoreError> {
    let mut stmt = conn.prepare("PRAGMA table_info(sheets)")?;
    let mut rows = stmt.query([])?;
    while let Some(r) = rows.next()? {
        let name: String = r.get(1)?;
        if name == "sheet_kind" {
            return Ok(true);
        }
    }
    Ok(false)
}

fn now_epoch_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}
