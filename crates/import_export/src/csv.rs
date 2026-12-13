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

//! Importação e exportação tabular em CSV (RFC 4180).
//!
//! Como CSV é plano, a importação cria um único tipo raiz e a exportação extrai
//! apenas o bloco selecionado, listando blocos omitidos em `omitted_relations`
//! (`docs/05-persistencia-e-intercambio.md`).

use crate::ImportExportError;
use nestor_core::{
    parse_raw_for_kind, Document, FieldDef, NaiveDate, RecordId, RecordSubtree, ScalarKind, Schema,
    TypeDef, TypeId,
};
use nestor_format::{format_value, resolve_format};
use nestor_i18n::Locale;
use nestor_view::ViewCache;
use std::collections::HashMap;

#[derive(Clone, Debug)]
pub struct CsvPreview {
    pub headers: Vec<String>,
    pub inferred_kinds: Vec<ScalarKind>,
    pub row_count: usize,
    pub sample_rows: Vec<Vec<String>>,
    pub delimiter: char,
}

#[derive(Clone, Debug)]
pub struct CsvExportResult {
    pub csv_text: String,
    pub rows_exported: usize,
    /// Coleções irmãs ou filhas omitidas porque CSV não representa hierarquia arbitrária.
    pub omitted_relations: Vec<String>,
}

/// Detecta delimitador (`;` ou `,`) e gera prévia das linhas CSV.
pub fn inspect_csv(
    bytes: &[u8],
    max_bytes: usize,
    delimiter: Option<char>,
) -> Result<CsvPreview, ImportExportError> {
    if bytes.len() > max_bytes {
        return Err(ImportExportError::SizeLimitExceeded { limit: max_bytes });
    }
    let text = std::str::from_utf8(bytes)
        .map_err(|e| ImportExportError::InvalidCsv(e.to_string()))?
        .trim_start_matches('\u{feff}');
    let delim = delimiter.unwrap_or_else(|| detect_delimiter(text));
    let rows = parse_csv_rows(text, delim)?;
    if rows.is_empty() {
        return Err(ImportExportError::InvalidCsv(
            Locale::PtBr.strings().excel.err_csv_empty.clone(),
        ));
    }

    let headers = rows[0].clone();
    let data_rows = &rows[1..];
    let default_year = NaiveDate::current_system_year();
    let mut inferred_kinds = vec![ScalarKind::Text; headers.len()];

    for (col_idx, kind_slot) in inferred_kinds.iter_mut().enumerate() {
        let mut saw_num = false;
        let mut saw_date = false;
        let mut saw_bool = false;
        let mut saw_text = false;
        for row in data_rows.iter().take(500) {
            let cell = row.get(col_idx).map(String::as_str).unwrap_or("").trim();
            if cell.is_empty() {
                continue;
            }
            if !parse_raw_for_kind(cell, ScalarKind::Number, default_year).is_invalid() {
                saw_num = true;
            } else if !parse_raw_for_kind(cell, ScalarKind::Date, default_year).is_invalid() {
                saw_date = true;
            } else if !parse_raw_for_kind(cell, ScalarKind::Boolean, default_year).is_invalid() {
                saw_bool = true;
            } else {
                saw_text = true;
                break;
            }
        }
        *kind_slot = if saw_text || (saw_num as u8 + saw_date as u8 + saw_bool as u8) > 1 {
            ScalarKind::Text
        } else if saw_num {
            ScalarKind::Number
        } else if saw_date {
            ScalarKind::Date
        } else if saw_bool {
            ScalarKind::Boolean
        } else {
            ScalarKind::Text
        };
    }

    Ok(CsvPreview {
        headers,
        inferred_kinds,
        row_count: data_rows.len(),
        sample_rows: data_rows.iter().take(5).cloned().collect(),
        delimiter: delim,
    })
}

/// Importa um CSV criando um documento plano com um único tipo raiz.
pub fn import_csv_new_document(
    bytes: &[u8],
    max_bytes: usize,
    title: impl Into<String>,
    type_name: impl Into<String>,
    delimiter: Option<char>,
) -> Result<(Document, usize), ImportExportError> {
    import_csv_new_document_with_col_prefix(
        bytes,
        max_bytes,
        title,
        type_name,
        Locale::PtBr
            .strings()
            .schema_defaults
            .fallback_column_prefix
            .as_str(),
        delimiter,
    )
}

