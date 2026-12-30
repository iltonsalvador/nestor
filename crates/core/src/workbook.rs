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

//! Modelo multi-abas (`Workbook`), metadados de aba (`SheetMeta`), validação de nomes,
//! histórico global (`WorkbookHistory`) e efeitos de recuperação (`WorkbookReplayEffect`)
//! para o formato `.eda` v7 (`proposta-abas.md`, Onda 1).

use crate::charts::{BlockChartDef, ChartKind, GanttChartConfig};
use crate::conditional::{ConditionalFormatRule, ConditionalRuleKind, HighlightCondition};
use crate::dashboard::DashboardDef;
use crate::document::{Document, ImportHistoryEntry, ImportProfileRecord};
use crate::format_model::{ColorRgba, Format};
use crate::history::{apply_forward, apply_inverse, InverseAction, OperationError};
use crate::ids::{
    CellAddress, ChartId, ColumnGroupId, ConditionalFormatId, CustomFormatId, FieldId, RecordId,
    SheetId, TypeId,
};
use crate::operation::{ChangeInvalidation, Operation};
use crate::record::{FieldMap, Record, RecordSubtree};
use crate::schema::{ColumnGroup, CustomFormatDef, FieldDef, FieldKind, Schema, TypeDef};
use crate::value::CellOverride;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use thiserror::Error;
use uuid::Uuid;

/// Tipo de conteúdo de uma aba no `Workbook`.
///
/// Abas de dados (`Data`) possuem uma árvore estrita de `record_types` e mantêm o rótulo da aba
/// sincronizado bidirecionalmente com o nome do bloco raiz. Abas não tabulares (`Dashboard` ou
/// extensões futuras `Custom(...)`) são persistidas sem exigir uma tabela `record_types` falsa e
/// têm nome independente.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SheetKind {
    #[default]
    Data,
    Dashboard,
    Custom(String),
}

impl SheetKind {
    #[must_use]
    pub fn as_storage_str(&self) -> &str {
        match self {
            Self::Data => "data",
            Self::Dashboard => "dashboard",
            Self::Custom(s) => s.as_str(),
        }
    }

    #[must_use]
    pub fn from_storage_str(raw: &str) -> Self {
        match raw.trim() {
            "" | "data" => Self::Data,
            "dashboard" => Self::Dashboard,
            other => Self::Custom(other.to_string()),
        }
    }

    #[must_use]
    pub const fn is_data(&self) -> bool {
        matches!(self, Self::Data)
    }

    /// Indica se o nome desta aba é o mesmo do bloco raiz (e renomear um renomeia o outro).
    #[must_use]
    pub const fn syncs_name_with_root_block(&self) -> bool {
        matches!(self, Self::Data)
    }
}

/// Sanitiza um nome arbitrário (ex.: nome do bloco raiz) para uso como nome válido de aba.
#[must_use]
pub fn sanitize_sheet_name(raw: &str, fallback: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|ch| {
            if matches!(ch, '\n' | '\r' | '\t') {
                ' '
            } else {
                ch
            }
        })
        .filter(|ch| !ch.is_control() && !matches!(ch, '!' | '\''))
        .collect::<String>()
        .trim()
        .chars()
        .take(MAX_SHEET_NAME_CHARS)
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        fallback.trim().to_string()
    } else {
        trimmed.to_string()
    }
}

/// Limite máximo de caracteres no rótulo de uma aba (`T10`).
pub const MAX_SHEET_NAME_CHARS: usize = 64;

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum SheetNameError {
    #[error("o nome da aba não pode ficar vazio")]
    Empty,
    #[error("o nome da aba excede o limite de {MAX_SHEET_NAME_CHARS} caracteres")]
    TooLong,
    #[error("o nome da aba contém caractere inválido '{0}'")]
    InvalidChar(char),
    #[error("já existe uma aba chamada '{0}' neste arquivo")]
    Duplicate(String),
}

/// Valida e normaliza (remove espaços nas pontas) o nome de uma aba (`T10`).
pub fn validate_sheet_name<'a>(
    raw: &str,
    existing_names: impl IntoIterator<Item = &'a str>,
) -> Result<String, SheetNameError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(SheetNameError::Empty);
    }
    if trimmed.chars().count() > MAX_SHEET_NAME_CHARS {
        return Err(SheetNameError::TooLong);
    }
    for ch in trimmed.chars() {
        if matches!(ch, '!' | '\'' | '\n' | '\r' | '\t') {
            return Err(SheetNameError::InvalidChar(ch));
        }
    }
    let norm = trimmed.to_lowercase();
    for existing in existing_names {
        if existing.trim().to_lowercase() == norm {
            return Err(SheetNameError::Duplicate(trimmed.to_string()));
        }
    }
    Ok(trimmed.to_string())
}

/// Gera nome único de cópia para duplicação de aba (`"<Nome> (2)"`, `"<Nome> (3)"`, ...),
/// respeitando [`MAX_SHEET_NAME_CHARS`] e unicidade case-insensitive (`T12`).
#[must_use]
pub fn next_duplicate_sheet_name<'a>(
    source_name: &str,
    existing_names: impl IntoIterator<Item = &'a str>,
) -> String {
    let existing: std::collections::HashSet<String> = existing_names
        .into_iter()
        .map(|s| s.trim().to_lowercase())
        .collect();
    let base = source_name.trim();
    let base = if base.is_empty() { "Planilha" } else { base };
    let mut n = 2usize;
    loop {
        let suffix = format!(" ({n})");
        let max_base_chars = MAX_SHEET_NAME_CHARS.saturating_sub(suffix.chars().count());
        let prefix: String = base.chars().take(max_base_chars).collect();
        let candidate = format!("{}{}", prefix.trim_end(), suffix);
        if !existing.contains(&candidate.to_lowercase()) {
            return candidate;
        }
        n += 1;
    }
}

/// SHA-256 puro em Rust (zero dependências externas) para derivação determinística de UUIDs
/// na duplicação de abas (`T12`, independente da ordem de iteração de `HashMap`).
fn sha256_bytes(input: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a_2f98,
        0x7137_4491,
        0xb5c0_fbcf,
        0xe9b5_dba5,
        0x3956_c25b,
        0x59f1_11f1,
        0x923f_82a4,
        0xab1c_5ed5,
        0xd807_aa98,
        0x1283_5b01,
        0x2431_85be,
        0x550c_7dc3,
        0x72be_5d74,
        0x80de_b1fe,
        0x9bdc_06a7,
        0xc19b_f174,
        0xe49b_69c1,
        0xefbe_4786,
        0x0fc1_9dc6,
        0x240c_a1cc,
        0x2de9_2c6f,
        0x4a74_84aa,
        0x5cb0_a9dc,
        0x76f9_88da,
        0x983e_5152,
        0xa831_c66d,
        0xb003_27c8,
        0xbf59_7fc7,
        0xc6e0_0bf3,
        0xd5a7_9147,
        0x06ca_6351,
        0x1429_2967,
        0x27b7_0a85,
        0x2e1b_2138,
        0x4d2c_6dfc,
        0x5338_0d13,
        0x650a_7354,
        0x766a_0abb,
        0x81c2_c92e,
        0x9272_2c85,
        0xa2bf_e8a1,
        0xa81a_664b,
        0xc24b_8b70,
        0xc76c_51a3,
        0xd192_e819,
        0xd699_0624,
        0xf40e_3585,
        0x106a_a070,
        0x19a4_c116,
        0x1e37_6c08,
        0x2748_774c,
        0x34b0_bcb5,
        0x391c_0cb3,
        0x4ed8_aa4a,
        0x5b9c_ca4f,
        0x682e_6ff3,
        0x748f_82ee,
        0x78a5_636f,
        0x84c8_7814,
        0x8cc7_0208,
        0x90be_fffa,
        0xa450_6ceb,
        0xbef9_a3f7,
        0xc671_78f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09_e667,
        0xbb67_ae85,
        0x3c6e_f372,
        0xa54f_f53a,
        0x510e_527f,
        0x9b05_688c,
        0x1f83_d9ab,
        0x5be0_cd19,
    ];
    let bit_len = (input.len() as u64) * 8;
    let mut msg = input.to_vec();
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in msg.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes(chunk[i * 4..i * 4 + 4].try_into().unwrap());
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }
    let mut out = [0u8; 32];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

/// Deriva um UUID determinístico (estilo RFC 4122 v5) a partir de `(id_seed, kind_tag, old_uuid)`.
/// Garante que a duplicação de aba e o replay do `.recovery.oplog` produzam exatamente os
/// mesmos identificadores bit a bit, mesmo em abas com centenas de milhares de registros (`T12`).
#[must_use]
pub fn derive_cloned_uuid(id_seed: [u8; 16], kind_tag: u8, old_uuid: Uuid) -> Uuid {
    let mut buf = [0u8; 33];
    buf[0..16].copy_from_slice(&id_seed);
    buf[16] = kind_tag;
    buf[17..33].copy_from_slice(old_uuid.as_bytes());
    let digest = sha256_bytes(&buf);
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&digest[0..16]);
    bytes[6] = (bytes[6] & 0x0F) | 0x50;
    bytes[8] = (bytes[8] & 0x3F) | 0x80;
    Uuid::from_bytes(bytes)
}

/// Mapa de remapeamento gerado durante [`clone_sheet_deterministic`] (usado para atualizar `ViewState`).
#[derive(Clone, Debug, Default)]
pub struct SheetCloneIdMap {
    pub types: HashMap<TypeId, TypeId>,
    pub fields: HashMap<FieldId, FieldId>,
    pub records: HashMap<RecordId, RecordId>,
    pub column_groups: HashMap<ColumnGroupId, ColumnGroupId>,
}

/// Remapeia tokens canônicos internos (`@F(uuid)`, `@C(uuid)`, `@B(type_uuid, field_uuid)`)
/// em uma fórmula canônica, preservando integralmente referências externas `@X(...)`.
#[must_use]
pub fn remap_canonical_formula_tokens(
    canonical: &str,
    type_map: &HashMap<TypeId, TypeId>,
    field_map: &HashMap<FieldId, FieldId>,
) -> String {
    let bytes = canonical.as_bytes();
    let mut out = String::with_capacity(canonical.len());
    let mut i = 0usize;
    let mut in_string = false;

    while i < bytes.len() {
        let b = bytes[i];
        if b == b'"' {
            in_string = !in_string;
            out.push('"');
            i += 1;
            continue;
        }
        if !in_string && b == b'@' && i + 2 < bytes.len() && bytes[i + 2] == b'(' {
            let tag = bytes[i + 1];
            if let Some(rel_close) = canonical[i + 3..].find(')') {
                let inner = &canonical[i + 3..i + 3 + rel_close];
                let end_idx = i + 3 + rel_close + 1;
                match tag {
                    b'F' | b'C' => {
                        if let Ok(old_fid) = FieldId::parse_str(inner.trim()) {
                            let new_fid = field_map.get(&old_fid).copied().unwrap_or(old_fid);
                            out.push('@');
                            out.push(tag as char);
                            out.push('(');
                            out.push_str(&new_fid.0.to_string());
                            out.push(')');
                            i = end_idx;
                            continue;
                        }
                    }
                    b'B' => {
                        if let Some((t_raw, f_raw)) = inner.split_once(',') {
                            if let (Ok(old_tid), Ok(old_fid)) = (
                                TypeId::parse_str(t_raw.trim()),
                                FieldId::parse_str(f_raw.trim()),
                            ) {
                                let new_tid = type_map.get(&old_tid).copied().unwrap_or(old_tid);
                                let new_fid = field_map.get(&old_fid).copied().unwrap_or(old_fid);
                                out.push_str("@B(");
                                out.push_str(&new_tid.0.to_string());
                                out.push_str(", ");
                                out.push_str(&new_fid.0.to_string());
                                out.push(')');
                                i = end_idx;
                                continue;
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        let ch = canonical[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Clona uma aba (`SheetEntry`) de forma 100% determinística a partir de `id_seed` (`T12`),
/// regenerando todos os UUIDs internos (tipos, campos, grupos, condicionais, gráficos e
/// registros quando `include_data == true`) e remapeando referências internas de fórmulas.
#[must_use]
pub fn clone_sheet_deterministic(
    source: &SheetEntry,
    new_sheet_id: SheetId,
    new_name: String,
    include_data: bool,
    id_seed: [u8; 16],
) -> (SheetEntry, SheetCloneIdMap) {
    if !source.meta.kind.is_data() {
        let mut meta = SheetMeta::with_id_and_kind(
            new_sheet_id,
            new_name,
            source.meta.kind.clone(),
            source.meta.kind_config_json.clone(),
        );
        meta.color = source.meta.color;
        meta.icon = source.meta.icon.clone();
        meta.data_revision = 1;
        return (
            SheetEntry {
                meta,
                doc: Document::new_empty(&source.doc.title),
                dashboard: None,
            },
            SheetCloneIdMap::default(),
        );
    }

    const TAG_TYPE: u8 = 1;
    const TAG_FIELD: u8 = 2;
    const TAG_RECORD: u8 = 3;
    const TAG_GROUP: u8 = 4;
    const TAG_CF: u8 = 5;
    const TAG_CHART: u8 = 6;

    let mut id_map = SheetCloneIdMap::default();
    for &old_tid in source.doc.schema.types.keys() {
        let new_tid = TypeId::from_uuid(derive_cloned_uuid(id_seed, TAG_TYPE, old_tid.0));
        id_map.types.insert(old_tid, new_tid);
    }
    for td in source.doc.schema.types.values() {
        for f in &td.fields {
            let new_fid = FieldId::from_uuid(derive_cloned_uuid(id_seed, TAG_FIELD, f.id.0));
            id_map.fields.insert(f.id, new_fid);
        }
    }

    let mut new_types = HashMap::with_capacity(source.doc.schema.types.len());
    for (&old_tid, td) in &source.doc.schema.types {
        let new_tid = id_map.types[&old_tid];
        let mut new_fields = Vec::with_capacity(td.fields.len());
        for f in &td.fields {
            let new_fid = id_map.fields[&f.id];
            let new_kind = match f.kind {
                FieldKind::Scalar(sk) => FieldKind::Scalar(sk),
                FieldKind::List { item_type } => FieldKind::List {
                    item_type: id_map.types.get(&item_type).copied().unwrap_or(item_type),
                },
            };
            let new_formula = f
                .formula
                .as_deref()
                .map(|c| remap_canonical_formula_tokens(c, &id_map.types, &id_map.fields));
            new_fields.push(FieldDef {
                id: new_fid,
                name: f.name.clone(),
                kind: new_kind,
                format: f.format.clone(),
                width: f.width,
                list_options: f.list_options.clone(),
                formula: new_formula,
                unique_policy: f.unique_policy,
                unique_scope: f.unique_scope,
            });
        }
        new_types.insert(
            new_tid,
            TypeDef {
                id: new_tid,
                name: td.name.clone(),
                fields: new_fields,
            },
        );
    }

    let new_root = id_map
        .types
        .get(&source.doc.schema.root_type)
        .copied()
        .unwrap_or(source.doc.schema.root_type);
    if source.meta.kind.syncs_name_with_root_block() {
        if let Some(root_td) = new_types.get_mut(&new_root) {
            root_td.name = new_name.clone();
        }
    }
    let mut new_schema = Schema::from_types(new_root, new_types);

    for g in &source.doc.schema.column_groups {
        let new_gid = ColumnGroupId::from_uuid(derive_cloned_uuid(id_seed, TAG_GROUP, g.id.0));
        id_map.column_groups.insert(g.id, new_gid);
        new_schema.column_groups.push(ColumnGroup {
            id: new_gid,
            type_id: id_map.types.get(&g.type_id).copied().unwrap_or(g.type_id),
            fields: g
                .fields
                .iter()
                .filter_map(|fid| id_map.fields.get(fid).copied())
                .collect(),
            summary_on_left: g.summary_on_left,
        });
    }

    for rule in &source.doc.schema.conditional_formats {
        let Some(&new_fid) = id_map.fields.get(&rule.field_id) else {
            continue;
        };
        let new_id = ConditionalFormatId::from_uuid(derive_cloned_uuid(id_seed, TAG_CF, rule.id.0));
        let new_kind = match &rule.kind {
            ConditionalRuleKind::Highlight { condition, style } => {
                let new_cond = match condition {
                    HighlightCondition::Formula(canon) => HighlightCondition::Formula(
                        remap_canonical_formula_tokens(canon, &id_map.types, &id_map.fields),
                    ),
                    other => other.clone(),
                };
                ConditionalRuleKind::Highlight {
                    condition: new_cond,
                    style: style.clone(),
                }
            }
            other => other.clone(),
        };
        new_schema.conditional_formats.push(ConditionalFormatRule {
            id: new_id,
            field_id: new_fid,
            enabled: rule.enabled,
            stop_if_true: rule.stop_if_true,
            scope: rule.scope,
            respect_filter: rule.respect_filter,
            kind: new_kind,
        });
    }

    for chart in &source.doc.schema.charts {
        let Some(&new_tid) = id_map.types.get(&chart.type_id) else {
            continue;
        };
        let new_cid = ChartId::from_uuid(derive_cloned_uuid(id_seed, TAG_CHART, chart.id.0));
        let new_kind = match &chart.kind {
            ChartKind::Gantt(g) => ChartKind::Gantt(GanttChartConfig {
                task_field: g.task_field.and_then(|f| id_map.fields.get(&f).copied()),
                start_field: id_map
                    .fields
                    .get(&g.start_field)
                    .copied()
                    .unwrap_or(g.start_field),
                end_field: id_map
                    .fields
                    .get(&g.end_field)
                    .copied()
                    .unwrap_or(g.end_field),
                progress_field: g
                    .progress_field
                    .and_then(|f| id_map.fields.get(&f).copied()),
                scale_scope: g.scale_scope,
                done_color: g.done_color,
                remaining_color: g.remaining_color,
                zero_color: g.zero_color,
            }),
        };
        new_schema.charts.push(BlockChartDef {
            id: new_cid,
            type_id: new_tid,
            title: chart.title.clone(),
            enabled: chart.enabled,
            width_px: chart.width_px,
            kind: new_kind,
        });
    }

    let mut new_doc = Document::from_parts(source.doc.title.clone(), new_schema);

    if include_data {
        new_doc.reserve_records(source.doc.total_records());
        new_doc.root_records.reserve(source.doc.root_records.len());

        fn clone_record_subtree(
            src_doc: &Document,
            dst_doc: &mut Document,
            id_seed: [u8; 16],
            id_map: &mut SheetCloneIdMap,
            old_rid: RecordId,
            new_parent: Option<(RecordId, FieldId)>,
            sibling_index: usize,
        ) -> Option<RecordId> {
            let old_rec = src_doc.record(old_rid)?;
            let new_rid = RecordId::from_uuid(derive_cloned_uuid(id_seed, TAG_RECORD, old_rid.0));
            id_map.records.insert(old_rid, new_rid);
            let new_tid = id_map
                .types
                .get(&old_rec.type_id)
                .copied()
                .unwrap_or(old_rec.type_id);
            let mut rec = Record::new(new_rid, new_tid, new_parent);
            if !old_rec.scalar_values.is_empty() {
                rec.scalar_values = FieldMap::with_capacity(old_rec.scalar_values.len());
                for (&old_fid, val) in &old_rec.scalar_values {
                    if let Some(&new_fid) = id_map.fields.get(&old_fid) {
                        rec.scalar_values.insert(new_fid, val.clone());
                    }
                }
            }
            let mut pending: Vec<(FieldId, Vec<RecordId>)> = Vec::new();
            for (&old_cfid, children) in &old_rec.child_lists {
                if let Some(&new_cfid) = id_map.fields.get(&old_cfid) {
                    let new_child_ids: Vec<RecordId> = children
                        .iter()
                        .map(|cid| {
                            RecordId::from_uuid(derive_cloned_uuid(id_seed, TAG_RECORD, cid.0))
                        })
                        .collect();
                    rec.child_lists.insert(new_cfid, new_child_ids);
                    pending.push((new_cfid, children.clone()));
                }
            }
            dst_doc.insert_loaded_record(rec, sibling_index);
            for (new_cfid, old_children) in pending {
                for (cidx, old_cid) in old_children.into_iter().enumerate() {
                    clone_record_subtree(
                        src_doc,
                        dst_doc,
                        id_seed,
                        id_map,
                        old_cid,
                        Some((new_rid, new_cfid)),
                        cidx,
                    );
                }
            }
            Some(new_rid)
        }

        for (ridx, &old_root) in source.doc.root_records.iter().enumerate() {
            if let Some(new_root_id) = clone_record_subtree(
                &source.doc,
                &mut new_doc,
                id_seed,
                &mut id_map,
                old_root,
                None,
                ridx,
            ) {
                new_doc.root_records.push(new_root_id);
            }
        }

        for (addr, fmt) in &source.doc.cell_formats {
            if let (Some(&new_rid), Some(&new_fid)) = (
                id_map.records.get(&addr.record_id),
                id_map.fields.get(&addr.field_id),
            ) {
                new_doc
                    .cell_formats
                    .insert(CellAddress::new(new_rid, new_fid), fmt.clone());
            }
        }

        for (addr, ovr) in &source.doc.cell_overrides {
            if let (Some(&new_rid), Some(&new_fid)) = (
                id_map.records.get(&addr.record_id),
                id_map.fields.get(&addr.field_id),
            ) {
                let new_ovr = match ovr {
                    CellOverride::Literal(v) => CellOverride::Literal(v.clone()),
                    CellOverride::Formula(canon) => CellOverride::Formula(
                        remap_canonical_formula_tokens(canon, &id_map.types, &id_map.fields),
                    ),
                };
                new_doc
                    .cell_overrides
                    .insert(CellAddress::new(new_rid, new_fid), new_ovr);
            }
        }
    }

    let mut meta = SheetMeta::with_id_and_kind(
        new_sheet_id,
        new_name,
        source.meta.kind.clone(),
        source.meta.kind_config_json.clone(),
    );
    meta.color = source.meta.color;
    meta.icon = source.meta.icon.clone();
    meta.data_revision = 1;
    let cloned_dashboard = source
        .dashboard
        .as_ref()
        .map(|d| d.remap_ids_deterministic(id_seed, &id_map.types, &id_map.fields));

    (
        SheetEntry {
            meta,
            doc: new_doc,
            dashboard: cloned_dashboard,
        },
        id_map,
    )
}

/// Metadados estáveis de uma aba dentro de um `Workbook` (`.eda` v7).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SheetMeta {
    pub id: SheetId,
    pub name: String,
    #[serde(default)]
    pub kind: SheetKind,
    #[serde(default)]
    pub kind_config_json: Option<String>,
    #[serde(default)]
    pub color: Option<ColorRgba>,
    #[serde(default)]
    pub icon: Option<String>,
    #[serde(default = "default_data_revision")]
    pub data_revision: u64,
}

const fn default_data_revision() -> u64 {
    1
}

impl SheetMeta {
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            id: SheetId::new(),
            name: name.into(),
            kind: SheetKind::Data,
            kind_config_json: None,
            color: None,
            icon: None,
            data_revision: 1,
        }
    }

    #[must_use]
    pub fn with_id(id: SheetId, name: impl Into<String>) -> Self {
        Self {
            id,
            name: name.into(),
            kind: SheetKind::Data,
            kind_config_json: None,
            color: None,
            icon: None,
            data_revision: 1,
        }
    }

    #[must_use]
    pub fn with_id_and_kind(
        id: SheetId,
        name: impl Into<String>,
        kind: SheetKind,
        kind_config_json: Option<String>,
    ) -> Self {
        Self {
            id,
            name: name.into(),
            kind,
            kind_config_json,
            color: None,
            icon: None,
            data_revision: 1,
        }
    }
}

/// Uma aba completa: metadados estáveis + árvore independente (`Document`).
///
/// Para abas não tabulares (`!meta.kind.is_data()`), `doc` mantém um `Document` vazio de
/// placeholder (0 registros, não persistido nas tabelas de dados do `.eda` v7).
#[derive(Clone, Debug)]
pub struct SheetEntry {
    pub meta: SheetMeta,
    pub doc: Document,
    pub dashboard: Option<DashboardDef>,
}

impl SheetEntry {
    #[must_use]
    pub fn new_empty(
        sheet_name: impl Into<String>,
        root_type_name: impl Into<String>,
        doc_title: impl Into<String>,
    ) -> Self {
        let name = sheet_name.into();
        Self {
            meta: SheetMeta::new(name),
            doc: Document::new_empty_with_root(doc_title, root_type_name),
            dashboard: None,
        }
    }

    #[must_use]
    pub fn new_empty_with_ids(
        sheet_id: SheetId,
        sheet_name: impl Into<String>,
        root_type_id: TypeId,
        root_type_name: impl Into<String>,
        doc_title: impl Into<String>,
    ) -> Self {
        let mut types = HashMap::new();
        types.insert(
            root_type_id,
            TypeDef {
                id: root_type_id,
                name: root_type_name.into(),
                fields: Vec::new(),
            },
        );
        let schema = Schema::from_types(root_type_id, types);
        Self {
            meta: SheetMeta::with_id(sheet_id, sheet_name),
            doc: Document::from_parts(doc_title, schema),
            dashboard: None,
        }
    }

    /// Cria uma aba não tabular (ex.: `SheetKind::Dashboard` ou `SheetKind::Custom(...)`)
    /// sem vínculo com bloco raiz de dados.
    #[must_use]
    pub fn new_non_data(
        sheet_id: SheetId,
        sheet_name: impl Into<String>,
        kind: SheetKind,
        kind_config_json: Option<String>,
        doc_title: impl Into<String>,
    ) -> Self {
        Self {
            meta: SheetMeta::with_id_and_kind(sheet_id, sheet_name, kind, kind_config_json),
            doc: Document::new_empty(doc_title),
            dashboard: None,
        }
    }

    /// Atalho para criar uma aba do tipo [`SheetKind::Dashboard`].
    #[must_use]
    pub fn new_dashboard(
        sheet_name: impl Into<String>,
        kind_config_json: Option<String>,
        doc_title: impl Into<String>,
    ) -> Self {
        Self::new_non_data(
            SheetId::new(),
            sheet_name,
            SheetKind::Dashboard,
            kind_config_json,
            doc_title,
        )
    }
}

/// Aresta persistida de dependência de fórmula entre abas (`.eda` v7 `cross_sheet_deps`;
/// vazia até a Onda 5).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct CrossSheetDep {
    pub target_sheet_id: SheetId,
    pub target_field_id: FieldId,
    pub source_sheet_id: SheetId,
    pub source_type_id: TypeId,
    pub source_field_id: FieldId,
}

/// Arquivo completo em memória (`.eda` v7): metadados de arquivo + lista ordenada de abas.
///
/// Separa o que pertence ao arquivo (`title`, `active_sheet_id`, `custom_formats`,
/// `import_profiles`, `import_history`, `cross_sheet_deps`) do que pertence a cada aba
/// (`SheetEntry`: metadados da aba + árvore estrita `Document`).
#[derive(Clone, Debug)]
pub struct Workbook {
    pub title: String,
    pub active_sheet_id: SheetId,
    pub sheets: Vec<SheetEntry>,
    pub custom_formats: Vec<CustomFormatDef>,
    pub import_profiles: Vec<ImportProfileRecord>,
    pub import_history: Vec<ImportHistoryEntry>,
    pub cross_sheet_deps: Vec<CrossSheetDep>,
}

impl Workbook {
    #[must_use]
    pub fn new_empty(
        title: impl Into<String>,
        first_sheet_name: impl Into<String>,
        root_type_name: impl Into<String>,
    ) -> Self {
        let title_s = title.into();
        let first = SheetEntry::new_empty(first_sheet_name, root_type_name, title_s.clone());
        let active_sheet_id = first.meta.id;
        Self {
            title: title_s,
            active_sheet_id,
            sheets: vec![first],
            custom_formats: Vec::new(),
            import_profiles: Vec::new(),
            import_history: Vec::new(),
            cross_sheet_deps: Vec::new(),
        }
    }

    /// Constrói um `Workbook` de 1 aba a partir de um `Document` existente, movendo
    /// metadados de arquivo (`custom_formats`, `import_profiles`, `import_history`)
    /// para o nível do `Workbook` (`T02`).
    #[must_use]
    pub fn from_single_document(mut doc: Document, sheet_name: impl Into<String>) -> Self {
        let title = doc.title.clone();
        let custom_formats = std::mem::take(&mut doc.schema.custom_formats);
        let import_profiles = std::mem::take(&mut doc.import_profiles);
        let import_history = std::mem::take(&mut doc.import_history);
        let meta = SheetMeta::new(sheet_name);
        let active_sheet_id = meta.id;
        Self {
            title,
            active_sheet_id,
            sheets: vec![SheetEntry {
                meta,
                doc,
                dashboard: None,
            }],
            custom_formats,
            import_profiles,
            import_history,
            cross_sheet_deps: Vec::new(),
        }
    }

    #[must_use]
    pub fn sheet_index(&self, sheet_id: SheetId) -> Option<usize> {
        self.sheets.iter().position(|s| s.meta.id == sheet_id)
    }

    #[must_use]
    pub fn sheet(&self, sheet_id: SheetId) -> Option<&SheetEntry> {
        self.sheets.iter().find(|s| s.meta.id == sheet_id)
    }

    pub fn sheet_mut(&mut self, sheet_id: SheetId) -> Option<&mut SheetEntry> {
        self.sheets.iter_mut().find(|s| s.meta.id == sheet_id)
    }

    #[must_use]
    pub fn active_sheet(&self) -> Option<&SheetEntry> {
        self.sheet(self.active_sheet_id)
            .or_else(|| self.sheets.first())
    }

    pub fn active_sheet_mut(&mut self) -> Option<&mut SheetEntry> {
        let active = self.active_sheet_id;
        if let Some(idx) = self.sheet_index(active) {
            self.sheets.get_mut(idx)
        } else {
            self.sheets.first_mut()
        }
    }

    /// Gera o próximo nome sequencial único (`"<prefix> 1"`, `"<prefix> 2"`, ...),
    /// ignorando caixa e pulando nomes já ocupados (`T09`).
    #[must_use]
    pub fn next_unique_sheet_name(&self, prefix: &str) -> String {
        let base = prefix.trim();
        let base = if base.is_empty() { "Planilha" } else { base };
        let mut n = 1usize;
        loop {
            let candidate = format!("{base} {n}");
            let norm = candidate.to_lowercase();
            if !self
                .sheets
                .iter()
                .any(|s| s.meta.name.trim().to_lowercase() == norm)
            {
                return candidate;
            }
            n += 1;
        }
    }

    #[must_use]
    pub fn total_records(&self) -> usize {
        self.sheets.iter().map(|s| s.doc.total_records()).sum()
    }
}

/// Payload serializável de uma aba completa para inserção reversível (`WorkbookMetaOp::InsertSheet`,
/// `T29`–`T30`) e gravação no `.recovery.oplog`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SheetSnapshotPayload {
    pub meta: SheetMeta,
    pub schema: Schema,
    pub root_subtrees: Vec<RecordSubtree>,
    pub cell_formats: Vec<(CellAddress, Format)>,
    pub cell_overrides: Vec<(CellAddress, CellOverride)>,
    #[serde(default)]
    pub dashboard: Option<DashboardDef>,
}

impl SheetSnapshotPayload {
    #[must_use]
    pub fn from_entry(entry: &SheetEntry) -> Self {
        let root_subtrees = entry
            .doc
            .root_records
            .iter()
            .filter_map(|&rid| entry.doc.snapshot_subtree(rid))
            .collect();
        let cell_formats = entry
            .doc
            .cell_formats
            .iter()
            .map(|(k, v)| (*k, v.clone()))
            .collect();
        let cell_overrides = entry
            .doc
            .cell_overrides
            .iter()
            .map(|(k, v)| (*k, v.clone()))
            .collect();
        Self {
            meta: entry.meta.clone(),
            schema: entry.doc.schema.clone(),
            root_subtrees,
            cell_formats,
            cell_overrides,
            dashboard: entry.dashboard.clone(),
        }
    }

    #[must_use]
    pub fn into_entry(self, title: String) -> SheetEntry {
        let mut doc = Document::from_parts(title, self.schema);
        for (idx, sub) in self.root_subtrees.into_iter().enumerate() {
            doc.insert_subtree_at(None, idx, sub);
        }
        for (addr, fmt) in self.cell_formats {
            doc.cell_formats.insert(addr, fmt);
        }
        for (addr, ov) in self.cell_overrides {
            doc.cell_overrides.insert(addr, ov);
        }
        SheetEntry {
            meta: self.meta,
            doc,
            dashboard: self.dashboard,
        }
    }
}

/// Operações reversíveis em nível de arquivo/aba (`T09`, `T10`, `T11`, `T12`, `T14`, `T29`, `T02`, `T23`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum WorkbookMetaOp {
    CreateSheet {
        sheet_id: SheetId,
        name: String,
        root_type_id: TypeId,
        root_type_name: String,
        insert_index: usize,
    },
    /// Cria uma aba não tabular (ex.: `Dashboard` ou `Custom(...)`) sem árvore de dados.
    CreateNonDataSheet {
        sheet_id: SheetId,
        name: String,
        kind: SheetKind,
        kind_config_json: Option<String>,
        insert_index: usize,
    },
    /// Insere uma aba completa já construída (ex.: importação de Excel/JSON/CSV como nova aba — `T29`/`T30`).
    InsertSheet {
        payload: Box<SheetSnapshotPayload>,
        insert_index: usize,
    },
    RenameSheet {
        sheet_id: SheetId,
        new_name: String,
    },
    ReorderSheet {
        sheet_id: SheetId,
        new_index: usize,
    },
    DuplicateSheet {
        source_sheet_id: SheetId,
        new_sheet_id: SheetId,
        insert_position: usize,
        new_name: String,
        include_data: bool,
        id_seed: [u8; 16],
    },
    SetSheetAppearance {
        sheet_id: SheetId,
        color: Option<ColorRgba>,
        icon: Option<String>,
    },
    AddCustomFormat(CustomFormatDef),
    RenameCustomFormat {
        id: CustomFormatId,
        new_name: String,
    },
    RemoveCustomFormat {
        id: CustomFormatId,
    },
}

/// Efeito reverso autocontido de [`WorkbookMetaOp`] para Undo e `.recovery.oplog`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum WorkbookMetaInverse {
    RemoveCreatedSheet {
        sheet_id: SheetId,
        prev_active_sheet_id: SheetId,
    },
    RemoveInsertedSheet {
        sheet_id: SheetId,
        prev_active_sheet_id: SheetId,
    },
    RestoreSheetName {
        sheet_id: SheetId,
        old_name: String,
    },
    RestoreSheetOrder {
        sheet_id: SheetId,
        old_index: usize,
    },
    RemoveDuplicatedSheet {
        sheet_id: SheetId,
        prev_active_sheet_id: SheetId,
    },
    RestoreSheetAppearance {
        sheet_id: SheetId,
        old_color: Option<ColorRgba>,
        old_icon: Option<String>,
    },
    RestoreCustomFormats {
        old_formats: Vec<CustomFormatDef>,
    },
}

/// Efeito concreto autocontido gravado em cada quadro do `.recovery.oplog` v3 (`.eda` v7).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum WorkbookReplayEffect {
    SheetForward {
        sheet_id: SheetId,
        op: Operation,
    },
    SheetInverse {
        sheet_id: SheetId,
        inverse: InverseAction,
    },
    WorkbookForward(WorkbookMetaOp),
    WorkbookInverse(WorkbookMetaInverse),
    /// Exclusão definitiva de aba (sem desfazer; gravada no log para não ressuscitar em crash).
    DeleteSheet {
        sheet_id: SheetId,
    },
    /// Atualização da definição do dashboard vinculado a uma aba de dados (Onda 2).
    SetSheetDashboard {
        sheet_id: SheetId,
        dashboard: Option<Box<DashboardDef>>,
    },
    Batch(Vec<WorkbookReplayEffect>),
}

/// Resultado de uma mutação composta em múltiplas abas (`T25`).
pub type MultiSheetMutation = (Vec<(SheetId, ChangeInvalidation)>, WorkbookReplayEffect);

/// Alvo da próxima entrada de Desfazer/Refazer no `WorkbookHistory`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorkbookStepTarget {
    Sheet(SheetId),
    MultiSheet(Vec<SheetId>),
    Meta,
}