/// Importa um CSV criando um documento plano com prefixo de coluna configurável para cabeçalhos vazios.
pub fn import_csv_new_document_with_col_prefix(
    bytes: &[u8],
    max_bytes: usize,
    title: impl Into<String>,
    type_name: impl Into<String>,
    col_prefix: &str,
    delimiter: Option<char>,
) -> Result<(Document, usize), ImportExportError> {
    let preview = inspect_csv(bytes, max_bytes, delimiter)?;
    let text = std::str::from_utf8(bytes)
        .map_err(|e| ImportExportError::InvalidCsv(e.to_string()))?
        .trim_start_matches('\u{feff}');
    let rows = parse_csv_rows(text, preview.delimiter)?;

    let mut fields = Vec::with_capacity(preview.headers.len());
    for (idx, h) in preview.headers.iter().enumerate() {
        let name = if h.trim().is_empty() {
            format!("{col_prefix} {}", idx + 1)
        } else {
            h.trim().to_string()
        };
        let sk = preview
            .inferred_kinds
            .get(idx)
            .copied()
            .unwrap_or(ScalarKind::Text);
        fields.push(FieldDef::scalar(name, sk));
    }

    let root_td = TypeDef::new(type_name, fields.clone());
    let root_id = root_td.id;
    let mut types = HashMap::new();
    types.insert(root_id, root_td);
    let schema = Schema::from_types(root_id, types);

    let mut doc = Document::from_parts(title, schema);
    let default_year = NaiveDate::current_system_year();
    let mut count = 0usize;

    for (r_idx, row) in rows.into_iter().skip(1).enumerate() {
        let mut sub = RecordSubtree::new_empty(RecordId::new(), root_id);
        for (c_idx, f) in fields.iter().enumerate() {
            let raw = row.get(c_idx).map(String::as_str).unwrap_or("");
            let sk = f.scalar_kind().unwrap_or(ScalarKind::Text);
            let val = parse_raw_for_kind(raw, sk, default_year);
            if !val.is_null() {
                sub.scalar_values.insert(f.id, val);
            }
        }
        doc.insert_subtree_at(None, r_idx, sub);
        count += 1;
    }

    Ok((doc, count))
}

/// Exporta um único bloco/coleção escolhido como CSV plano, listando as relações omitidas.
///
/// Mantém a neutralização de fórmulas desligada por padrão (`[L02]`); utilize
/// `export_csv_block_with_options` para habilitá-la explicitamente.
pub fn export_csv_block(
    doc: &Document,
    cache: Option<&ViewCache>,
    target_type: TypeId,
    delimiter: char,
) -> Result<CsvExportResult, ImportExportError> {
    export_csv_block_with_options(doc, cache, target_type, delimiter, false)
}