/// Resultado estrutural de uma operação de metadados (`WorkbookMetaOp`) aplicada de forma
/// leve em um editor que projeta abas em slots separados sem clonar documentos inativos.
#[derive(Clone, Debug)]
pub enum WorkbookMetaOutcome {
    CreatedSheet {
        insert_index: usize,
        entry: Box<SheetEntry>,
    },
    RemovedSheet {
        sheet_id: SheetId,
        new_active_sheet_id: SheetId,
    },
    RenamedSheet {
        sheet_id: SheetId,
        new_name: String,
    },
    ReorderedSheet {
        sheet_id: SheetId,
        new_index: usize,
    },
    DuplicatedSheet {
        source_sheet_id: SheetId,
        new_sheet_id: SheetId,
        insert_position: usize,
        new_name: String,
        include_data: bool,
        id_seed: [u8; 16],
    },
    AppearanceChanged {
        sheet_id: SheetId,
        color: Option<ColorRgba>,
        icon: Option<String>,
    },
    CustomFormatsChanged,
}

/// Descreve o escopo afetado por uma mutação no `Workbook`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WorkbookChange {
    pub affected_sheet: Option<SheetId>,
    pub invalidation: ChangeInvalidation,
    pub sheets_changed: bool,
    pub custom_formats_changed: bool,
}

#[derive(Clone, Debug)]
enum WorkbookForwardAction {
    Sheet {
        sheet_id: SheetId,
        op: Box<Operation>,
    },
    MultiSheet(Vec<(SheetId, Operation)>),
    Meta(WorkbookMetaOp),
}

#[derive(Clone, Debug)]
enum WorkbookInverseAction {
    Sheet {
        sheet_id: SheetId,
        inverse: Box<InverseAction>,
    },
    MultiSheet(Vec<(SheetId, InverseAction)>),
    Meta(WorkbookMetaInverse),
}

#[derive(Clone, Debug)]
struct WorkbookHistoryEntry {
    label: String,
    affected_sheet: Option<SheetId>,
    forward: WorkbookForwardAction,
    inverse: WorkbookInverseAction,
}

/// Histórico global unificado de Desfazer/Refazer para todo o arquivo (`Workbook`).
///
/// Reúne edições de dados/schema/formatação em qualquer aba e operações reversíveis de
/// aba (criar, renomear, etc.) em uma única linha do tempo (`T23`).
#[derive(Clone, Debug, Default)]
pub struct WorkbookHistory {
    entries: Vec<WorkbookHistoryEntry>,
    cursor: usize,
    saved_cursor: usize,
}

impl WorkbookHistory {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn can_undo(&self) -> bool {
        self.cursor > 0
    }

    #[must_use]
    pub fn can_redo(&self) -> bool {
        self.cursor < self.entries.len()
    }

    #[must_use]
    pub fn position(&self) -> (usize, usize) {
        (self.cursor, self.entries.len())
    }

    #[must_use]
    pub fn is_dirty(&self) -> bool {
        self.cursor != self.saved_cursor
    }

    pub fn mark_saved(&mut self) {
        self.saved_cursor = self.cursor;
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.cursor = 0;
        self.saved_cursor = 0;
    }

    /// Limpa o histórico após uma ação irreversível (ex.: `DeleteSheet` na Onda 2)
    /// mantendo `is_dirty() == true` até o próximo salvamento (`T13`).
    pub fn clear_irreversible(&mut self) {
        self.entries.clear();
        self.cursor = 0;
        self.saved_cursor = usize::MAX;
    }

    #[must_use]
    pub fn next_undo_label(&self) -> Option<&str> {
        if self.cursor > 0 {
            Some(self.entries[self.cursor - 1].label.as_str())
        } else {
            None
        }
    }

    #[must_use]
    pub fn next_undo_sheet(&self) -> Option<SheetId> {
        if self.cursor > 0 {
            self.entries[self.cursor - 1].affected_sheet
        } else {
            None
        }
    }

    #[must_use]
    pub fn next_redo_label(&self) -> Option<&str> {
        self.entries.get(self.cursor).map(|e| e.label.as_str())
    }

    #[must_use]
    pub fn next_redo_sheet(&self) -> Option<SheetId> {
        self.entries.get(self.cursor).and_then(|e| e.affected_sheet)
    }

    #[must_use]
    pub fn peek_undo_target(&self) -> Option<WorkbookStepTarget> {
        if self.cursor == 0 {
            return None;
        }
        match &self.entries[self.cursor - 1].inverse {
            WorkbookInverseAction::Sheet { sheet_id, .. } => {
                Some(WorkbookStepTarget::Sheet(*sheet_id))
            }
            WorkbookInverseAction::MultiSheet(items) => Some(WorkbookStepTarget::MultiSheet(
                items.iter().map(|(s, _)| *s).collect(),
            )),
            WorkbookInverseAction::Meta(_) => Some(WorkbookStepTarget::Meta),
        }
    }

    #[must_use]
    pub fn peek_redo_target(&self) -> Option<WorkbookStepTarget> {
        let entry = self.entries.get(self.cursor)?;
        match &entry.forward {
            WorkbookForwardAction::Sheet { sheet_id, .. } => {
                Some(WorkbookStepTarget::Sheet(*sheet_id))
            }
            WorkbookForwardAction::MultiSheet(items) => Some(WorkbookStepTarget::MultiSheet(
                items.iter().map(|(s, _)| *s).collect(),
            )),
            WorkbookForwardAction::Meta(_) => Some(WorkbookStepTarget::Meta),
        }
    }

    /// Aplica uma operação composta em múltiplas abas (ex.: recorte adiado da Aba A colado
    /// na Aba B — `T25`) como uma única entrada global de Desfazer/Refazer e um único
    /// `WorkbookReplayEffect::Batch`.
    pub fn apply_multi_sheet_direct(
        &mut self,
        ops: Vec<(SheetId, Operation)>,
        primary_sheet: SheetId,
        label: impl Into<String>,
        docs: &mut HashMap<SheetId, &mut Document>,
    ) -> Result<MultiSheetMutation, OperationError> {
        let mut inverses: Vec<(SheetId, InverseAction)> = Vec::with_capacity(ops.len());
        let mut invalidations: Vec<(SheetId, ChangeInvalidation)> = Vec::with_capacity(ops.len());
        let mut effects: Vec<WorkbookReplayEffect> = Vec::with_capacity(ops.len());

        for (sid, op) in &ops {
            let Some(doc) = docs.get_mut(sid).map(|d| &mut **d) else {
                for (prev_sid, prev_inv) in inverses.into_iter().rev() {
                    if let Some(prev_doc) = docs.get_mut(&prev_sid).map(|d| &mut **d) {
                        let _ = apply_inverse(prev_doc, &prev_inv);
                    }
                }
                return Err(OperationError::Invalid(format!(
                    "aba '{sid}' não encontrada"
                )));
            };
            match apply_forward(doc, op) {
                Ok((inv, ci)) => {
                    inverses.push((*sid, inv));
                    invalidations.push((*sid, ci));
                    effects.push(WorkbookReplayEffect::SheetForward {
                        sheet_id: *sid,
                        op: op.clone(),
                    });
                }
                Err(e) => {
                    for (prev_sid, prev_inv) in inverses.into_iter().rev() {
                        if let Some(prev_doc) = docs.get_mut(&prev_sid).map(|d| &mut **d) {
                            let _ = apply_inverse(prev_doc, &prev_inv);
                        }
                    }
                    return Err(e);
                }
            }
        }

        self.push_entry(WorkbookHistoryEntry {
            label: label.into(),
            affected_sheet: Some(primary_sheet),
            forward: WorkbookForwardAction::MultiSheet(ops),
            inverse: WorkbookInverseAction::MultiSheet(inverses),
        });
        Ok((invalidations, WorkbookReplayEffect::Batch(effects)))
    }

    /// Desfaz uma entrada composta `MultiSheet` (`T25`).
    pub fn undo_multi_sheet_direct(
        &mut self,
        docs: &mut HashMap<SheetId, &mut Document>,
    ) -> Result<Option<MultiSheetMutation>, OperationError> {
        if self.cursor == 0 {
            return Ok(None);
        }
        let idx = self.cursor - 1;
        let WorkbookInverseAction::MultiSheet(items) = self.entries[idx].inverse.clone() else {
            return Err(OperationError::Invalid(
                "entrada de desfazer não é multi-abas".into(),
            ));
        };
        let mut invalidations = Vec::with_capacity(items.len());
        let mut effects = Vec::with_capacity(items.len());
        for (sid, inv_act) in items.into_iter().rev() {
            let doc = docs
                .get_mut(&sid)
                .map(|d| &mut **d)
                .ok_or_else(|| OperationError::Invalid(format!("aba '{sid}' não encontrada")))?;
            let ci = apply_inverse(doc, &inv_act)?;
            invalidations.push((sid, ci));
            effects.push(WorkbookReplayEffect::SheetInverse {
                sheet_id: sid,
                inverse: inv_act,
            });
        }
        self.cursor -= 1;
        Ok(Some((invalidations, WorkbookReplayEffect::Batch(effects))))
    }

    /// Refaz uma entrada composta `MultiSheet` (`T25`).
    pub fn redo_multi_sheet_direct(
        &mut self,
        docs: &mut HashMap<SheetId, &mut Document>,
    ) -> Result<Option<MultiSheetMutation>, OperationError> {
        if self.cursor >= self.entries.len() {
            return Ok(None);
        }
        let WorkbookForwardAction::MultiSheet(items) = self.entries[self.cursor].forward.clone()
        else {
            return Err(OperationError::Invalid(
                "entrada de refazer não é multi-abas".into(),
            ));
        };
        let mut new_invs = Vec::with_capacity(items.len());
        let mut invalidations = Vec::with_capacity(items.len());
        let mut effects = Vec::with_capacity(items.len());
        for (sid, op) in items {
            let doc = docs
                .get_mut(&sid)
                .map(|d| &mut **d)
                .ok_or_else(|| OperationError::Invalid(format!("aba '{sid}' não encontrada")))?;
            let (inv_act, ci) = apply_forward(doc, &op)?;
            new_invs.push((sid, inv_act));
            invalidations.push((sid, ci));
            effects.push(WorkbookReplayEffect::SheetForward { sheet_id: sid, op });
        }
        self.entries[self.cursor].inverse = WorkbookInverseAction::MultiSheet(new_invs);
        self.cursor += 1;
        Ok(Some((invalidations, WorkbookReplayEffect::Batch(effects))))
    }

    /// Aplica uma `Operation` diretamente sobre o `Document` da aba ativa (sem clonar abas inativas).
    pub fn apply_sheet_op_direct(
        &mut self,
        sheet_id: SheetId,
        doc: &mut Document,
        op: Operation,
        label: impl Into<String>,
    ) -> Result<(ChangeInvalidation, WorkbookReplayEffect), OperationError> {
        let (inverse, inv) = apply_forward(doc, &op)?;
        let effect = WorkbookReplayEffect::SheetForward {
            sheet_id,
            op: op.clone(),
        };
        self.push_entry(WorkbookHistoryEntry {
            label: label.into(),
            affected_sheet: Some(sheet_id),
            forward: WorkbookForwardAction::Sheet {
                sheet_id,
                op: Box::new(op),
            },
            inverse: WorkbookInverseAction::Sheet {
                sheet_id,
                inverse: Box::new(inverse),
            },
        });
        Ok((inv, effect))
    }

    /// Desfaz diretamente uma entrada local de aba já ativa no `Document`.
    pub fn undo_sheet_direct(
        &mut self,
        expected_sheet_id: SheetId,
        doc: &mut Document,
    ) -> Result<Option<(ChangeInvalidation, WorkbookReplayEffect)>, OperationError> {
        if self.cursor == 0 {
            return Ok(None);
        }
        let idx = self.cursor - 1;
        let WorkbookInverseAction::Sheet { sheet_id, inverse } = self.entries[idx].inverse.clone()
        else {
            return Err(OperationError::Invalid(
                "entrada de desfazer não é local de aba".into(),
            ));
        };
        if sheet_id != expected_sheet_id {
            return Err(OperationError::Invalid(
                "aba ativa difere da aba alvo de desfazer".into(),
            ));
        }
        let inv = apply_inverse(doc, &inverse)?;
        self.cursor -= 1;
        Ok(Some((
            inv,
            WorkbookReplayEffect::SheetInverse {
                sheet_id,
                inverse: *inverse,
            },
        )))
    }

    /// Refaz diretamente uma entrada local de aba já ativa no `Document`.
    pub fn redo_sheet_direct(
        &mut self,
        expected_sheet_id: SheetId,
        doc: &mut Document,
    ) -> Result<Option<(ChangeInvalidation, WorkbookReplayEffect)>, OperationError> {
        if self.cursor >= self.entries.len() {
            return Ok(None);
        }
        let WorkbookForwardAction::Sheet { sheet_id, op } =
            self.entries[self.cursor].forward.clone()
        else {
            return Err(OperationError::Invalid(
                "entrada de refazer não é local de aba".into(),
            ));
        };
        if sheet_id != expected_sheet_id {
            return Err(OperationError::Invalid(
                "aba ativa difere da aba alvo de refazer".into(),
            ));
        }
        let (new_inv, inv) = apply_forward(doc, &op)?;
        self.entries[self.cursor].inverse = WorkbookInverseAction::Sheet {
            sheet_id,
            inverse: Box::new(new_inv),
        };
        self.cursor += 1;
        Ok(Some((
            inv,
            WorkbookReplayEffect::SheetForward { sheet_id, op: *op },
        )))
    }

    /// Aplica uma `WorkbookMetaOp` sobre os metadados leves sem clonar documentos das abas.
    pub fn apply_meta_op_light(
        &mut self,
        title: &str,
        active_sheet_id: &mut SheetId,
        sheet_metas: &mut Vec<SheetMeta>,
        custom_formats: &mut Vec<CustomFormatDef>,
        op: WorkbookMetaOp,
        label: impl Into<String>,
    ) -> Result<(WorkbookMetaOutcome, WorkbookReplayEffect), OperationError> {
        let (inverse, affected_sheet, outcome) =
            apply_meta_forward_light(title, active_sheet_id, sheet_metas, custom_formats, &op)?;
        let effect = WorkbookReplayEffect::WorkbookForward(op.clone());
        self.push_entry(WorkbookHistoryEntry {
            label: label.into(),
            affected_sheet,
            forward: WorkbookForwardAction::Meta(op),
            inverse: WorkbookInverseAction::Meta(inverse),
        });
        Ok((outcome, effect))
    }

    /// Desfaz uma entrada de metadados (`WorkbookMetaOp`) sem clonar documentos das abas.
    pub fn undo_meta_light(
        &mut self,
        active_sheet_id: &mut SheetId,
        sheet_metas: &mut Vec<SheetMeta>,
        custom_formats: &mut Vec<CustomFormatDef>,
    ) -> Result<Option<(WorkbookMetaOutcome, WorkbookReplayEffect)>, OperationError> {
        if self.cursor == 0 {
            return Ok(None);
        }
        let idx = self.cursor - 1;
        let WorkbookInverseAction::Meta(meta_inv) = self.entries[idx].inverse.clone() else {
            return Err(OperationError::Invalid(
                "entrada de desfazer não é operação de metadados".into(),
            ));
        };
        let outcome =
            apply_meta_inverse_light(active_sheet_id, sheet_metas, custom_formats, &meta_inv)?;
        self.cursor -= 1;
        Ok(Some((
            outcome,
            WorkbookReplayEffect::WorkbookInverse(meta_inv),
        )))
    }

    /// Refaz uma entrada de metadados (`WorkbookMetaOp`) sem clonar documentos das abas.
    pub fn redo_meta_light(
        &mut self,
        title: &str,
        active_sheet_id: &mut SheetId,
        sheet_metas: &mut Vec<SheetMeta>,
        custom_formats: &mut Vec<CustomFormatDef>,
    ) -> Result<Option<(WorkbookMetaOutcome, WorkbookReplayEffect)>, OperationError> {
        if self.cursor >= self.entries.len() {
            return Ok(None);
        }
        let WorkbookForwardAction::Meta(meta_op) = self.entries[self.cursor].forward.clone() else {
            return Err(OperationError::Invalid(
                "entrada de refazer não é operação de metadados".into(),
            ));
        };
        let (new_inv, _, outcome) = apply_meta_forward_light(
            title,
            active_sheet_id,
            sheet_metas,
            custom_formats,
            &meta_op,
        )?;
        self.entries[self.cursor].inverse = WorkbookInverseAction::Meta(new_inv);
        self.cursor += 1;
        Ok(Some((
            outcome,
            WorkbookReplayEffect::WorkbookForward(meta_op),
        )))
    }

    fn push_entry(&mut self, entry: WorkbookHistoryEntry) {
        if self.cursor < self.entries.len() {
            self.entries.truncate(self.cursor);
            if self.saved_cursor > self.cursor {
                self.saved_cursor = usize::MAX;
            }
        }
        self.entries.push(entry);
        self.cursor += 1;
    }

    /// Aplica uma `Operation` dentro da aba `sheet_id`, registra no histórico global e
    /// devolve `(WorkbookChange, WorkbookReplayEffect)`.
    pub fn apply_sheet_op(
        &mut self,
        wb: &mut Workbook,
        sheet_id: SheetId,
        op: Operation,
        label: impl Into<String>,
    ) -> Result<(WorkbookChange, WorkbookReplayEffect), OperationError> {
        let old_root_name = wb.sheet(sheet_id).and_then(sheet_root_name_owned);
        let sheet = wb
            .sheet_mut(sheet_id)
            .ok_or_else(|| OperationError::Invalid(format!("aba '{sheet_id}' não encontrada")))?;
        let (inverse, inv) = apply_forward(&mut sheet.doc, &op)?;
        sheet.meta.data_revision = sheet.meta.data_revision.saturating_add(1);
        let sheets_changed = if inv.schema_changed {
            sync_sheet_meta_name_if_root_renamed(wb, sheet_id, old_root_name.as_deref())
        } else {
            false
        };
        let effect = WorkbookReplayEffect::SheetForward {
            sheet_id,
            op: op.clone(),
        };
        self.push_entry(WorkbookHistoryEntry {
            label: label.into(),
            affected_sheet: Some(sheet_id),
            forward: WorkbookForwardAction::Sheet {
                sheet_id,
                op: Box::new(op),
            },
            inverse: WorkbookInverseAction::Sheet {
                sheet_id,
                inverse: Box::new(inverse),
            },
        });
        Ok((
            WorkbookChange {
                affected_sheet: Some(sheet_id),
                invalidation: inv,
                sheets_changed,
                custom_formats_changed: false,
            },
            effect,
        ))
    }

    /// Aplica uma operação em nível de arquivo/aba (`WorkbookMetaOp`), registra no
    /// histórico global e devolve `(WorkbookChange, WorkbookReplayEffect)`.
    pub fn apply_meta_op(
        &mut self,
        wb: &mut Workbook,
        op: WorkbookMetaOp,
        label: impl Into<String>,
    ) -> Result<(WorkbookChange, WorkbookReplayEffect), OperationError> {
        let (inverse, change) = apply_meta_forward(wb, &op)?;
        let effect = WorkbookReplayEffect::WorkbookForward(op.clone());
        self.push_entry(WorkbookHistoryEntry {
            label: label.into(),
            affected_sheet: change.affected_sheet,
            forward: WorkbookForwardAction::Meta(op),
            inverse: WorkbookInverseAction::Meta(inverse),
        });
        Ok((change, effect))
    }