/// Exporta um único bloco/coleção como CSV plano com opção explícita de neutralização de fórmulas.
pub fn export_csv_block_with_options(
    doc: &Document,
    cache: Option<&ViewCache>,
    target_type: TypeId,
    delimiter: char,
    neutralize_formulas: bool,
) -> Result<CsvExportResult, ImportExportError> {
    let td = doc
        .schema
        .type_def(target_type)
        .ok_or(ImportExportError::TypeNotFound)?;

    let mut omitted = Vec::new();
    for (tid, other) in &doc.schema.types {
        if *tid != target_type {
            omitted.push(other.name.clone());
        }
    }
    omitted.sort();

    let scalar_fields: Vec<&FieldDef> = td.scalar_fields().collect();
    let mut lines = Vec::new();
    let header_line: Vec<String> = scalar_fields
        .iter()
        .map(|f| {
            crate::excel_validation::csv_cell_with_options(&f.name, delimiter, neutralize_formulas)
        })
        .collect();
    lines.push(header_line.join(&delimiter.to_string()));

    let mut records_to_export = Vec::new();
    match cache {
        Some(c) => {
            for &rid in &c.visible_roots {
                collect_visible_of_type(doc, c, rid, target_type, &mut records_to_export);
            }
        }
        None => {
            for &rid in &doc.root_records {
                collect_all_of_type(doc, rid, target_type, &mut records_to_export);
            }
        }
    }

    let fallback_eval;
    let eval_ref = if cache.is_none() {
        fallback_eval = Some(nestor_formulas::EvalCache::new(doc));
        fallback_eval.as_ref()
    } else {
        None
    };

    let rows_exported = records_to_export.len();
    for rid in records_to_export {
        let Some(_rec) = doc.record(rid) else {
            continue;
        };
        // Em colunas calculadas, avalia a fórmula (ou exceção) para exportar valores
        // visíveis, nunca células vazias de `scalar_values`.
        let mut cells = Vec::with_capacity(scalar_fields.len());
        for f in &scalar_fields {
            let sk = f.scalar_kind().unwrap_or(ScalarKind::Text);
            let addr = nestor_core::CellAddress::new(rid, f.id);
            let resolved = resolve_format(doc.cell_formats.get(&addr), Some(&f.format), sk);
            let val = match cache {
                Some(c) => c.eval_cell_as_value(doc, addr),
                None => eval_ref
                    .expect("eval_ref")
                    .eval_cell(doc, &nestor_formulas::AllRecordsScope, addr, false)
                    .to_core_value(),
            };
            let txt = format_value(&val, &resolved);
            cells.push(crate::excel_validation::csv_cell_with_options(
                &txt,
                delimiter,
                neutralize_formulas,
            ));
        }
        lines.push(cells.join(&delimiter.to_string()));
    }

    Ok(CsvExportResult {
        csv_text: lines.join("\n"),
        rows_exported,
        omitted_relations: omitted,
    })
}

fn collect_visible_of_type(
    doc: &Document,
    cache: &ViewCache,
    rid: RecordId,
    target_type: TypeId,
    out: &mut Vec<RecordId>,
) {
    let Some(rec) = doc.record(rid) else {
        return;
    };
    if rec.type_id == target_type {
        out.push(rid);
        return;
    }
    if let Some(td) = doc.schema.type_def(rec.type_id) {
        for f in td.list_fields() {
            for &cid in cache.children_for(doc, rid, f.id) {
                collect_visible_of_type(doc, cache, cid, target_type, out);
            }
        }
    }
}

fn collect_all_of_type(
    doc: &Document,
    rid: RecordId,
    target_type: TypeId,
    out: &mut Vec<RecordId>,
) {
    let Some(rec) = doc.record(rid) else {
        return;
    };
    if rec.type_id == target_type {
        out.push(rid);
        return;
    }
    if let Some(td) = doc.schema.type_def(rec.type_id) {
        for f in td.list_fields() {
            for &cid in rec.children(f.id) {
                collect_all_of_type(doc, cid, target_type, out);
            }
        }
    }
}

fn detect_delimiter(text: &str) -> char {
    let first_line = text.lines().next().unwrap_or("");
    let semis = first_line.matches(';').count();
    let commas = first_line.matches(',').count();
    if semis > commas {
        ';'
    } else {
        ','
    }
}

fn parse_csv_rows(text: &str, delim: char) -> Result<Vec<Vec<String>>, ImportExportError> {
    let mut rows = Vec::new();
    let mut cur_row = Vec::new();
    let mut cur_cell = String::new();
    let mut in_quotes = false;
    let mut chars = text.chars().peekable();

    while let Some(ch) = chars.next() {
        if in_quotes {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    cur_cell.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                cur_cell.push(ch);
            }
        } else if ch == '"' && cur_cell.is_empty() {
            in_quotes = true;
        } else if ch == delim {
            cur_row.push(std::mem::take(&mut cur_cell));
        } else if ch == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            cur_row.push(std::mem::take(&mut cur_cell));
            rows.push(std::mem::take(&mut cur_row));
        } else if ch == '\n' {
            cur_row.push(std::mem::take(&mut cur_cell));
            rows.push(std::mem::take(&mut cur_row));
        } else {
            cur_cell.push(ch);
        }
    }

    if in_quotes {
        return Err(ImportExportError::InvalidCsv(
            Locale::PtBr.strings().excel.err_csv_unclosed_quote.clone(),
        ));
    }
    if !cur_cell.is_empty() || !cur_row.is_empty() {
        cur_row.push(cur_cell);
        rows.push(cur_row);
    }
    Ok(rows)
}