    /// Desfaz a última entrada do histórico global e retorna o efeito concreto para o `.recovery.oplog`.
    pub fn undo_with_effect(
        &mut self,
        wb: &mut Workbook,
    ) -> Result<Option<(WorkbookChange, WorkbookReplayEffect)>, OperationError> {
        if self.cursor == 0 {
            return Ok(None);
        }
        let idx = self.cursor - 1;
        let inv_action = self.entries[idx].inverse.clone();
        let (change, effect) = match inv_action {
            WorkbookInverseAction::Sheet { sheet_id, inverse } => {
                let old_root_name = wb.sheet(sheet_id).and_then(sheet_root_name_owned);
                let sheet = wb.sheet_mut(sheet_id).ok_or_else(|| {
                    OperationError::Invalid(format!("aba '{sheet_id}' não encontrada"))
                })?;
                let inv = apply_inverse(&mut sheet.doc, &inverse)?;
                sheet.meta.data_revision = sheet.meta.data_revision.saturating_add(1);
                let sheets_changed = if inv.schema_changed {
                    sync_sheet_meta_name_if_root_renamed(wb, sheet_id, old_root_name.as_deref())
                } else {
                    false
                };
                (
                    WorkbookChange {
                        affected_sheet: Some(sheet_id),
                        invalidation: inv,
                        sheets_changed,
                        custom_formats_changed: false,
                    },
                    WorkbookReplayEffect::SheetInverse {
                        sheet_id,
                        inverse: *inverse,
                    },
                )
            }
            WorkbookInverseAction::MultiSheet(items) => {
                let mut merged = ChangeInvalidation::default();
                let mut effects = Vec::with_capacity(items.len());
                let mut last_sheet = None;
                for (sheet_id, inverse) in items.into_iter().rev() {
                    let sheet = wb.sheet_mut(sheet_id).ok_or_else(|| {
                        OperationError::Invalid(format!("aba '{sheet_id}' não encontrada"))
                    })?;
                    merged.merge(apply_inverse(&mut sheet.doc, &inverse)?);
                    sheet.meta.data_revision = sheet.meta.data_revision.saturating_add(1);
                    last_sheet = Some(sheet_id);
                    effects.push(WorkbookReplayEffect::SheetInverse { sheet_id, inverse });
                }
                (
                    WorkbookChange {
                        affected_sheet: last_sheet,
                        invalidation: merged,
                        sheets_changed: false,
                        custom_formats_changed: false,
                    },
                    WorkbookReplayEffect::Batch(effects),
                )
            }
            WorkbookInverseAction::Meta(meta_inv) => {
                let change = apply_meta_inverse(wb, &meta_inv)?;
                (change, WorkbookReplayEffect::WorkbookInverse(meta_inv))
            }
        };
        self.cursor -= 1;
        Ok(Some((change, effect)))
    }

    /// Refaz a próxima entrada do histórico global e retorna o efeito concreto para o `.recovery.oplog`.
    pub fn redo_with_effect(
        &mut self,
        wb: &mut Workbook,
    ) -> Result<Option<(WorkbookChange, WorkbookReplayEffect)>, OperationError> {
        if self.cursor >= self.entries.len() {
            return Ok(None);
        }
        let fwd_action = self.entries[self.cursor].forward.clone();
        let (new_inv, change, effect) = match fwd_action {
            WorkbookForwardAction::Sheet { sheet_id, op } => {
                let old_root_name = wb.sheet(sheet_id).and_then(sheet_root_name_owned);
                let sheet = wb.sheet_mut(sheet_id).ok_or_else(|| {
                    OperationError::Invalid(format!("aba '{sheet_id}' não encontrada"))
                })?;
                let (inverse, inv) = apply_forward(&mut sheet.doc, &op)?;
                sheet.meta.data_revision = sheet.meta.data_revision.saturating_add(1);
                let sheets_changed = if inv.schema_changed {
                    sync_sheet_meta_name_if_root_renamed(wb, sheet_id, old_root_name.as_deref())
                } else {
                    false
                };
                (
                    WorkbookInverseAction::Sheet {
                        sheet_id,
                        inverse: Box::new(inverse),
                    },
                    WorkbookChange {
                        affected_sheet: Some(sheet_id),
                        invalidation: inv,
                        sheets_changed,
                        custom_formats_changed: false,
                    },
                    WorkbookReplayEffect::SheetForward { sheet_id, op: *op },
                )
            }
            WorkbookForwardAction::MultiSheet(items) => {
                let mut new_invs = Vec::with_capacity(items.len());
                let mut merged = ChangeInvalidation::default();
                let mut effects = Vec::with_capacity(items.len());
                let mut last_sheet = None;
                for (sheet_id, op) in items {
                    let sheet = wb.sheet_mut(sheet_id).ok_or_else(|| {
                        OperationError::Invalid(format!("aba '{sheet_id}' não encontrada"))
                    })?;
                    let (inv_act, ci) = apply_forward(&mut sheet.doc, &op)?;
                    sheet.meta.data_revision = sheet.meta.data_revision.saturating_add(1);
                    new_invs.push((sheet_id, inv_act));
                    merged.merge(ci);
                    last_sheet = Some(sheet_id);
                    effects.push(WorkbookReplayEffect::SheetForward { sheet_id, op });
                }
                (
                    WorkbookInverseAction::MultiSheet(new_invs),
                    WorkbookChange {
                        affected_sheet: last_sheet,
                        invalidation: merged,
                        sheets_changed: false,
                        custom_formats_changed: false,
                    },
                    WorkbookReplayEffect::Batch(effects),
                )
            }
            WorkbookForwardAction::Meta(meta_op) => {
                let (inverse, change) = apply_meta_forward(wb, &meta_op)?;
                (
                    WorkbookInverseAction::Meta(inverse),
                    change,
                    WorkbookReplayEffect::WorkbookForward(meta_op),
                )
            }
        };
        self.entries[self.cursor].inverse = new_inv;
        self.cursor += 1;
        Ok(Some((change, effect)))
    }
}

fn apply_meta_forward_light(
    title: &str,
    active_sheet_id: &mut SheetId,
    sheet_metas: &mut Vec<SheetMeta>,
    custom_formats: &mut Vec<CustomFormatDef>,
    op: &WorkbookMetaOp,
) -> Result<(WorkbookMetaInverse, Option<SheetId>, WorkbookMetaOutcome), OperationError> {
    match op {
        WorkbookMetaOp::CreateSheet {
            sheet_id,
            name,
            root_type_id,
            root_type_name,
            insert_index,
        } => {
            if sheet_metas.iter().any(|m| m.id == *sheet_id) {
                return Err(OperationError::Invalid(format!(
                    "aba '{sheet_id}' já existe"
                )));
            }
            let validated = validate_sheet_name(name, sheet_metas.iter().map(|m| m.name.as_str()))
                .map_err(|e| OperationError::Invalid(e.to_string()))?;
            let prev_active = *active_sheet_id;
            let entry = SheetEntry::new_empty_with_ids(
                *sheet_id,
                validated,
                *root_type_id,
                root_type_name.clone(),
                title.to_string(),
            );
            let idx = (*insert_index).min(sheet_metas.len());
            sheet_metas.insert(idx, entry.meta.clone());
            *active_sheet_id = *sheet_id;
            Ok((
                WorkbookMetaInverse::RemoveCreatedSheet {
                    sheet_id: *sheet_id,
                    prev_active_sheet_id: prev_active,
                },
                Some(*sheet_id),
                WorkbookMetaOutcome::CreatedSheet {
                    insert_index: idx,
                    entry: Box::new(entry),
                },
            ))
        }
        WorkbookMetaOp::CreateNonDataSheet {
            sheet_id,
            name,
            kind,
            kind_config_json,
            insert_index,
        } => {
            if kind.is_data() {
                return Err(OperationError::Invalid(
                    "CreateNonDataSheet requer um SheetKind não tabular".into(),
                ));
            }
            if sheet_metas.iter().any(|m| m.id == *sheet_id) {
                return Err(OperationError::Invalid(format!(
                    "aba '{sheet_id}' já existe"
                )));
            }
            let validated = validate_sheet_name(name, sheet_metas.iter().map(|m| m.name.as_str()))
                .map_err(|e| OperationError::Invalid(e.to_string()))?;
            let prev_active = *active_sheet_id;
            let entry = SheetEntry::new_non_data(
                *sheet_id,
                validated,
                kind.clone(),
                kind_config_json.clone(),
                title.to_string(),
            );
            let idx = (*insert_index).min(sheet_metas.len());
            sheet_metas.insert(idx, entry.meta.clone());
            *active_sheet_id = *sheet_id;
            Ok((
                WorkbookMetaInverse::RemoveCreatedSheet {
                    sheet_id: *sheet_id,
                    prev_active_sheet_id: prev_active,
                },
                Some(*sheet_id),
                WorkbookMetaOutcome::CreatedSheet {
                    insert_index: idx,
                    entry: Box::new(entry),
                },
            ))
        }
        WorkbookMetaOp::InsertSheet {
            payload,
            insert_index,
        } => {
            let sheet_id = payload.meta.id;
            if sheet_metas.iter().any(|m| m.id == sheet_id) {
                return Err(OperationError::Invalid(format!(
                    "aba '{sheet_id}' já existe"
                )));
            }
            let validated = validate_sheet_name(
                &payload.meta.name,
                sheet_metas.iter().map(|m| m.name.as_str()),
            )
            .map_err(|e| OperationError::Invalid(e.to_string()))?;
            let mut snap = (**payload).clone();
            snap.meta.name = validated.clone();
            if snap.meta.kind.syncs_name_with_root_block() {
                let root_tid = snap.schema.root_type;
                if let Some(root_td) = snap.schema.type_def_mut(root_tid) {
                    root_td.name = validated;
                }
            }
            let entry = snap.into_entry(title.to_string());
            let prev_active = *active_sheet_id;
            let idx = (*insert_index).min(sheet_metas.len());
            sheet_metas.insert(idx, entry.meta.clone());
            *active_sheet_id = sheet_id;
            Ok((
                WorkbookMetaInverse::RemoveInsertedSheet {
                    sheet_id,
                    prev_active_sheet_id: prev_active,
                },
                Some(sheet_id),
                WorkbookMetaOutcome::CreatedSheet {
                    insert_index: idx,
                    entry: Box::new(entry),
                },
            ))
        }
        WorkbookMetaOp::RenameSheet { sheet_id, new_name } => {
            let idx = sheet_metas
                .iter()
                .position(|m| m.id == *sheet_id)
                .ok_or_else(|| {
                    OperationError::Invalid(format!("aba '{sheet_id}' não encontrada"))
                })?;
            let validated = validate_sheet_name(
                new_name,
                sheet_metas
                    .iter()
                    .filter(|m| m.id != *sheet_id)
                    .map(|m| m.name.as_str()),
            )
            .map_err(|e| OperationError::Invalid(e.to_string()))?;
            let old_name = sheet_metas[idx].name.clone();
            sheet_metas[idx].name = validated.clone();
            Ok((
                WorkbookMetaInverse::RestoreSheetName {
                    sheet_id: *sheet_id,
                    old_name,
                },
                Some(*sheet_id),
                WorkbookMetaOutcome::RenamedSheet {
                    sheet_id: *sheet_id,
                    new_name: validated,
                },
            ))
        }
        WorkbookMetaOp::ReorderSheet {
            sheet_id,
            new_index,
        } => {
            let old_index = sheet_metas
                .iter()
                .position(|m| m.id == *sheet_id)
                .ok_or_else(|| {
                    OperationError::Invalid(format!("aba '{sheet_id}' não encontrada"))
                })?;
            let clamped = (*new_index).min(sheet_metas.len().saturating_sub(1));
            let item = sheet_metas.remove(old_index);
            sheet_metas.insert(clamped, item);
            Ok((
                WorkbookMetaInverse::RestoreSheetOrder {
                    sheet_id: *sheet_id,
                    old_index,
                },
                Some(*sheet_id),
                WorkbookMetaOutcome::ReorderedSheet {
                    sheet_id: *sheet_id,
                    new_index: clamped,
                },
            ))
        }
        WorkbookMetaOp::DuplicateSheet {
            source_sheet_id,
            new_sheet_id,
            insert_position,
            new_name,
            include_data,
            id_seed,
        } => {
            let src_meta = sheet_metas
                .iter()
                .find(|m| m.id == *source_sheet_id)
                .cloned()
                .ok_or_else(|| {
                    OperationError::Invalid(format!(
                        "aba origem '{source_sheet_id}' não encontrada"
                    ))
                })?;
            if sheet_metas.iter().any(|m| m.id == *new_sheet_id) {
                return Err(OperationError::Invalid(format!(
                    "aba '{new_sheet_id}' já existe"
                )));
            }
            let validated =
                validate_sheet_name(new_name, sheet_metas.iter().map(|m| m.name.as_str()))
                    .map_err(|e| OperationError::Invalid(e.to_string()))?;
            let prev_active = *active_sheet_id;
            let idx = (*insert_position).min(sheet_metas.len());
            let mut new_meta = SheetMeta::with_id_and_kind(
                *new_sheet_id,
                validated.clone(),
                src_meta.kind,
                src_meta.kind_config_json,
            );
            new_meta.color = src_meta.color;
            new_meta.icon = src_meta.icon;
            sheet_metas.insert(idx, new_meta);
            *active_sheet_id = *new_sheet_id;
            Ok((
                WorkbookMetaInverse::RemoveDuplicatedSheet {
                    sheet_id: *new_sheet_id,
                    prev_active_sheet_id: prev_active,
                },
                Some(*new_sheet_id),
                WorkbookMetaOutcome::DuplicatedSheet {
                    source_sheet_id: *source_sheet_id,
                    new_sheet_id: *new_sheet_id,
                    insert_position: idx,
                    new_name: validated,
                    include_data: *include_data,
                    id_seed: *id_seed,
                },
            ))
        }
        WorkbookMetaOp::SetSheetAppearance {
            sheet_id,
            color,
            icon,
        } => {
            let meta = sheet_metas
                .iter_mut()
                .find(|m| m.id == *sheet_id)
                .ok_or_else(|| {
                    OperationError::Invalid(format!("aba '{sheet_id}' não encontrada"))
                })?;
            let old_color = meta.color;
            let old_icon = meta.icon.clone();
            meta.color = *color;
            meta.icon = icon.clone();
            Ok((
                WorkbookMetaInverse::RestoreSheetAppearance {
                    sheet_id: *sheet_id,
                    old_color,
                    old_icon,
                },
                Some(*sheet_id),
                WorkbookMetaOutcome::AppearanceChanged {
                    sheet_id: *sheet_id,
                    color: *color,
                    icon: icon.clone(),
                },
            ))
        }
        WorkbookMetaOp::AddCustomFormat(def) => {
            let old_formats = custom_formats.clone();
            if let Some(existing) = custom_formats
                .iter_mut()
                .find(|c| c.id == def.id || c.name.eq_ignore_ascii_case(&def.name))
            {
                existing.name = def.name.clone();
                existing.canonical = def.canonical.clone();
            } else {
                custom_formats.push(def.clone());
            }
            Ok((
                WorkbookMetaInverse::RestoreCustomFormats { old_formats },
                None,
                WorkbookMetaOutcome::CustomFormatsChanged,
            ))
        }
        WorkbookMetaOp::RenameCustomFormat { id, new_name } => {
            let old_formats = custom_formats.clone();
            if let Some(cf) = custom_formats.iter_mut().find(|c| c.id == *id) {
                cf.name = new_name.clone();
            }
            Ok((
                WorkbookMetaInverse::RestoreCustomFormats { old_formats },
                None,
                WorkbookMetaOutcome::CustomFormatsChanged,
            ))
        }
        WorkbookMetaOp::RemoveCustomFormat { id } => {
            let old_formats = custom_formats.clone();
            custom_formats.retain(|c| c.id != *id);
            Ok((
                WorkbookMetaInverse::RestoreCustomFormats { old_formats },
                None,
                WorkbookMetaOutcome::CustomFormatsChanged,
            ))
        }
    }
}

fn apply_meta_inverse_light(
    active_sheet_id: &mut SheetId,
    sheet_metas: &mut Vec<SheetMeta>,
    custom_formats: &mut Vec<CustomFormatDef>,
    inv: &WorkbookMetaInverse,
) -> Result<WorkbookMetaOutcome, OperationError> {
    match inv {
        WorkbookMetaInverse::RemoveCreatedSheet {
            sheet_id,
            prev_active_sheet_id,
        }
        | WorkbookMetaInverse::RemoveInsertedSheet {
            sheet_id,
            prev_active_sheet_id,
        }
        | WorkbookMetaInverse::RemoveDuplicatedSheet {
            sheet_id,
            prev_active_sheet_id,
        } => {
            if sheet_metas.len() <= 1 {
                return Err(OperationError::Invalid(
                    "não é possível remover a última aba".into(),
                ));
            }
            let pos = sheet_metas
                .iter()
                .position(|m| m.id == *sheet_id)
                .ok_or_else(|| {
                    OperationError::Invalid(format!("aba '{sheet_id}' não encontrada"))
                })?;
            sheet_metas.remove(pos);
            if sheet_metas.iter().any(|m| m.id == *prev_active_sheet_id) {
                *active_sheet_id = *prev_active_sheet_id;
            } else if let Some(first) = sheet_metas.first() {
                *active_sheet_id = first.id;
            }
            Ok(WorkbookMetaOutcome::RemovedSheet {
                sheet_id: *sheet_id,
                new_active_sheet_id: *active_sheet_id,
            })
        }
        WorkbookMetaInverse::RestoreSheetName { sheet_id, old_name } => {
            let meta = sheet_metas
                .iter_mut()
                .find(|m| m.id == *sheet_id)
                .ok_or_else(|| {
                    OperationError::Invalid(format!("aba '{sheet_id}' não encontrada"))
                })?;
            meta.name = old_name.clone();
            Ok(WorkbookMetaOutcome::RenamedSheet {
                sheet_id: *sheet_id,
                new_name: old_name.clone(),
            })
        }
        WorkbookMetaInverse::RestoreSheetOrder {
            sheet_id,
            old_index,
        } => {
            let cur = sheet_metas
                .iter()
                .position(|m| m.id == *sheet_id)
                .ok_or_else(|| {
                    OperationError::Invalid(format!("aba '{sheet_id}' não encontrada"))
                })?;
            let clamped = (*old_index).min(sheet_metas.len().saturating_sub(1));
            let item = sheet_metas.remove(cur);
            sheet_metas.insert(clamped, item);
            Ok(WorkbookMetaOutcome::ReorderedSheet {
                sheet_id: *sheet_id,
                new_index: clamped,
            })
        }
        WorkbookMetaInverse::RestoreSheetAppearance {
            sheet_id,
            old_color,
            old_icon,
        } => {
            let meta = sheet_metas
                .iter_mut()
                .find(|m| m.id == *sheet_id)
                .ok_or_else(|| {
                    OperationError::Invalid(format!("aba '{sheet_id}' não encontrada"))
                })?;
            meta.color = *old_color;
            meta.icon = old_icon.clone();
            Ok(WorkbookMetaOutcome::AppearanceChanged {
                sheet_id: *sheet_id,
                color: *old_color,
                icon: old_icon.clone(),
            })
        }
        WorkbookMetaInverse::RestoreCustomFormats { old_formats } => {
            *custom_formats = old_formats.clone();
            Ok(WorkbookMetaOutcome::CustomFormatsChanged)
        }
    }
}

fn apply_meta_forward(
    wb: &mut Workbook,
    op: &WorkbookMetaOp,
) -> Result<(WorkbookMetaInverse, WorkbookChange), OperationError> {
    match op {
        WorkbookMetaOp::CreateSheet {
            sheet_id,
            name,
            root_type_id,
            root_type_name,
            insert_index,
        } => {
            if wb.sheet(*sheet_id).is_some() {
                return Err(OperationError::Invalid(format!(
                    "aba '{sheet_id}' já existe"
                )));
            }
            let validated =
                validate_sheet_name(name, wb.sheets.iter().map(|s| s.meta.name.as_str()))
                    .map_err(|e| OperationError::Invalid(e.to_string()))?;
            let prev_active = wb.active_sheet_id;
            let entry = SheetEntry::new_empty_with_ids(
                *sheet_id,
                validated,
                *root_type_id,
                root_type_name.clone(),
                wb.title.clone(),
            );
            let idx = (*insert_index).min(wb.sheets.len());
            wb.sheets.insert(idx, entry);
            wb.active_sheet_id = *sheet_id;
            Ok((
                WorkbookMetaInverse::RemoveCreatedSheet {
                    sheet_id: *sheet_id,
                    prev_active_sheet_id: prev_active,
                },
                WorkbookChange {
                    affected_sheet: Some(*sheet_id),
                    invalidation: ChangeInvalidation::full(),
                    sheets_changed: true,
                    custom_formats_changed: false,
                },
            ))
        }
        WorkbookMetaOp::CreateNonDataSheet {
            sheet_id,
            name,
            kind,
            kind_config_json,
            insert_index,
        } => {
            if kind.is_data() {
                return Err(OperationError::Invalid(
                    "CreateNonDataSheet requer um SheetKind não tabular".into(),
                ));
            }
            if wb.sheet(*sheet_id).is_some() {
                return Err(OperationError::Invalid(format!(
                    "aba '{sheet_id}' já existe"
                )));
            }
            let validated =
                validate_sheet_name(name, wb.sheets.iter().map(|s| s.meta.name.as_str()))
                    .map_err(|e| OperationError::Invalid(e.to_string()))?;
            let prev_active = wb.active_sheet_id;
            let entry = SheetEntry::new_non_data(
                *sheet_id,
                validated,
                kind.clone(),
                kind_config_json.clone(),
                wb.title.clone(),
            );
            let idx = (*insert_index).min(wb.sheets.len());
            wb.sheets.insert(idx, entry);
            wb.active_sheet_id = *sheet_id;
            Ok((
                WorkbookMetaInverse::RemoveCreatedSheet {
                    sheet_id: *sheet_id,
                    prev_active_sheet_id: prev_active,
                },
                WorkbookChange {
                    affected_sheet: Some(*sheet_id),
                    invalidation: ChangeInvalidation::full(),
                    sheets_changed: true,
                    custom_formats_changed: false,
                },
            ))
        }
        WorkbookMetaOp::InsertSheet {
            payload,
            insert_index,
        } => {
            let sheet_id = payload.meta.id;
            if wb.sheet(sheet_id).is_some() {
                return Err(OperationError::Invalid(format!(
                    "aba '{sheet_id}' já existe"
                )));
            }
            let validated = validate_sheet_name(
                &payload.meta.name,
                wb.sheets.iter().map(|s| s.meta.name.as_str()),
            )
            .map_err(|e| OperationError::Invalid(e.to_string()))?;
            let mut snap = (**payload).clone();
            snap.meta.name = validated.clone();
            if snap.meta.kind.syncs_name_with_root_block() {
                let root_tid = snap.schema.root_type;
                if let Some(root_td) = snap.schema.type_def_mut(root_tid) {
                    root_td.name = validated;
                }
            }
            let entry = snap.into_entry(wb.title.clone());
            let prev_active = wb.active_sheet_id;
            let idx = (*insert_index).min(wb.sheets.len());
            wb.sheets.insert(idx, entry);
            wb.active_sheet_id = sheet_id;
            Ok((
                WorkbookMetaInverse::RemoveInsertedSheet {
                    sheet_id,
                    prev_active_sheet_id: prev_active,
                },
                WorkbookChange {
                    affected_sheet: Some(sheet_id),
                    invalidation: ChangeInvalidation::full(),
                    sheets_changed: true,
                    custom_formats_changed: false,
                },
            ))
        }
        WorkbookMetaOp::RenameSheet { sheet_id, new_name } => {
            let idx = wb.sheet_index(*sheet_id).ok_or_else(|| {
                OperationError::Invalid(format!("aba '{sheet_id}' não encontrada"))
            })?;
            let validated = validate_sheet_name(
                new_name,
                wb.sheets
                    .iter()
                    .filter(|s| s.meta.id != *sheet_id)
                    .map(|s| s.meta.name.as_str()),
            )
            .map_err(|e| OperationError::Invalid(e.to_string()))?;
            let old_name = wb.sheets[idx].meta.name.clone();
            wb.sheets[idx].meta.name = validated.clone();
            let mut inv = ChangeInvalidation::default();
            if wb.sheets[idx].meta.kind.syncs_name_with_root_block() {
                let root_tid = wb.sheets[idx].doc.schema.root_type;
                if let Some(root_td) = wb.sheets[idx].doc.schema.type_def_mut(root_tid) {
                    root_td.name = validated;
                    inv.schema_changed = true;
                }
            }
            Ok((
                WorkbookMetaInverse::RestoreSheetName {
                    sheet_id: *sheet_id,
                    old_name,
                },
                WorkbookChange {
                    affected_sheet: Some(*sheet_id),
                    invalidation: inv,
                    sheets_changed: true,
                    custom_formats_changed: false,
                },
            ))
        }
        WorkbookMetaOp::ReorderSheet {
            sheet_id,
            new_index,
        } => {
            let old_index = wb.sheet_index(*sheet_id).ok_or_else(|| {
                OperationError::Invalid(format!("aba '{sheet_id}' não encontrada"))
            })?;
            let clamped = (*new_index).min(wb.sheets.len().saturating_sub(1));
            let entry = wb.sheets.remove(old_index);
            wb.sheets.insert(clamped, entry);
            Ok((
                WorkbookMetaInverse::RestoreSheetOrder {
                    sheet_id: *sheet_id,
                    old_index,
                },
                WorkbookChange {
                    affected_sheet: Some(*sheet_id),
                    invalidation: ChangeInvalidation::default(),
                    sheets_changed: true,
                    custom_formats_changed: false,
                },
            ))
        }
        WorkbookMetaOp::DuplicateSheet {
            source_sheet_id,
            new_sheet_id,
            insert_position,
            new_name,
            include_data,
            id_seed,
        } => {
            let src = wb.sheet(*source_sheet_id).ok_or_else(|| {
                OperationError::Invalid(format!("aba origem '{source_sheet_id}' não encontrada"))
            })?;
            if wb.sheet(*new_sheet_id).is_some() {
                return Err(OperationError::Invalid(format!(
                    "aba '{new_sheet_id}' já existe"
                )));
            }
            let validated =
                validate_sheet_name(new_name, wb.sheets.iter().map(|s| s.meta.name.as_str()))
                    .map_err(|e| OperationError::Invalid(e.to_string()))?;
            let (cloned_entry, _) =
                clone_sheet_deterministic(src, *new_sheet_id, validated, *include_data, *id_seed);
            let prev_active = wb.active_sheet_id;
            let idx = (*insert_position).min(wb.sheets.len());
            wb.sheets.insert(idx, cloned_entry);
            wb.active_sheet_id = *new_sheet_id;
            Ok((
                WorkbookMetaInverse::RemoveDuplicatedSheet {
                    sheet_id: *new_sheet_id,
                    prev_active_sheet_id: prev_active,
                },
                WorkbookChange {
                    affected_sheet: Some(*new_sheet_id),
                    invalidation: ChangeInvalidation::full(),
                    sheets_changed: true,
                    custom_formats_changed: false,
                },
            ))
        }
        WorkbookMetaOp::SetSheetAppearance {
            sheet_id,
            color,
            icon,
        } => {
            let sheet = wb.sheet_mut(*sheet_id).ok_or_else(|| {
                OperationError::Invalid(format!("aba '{sheet_id}' não encontrada"))
            })?;
            let old_color = sheet.meta.color;
            let old_icon = sheet.meta.icon.clone();
            sheet.meta.color = *color;
            sheet.meta.icon = icon.clone();
            Ok((
                WorkbookMetaInverse::RestoreSheetAppearance {
                    sheet_id: *sheet_id,
                    old_color,
                    old_icon,
                },
                WorkbookChange {
                    affected_sheet: Some(*sheet_id),
                    invalidation: ChangeInvalidation::default(),
                    sheets_changed: true,
                    custom_formats_changed: false,
                },
            ))
        }
        WorkbookMetaOp::AddCustomFormat(def) => {
            let old_formats = wb.custom_formats.clone();
            if let Some(existing) = wb
                .custom_formats
                .iter_mut()
                .find(|c| c.id == def.id || c.name.eq_ignore_ascii_case(&def.name))
            {
                existing.name = def.name.clone();
                existing.canonical = def.canonical.clone();
            } else {
                wb.custom_formats.push(def.clone());
            }
            Ok((
                WorkbookMetaInverse::RestoreCustomFormats { old_formats },
                WorkbookChange {
                    affected_sheet: None,
                    invalidation: ChangeInvalidation::default(),
                    sheets_changed: false,
                    custom_formats_changed: true,
                },
            ))
        }
        WorkbookMetaOp::RenameCustomFormat { id, new_name } => {
            let old_formats = wb.custom_formats.clone();
            if let Some(cf) = wb.custom_formats.iter_mut().find(|c| c.id == *id) {
                cf.name = new_name.clone();
            }
            Ok((
                WorkbookMetaInverse::RestoreCustomFormats { old_formats },
                WorkbookChange {
                    affected_sheet: None,
                    invalidation: ChangeInvalidation::default(),
                    sheets_changed: false,
                    custom_formats_changed: true,
                },
            ))
        }
        WorkbookMetaOp::RemoveCustomFormat { id } => {
            let old_formats = wb.custom_formats.clone();
            wb.custom_formats.retain(|c| c.id != *id);
            Ok((
                WorkbookMetaInverse::RestoreCustomFormats { old_formats },
                WorkbookChange {
                    affected_sheet: None,
                    invalidation: ChangeInvalidation::default(),
                    sheets_changed: false,
                    custom_formats_changed: true,
                },
            ))
        }
    }
}

fn apply_meta_inverse(
    wb: &mut Workbook,
    inv: &WorkbookMetaInverse,
) -> Result<WorkbookChange, OperationError> {
    match inv {
        WorkbookMetaInverse::RemoveCreatedSheet {
            sheet_id,
            prev_active_sheet_id,
        }
        | WorkbookMetaInverse::RemoveInsertedSheet {
            sheet_id,
            prev_active_sheet_id,
        }
        | WorkbookMetaInverse::RemoveDuplicatedSheet {
            sheet_id,
            prev_active_sheet_id,
        } => {
            if wb.sheets.len() <= 1 {
                return Err(OperationError::Invalid(
                    "não é possível remover a última aba".into(),
                ));
            }
            let pos = wb.sheet_index(*sheet_id).ok_or_else(|| {
                OperationError::Invalid(format!("aba '{sheet_id}' não encontrada"))
            })?;
            wb.sheets.remove(pos);
            if wb.sheet(*prev_active_sheet_id).is_some() {
                wb.active_sheet_id = *prev_active_sheet_id;
            } else if let Some(first) = wb.sheets.first() {
                wb.active_sheet_id = first.meta.id;
            }
            Ok(WorkbookChange {
                affected_sheet: Some(wb.active_sheet_id),
                invalidation: ChangeInvalidation::full(),
                sheets_changed: true,
                custom_formats_changed: false,
            })
        }
        WorkbookMetaInverse::RestoreSheetName { sheet_id, old_name } => {
            let sheet = wb.sheet_mut(*sheet_id).ok_or_else(|| {
                OperationError::Invalid(format!("aba '{sheet_id}' não encontrada"))
            })?;
            sheet.meta.name = old_name.clone();
            let mut inv = ChangeInvalidation::default();
            if sheet.meta.kind.syncs_name_with_root_block() {
                let root_tid = sheet.doc.schema.root_type;
                if let Some(root_td) = sheet.doc.schema.type_def_mut(root_tid) {
                    root_td.name = old_name.clone();
                    inv.schema_changed = true;
                }
            }
            Ok(WorkbookChange {
                affected_sheet: Some(*sheet_id),
                invalidation: inv,
                sheets_changed: true,
                custom_formats_changed: false,
            })
        }
        WorkbookMetaInverse::RestoreSheetOrder {
            sheet_id,
            old_index,
        } => {
            let cur = wb.sheet_index(*sheet_id).ok_or_else(|| {
                OperationError::Invalid(format!("aba '{sheet_id}' não encontrada"))
            })?;
            let clamped = (*old_index).min(wb.sheets.len().saturating_sub(1));
            let entry = wb.sheets.remove(cur);
            wb.sheets.insert(clamped, entry);
            Ok(WorkbookChange {
                affected_sheet: Some(*sheet_id),
                invalidation: ChangeInvalidation::default(),
                sheets_changed: true,
                custom_formats_changed: false,
            })
        }
        WorkbookMetaInverse::RestoreSheetAppearance {
            sheet_id,
            old_color,
            old_icon,
        } => {
            let sheet = wb.sheet_mut(*sheet_id).ok_or_else(|| {
                OperationError::Invalid(format!("aba '{sheet_id}' não encontrada"))
            })?;
            sheet.meta.color = *old_color;
            sheet.meta.icon = old_icon.clone();
            Ok(WorkbookChange {
                affected_sheet: Some(*sheet_id),
                invalidation: ChangeInvalidation::default(),
                sheets_changed: true,
                custom_formats_changed: false,
            })
        }
        WorkbookMetaInverse::RestoreCustomFormats { old_formats } => {
            wb.custom_formats = old_formats.clone();
            Ok(WorkbookChange {
                affected_sheet: None,
                invalidation: ChangeInvalidation::default(),
                sheets_changed: false,
                custom_formats_changed: true,
            })
        }
    }
}

fn sheet_root_name_owned(sheet: &SheetEntry) -> Option<String> {
    if !sheet.meta.kind.syncs_name_with_root_block() {
        return None;
    }
    sheet
        .doc
        .schema
        .type_def(sheet.doc.schema.root_type)
        .map(|td| td.name.clone())
}

/// Mantém `sheet.meta.name` sincronizado somente quando o nome do bloco raiz efetivamente
/// mudou durante uma operação de schema (`SchemaOp::RenameRecordType`) em uma aba de dados.
fn sync_sheet_meta_name_if_root_renamed(
    wb: &mut Workbook,
    sheet_id: SheetId,
    old_root_name: Option<&str>,
) -> bool {
    let Some(idx) = wb.sheet_index(sheet_id) else {
        return false;
    };
    if !wb.sheets[idx].meta.kind.syncs_name_with_root_block() {
        return false;
    }
    let root_tid = wb.sheets[idx].doc.schema.root_type;
    let Some(root_name) = wb.sheets[idx]
        .doc
        .schema
        .type_def(root_tid)
        .map(|td| td.name.clone())
    else {
        return false;
    };
    if old_root_name == Some(root_name.as_str()) || wb.sheets[idx].meta.name == root_name {
        return false;
    }
    if let Ok(validated) = validate_sheet_name(
        &root_name,
        wb.sheets
            .iter()
            .filter(|s| s.meta.id != sheet_id)
            .map(|s| s.meta.name.as_str()),
    ) {
        wb.sheets[idx].meta.name = validated;
        true
    } else {
        false
    }
}

/// Reaplica diretamente um [`WorkbookReplayEffect`] durante recuperação de crash.
pub fn apply_workbook_replay_effect(
    wb: &mut Workbook,
    effect: &WorkbookReplayEffect,
) -> Result<WorkbookChange, OperationError> {
    match effect {
        WorkbookReplayEffect::SheetForward { sheet_id, op } => {
            let old_root_name = wb.sheet(*sheet_id).and_then(sheet_root_name_owned);
            let sheet = wb.sheet_mut(*sheet_id).ok_or_else(|| {
                OperationError::Invalid(format!("aba '{sheet_id}' não encontrada"))
            })?;
            let (_, inv) = apply_forward(&mut sheet.doc, op)?;
            sheet.meta.data_revision = sheet.meta.data_revision.saturating_add(1);
            let sheets_changed = if inv.schema_changed {
                sync_sheet_meta_name_if_root_renamed(wb, *sheet_id, old_root_name.as_deref())
            } else {
                false
            };
            Ok(WorkbookChange {
                affected_sheet: Some(*sheet_id),
                invalidation: inv,
                sheets_changed,
                custom_formats_changed: false,
            })
        }
        WorkbookReplayEffect::SheetInverse { sheet_id, inverse } => {
            let old_root_name = wb.sheet(*sheet_id).and_then(sheet_root_name_owned);
            let sheet = wb.sheet_mut(*sheet_id).ok_or_else(|| {
                OperationError::Invalid(format!("aba '{sheet_id}' não encontrada"))
            })?;
            let inv = apply_inverse(&mut sheet.doc, inverse)?;
            sheet.meta.data_revision = sheet.meta.data_revision.saturating_add(1);
            let sheets_changed = if inv.schema_changed {
                sync_sheet_meta_name_if_root_renamed(wb, *sheet_id, old_root_name.as_deref())
            } else {
                false
            };
            Ok(WorkbookChange {
                affected_sheet: Some(*sheet_id),
                invalidation: inv,
                sheets_changed,
                custom_formats_changed: false,
            })
        }
        WorkbookReplayEffect::WorkbookForward(op) => apply_meta_forward(wb, op).map(|(_, ch)| ch),
        WorkbookReplayEffect::WorkbookInverse(inv) => apply_meta_inverse(wb, inv),
        WorkbookReplayEffect::DeleteSheet { sheet_id } => {
            if wb.sheets.len() <= 1 {
                return Err(OperationError::Invalid(
                    "não é possível excluir a última aba".into(),
                ));
            }
            let Some(pos) = wb.sheet_index(*sheet_id) else {
                return Ok(WorkbookChange::default());
            };
            wb.sheets.remove(pos);
            wb.cross_sheet_deps
                .retain(|d| d.target_sheet_id != *sheet_id && d.source_sheet_id != *sheet_id);
            if wb.active_sheet_id == *sheet_id {
                let next_idx = pos.min(wb.sheets.len().saturating_sub(1));
                wb.active_sheet_id = wb.sheets[next_idx].meta.id;
            }
            Ok(WorkbookChange {
                affected_sheet: Some(wb.active_sheet_id),
                invalidation: ChangeInvalidation::full(),
                sheets_changed: true,
                custom_formats_changed: false,
            })
        }
        WorkbookReplayEffect::SetSheetDashboard {
            sheet_id,
            dashboard,
        } => {
            let sheet = wb.sheet_mut(*sheet_id).ok_or_else(|| {
                OperationError::Invalid(format!("aba '{sheet_id}' não encontrada"))
            })?;
            sheet.dashboard = dashboard.as_deref().cloned();
            Ok(WorkbookChange {
                affected_sheet: Some(*sheet_id),
                invalidation: ChangeInvalidation::default(),
                sheets_changed: false,
                custom_formats_changed: false,
            })
        }
        WorkbookReplayEffect::Batch(effects) => {
            let mut merged = WorkbookChange::default();
            for sub in effects {
                let ch = apply_workbook_replay_effect(wb, sub)?;
                merged.affected_sheet = ch.affected_sheet.or(merged.affected_sheet);
                merged.invalidation.merge(ch.invalidation);
                merged.sheets_changed |= ch.sheets_changed;
                merged.custom_formats_changed |= ch.custom_formats_changed;
            }
            Ok(merged)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::{CellAddress, RecordId};
    use crate::operation::{DataOp, SchemaOp};
    use crate::record::RecordSubtree;
    use crate::schema::{FieldDef, ScalarKind};
    use crate::value::Value;

    #[test]
    fn workbook_multi_sheet_isolation_and_strict_trees_t01() {
        let mut wb = Workbook::new_empty("Empresa", "Pedidos", "Pedido");
        let mut hist = WorkbookHistory::new();
        let s1 = wb.active_sheet_id;

        // Cria Abas 2 e 3 com blocos/colunas de mesmo nome sem colisão de IDs
        let s2 = SheetId::new();
        let s3 = SheetId::new();
        hist.apply_meta_op(
            &mut wb,
            WorkbookMetaOp::CreateSheet {
                sheet_id: s2,
                name: "Catálogo".into(),
                root_type_id: TypeId::new(),
                root_type_name: "Pedido".into(),
                insert_index: 1,
            },
            "Create 2",
        )
        .unwrap();
        hist.apply_meta_op(
            &mut wb,
            WorkbookMetaOp::CreateSheet {
                sheet_id: s3,
                name: "Resumo".into(),
                root_type_id: TypeId::new(),
                root_type_name: "Pedido".into(),
                insert_index: 2,
            },
            "Create 3",
        )
        .unwrap();

        assert_eq!(wb.sheets.len(), 3);
        let mut all_type_ids = std::collections::HashSet::new();
        for (i, sid) in [s1, s2, s3].into_iter().enumerate() {
            let root_tid = wb.sheet(sid).unwrap().doc.schema.root_type;
            assert!(all_type_ids.insert(root_tid));
            let col = FieldDef::scalar("Nome", ScalarKind::Text);
            let fid = col.id;
            hist.apply_sheet_op(
                &mut wb,
                sid,
                Operation::Schema(SchemaOp::AddField {
                    type_id: root_tid,
                    field: col,
                    index: 0,
                }),
                "Add col",
            )
            .unwrap();
            let rid = RecordId::new();
            let mut sub = RecordSubtree::new_empty(rid, root_tid);
            sub.scalar_values
                .insert(fid, Value::Text(format!("Aba {i}")));
            hist.apply_sheet_op(
                &mut wb,
                sid,
                Operation::Data(DataOp::InsertRecord {
                    record: sub,
                    index: 0,
                }),
                "Insert rec",
            )
            .unwrap();
            wb.sheet(sid)
                .unwrap()
                .doc
                .schema
                .validate_strict_tree()
                .unwrap();
        }
        assert_eq!(wb.total_records(), 3);
    }

    #[test]
    fn workbook_history_global_undo_redo_and_name_validation_t09_t10_t23() {
        let mut wb = Workbook::new_empty("Teste", "Planilha 1", "Registros");
        let mut hist = WorkbookHistory::new();
        let s1 = wb.active_sheet_id;
        assert_eq!(wb.next_unique_sheet_name("Planilha"), "Planilha 2");

        // Validações de nome
        assert_eq!(
            validate_sheet_name("  ", ["Planilha 1"]),
            Err(SheetNameError::Empty)
        );
        assert!(matches!(
            validate_sheet_name("A!B", ["Planilha 1"]),
            Err(SheetNameError::InvalidChar('!'))
        ));
        assert!(matches!(
            validate_sheet_name("A'B", ["Planilha 1"]),
            Err(SheetNameError::InvalidChar('\''))
        ));
        assert!(matches!(
            validate_sheet_name("planilha 1", ["Planilha 1"]),
            Err(SheetNameError::Duplicate(_))
        ));
        assert_eq!(
            validate_sheet_name(&"x".repeat(MAX_SHEET_NAME_CHARS + 1), std::iter::empty()),
            Err(SheetNameError::TooLong)
        );

        // Cria Aba 2, edita Aba 2, renomeia Aba 2 e desfaz/refaz tudo
        let s2 = SheetId::new();
        hist.apply_meta_op(
            &mut wb,
            WorkbookMetaOp::CreateSheet {
                sheet_id: s2,
                name: "Planilha 2".into(),
                root_type_id: TypeId::new(),
                root_type_name: "Registros".into(),
                insert_index: 1,
            },
            "Create sheet",
        )
        .unwrap();
        let s2_root = wb.sheet(s2).unwrap().doc.schema.root_type;
        let col = FieldDef::scalar("Valor", ScalarKind::Text);
        let fid = col.id;
        hist.apply_sheet_op(
            &mut wb,
            s2,
            Operation::Schema(SchemaOp::AddField {
                type_id: s2_root,
                field: col,
                index: 0,
            }),
            "Add col",
        )
        .unwrap();
        let rid = RecordId::new();
        hist.apply_sheet_op(
            &mut wb,
            s2,
            Operation::Data(DataOp::InsertRecord {
                record: RecordSubtree::new_empty(rid, s2_root),
                index: 0,
            }),
            "Insert row",
        )
        .unwrap();
        hist.apply_sheet_op(
            &mut wb,
            s2,
            Operation::Data(DataOp::SetCellValue {
                address: CellAddress::new(rid, fid),
                value: Value::Text("OK".into()),
            }),
            "Edit cell",
        )
        .unwrap();
        hist.apply_meta_op(
            &mut wb,
            WorkbookMetaOp::RenameSheet {
                sheet_id: s2,
                new_name: "Vendas".into(),
            },
            "Rename",
        )
        .unwrap();
        assert_eq!(wb.sheet(s2).unwrap().meta.name, "Vendas");

        // Undo Rename -> "Planilha 2"
        hist.undo_with_effect(&mut wb).unwrap().unwrap();
        assert_eq!(wb.sheet(s2).unwrap().meta.name, "Planilha 2");
        // Undo Edit + Insert + AddCol + CreateSheet -> volta a 1 aba
        for _ in 0..4 {
            hist.undo_with_effect(&mut wb).unwrap().unwrap();
        }
        assert_eq!(wb.sheets.len(), 1);
        assert_eq!(wb.active_sheet_id, s1);

        // Redo tudo
        for _ in 0..5 {
            hist.redo_with_effect(&mut wb).unwrap().unwrap();
        }
        assert_eq!(wb.sheets.len(), 2);
        assert_eq!(wb.sheet(s2).unwrap().meta.name, "Vendas");
        assert_eq!(
            wb.sheet(s2)
                .unwrap()
                .doc
                .cell_value(CellAddress::new(rid, fid)),
            &Value::Text("OK".into())
        );

        // `clear_irreversible` limpa histórico mantendo is_dirty == true
        hist.mark_saved();
        assert!(!hist.is_dirty());
        hist.clear_irreversible();
        assert!(!hist.can_undo());
        assert!(hist.is_dirty());
    }

    #[test]
    fn duplicate_sheet_deterministic_ids_formula_remap_and_undo_t12() {
        let (doc, ids) = crate::synthetic::build_demo_document();
        let mut wb = Workbook::from_single_document(doc, "Pedidos");
        let s1 = wb.active_sheet_id;
        // Adiciona coluna calculada com referência interna (@F) e referência externa simulada (@X)
        let calc_fid = FieldId::new();
        let ext_sid = SheetId::new();
        let ext_tid = TypeId::new();
        let ext_fid = FieldId::new();
        let formula_canon = format!(
            "=@F({}) + SUM(@X({}, {}, {}))",
            ids.item_qtde.0, ext_sid.0, ext_tid.0, ext_fid.0
        );
        let mut calc_field = FieldDef::scalar("CalcDup", ScalarKind::Number);
        calc_field.id = calc_fid;
        calc_field.formula = Some(formula_canon);
        let mut hist = WorkbookHistory::new();
        hist.apply_sheet_op(
            &mut wb,
            s1,
            Operation::Schema(SchemaOp::AddField {
                type_id: ids.item_type,
                field: calc_field,
                index: 3,
            }),
            "Add calc",
        )
        .unwrap();

        let dup_id = SheetId::new();
        let seed = [0x42u8; 16];
        let dup_op = WorkbookMetaOp::DuplicateSheet {
            source_sheet_id: s1,
            new_sheet_id: dup_id,
            insert_position: 1,
            new_name: "Pedidos (2)".into(),
            include_data: true,
            id_seed: seed,
        };
        let mut wb_replay = wb.clone();
        let (_, eff) = hist.apply_meta_op(&mut wb, dup_op, "Duplicar").unwrap();
        assert_eq!(wb.sheets.len(), 2);
        assert_eq!(wb.active_sheet_id, dup_id);

        // Todos os TypeId, FieldId e RecordId da cópia devem ser 100% disjuntos da origem
        let orig = wb.sheet(s1).unwrap();
        let copy = wb.sheet(dup_id).unwrap();
        assert_eq!(copy.doc.total_records(), orig.doc.total_records());
        for tid in copy.doc.schema.types.keys() {
            assert!(!orig.doc.schema.types.contains_key(tid));
        }
        for rid in &copy.doc.root_records {
            assert!(orig.doc.record(*rid).is_none());
        }
        // Fórmula interna @F foi remapeada para novo FieldId, mas @X externo foi preservado!
        let copy_calc = copy
            .doc
            .schema
            .types
            .values()
            .flat_map(|t| t.fields.iter())
            .find(|f| f.name == "CalcDup")
            .unwrap();
        let copy_formula = copy_calc.formula.as_deref().unwrap();
        assert!(!copy_formula.contains(&ids.item_qtde.0.to_string()));
        assert!(copy_formula.contains(&format!("@X({}, {}, {})", ext_sid.0, ext_tid.0, ext_fid.0)));

        // Replay do mesmo WorkbookReplayEffect com o mesmo id_seed gera UUIDs idênticos bit-a-bit!
        let copy_root_type = copy.doc.schema.root_type;
        let copy_roots = copy.doc.root_records.clone();
        let orig_types_len = orig.doc.schema.types.len();
        apply_workbook_replay_effect(&mut wb_replay, &eff).unwrap();
        let replay_copy = wb_replay.sheet(dup_id).unwrap();
        assert_eq!(replay_copy.doc.schema.root_type, copy_root_type);
        assert_eq!(replay_copy.doc.root_records, copy_roots);

        // Duplicação somente estrutura zera registros
        let struct_id = SheetId::new();
        hist.apply_meta_op(
            &mut wb,
            WorkbookMetaOp::DuplicateSheet {
                source_sheet_id: s1,
                new_sheet_id: struct_id,
                insert_position: 2,
                new_name: "Pedidos (3)".into(),
                include_data: false,
                id_seed: [0x99u8; 16],
            },
            "Duplicar estrutura",
        )
        .unwrap();
        assert_eq!(wb.sheet(struct_id).unwrap().doc.total_records(), 0);
        assert_eq!(
            wb.sheet(struct_id).unwrap().doc.schema.types.len(),
            orig_types_len
        );

        // Undo das duas duplicações restaura apenas a aba original
        hist.undo_with_effect(&mut wb).unwrap().unwrap();
        hist.undo_with_effect(&mut wb).unwrap().unwrap();
        assert_eq!(wb.sheets.len(), 1);
        assert_eq!(wb.active_sheet_id, s1);
    }

    #[test]
    fn reorder_and_appearance_undo_redo_t11_t14() {
        let mut wb = Workbook::new_empty("Doc", "Aba 1", "Bloco");
        let s1 = wb.active_sheet_id;
        let s2 = SheetId::new();
        let s3 = SheetId::new();
        let mut hist = WorkbookHistory::new();
        hist.apply_meta_op(
            &mut wb,
            WorkbookMetaOp::CreateSheet {
                sheet_id: s2,
                name: "Aba 2".into(),
                root_type_id: TypeId::new(),
                root_type_name: "Bloco".into(),
                insert_index: 1,
            },
            "Nova",
        )
        .unwrap();
        hist.apply_meta_op(
            &mut wb,
            WorkbookMetaOp::CreateSheet {
                sheet_id: s3,
                name: "Aba 3".into(),
                root_type_id: TypeId::new(),
                root_type_name: "Bloco".into(),
                insert_index: 2,
            },
            "Nova",
        )
        .unwrap();
        hist.apply_meta_op(
            &mut wb,
            WorkbookMetaOp::ReorderSheet {
                sheet_id: s3,
                new_index: 0,
            },
            "Reordenar",
        )
        .unwrap();
        assert_eq!(
            wb.sheets.iter().map(|s| s.meta.id).collect::<Vec<_>>(),
            vec![s3, s1, s2]
        );
        hist.apply_meta_op(
            &mut wb,
            WorkbookMetaOp::SetSheetAppearance {
                sheet_id: s1,
                color: Some(ColorRgba::new(0x1E, 0x88, 0xE5, 255)),
                icon: Some("finance".into()),
            },
            "Aparência",
        )
        .unwrap();
        assert_eq!(
            wb.sheet(s1).unwrap().meta.color,
            Some(ColorRgba::new(0x1E, 0x88, 0xE5, 255))
        );
        assert_eq!(wb.sheet(s1).unwrap().meta.icon.as_deref(), Some("finance"));

        hist.undo_with_effect(&mut wb).unwrap().unwrap();
        assert_eq!(wb.sheet(s1).unwrap().meta.color, None);
        assert_eq!(wb.sheet(s1).unwrap().meta.icon, None);

        hist.undo_with_effect(&mut wb).unwrap().unwrap();
        assert_eq!(
            wb.sheets.iter().map(|s| s.meta.id).collect::<Vec<_>>(),
            vec![s1, s2, s3]
        );
    }

    #[test]
    fn root_block_and_tab_name_bidirectional_sync_and_non_data_sheet_kind() {
        let mut wb = Workbook::new_empty("Doc", "Pedidos", "Pedidos");
        let s1 = wb.active_sheet_id;
        let root_tid = wb.sheet(s1).unwrap().doc.schema.root_type;
        let mut hist = WorkbookHistory::new();

        // 1) Renomear aba renomeia bloco raiz; Undo/Redo revertem ambos
        let (_, eff_rename) = hist
            .apply_meta_op(
                &mut wb,
                WorkbookMetaOp::RenameSheet {
                    sheet_id: s1,
                    new_name: "Vendas".into(),
                },
                "Renomear",
            )
            .unwrap();
        assert_eq!(wb.sheet(s1).unwrap().meta.name, "Vendas");
        assert_eq!(
            wb.sheet(s1)
                .unwrap()
                .doc
                .schema
                .type_def(root_tid)
                .unwrap()
                .name,
            "Vendas"
        );

        let (_, eff_undo) = hist.undo_with_effect(&mut wb).unwrap().unwrap();
        assert_eq!(wb.sheet(s1).unwrap().meta.name, "Pedidos");
        assert_eq!(
            wb.sheet(s1)
                .unwrap()
                .doc
                .schema
                .type_def(root_tid)
                .unwrap()
                .name,
            "Pedidos"
        );

        hist.redo_with_effect(&mut wb).unwrap().unwrap();
        assert_eq!(wb.sheet(s1).unwrap().meta.name, "Vendas");
        assert_eq!(
            wb.sheet(s1)
                .unwrap()
                .doc
                .schema
                .type_def(root_tid)
                .unwrap()
                .name,
            "Vendas"
        );

        // Replay do log reproduz exatamente a sincronização
        let mut replay_wb = Workbook::new_empty("Doc", "Pedidos", "Pedidos");
        replay_wb.sheets[0].meta.id = s1;
        replay_wb.active_sheet_id = s1;
        let replay_root = replay_wb.sheets[0].doc.schema.root_type;
        apply_workbook_replay_effect(&mut replay_wb, &eff_rename).unwrap();
        assert_eq!(replay_wb.sheet(s1).unwrap().meta.name, "Vendas");
        assert_eq!(
            replay_wb
                .sheet(s1)
                .unwrap()
                .doc
                .schema
                .type_def(replay_root)
                .unwrap()
                .name,
            "Vendas"
        );
        apply_workbook_replay_effect(&mut replay_wb, &eff_undo).unwrap();
        assert_eq!(replay_wb.sheet(s1).unwrap().meta.name, "Pedidos");
        assert_eq!(
            replay_wb
                .sheet(s1)
                .unwrap()
                .doc
                .schema
                .type_def(replay_root)
                .unwrap()
                .name,
            "Pedidos"
        );

        // 2) Renomear bloco raiz diretamente via SchemaOp sincroniza o nome da aba
        hist.apply_sheet_op(
            &mut wb,
            s1,
            Operation::Schema(SchemaOp::RenameRecordType {
                type_id: root_tid,
                new_name: "Faturamento".into(),
            }),
            "Renomear bloco",
        )
        .unwrap();
        assert_eq!(wb.sheet(s1).unwrap().meta.name, "Faturamento");
        hist.undo_with_effect(&mut wb).unwrap().unwrap();
        assert_eq!(wb.sheet(s1).unwrap().meta.name, "Vendas");

        // 3) Duplicar aba sincroniza o nome do bloco raiz copiado
        let dup_id = SheetId::new();
        hist.apply_meta_op(
            &mut wb,
            WorkbookMetaOp::DuplicateSheet {
                source_sheet_id: s1,
                new_sheet_id: dup_id,
                insert_position: 1,
                new_name: "Vendas (2)".into(),
                include_data: true,
                id_seed: [0x22u8; 16],
            },
            "Duplicar",
        )
        .unwrap();
        let dup_sheet = wb.sheet(dup_id).unwrap();
        assert_eq!(dup_sheet.meta.name, "Vendas (2)");
        assert_eq!(
            dup_sheet
                .doc
                .schema
                .type_def(dup_sheet.doc.schema.root_type)
                .unwrap()
                .name,
            "Vendas (2)"
        );

        // 4) Aba não tabular (Dashboard): tipo, config JSON, renomeação independente e duplicação
        let dash_id = SheetId::new();
        hist.apply_meta_op(
            &mut wb,
            WorkbookMetaOp::CreateNonDataSheet {
                sheet_id: dash_id,
                name: "Painel".into(),
                kind: SheetKind::Dashboard,
                kind_config_json: Some("{\"columns\":2}".into()),
                insert_index: 2,
            },
            "Criar Dashboard",
        )
        .unwrap();
        let dash = wb.sheet(dash_id).unwrap();
        assert_eq!(dash.meta.kind, SheetKind::Dashboard);
        assert!(!dash.meta.kind.is_data());
        assert!(!dash.meta.kind.syncs_name_with_root_block());
        assert_eq!(
            dash.meta.kind_config_json.as_deref(),
            Some("{\"columns\":2}")
        );

        let dash_dup = SheetId::new();
        hist.apply_meta_op(
            &mut wb,
            WorkbookMetaOp::DuplicateSheet {
                source_sheet_id: dash_id,
                new_sheet_id: dash_dup,
                insert_position: 3,
                new_name: "Painel (2)".into(),
                include_data: true,
                id_seed: [0x33u8; 16],
            },
            "Duplicar Dashboard",
        )
        .unwrap();
        let dash2 = wb.sheet(dash_dup).unwrap();
        assert_eq!(dash2.meta.kind, SheetKind::Dashboard);
        assert_eq!(
            dash2.meta.kind_config_json.as_deref(),
            Some("{\"columns\":2}")
        );
    }
}
