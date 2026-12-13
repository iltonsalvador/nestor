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

//! Importação de planilhas Excel (`.xlsx` / `.xlsm`) via `calamine`.
//!
//! Implementa inspeção de abas, detecção do intervalo usado, cabeçalho ajustável,
//! inferência de tipos (`ScalarKind` + `NumberFormat`) e criação de novo `Document`
//! com progresso e cancelamento (`requisitos-importacao-excel.md`, Onda 1).

use crate::ImportExportError;
use calamine::{
    open_workbook, open_workbook_auto, Data, DataType, ExcelDateTime, Range, Reader, Xlsx,
};
use nestor_core::{
    parse_raw_for_kind, CellAddress, CellOverride, DataOp, DateFormat, Decimal, Document, FieldDef,
    FieldId, Format, NaiveDate, NumberFormat, Operation, RecordId, RecordSubtree, ScalarKind,
    Schema, SchemaOp, TypeDef, TypeId, Value,
};
use nestor_i18n::{fmt1, fmt2, fmt3, Locale};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// Escolha simplificada de tipo/formato exibida na etapa de colunas da importação (I11).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum ExcelColumnTypeChoice {
    GeneralText,
    Integer,
    Decimal,
    Currency,
    Percent,
    Date,
    Boolean,
}

impl ExcelColumnTypeChoice {
    #[must_use]
    pub const fn all() -> &'static [Self] {
        &[
            Self::GeneralText,
            Self::Integer,
            Self::Decimal,
            Self::Currency,
            Self::Percent,
            Self::Date,
            Self::Boolean,
        ]
    }

    #[must_use]
    pub const fn scalar_kind(self) -> ScalarKind {
        match self {
            Self::GeneralText => ScalarKind::Text,
            Self::Integer | Self::Decimal | Self::Currency | Self::Percent => ScalarKind::Number,
            Self::Date => ScalarKind::Date,
            Self::Boolean => ScalarKind::Boolean,
        }
    }

    #[must_use]
    pub fn default_format(self, currency_symbol: &str, is_en: bool) -> Format {
        let mut fmt = Format::default();
        match self {
            Self::GeneralText | Self::Boolean => {}
            Self::Integer => fmt.number_format = Some(NumberFormat::Integer),
            Self::Decimal => fmt.number_format = Some(NumberFormat::Decimal(2)),
            Self::Currency => {
                fmt.number_format = Some(NumberFormat::currency(currency_symbol, 2));
            }
            Self::Percent => fmt.number_format = Some(NumberFormat::Percent { decimals: 2 }),
            Self::Date => {
                fmt.date_format = Some(if is_en {
                    DateFormat::Iso
                } else {
                    DateFormat::PtBr
                });
            }
        }
        fmt
    }
}

/// Metadados resumidos de uma aba na pasta de trabalho (I04, I05).
#[derive(Clone, Debug)]
pub struct ExcelSheetInfo {
    pub name: String,
    pub used_rows: usize,
    pub used_cols: usize,
    pub first_row_1based: usize,
    pub first_col_1based: usize,
}

/// Configuração de uma coluna detectada na prévia da importação (I10, I11).
#[derive(Clone, Debug)]
pub struct ExcelColumnMapping {
    pub source_index: usize,
    pub source_name: String,
    pub target_name: String,
    pub choice: ExcelColumnTypeChoice,
    pub include: bool,
}

/// Prévia de uma aba selecionada antes da aplicação (I06–I08).
#[derive(Clone, Debug)]
pub struct ExcelSheetPreview {
    pub sheet_name: String,
    pub used_min_row: usize,
    pub used_min_col: usize,
    pub used_max_row: usize,
    pub used_max_col: usize,
    pub has_header: bool,
    pub header_row_1based: usize,
    pub total_data_rows: usize,
    pub columns: Vec<ExcelColumnMapping>,
    pub sample_rows: Vec<Vec<String>>,
}

/// Relatório final da importação de um arquivo novo (I18).
#[derive(Clone, Debug)]
pub struct ExcelImportReport {
    pub document: Document,
    pub rows_imported: usize,
    pub cols_imported: usize,
    pub warnings: Vec<String>,
}

/// Lista as abas de uma planilha `.xlsx` / `.xlsm`, rejeitando `.xls` legado (I02, I04).
pub fn inspect_excel_sheets(path: &Path) -> Result<Vec<ExcelSheetInfo>, ImportExportError> {
    reject_legacy_xls_if_needed(path)?;
    let mut wb = open_workbook_auto(path).map_err(map_calamine_err)?;
    let names = wb.sheet_names();
    let mut infos = Vec::with_capacity(names.len());
    for name in names {
        let range = wb
            .worksheet_range(&name)
            .map_err(|e| ImportExportError::Excel(e.to_string()))?;
        if let Some(((r0, c0), (r1, c1))) = trimmed_bounds(&range) {
            infos.push(ExcelSheetInfo {
                name,
                used_rows: r1 - r0 + 1,
                used_cols: c1 - c0 + 1,
                first_row_1based: r0 + 1,
                first_col_1based: c0 + 1,
            });
        } else {
            infos.push(ExcelSheetInfo {
                name,
                used_rows: 0,
                used_cols: 0,
                first_row_1based: 1,
                first_col_1based: 1,
            });
        }
    }
    Ok(infos)
}

/// Gera a prévia (até 50 linhas não vazias) e inferência de tipos de uma aba (I05–I14).
pub fn preview_excel_sheet(
    path: &Path,
    sheet_name: &str,
    has_header: bool,
    header_row_1based: Option<usize>,
    fallback_col_prefix: &str,
) -> Result<ExcelSheetPreview, ImportExportError> {
    reject_legacy_xls_if_needed(path)?;
    let mut wb = open_workbook_auto(path).map_err(map_calamine_err)?;
    let range = wb
        .worksheet_range(sheet_name)
        .map_err(|e| ImportExportError::Excel(e.to_string()))?;

    let Some(((r0, c0), (r1, c1))) = trimmed_bounds(&range) else {
        return Ok(ExcelSheetPreview {
            sheet_name: sheet_name.to_string(),
            used_min_row: 0,
            used_min_col: 0,
            used_max_row: 0,
            used_max_col: 0,
            has_header,
            header_row_1based: 1,
            total_data_rows: 0,
            columns: Vec::new(),
            sample_rows: Vec::new(),
        });
    };

    let effective_header_1based = header_row_1based.unwrap_or(r0 + 1).max(r0 + 1).min(r1 + 1);
    let (sr, sc) = range
        .start()
        .map_or((0usize, 0usize), |(r, c)| (r as usize, c as usize));
    let header_idx_in_range = (effective_header_1based - 1).saturating_sub(sr);
    let data_start_row = if has_header {
        header_idx_in_range + 1
    } else {
        r0.saturating_sub(sr)
    };

    let rel_c0 = c0 - sc;
    let rel_c1 = c1 - sc;
    let col_count = rel_c1 - rel_c0 + 1;

    let raw_headers: Vec<String> = (0..col_count)
        .map(|ci| {
            if !has_header {
                format!("{fallback_col_prefix} {}", ci + 1)
            } else {
                range
                    .get((header_idx_in_range, rel_c0 + ci))
                    .map(cell_to_preview_string)
                    .unwrap_or_default()
            }
        })
        .collect();
    let dedup_headers = deduplicate_headers(&raw_headers, fallback_col_prefix);

    let max_rel_r = r1 - sr;
    let mut non_empty_rows = Vec::new();
    let mut total_data_rows = 0usize;

    for rr in data_start_row..=max_rel_r {
        if row_is_empty(&range, rr, rel_c0, rel_c1) {
            continue;
        }
        total_data_rows += 1;
        if non_empty_rows.len() < 500 {
            non_empty_rows.push(rr);
        }
    }

    let columns: Vec<ExcelColumnMapping> = (0..col_count)
        .map(|ci| {
            let choice = infer_column_choice(&range, &non_empty_rows, rel_c0 + ci);
            ExcelColumnMapping {
                source_index: ci,
                source_name: raw_headers[ci].clone(),
                target_name: dedup_headers[ci].clone(),
                choice,
                include: true,
            }
        })
        .collect();

    let sample_rows: Vec<Vec<String>> = non_empty_rows
        .iter()
        .take(50)
        .map(|&rr| {
            (0..col_count)
                .map(|ci| {
                    range
                        .get((rr, rel_c0 + ci))
                        .map(cell_to_preview_string)
                        .unwrap_or_default()
                })
                .collect()
        })
        .collect();

    Ok(ExcelSheetPreview {
        sheet_name: sheet_name.to_string(),
        used_min_row: r0,
        used_min_col: c0,
        used_max_row: r1,
        used_max_col: c1,
        has_header,
        header_row_1based: effective_header_1based,
        total_data_rows,
        columns,
        sample_rows,
    })
}

/// Importa uma aba da planilha para um novo `Document` com bloco raiz único (I09–I18).
#[allow(clippy::too_many_arguments)]
pub fn import_excel_new_document(
    path: &Path,
    sheet_name: &str,
    root_block_name: &str,
    has_header: bool,
    header_row_1based: Option<usize>,
    columns: &[ExcelColumnMapping],
    currency_symbol: &str,
    is_en: bool,
    progress: &dyn Fn(usize, usize),
    cancel: &AtomicBool,
) -> Result<ExcelImportReport, ImportExportError> {
    reject_legacy_xls_if_needed(path)?;
    if cancel.load(Ordering::Relaxed) {
        return Err(ImportExportError::Cancelled);
    }

    let mut wb = open_workbook_auto(path).map_err(map_calamine_err)?;
    let range = wb
        .worksheet_range(sheet_name)
        .map_err(|e| ImportExportError::Excel(e.to_string()))?;

    let loc = Locale::from_is_en(is_en);
    let loc_s = loc.strings();
    let fallback_prefix = loc_s.schema_defaults.fallback_column_prefix.as_str();
    let title = path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(sheet_name)
        .to_string();
    let root_name = if root_block_name.trim().is_empty() {
        sheet_name.trim().to_string()
    } else {
        root_block_name.trim().to_string()
    };

    let active_cols: Vec<&ExcelColumnMapping> = columns.iter().filter(|c| c.include).collect();
    let active_names: Vec<String> = active_cols.iter().map(|c| c.target_name.clone()).collect();
    let final_names = deduplicate_headers(&active_names, fallback_prefix);

    let mut fields = Vec::with_capacity(active_cols.len());
    for (col, fname) in active_cols.iter().zip(final_names) {
        let mut f = FieldDef::scalar(fname, col.choice.scalar_kind());
        f.format = col.choice.default_format(currency_symbol, is_en);
        fields.push(f);
    }

    let root_td = TypeDef::new(root_name, fields.clone());
    let root_tid = root_td.id;
    let mut types = HashMap::new();
    types.insert(root_tid, root_td);
    let schema = Schema::from_types(root_tid, types);
    let mut doc = Document::from_parts(title, schema);

    let Some(((r0, c0), (r1, c1))) = trimmed_bounds(&range) else {
        progress(0, 0);
        return Ok(ExcelImportReport {
            document: doc,
            rows_imported: 0,
            cols_imported: fields.len(),
            warnings: Vec::new(),
        });
    };

    let (sr, sc) = range
        .start()
        .map_or((0usize, 0usize), |(r, c)| (r as usize, c as usize));
    let effective_header_1based = header_row_1based.unwrap_or(r0 + 1).max(r0 + 1).min(r1 + 1);
    let header_idx_in_range = (effective_header_1based - 1).saturating_sub(sr);
    let data_start_row = if has_header {
        header_idx_in_range + 1
    } else {
        r0.saturating_sub(sr)
    };
    let rel_c0 = c0 - sc;
    let rel_c1 = c1 - sc;
    let max_rel_r = r1 - sr;
    let total_scan = max_rel_r.saturating_sub(data_start_row) + 1;

    let default_year = NaiveDate::current_system_year();
    let mut rows_imported = 0usize;
    let mut error_cells = 0usize;
    let mut invalid_cells = 0usize;

    for (step, rr) in (data_start_row..=max_rel_r).enumerate() {
        if step % 64 == 0 {
            if cancel.load(Ordering::Relaxed) {
                return Err(ImportExportError::Cancelled);
            }
            progress(step, total_scan);
        }
        if row_is_empty(&range, rr, rel_c0, rel_c1) {
            continue;
        }
        let mut sub = RecordSubtree::new_empty(RecordId::new(), root_tid);
        for (col, fdef) in active_cols.iter().zip(&fields) {
            if let Some(cell) = range.get((rr, rel_c0 + col.source_index)) {
                if cell.is_error() {
                    error_cells += 1;
                    continue;
                }
                let val = convert_calamine_cell(cell, col.choice, default_year);
                if val.is_invalid() {
                    invalid_cells += 1;
                }
                if !val.is_null() {
                    sub.scalar_values.insert(fdef.id, val);
                }
            }
        }
        doc.insert_subtree_at(None, rows_imported, sub);
        rows_imported += 1;
    }

    progress(total_scan, total_scan);

    let ex = &loc_s.excel;
    let mut warnings = Vec::new();
    if error_cells > 0 {
        warnings.push(fmt1(&ex.warn_excel_error_cells, error_cells));
    }
    if invalid_cells > 0 {
        warnings.push(fmt1(&ex.warn_invalid_conversion_cells, invalid_cells));
    }

    Ok(ExcelImportReport {
        document: doc,
        rows_imported,
        cols_imported: fields.len(),
        warnings,
    })
}

pub(crate) fn reject_legacy_xls_if_needed(path: &Path) -> Result<(), ImportExportError> {
    if path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("xls"))
    {
        return Err(ImportExportError::UnsupportedXlsFormat);
    }
    if let Ok(meta) = std::fs::metadata(path) {
        if meta.len() > crate::MAX_IMPORT_BYTES as u64 {
            return Err(ImportExportError::SizeLimitExceeded {
                limit: crate::MAX_IMPORT_BYTES,
            });
        }
    }
    Ok(())
}

pub(crate) fn map_calamine_err(err: calamine::Error) -> ImportExportError {
    let msg = err.to_string();
    let low = msg.to_ascii_lowercase();
    if low.contains("password")
        || low.contains("encrypted")
        || low.contains("cfb") && low.contains("encrypt")
    {
        ImportExportError::PasswordProtected
    } else if matches!(err, calamine::Error::Xls(_)) {
        ImportExportError::UnsupportedXlsFormat
    } else {
        ImportExportError::Excel(msg)
    }
}

/// Calcula limites mínimos/máximos `(r0, c0), (r1, c1)` ignorando bordas totalmente vazias (I05).
pub(crate) fn trimmed_bounds(range: &Range<Data>) -> Option<((usize, usize), (usize, usize))> {
    let (sr_u32, sc_u32) = range.start()?;
    let sr = sr_u32 as usize;
    let sc = sc_u32 as usize;
    let (h, w) = range.get_size();
    if h == 0 || w == 0 {
        return None;
    }
    let mut min_r = usize::MAX;
    let mut max_r = 0usize;
    let mut min_c = usize::MAX;
    let mut max_c = 0usize;
    let mut found = false;

    for r in 0..h {
        for c in 0..w {
            if let Some(cell) = range.get((r, c)) {
                if !is_cell_blank(cell) {
                    found = true;
                    min_r = min_r.min(sr + r);
                    max_r = max_r.max(sr + r);
                    min_c = min_c.min(sc + c);
                    max_c = max_c.max(sc + c);
                }
            }
        }
    }

    if found {
        Some(((min_r, min_c), (max_r, max_c)))
    } else {
        None
    }
}

fn is_cell_blank(cell: &Data) -> bool {
    match cell {
        Data::Empty => true,
        Data::String(s) => s.trim().is_empty(),
        _ => false,
    }
}

pub(crate) fn row_is_empty(
    range: &Range<Data>,
    rel_r: usize,
    rel_c0: usize,
    rel_c1: usize,
) -> bool {
    for rel_c in rel_c0..=rel_c1 {
        if let Some(cell) = range.get((rel_r, rel_c)) {
            if !is_cell_blank(cell) {
                return false;
            }
        }
    }
    true
}

pub(crate) fn cell_to_preview_string(cell: &Data) -> String {
    match cell {
        Data::Empty => String::new(),
        Data::String(s) => s.clone(),
        Data::Int(i) => i.to_string(),
        Data::Float(f) => format_clean_float(*f),
        Data::Bool(b) => if *b { "true" } else { "false" }.to_string(),
        Data::DateTime(dt) => format_excel_datetime(dt),
        Data::DateTimeIso(s) | Data::DurationIso(s) => s.clone(),
        Data::Error(e) => format!("#ERR({e:?})"),
    }
}

fn format_clean_float(f: f64) -> String {
    if !f.is_finite() {
        return String::new();
    }
    Decimal::from_f64_checked(f)
        .map(Decimal::to_string_canonical)
        .unwrap_or_else(|_| f.to_string())
}

fn format_excel_datetime(dt: &ExcelDateTime) -> String {
    if dt.is_duration() {
        let secs = (dt.as_f64() * 86_400.0).round() as i64;
        return nestor_core::format_duration_hms(secs);
    }
    if dt.as_f64() >= 0.0 && dt.as_f64() < 1.0 {
        let (_, _, _, h, m, s, _) = dt.to_ymd_hms_milli();
        let secs = u32::from(h) * 3600 + u32::from(m) * 60 + u32::from(s);
        return nestor_core::format_time_hms(secs);
    }
    let (y, mo, d, h, m, s, _) = dt.to_ymd_hms_milli();
    if let Ok(nd) = NaiveDate::from_ymd(i32::from(y), mo, d) {
        let secs = u32::from(h) * 3600 + u32::from(m) * 60 + u32::from(s);
        if secs == 0 {
            return nd.format_pt_br();
        }
        return format!(
            "{} {}",
            nd.format_pt_br(),
            nestor_core::format_time_hms(secs)
        );
    }
    format_clean_float(dt.as_f64())
}

pub(crate) fn infer_column_choice(
    range: &Range<Data>,
    rows: &[usize],
    rel_c: usize,
) -> ExcelColumnTypeChoice {
    let mut saw_int = false;
    let mut saw_decimal = false;
    let mut saw_date = false;
    let mut saw_bool = false;
    let mut saw_text = false;
    let default_year = NaiveDate::current_system_year();

    for &rr in rows {
        let Some(cell) = range.get((rr, rel_c)) else {
            continue;
        };
        if is_cell_blank(cell) || cell.is_error() {
            continue;
        }
        match cell {
            Data::Int(_) => saw_int = true,
            Data::Float(f) => {
                if f.fract().abs() < 1e-12 {
                    saw_int = true;
                } else {
                    saw_decimal = true;
                }
            }
            Data::Bool(_) => saw_bool = true,
            Data::DateTime(_) | Data::DateTimeIso(_) | Data::DurationIso(_) => saw_date = true,
            Data::String(s) => {
                let trimmed = s.trim();
                let parsed_num = parse_raw_for_kind(trimmed, ScalarKind::Number, default_year);
                let parsed_date = parse_raw_for_kind(trimmed, ScalarKind::Date, default_year);
                if !parsed_num.is_invalid() && trimmed.chars().any(|c| c.is_ascii_digit()) {
                    if let Value::Number(d) = parsed_num {
                        if d.scale() == 0 {
                            saw_int = true;
                        } else {
                            saw_decimal = true;
                        }
                    }
                } else if !parsed_date.is_invalid() {
                    saw_date = true;
                } else if matches!(
                    trimmed.to_lowercase().as_str(),
                    "true"
                        | "false"
                        | "sim"
                        | "não"
                        | "nao"
                        | "yes"
                        | "no"
                        | "verdadeiro"
                        | "falso"
                ) {
                    saw_bool = true;
                } else {
                    saw_text = true;
                    break;
                }
            }
            Data::Empty | Data::Error(_) => {}
        }
    }

    let kind_count = (saw_int || saw_decimal) as u8 + saw_date as u8 + saw_bool as u8;
    if saw_text || kind_count > 1 {
        ExcelColumnTypeChoice::GeneralText
    } else if saw_decimal {
        ExcelColumnTypeChoice::Decimal
    } else if saw_int {
        ExcelColumnTypeChoice::Integer
    } else if saw_date {
        ExcelColumnTypeChoice::Date
    } else if saw_bool {
        ExcelColumnTypeChoice::Boolean
    } else {
        ExcelColumnTypeChoice::GeneralText
    }
}

pub(crate) fn convert_calamine_cell(
    cell: &Data,
    choice: ExcelColumnTypeChoice,
    default_year: i32,
) -> Value {
    let target = choice.scalar_kind();
    match (cell, target) {
        (Data::Empty | Data::Error(_), _) => Value::Null,
        (Data::String(s), _) => {
            if choice == ExcelColumnTypeChoice::Percent {
                let fmt = Format {
                    number_format: Some(NumberFormat::Percent { decimals: 2 }),
                    ..Format::default()
                };
                nestor_format::parse_user_input_with_format(s, target, Some(&fmt), default_year)
            } else {
                parse_raw_for_kind(s, target, default_year)
            }
        }
        (Data::Int(i), ScalarKind::Number) => Value::Number(Decimal::from_i64(*i)),
        (Data::Float(f), ScalarKind::Number) => Decimal::from_f64_checked(*f)
            .map(Value::Number)
            .unwrap_or_else(|_| Value::Invalid {
                raw: format_clean_float(*f),
                target,
            }),
        (Data::Bool(b), ScalarKind::Number) => Value::Number(Decimal::from_i64(i64::from(*b))),
        (Data::Int(i), ScalarKind::Text) => Value::Text(i.to_string()),
        (Data::Float(f), ScalarKind::Text) => Value::Text(format_clean_float(*f)),
        (Data::Bool(b), ScalarKind::Text) => {
            let fmt_s = &Locale::PtBr.strings().format;
            Value::Text(
                if *b {
                    &fmt_s.yes_label
                } else {
                    &fmt_s.no_label
                }
                .clone(),
            )
        }
        (Data::Bool(b), ScalarKind::Boolean) => Value::Boolean(*b),
        (Data::Int(i), ScalarKind::Boolean) => match *i {
            0 => Value::Boolean(false),
            1 => Value::Boolean(true),
            other => Value::Invalid {
                raw: other.to_string(),
                target,
            },
        },
        (Data::DateTime(dt), ScalarKind::Date) => excel_dt_to_value(dt),
        (Data::DateTime(dt), ScalarKind::Text) => Value::Text(format_excel_datetime(dt)),
        (Data::DateTimeIso(s) | Data::DurationIso(s), ScalarKind::Date) => {
            parse_raw_for_kind(s, ScalarKind::Date, default_year)
        }
        (Data::DateTimeIso(s) | Data::DurationIso(s), ScalarKind::Text) => Value::Text(s.clone()),
        (other, _) => {
            let raw = cell_to_preview_string(other);
            parse_raw_for_kind(&raw, target, default_year)
        }
    }
}

fn excel_dt_to_value(dt: &ExcelDateTime) -> Value {
    if dt.is_duration() {
        let secs = (dt.as_f64() * 86_400.0).round() as i64;
        return Value::Duration(secs);
    }
    if dt.as_f64() >= 0.0 && dt.as_f64() < 1.0 {
        let (_, _, _, h, m, s, _) = dt.to_ymd_hms_milli();
        let secs = u32::from(h) * 3600 + u32::from(m) * 60 + u32::from(s);
        return Value::Time(secs);
    }
    let (y, mo, d, h, m, s, _) = dt.to_ymd_hms_milli();
    if let Ok(nd) = NaiveDate::from_ymd(i32::from(y), mo, d) {
        let secs = u32::from(h) * 3600 + u32::from(m) * 60 + u32::from(s);
        if secs == 0 {
            return Value::Date(nd);
        }
        return Value::DateTime {
            date: nd,
            seconds: secs,
        };
    }
    Value::Invalid {
        raw: format_excel_datetime(dt),
        target: ScalarKind::Date,
    }
}

/// Gera nomes únicos e não vazios para cabeçalhos da planilha (`Coluna N`, `Nome 2`, I10).
#[must_use]
pub fn deduplicate_headers(raw_names: &[String], fallback_prefix: &str) -> Vec<String> {
    let mut used: HashSet<String> = HashSet::new();
    let mut out = Vec::with_capacity(raw_names.len());
    for (idx, raw) in raw_names.iter().enumerate() {
        let base = if raw.trim().is_empty() {
            format!("{fallback_prefix} {}", idx + 1)
        } else {
            raw.trim().to_string()
        };
        let mut candidate = base.clone();
        let mut suffix = 2usize;
        while !used.insert(candidate.to_lowercase()) {
            candidate = format!("{base} {suffix}");
            suffix += 1;
        }
        out.push(candidate);
    }
    out
}

/// Normaliza nome de coluna para mapeamento automático ignorando maiúsculas, acentos e espaços (I22).
#[must_use]
pub fn normalize_match_name(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut last_space = true;
    for ch in s.trim().chars() {
        let folded = match ch {
            'á' | 'à' | 'â' | 'ã' | 'ä' | 'å' | 'Á' | 'À' | 'Â' | 'Ã' | 'Ä' | 'Å' => {
                'a'
            }
            'é' | 'è' | 'ê' | 'ë' | 'É' | 'È' | 'Ê' | 'Ë' => 'e',
            'í' | 'ì' | 'î' | 'ï' | 'Í' | 'Ì' | 'Î' | 'Ï' => 'i',
            'ó' | 'ò' | 'ô' | 'õ' | 'ö' | 'Ó' | 'Ò' | 'Ô' | 'Õ' | 'Ö' => 'o',
            'ú' | 'ù' | 'û' | 'ü' | 'Ú' | 'Ù' | 'Û' | 'Ü' => 'u',
            'ç' | 'Ç' => 'c',
            'ñ' | 'Ñ' => 'n',
            _ => ch.to_ascii_lowercase(),
        };
        if folded.is_whitespace() || folded == '_' || folded == '-' {
            if !last_space {
                out.push(' ');
                last_space = true;
            }
        } else {
            out.push(folded);
            last_space = false;
        }
    }
    out.trim().to_string()
}

/// Destino de cada coluna da planilha no modo Incrementar (I21).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum AppendColumnAction {
    MapToExisting(FieldId),
    CreateNewColumn,
    Ignore,
}

/// Política para células/colunas com fórmula durante a importação (I107–I110).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Default)]
pub enum FormulaImportPolicy {
    #[default]
    KeepFormula,
    ReplaceWithValue,
}

/// Posição de inserção no bloco alvo no modo Incrementar (I26).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Default)]
pub enum InsertPosition {
    #[default]
    EndOfBlock,
    AfterRecord(RecordId),
}

/// Estado de mapeamento de uma coluna no modo Incrementar (I21–I23, I107–I118).
#[derive(Clone, Debug)]
pub struct AppendImportColumn {
    pub source_index: usize,
    pub source_name: String,
    pub target_name: String,
    pub choice: ExcelColumnTypeChoice,
    pub include: bool,
    pub action: AppendColumnAction,
    pub formula_policy: FormulaImportPolicy,
}

/// Configuração completa para executar ou pré-visualizar o modo Incrementar (I19–I33).
#[derive(Clone, Debug)]
pub struct AppendImportSpec {
    pub sheet_name: String,
    pub has_header: bool,
    pub header_row_1based: Option<usize>,
    pub target_type: TypeId,
    pub parent_id: Option<RecordId>,
    pub position: InsertPosition,
    pub replace_all_formulas: bool,
    pub currency_symbol: String,
    pub is_en: bool,
    pub columns: Vec<AppendImportColumn>,
}

/// Resultado compilado pronto para aplicar como um único `Operation::Batch` (I28–I31).
#[derive(Clone, Debug)]
pub struct AppendImportOutcome {
    pub operations: Vec<Operation>,
    pub inserted_record_ids: Vec<RecordId>,
    pub created_column_count: usize,
    pub invalid_cell_count: usize,
    pub error_cell_count: usize,
    pub replaced_formula_count: usize,
    pub warnings: Vec<String>,
}

/// Tipo de origem dentro de uma pasta Excel (Onda 3, I34–I36).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum ExcelSourceKind {
    Sheet,
    Table,
}

/// Identificador estável de uma aba ou objeto tabela (`ListObject`) (I34–I36).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ExcelSourceRef {
    pub kind: ExcelSourceKind,
    pub sheet_name: String,
    pub table_name: Option<String>,
    pub display_name: String,
}

impl ExcelSourceRef {
    #[must_use]
    pub fn sheet(name: impl Into<String>) -> Self {
        let s = name.into();
        Self {
            kind: ExcelSourceKind::Sheet,
            sheet_name: s.clone(),
            table_name: None,
            display_name: s,
        }
    }

    #[must_use]
    pub fn table(sheet_name: impl Into<String>, table_name: impl Into<String>) -> Self {
        let s = sheet_name.into();
        let t = table_name.into();
        Self {
            kind: ExcelSourceKind::Table,
            sheet_name: s,
            table_name: Some(t.clone()),
            display_name: t,
        }
    }
}

/// Metadados resumidos de uma origem (aba ou objeto tabela `ListObject`) (I34–I36).
#[derive(Clone, Debug)]
pub struct ExcelSourceInfo {
    pub source: ExcelSourceRef,
    pub used_rows: usize,
    pub used_cols: usize,
    pub first_row_1based: usize,
    pub first_col_1based: usize,
}

/// Política para linhas filhas cujo pai não existe no arquivo importado (I44).
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum OrphanPolicy {
    #[default]
    CreateEmptyParent,
    Ignore,
    Error,
}

/// Papel hierárquico de cada origem em importação multitabela (I38, I46).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MultiSourceRole {
    /// Bloco raiz único do documento (`Schema::root_type`, I46).
    Root,
    /// Bloco filho de outra origem na mesma importação (índice em `specs`, I38, I42).
    ChildOfImported { parent_source_idx: usize },
    /// Bloco filho de um bloco já existente no documento atual (somente em Incrementar, I38, I47).
    ChildOfExisting {
        target_type: TypeId,
        parent_type: Option<TypeId>,
    },
}

/// Especificação por origem em importação multitabela (`I34`–`I47`).
#[derive(Clone, Debug)]
pub struct MultiSourceSpec {
    pub source: ExcelSourceRef,
    pub block_name: String,
    pub has_header: bool,
    pub header_row_1based: Option<usize>,
    pub role: MultiSourceRole,
    pub columns: Vec<ExcelColumnMapping>,
    pub existing_target_type: Option<TypeId>,
    pub append_columns: Vec<AppendImportColumn>,
    /// Índice da coluna nesta origem usada para vincular ao pai (`source_index`, I39–I41).
    pub link_source_col_idx: Option<usize>,
    /// Índice da coluna-chave na origem pai (`source_index`, I39).
    pub parent_key_col_idx: Option<usize>,
    /// Se verdadeiro e `link_source_col_idx` não encontrar correspondência válida, importa-a como dado (I41).
    pub keep_unmatched_link_as_data: bool,
    pub orphan_policy: OrphanPolicy,
}

/// Resumo de validação da coluna de ligação entre origem filha e origem pai (I40, I41, I44).
#[derive(Clone, Debug, Default)]
pub struct LinkValidationSummary {
    pub total_child_rows: usize,
    pub matched_rows: usize,
    pub orphan_rows: usize,
    pub empty_link_rows: usize,
    pub parent_key_available: bool,
}

/// Chaves normalizadas por coluna de uma origem carregada em memória (`I40`).
#[derive(Clone, Debug, Default)]
pub struct SourceLinkColumns {
    pub total_rows: usize,
    pub col_keys: Vec<Vec<String>>,
}

/// Índice em memória das chaves de ligação de múltiplas origens (`I40`, `I41`, `I44`).
///
/// Evita reabrir a pasta `.xlsx`/`.xlsm` a cada redesenho da interface e usa `HashSet`
/// em cache para validar ligações pai/filho em tempo linear.
#[derive(Clone, Debug, Default)]
pub struct MultiSourceLinkIndex {
    sources: Vec<SourceLinkColumns>,
    parent_key_sets: HashMap<(usize, usize), Arc<HashSet<String>>>,
}

impl MultiSourceLinkIndex {
    pub fn clear(&mut self) {
        self.sources.clear();
        self.parent_key_sets.clear();
    }

    #[must_use]
    pub fn source_count(&self) -> usize {
        self.sources.len()
    }

    pub fn parent_key_set(
        &mut self,
        source_idx: usize,
        col_idx: usize,
    ) -> Option<Arc<HashSet<String>>> {
        if let Some(existing) = self.parent_key_sets.get(&(source_idx, col_idx)) {
            return Some(Arc::clone(existing));
        }
        let col = self.sources.get(source_idx)?.col_keys.get(col_idx)?;
        let set: HashSet<String> = col.iter().filter(|k| !k.is_empty()).cloned().collect();
        let arc = Arc::new(set);
        self.parent_key_sets
            .insert((source_idx, col_idx), Arc::clone(&arc));
        Some(arc)
    }
}

/// Resultado de incremento multitabela (I47).
#[derive(Clone, Debug)]
pub struct MultiAppendOutcome {
    pub operations: Vec<Operation>,
    pub inserted_record_ids: Vec<RecordId>,
    pub inserted_by_block: Vec<(String, usize)>,
    pub created_column_count: usize,
    pub warnings: Vec<String>,
}

/// Monta mapeamentos iniciais para Incrementar cruzando nomes da prévia com o bloco destino (I22, I107–I108).
#[must_use]
pub fn build_append_mappings(
    doc: &Document,
    target_type: TypeId,
    preview_cols: &[ExcelColumnMapping],
) -> Vec<AppendImportColumn> {
    let mut existing_norm: Vec<(String, FieldId, ScalarKind, bool)> = Vec::new();
    if let Some(td) = doc.schema.type_def(target_type) {
        for f in td.scalar_fields() {
            if let Some(sk) = f.scalar_kind() {
                existing_norm.push((normalize_match_name(&f.name), f.id, sk, f.is_calculated()));
            }
        }
    }

    let mut used_fids = HashSet::new();
    preview_cols
        .iter()
        .map(|col| {
            let norm_src = normalize_match_name(&col.target_name);
            let matched = existing_norm.iter().find(|(nm, fid, _, _)| {
                !norm_src.is_empty() && *nm == norm_src && !used_fids.contains(fid)
            });
            let action = if let Some((_, fid, _, _)) = matched {
                used_fids.insert(*fid);
                AppendColumnAction::MapToExisting(*fid)
            } else {
                AppendColumnAction::CreateNewColumn
            };
            AppendImportColumn {
                source_index: col.source_index,
                source_name: col.source_name.clone(),
                target_name: col.target_name.clone(),
                choice: col.choice,
                include: col.include,
                action,
                formula_policy: FormulaImportPolicy::KeepFormula,
            }
        })
        .collect()
}

/// Verifica se o campo destino é calculado (fórmula de coluna) ou misto (células com fórmula própria, I107–I108).
#[must_use]
pub fn inspect_target_field_formula_kind(doc: &Document, field_id: FieldId) -> (bool, bool) {
    let is_calc_col = doc
        .schema
        .find_field(field_id)
        .is_some_and(|(_, f)| f.is_calculated());
    let has_cell_formula = doc
        .cell_overrides
        .iter()
        .any(|(addr, ovr)| addr.field_id == field_id && matches!(ovr, CellOverride::Formula(_)));
    (is_calc_col, !is_calc_col && has_cell_formula)
}

/// Parâmetros para contar valores possivelmente duplicados antes do modo Incrementar (I30).
#[derive(Clone, Copy, Debug)]
pub struct AppendDuplicateCheck<'a> {
    pub doc: &'a Document,
    pub path: &'a Path,
    pub sheet_name: &'a str,
    pub has_header: bool,
    pub header_row_1based: Option<usize>,
    pub source_col_index: usize,
    pub target_type: TypeId,
    pub target_field: FieldId,
    pub choice: ExcelColumnTypeChoice,
}

/// Conta duplicados entre os valores da planilha e os registros atuais no bloco (I30).
#[must_use]
pub fn count_append_key_duplicates(req: &AppendDuplicateCheck<'_>) -> usize {
    let Ok(mut wb) = open_workbook_auto(req.path) else {
        return 0;
    };
    let Ok(range) = wb.worksheet_range(req.sheet_name) else {
        return 0;
    };
    let Some(((r0, c0), (r1, c1))) = trimmed_bounds(&range) else {
        return 0;
    };
    let (sr, sc) = range
        .start()
        .map_or((0usize, 0usize), |(r, c)| (r as usize, c as usize));
    let effective_header_1based = req
        .header_row_1based
        .unwrap_or(r0 + 1)
        .max(r0 + 1)
        .min(r1 + 1);
    let header_idx_in_range = (effective_header_1based - 1).saturating_sub(sr);
    let data_start_row = if req.has_header {
        header_idx_in_range + 1
    } else {
        r0.saturating_sub(sr)
    };
    let rel_c0 = c0 - sc;
    let rel_c1 = c1 - sc;
    let max_rel_r = r1 - sr;
    let default_year = NaiveDate::current_system_year();

    let existing_keys: HashSet<String> = req
        .doc
        .iter_records()
        .filter(|r| r.type_id == req.target_type)
        .map(|r| {
            r.get_scalar(req.target_field)
                .to_raw_string()
                .trim()
                .to_lowercase()
        })
        .filter(|s| !s.is_empty())
        .collect();
    if existing_keys.is_empty() {
        return 0;
    }

    let mut dup_count = 0usize;
    let mut seen_sheet = HashSet::new();
    for rr in data_start_row..=max_rel_r {
        if row_is_empty(&range, rr, rel_c0, rel_c1) {
            continue;
        }
        if let Some(cell) = range.get((rr, rel_c0 + req.source_col_index)) {
            if cell.is_error() {
                continue;
            }
            let val = convert_calamine_cell(cell, req.choice, default_year);
            let k = val.to_raw_string().trim().to_lowercase();
            if !k.is_empty() && (existing_keys.contains(&k) || !seen_sheet.insert(k)) {
                dup_count += 1;
            }
        }
    }
    dup_count
}

/// Constrói o lote atômico de operações para o modo Incrementar (I19–I32, I107–I118).
pub fn build_append_import_plan(
    doc: &Document,
    path: &Path,
    spec: &AppendImportSpec,
    progress: &dyn Fn(usize, usize),
    cancel: &AtomicBool,
) -> Result<AppendImportOutcome, ImportExportError> {
    reject_legacy_xls_if_needed(path)?;
    if cancel.load(Ordering::Relaxed) {
        return Err(ImportExportError::Cancelled);
    }
    let Some(td) = doc.schema.type_def(spec.target_type) else {
        return Err(ImportExportError::TypeNotFound);
    };
    let collection_field = doc
        .schema
        .parent_of_type(spec.target_type)
        .map(|(_, fid)| fid);
    let loc_s = Locale::from_is_en(spec.is_en).strings();
    let ex = &loc_s.excel;
    if collection_field.is_some() && spec.parent_id.is_none() {
        return Err(ImportExportError::Excel(ex.err_select_parent_first.clone()));
    }

    let mut wb = open_workbook_auto(path).map_err(map_calamine_err)?;
    let range = wb
        .worksheet_range(&spec.sheet_name)
        .map_err(|e| ImportExportError::Excel(e.to_string()))?;

    let mut ops: Vec<Operation> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    if spec.columns.len() > 100 {
        warnings.push(fmt1(&ex.warn_many_columns_scroll, spec.columns.len()));
    }

    let mut existing_names_lower: HashSet<String> = td
        .scalar_fields()
        .map(|f| f.name.trim().to_lowercase())
        .collect();
    let mut insert_col_idx = td.fields.len();

    enum ResolvedTarget {
        Existing {
            field_id: FieldId,
            kind: ScalarKind,
            is_calc: bool,
            replace_formula: bool,
            choice: ExcelColumnTypeChoice,
        },
        New {
            field_id: FieldId,
            choice: ExcelColumnTypeChoice,
        },
    }

    let mut mapped_sources: Vec<(usize, ResolvedTarget)> = Vec::new();
    let mut created_column_count = 0usize;

    for col in &spec.columns {
        if !col.include || col.action == AppendColumnAction::Ignore {
            continue;
        }
        match col.action {
            AppendColumnAction::Ignore => {}
            AppendColumnAction::MapToExisting(fid) => {
                if let Some(fdef) = td.field(fid) {
                    if let Some(sk) = fdef.scalar_kind() {
                        let replace = spec.replace_all_formulas
                            || col.formula_policy == FormulaImportPolicy::ReplaceWithValue;
                        let choice = match sk {
                            ScalarKind::Text => ExcelColumnTypeChoice::GeneralText,
                            ScalarKind::Number => match fdef.format.number_format {
                                Some(NumberFormat::Percent { .. }) => {
                                    ExcelColumnTypeChoice::Percent
                                }
                                _ => ExcelColumnTypeChoice::Decimal,
                            },
                            ScalarKind::Date => ExcelColumnTypeChoice::Date,
                            ScalarKind::Boolean => ExcelColumnTypeChoice::Boolean,
                        };
                        mapped_sources.push((
                            col.source_index,
                            ResolvedTarget::Existing {
                                field_id: fid,
                                kind: sk,
                                is_calc: fdef.is_calculated(),
                                replace_formula: replace,
                                choice,
                            },
                        ));
                    }
                }
            }
            AppendColumnAction::CreateNewColumn => {
                let raw_name = if col.target_name.trim().is_empty() {
                    format!(
                        "{} {}",
                        loc_s.schema_defaults.fallback_column_prefix,
                        col.source_index + 1
                    )
                } else {
                    col.target_name.trim().to_string()
                };
                let mut candidate = raw_name.clone();
                let mut suf = 2usize;
                while !existing_names_lower.insert(candidate.to_lowercase()) {
                    candidate = format!("{raw_name} {suf}");
                    suf += 1;
                }
                let mut fdef = FieldDef::scalar(candidate, col.choice.scalar_kind());
                fdef.format = col.choice.default_format(&spec.currency_symbol, spec.is_en);
                let new_fid = fdef.id;
                ops.push(Operation::Schema(SchemaOp::AddField {
                    type_id: spec.target_type,
                    field: fdef,
                    index: insert_col_idx,
                }));
                insert_col_idx += 1;
                created_column_count += 1;
                mapped_sources.push((
                    col.source_index,
                    ResolvedTarget::New {
                        field_id: new_fid,
                        choice: col.choice,
                    },
                ));
            }
        }
    }

    let Some(((r0, c0), (r1, c1))) = trimmed_bounds(&range) else {
        return Ok(AppendImportOutcome {
            operations: ops,
            inserted_record_ids: Vec::new(),
            created_column_count,
            invalid_cell_count: 0,
            error_cell_count: 0,
            replaced_formula_count: 0,
            warnings,
        });
    };

    let (sr, sc) = range
        .start()
        .map_or((0usize, 0usize), |(r, c)| (r as usize, c as usize));
    let effective_header_1based = spec
        .header_row_1based
        .unwrap_or(r0 + 1)
        .max(r0 + 1)
        .min(r1 + 1);
    let header_idx_in_range = (effective_header_1based - 1).saturating_sub(sr);
    let data_start_row = if spec.has_header {
        header_idx_in_range + 1
    } else {
        r0.saturating_sub(sr)
    };
    let rel_c0 = c0 - sc;
    let rel_c1 = c1 - sc;
    let max_rel_r = r1 - sr;
    let total_scan = max_rel_r.saturating_sub(data_start_row) + 1;

    let existing_len = match (collection_field, spec.parent_id) {
        (Some(cfid), Some(pid)) => doc.record(pid).map(|p| p.children(cfid).len()).unwrap_or(0),
        _ => doc.root_records.len(),
    };
    let mut insert_at = match spec.position {
        InsertPosition::EndOfBlock => existing_len,
        InsertPosition::AfterRecord(rid) => match (collection_field, spec.parent_id) {
            (Some(cfid), Some(pid)) => doc
                .record(pid)
                .and_then(|p| p.children(cfid).iter().position(|id| *id == rid))
                .map(|i| i + 1)
                .unwrap_or(existing_len),
            _ => doc
                .root_records
                .iter()
                .position(|id| *id == rid)
                .map(|i| i + 1)
                .unwrap_or(existing_len),
        },
    };

    let default_year = NaiveDate::current_system_year();
    let mut inserted_ids = Vec::new();
    let mut override_ops = Vec::new();
    let mut invalid_cell_count = 0usize;
    let mut error_cell_count = 0usize;
    let mut replaced_formula_count = 0usize;

    for (step, rr) in (data_start_row..=max_rel_r).enumerate() {
        if step % 64 == 0 {
            if cancel.load(Ordering::Relaxed) {
                return Err(ImportExportError::Cancelled);
            }
            progress(step, total_scan);
        }
        if row_is_empty(&range, rr, rel_c0, rel_c1) {
            continue;
        }
        let new_rid = RecordId::new();
        let mut sub = RecordSubtree::new_empty(new_rid, spec.target_type);
        for (src_idx, target) in &mapped_sources {
            let Some(cell) = range.get((rr, rel_c0 + *src_idx)) else {
                continue;
            };
            if cell.is_error() {
                error_cell_count += 1;
                continue;
            }
            match target {
                ResolvedTarget::Existing {
                    field_id,
                    kind,
                    is_calc,
                    replace_formula,
                    choice,
                } => {
                    if *is_calc && !*replace_formula {
                        // Coluna calculada mantém fórmula (I107, I111).
                        continue;
                    }
                    let val = convert_calamine_cell(cell, *choice, default_year);
                    if val.is_invalid() {
                        invalid_cell_count += 1;
                    }
                    if *is_calc {
                        if !val.is_null() {
                            replaced_formula_count += 1;
                            override_ops.push(Operation::Data(DataOp::SetCellOverride {
                                address: CellAddress::new(new_rid, *field_id),
                                override_val: CellOverride::Literal(val),
                            }));
                        }
                    } else if !val.is_null() {
                        let _ = kind;
                        sub.scalar_values.insert(*field_id, val);
                    }
                }
                ResolvedTarget::New { field_id, choice } => {
                    let val = convert_calamine_cell(cell, *choice, default_year);
                    if val.is_invalid() {
                        invalid_cell_count += 1;
                    }
                    if !val.is_null() {
                        sub.scalar_values.insert(*field_id, val);
                    }
                }
            }
        }

        let insert_op = match (collection_field, spec.parent_id) {
            (Some(cfid), Some(pid)) => Operation::Data(DataOp::InsertChildRecord {
                parent_id: pid,
                collection_field: cfid,
                record: sub,
                index: insert_at,
            }),
            _ => Operation::Data(DataOp::InsertRecord {
                record: sub,
                index: insert_at,
            }),
        };
        ops.push(insert_op);
        inserted_ids.push(new_rid);
        insert_at += 1;
    }

    ops.extend(override_ops);
    progress(total_scan, total_scan);

    if error_cell_count > 0 {
        warnings.push(fmt1(&ex.warn_excel_error_cells, error_cell_count));
    }
    if invalid_cell_count > 0 {
        warnings.push(fmt1(&ex.warn_invalid_conversion_cells, invalid_cell_count));
    }

    Ok(AppendImportOutcome {
        operations: ops,
        inserted_record_ids: inserted_ids,
        created_column_count,
        invalid_cell_count,
        error_cell_count,
        replaced_formula_count,
        warnings,
    })
}

pub(crate) struct LoadedSourceGrid {
    pub(crate) range: Range<Data>,
    pub(crate) fixed_headers: Option<Vec<String>>,
    pub(crate) r0: usize,
    pub(crate) c0: usize,
    pub(crate) r1: usize,
    pub(crate) c1: usize,
    pub(crate) sr: usize,
    pub(crate) sc: usize,
}

impl LoadedSourceGrid {
    pub(crate) fn data_start_and_headers(
        &self,
        has_header: bool,
        header_row_1based: Option<usize>,
        fallback_col_prefix: &str,
    ) -> (usize, Vec<String>, Vec<String>) {
        let rel_c0 = self.c0.saturating_sub(self.sc);
        let rel_c1 = self.c1.saturating_sub(self.sc);
        if let Some(hdrs) = &self.fixed_headers {
            let dedup = deduplicate_headers(hdrs, fallback_col_prefix);
            return (0, hdrs.clone(), dedup);
        }
        let effective_header_1based = header_row_1based
            .unwrap_or(self.r0 + 1)
            .max(self.r0 + 1)
            .min(self.r1 + 1);
        let header_idx_in_range = (effective_header_1based - 1).saturating_sub(self.sr);
        let data_start_row = if has_header {
            header_idx_in_range + 1
        } else {
            self.r0.saturating_sub(self.sr)
        };
        let col_count = rel_c1.saturating_sub(rel_c0) + 1;
        let raw_headers: Vec<String> = (0..col_count)
            .map(|ci| {
                if !has_header {
                    format!("{fallback_col_prefix} {}", ci + 1)
                } else {
                    self.range
                        .get((header_idx_in_range, rel_c0 + ci))
                        .map(cell_to_preview_string)
                        .unwrap_or_default()
                }
            })
            .collect();
        let dedup = deduplicate_headers(&raw_headers, fallback_col_prefix);
        (data_start_row, raw_headers, dedup)
    }
}

fn loaded_grid_from_range(range: Range<Data>) -> Option<LoadedSourceGrid> {
    let ((r0, c0), (r1, c1)) = trimmed_bounds(&range)?;
    let (sr, sc) = range
        .start()
        .map_or((0usize, 0usize), |(r, c)| (r as usize, c as usize));
    Some(LoadedSourceGrid {
        range,
        fixed_headers: None,
        r0,
        c0,
        r1,
        c1,
        sr,
        sc,
    })
}

#[cfg(test)]
thread_local! {
    static TEST_WORKBOOK_OPEN_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(crate) fn reset_workbook_open_calls() -> usize {
    TEST_WORKBOOK_OPEN_CALLS.with(|c| c.replace(0))
}

pub(crate) fn load_grids_single_pass(
    path: &Path,
    sources: &[ExcelSourceRef],
) -> Result<Vec<Option<LoadedSourceGrid>>, ImportExportError> {
    reject_legacy_xls_if_needed(path)?;
    if sources.is_empty() {
        return Ok(Vec::new());
    }
    #[cfg(test)]
    TEST_WORKBOOK_OPEN_CALLS.with(|c| c.set(c.get() + 1));

    if let Ok(mut xlsx) = open_workbook::<Xlsx<_>, _>(path) {
        if sources.iter().any(|s| s.kind == ExcelSourceKind::Table) {
            let _ = xlsx.load_tables();
        }
        let mut sheet_cache: HashMap<String, Range<Data>> = HashMap::new();
        let mut out = Vec::with_capacity(sources.len());
        for source in sources {
            if source.kind == ExcelSourceKind::Table {
                if let Some(tbl_name) = &source.table_name {
                    if let Ok(tbl) = xlsx.table_by_name(tbl_name) {
                        let data = tbl.data().clone();
                        let (sr, sc) = data
                            .start()
                            .map_or((0usize, 0usize), |(r, c)| (r as usize, c as usize));
                        let col_count = tbl.columns().len().max(data.width());
                        let row_count = data.height();
                        if col_count == 0 {
                            out.push(None);
                        } else {
                            out.push(Some(LoadedSourceGrid {
                                range: data,
                                fixed_headers: Some(tbl.columns().to_vec()),
                                r0: sr,
                                c0: sc,
                                r1: sr + row_count.saturating_sub(1),
                                c1: sc + col_count - 1,
                                sr,
                                sc,
                            }));
                        }
                        continue;
                    }
                }
            }
            if !sheet_cache.contains_key(&source.sheet_name) {
                let range = xlsx
                    .worksheet_range(&source.sheet_name)
                    .map_err(|e| ImportExportError::Excel(e.to_string()))?;
                sheet_cache.insert(source.sheet_name.clone(), range);
            }
            let range = sheet_cache
                .get(&source.sheet_name)
                .cloned()
                .unwrap_or_else(Range::empty);
            out.push(loaded_grid_from_range(range));
        }
        return Ok(out);
    }

    let mut wb = open_workbook_auto(path).map_err(map_calamine_err)?;
    let mut sheet_cache: HashMap<String, Range<Data>> = HashMap::new();
    let mut out = Vec::with_capacity(sources.len());
    for source in sources {
        if !sheet_cache.contains_key(&source.sheet_name) {
            let range = wb
                .worksheet_range(&source.sheet_name)
                .map_err(|e| ImportExportError::Excel(e.to_string()))?;
            sheet_cache.insert(source.sheet_name.clone(), range);
        }
        let range = sheet_cache
            .get(&source.sheet_name)
            .cloned()
            .unwrap_or_else(Range::empty);
        out.push(loaded_grid_from_range(range));
    }
    Ok(out)
}

pub(crate) fn load_source_grid(
    path: &Path,
    source: &ExcelSourceRef,
) -> Result<Option<LoadedSourceGrid>, ImportExportError> {
    let mut grids = load_grids_single_pass(path, std::slice::from_ref(source))?;
    Ok(grids.pop().flatten())
}

/// Carrega prévias e índice de chaves de ligação em uma única leitura da pasta Excel.
pub fn load_multi_source_previews_and_index(
    path: &Path,
    sources: &[ExcelSourceRef],
    has_header: bool,
    header_row_1based: Option<usize>,
    fallback_col_prefix: &str,
) -> Result<(Vec<ExcelSheetPreview>, MultiSourceLinkIndex), ImportExportError> {
    let grids = load_grids_single_pass(path, sources)?;
    let mut previews = Vec::with_capacity(sources.len());
    let mut index_sources = Vec::with_capacity(sources.len());

    for (source, grid_opt) in sources.iter().zip(grids) {
        let Some(grid) = grid_opt else {
            let sheet_name = if source.kind == ExcelSourceKind::Table {
                source.display_name.clone()
            } else {
                source.sheet_name.clone()
            };
            previews.push(ExcelSheetPreview {
                sheet_name,
                used_min_row: 0,
                used_min_col: 0,
                used_max_row: 0,
                used_max_col: 0,
                has_header: if source.kind == ExcelSourceKind::Table {
                    true
                } else {
                    has_header
                },
                header_row_1based: 1,
                total_data_rows: 0,
                columns: Vec::new(),
                sample_rows: Vec::new(),
            });
            index_sources.push(SourceLinkColumns::default());
            continue;
        };

        let effective_has_header = if source.kind == ExcelSourceKind::Table {
            true
        } else {
            has_header
        };
        let effective_hdr_opt = if source.kind == ExcelSourceKind::Table {
            None
        } else {
            header_row_1based
        };
        let (data_start_row, raw_headers, dedup_headers) = grid.data_start_and_headers(
            effective_has_header,
            effective_hdr_opt,
            fallback_col_prefix,
        );
        let rel_c0 = grid.c0.saturating_sub(grid.sc);
        let rel_c1 = grid.c1.saturating_sub(grid.sc);
        let col_count = raw_headers.len();
        let max_rel_r = grid.r1.saturating_sub(grid.sr);

        let mut non_empty_rows = Vec::new();
        let mut total_data_rows = 0usize;
        let mut col_keys: Vec<Vec<String>> = vec![Vec::new(); col_count];

        if grid.range.height() > 0 {
            for rr in data_start_row..=max_rel_r.min(grid.range.height().saturating_sub(1)) {
                if row_is_empty(&grid.range, rr, rel_c0, rel_c1) {
                    continue;
                }
                total_data_rows += 1;
                if non_empty_rows.len() < 500 {
                    non_empty_rows.push(rr);
                }
                for (ci, keys) in col_keys.iter_mut().enumerate() {
                    let k = grid
                        .range
                        .get((rr, rel_c0 + ci))
                        .map(normalized_link_key_from_cell)
                        .unwrap_or_default();
                    keys.push(k);
                }
            }
        }

        let columns = (0..col_count)
            .map(|ci| {
                let choice = infer_column_choice(&grid.range, &non_empty_rows, rel_c0 + ci);
                ExcelColumnMapping {
                    source_index: ci,
                    source_name: raw_headers[ci].clone(),
                    target_name: dedup_headers[ci].clone(),
                    choice,
                    include: true,
                }
            })
            .collect();

        let sample_rows = non_empty_rows
            .iter()
            .take(50)
            .map(|&rr| {
                (0..col_count)
                    .map(|ci| {
                        grid.range
                            .get((rr, rel_c0 + ci))
                            .map(cell_to_preview_string)
                            .unwrap_or_default()
                    })
                    .collect()
            })
            .collect();

        let (preview_sheet_name, effective_header_1based) = if source.kind == ExcelSourceKind::Table
        {
            (source.display_name.clone(), grid.r0.saturating_sub(1) + 1)
        } else {
            let eff = header_row_1based
                .unwrap_or(grid.r0 + 1)
                .max(grid.r0 + 1)
                .min(grid.r1 + 1);
            (source.sheet_name.clone(), eff)
        };

        previews.push(ExcelSheetPreview {
            sheet_name: preview_sheet_name,
            used_min_row: grid.r0,
            used_min_col: grid.c0,
            used_max_row: grid.r1,
            used_max_col: grid.c1,
            has_header: effective_has_header,
            header_row_1based: effective_header_1based,
            total_data_rows,
            columns,
            sample_rows,
        });
        index_sources.push(SourceLinkColumns {
            total_rows: total_data_rows,
            col_keys,
        });
    }

    Ok((
        previews,
        MultiSourceLinkIndex {
            sources: index_sources,
            parent_key_sets: HashMap::new(),
        },
    ))
}

/// Lista abas e objetos tabela (`ListObject`) agrupados por aba (I34–I36).
pub fn inspect_excel_sources(path: &Path) -> Result<Vec<ExcelSourceInfo>, ImportExportError> {
    reject_legacy_xls_if_needed(path)?;
    if let Ok(mut xlsx) = open_workbook::<Xlsx<_>, _>(path) {
        let _ = xlsx.load_tables();
        let names = xlsx.sheet_names();
        let mut out = Vec::new();
        for sname in names {
            let range = xlsx
                .worksheet_range(&sname)
                .map_err(|e| ImportExportError::Excel(e.to_string()))?;
            if let Some(((r0, c0), (r1, c1))) = trimmed_bounds(&range) {
                out.push(ExcelSourceInfo {
                    source: ExcelSourceRef::sheet(&sname),
                    used_rows: r1 - r0 + 1,
                    used_cols: c1 - c0 + 1,
                    first_row_1based: r0 + 1,
                    first_col_1based: c0 + 1,
                });
            } else {
                out.push(ExcelSourceInfo {
                    source: ExcelSourceRef::sheet(&sname),
                    used_rows: 0,
                    used_cols: 0,
                    first_row_1based: 1,
                    first_col_1based: 1,
                });
            }

            let tbl_names: Vec<String> = xlsx
                .table_names_in_sheet(&sname)
                .into_iter()
                .map(ToString::to_string)
                .collect();
            for tname in tbl_names {
                if let Ok(tbl) = xlsx.table_by_name(&tname) {
                    let data = tbl.data();
                    let (sr, sc) = data
                        .start()
                        .map_or((0usize, 0usize), |(r, c)| (r as usize, c as usize));
                    out.push(ExcelSourceInfo {
                        source: ExcelSourceRef::table(&sname, &tname),
                        used_rows: data.height() + 1,
                        used_cols: tbl.columns().len().max(data.width()),
                        first_row_1based: sr.saturating_sub(1) + 1,
                        first_col_1based: sc + 1,
                    });
                }
            }
        }
        return Ok(out);
    }

    let sheets = inspect_excel_sheets(path)?;
    Ok(sheets
        .into_iter()
        .map(|s| ExcelSourceInfo {
            source: ExcelSourceRef::sheet(s.name),
            used_rows: s.used_rows,
            used_cols: s.used_cols,
            first_row_1based: s.first_row_1based,
            first_col_1based: s.first_col_1based,
        })
        .collect())
}

/// Gera prévia unificada para uma aba ou objeto tabela (`ListObject`) (I05–I14, I35).
pub fn preview_excel_source(
    path: &Path,
    source: &ExcelSourceRef,
    has_header: bool,
    header_row_1based: Option<usize>,
    fallback_col_prefix: &str,
) -> Result<ExcelSheetPreview, ImportExportError> {
    if source.kind == ExcelSourceKind::Sheet {
        return preview_excel_sheet(
            path,
            &source.sheet_name,
            has_header,
            header_row_1based,
            fallback_col_prefix,
        );
    }
    let Some(grid) = load_source_grid(path, source)? else {
        return Ok(ExcelSheetPreview {
            sheet_name: source.display_name.clone(),
            used_min_row: 0,
            used_min_col: 0,
            used_max_row: 0,
            used_max_col: 0,
            has_header: true,
            header_row_1based: 1,
            total_data_rows: 0,
            columns: Vec::new(),
            sample_rows: Vec::new(),
        });
    };
    let (data_start_row, raw_headers, dedup_headers) =
        grid.data_start_and_headers(true, None, fallback_col_prefix);
    let rel_c0 = grid.c0.saturating_sub(grid.sc);
    let rel_c1 = grid.c1.saturating_sub(grid.sc);
    let col_count = raw_headers.len();
    let max_rel_r = grid.r1.saturating_sub(grid.sr);

    let mut non_empty_rows = Vec::new();
    let mut total_data_rows = 0usize;
    if grid.range.height() > 0 {
        for rr in data_start_row..=max_rel_r.min(grid.range.height().saturating_sub(1)) {
            if row_is_empty(&grid.range, rr, rel_c0, rel_c1) {
                continue;
            }
            total_data_rows += 1;
            if non_empty_rows.len() < 500 {
                non_empty_rows.push(rr);
            }
        }
    }

    let columns = (0..col_count)
        .map(|ci| {
            let choice = infer_column_choice(&grid.range, &non_empty_rows, rel_c0 + ci);
            ExcelColumnMapping {
                source_index: ci,
                source_name: raw_headers[ci].clone(),
                target_name: dedup_headers[ci].clone(),
                choice,
                include: true,
            }
        })
        .collect();

    let sample_rows = non_empty_rows
        .iter()
        .take(50)
        .map(|&rr| {
            (0..col_count)
                .map(|ci| {
                    grid.range
                        .get((rr, rel_c0 + ci))
                        .map(cell_to_preview_string)
                        .unwrap_or_default()
                })
                .collect()
        })
        .collect();

    Ok(ExcelSheetPreview {
        sheet_name: source.display_name.clone(),
        used_min_row: grid.r0,
        used_min_col: grid.c0,
        used_max_row: grid.r1,
        used_max_col: grid.c1,
        has_header: true,
        header_row_1based: grid.r0.saturating_sub(1) + 1,
        total_data_rows,
        columns,
        sample_rows,
    })
}

pub(crate) fn normalized_link_key_from_cell(cell: &Data) -> String {
    match cell {
        Data::Int(v) => v.to_string(),
        Data::Float(v) => {
            if v.fract() == 0.0 && v.is_finite() {
                format!("{:.0}", v)
            } else {
                v.to_string()
            }
        }
        Data::Bool(b) => if *b { "true" } else { "false" }.to_string(),
        _ => cell_to_preview_string(cell).trim().to_lowercase(),
    }
}

/// Remove prefixo `tb` de nomes de objetos tabela exportados pelo Nestor (`tbItensPedido` -> `itenspedido`).
fn clean_table_block_alias(spec: &MultiSourceSpec) -> String {
    let base = spec
        .source
        .table_name
        .as_deref()
        .map(|t| t.strip_prefix("tb").unwrap_or(t))
        .unwrap_or(&spec.block_name);
    normalize_match_name(base)
}

/// Sugere automaticamente relações pai/filho usando um índice já carregado em memória (`I39`, `I40`, `E42`).
pub fn suggest_multi_source_relations_with_index(
    index: &MultiSourceLinkIndex,
    specs: &mut [MultiSourceSpec],
) {
    if specs.len() <= 1 {
        return;
    }

    let source_col_sets: Vec<Vec<HashSet<&str>>> = index
        .sources
        .iter()
        .map(|src| {
            src.col_keys
                .iter()
                .map(|keys| {
                    keys.iter()
                        .filter(|k| !k.is_empty())
                        .map(String::as_str)
                        .collect()
                })
                .collect()
        })
        .collect();

    // Garante raiz na primeira origem se nenhuma estiver como Root.
    if !specs
        .iter()
        .any(|s| matches!(s.role, MultiSourceRole::Root))
    {
        specs[0].role = MultiSourceRole::Root;
    }

    let aliases: Vec<(String, String)> = specs
        .iter()
        .map(|s| {
            (
                normalize_match_name(&s.block_name),
                clean_table_block_alias(s),
            )
        })
        .collect();

    for ci in 0..specs.len() {
        if matches!(specs[ci].role, MultiSourceRole::Root) {
            continue;
        }
        // Tenta descobrir se alguma coluna de `ci` casa com o nome/alias de outra origem `pi`.
        let mut found: Option<(usize, usize, usize)> = None;
        for (pi, (alias_b, alias_t)) in aliases.iter().enumerate() {
            if pi == ci {
                continue;
            }
            for col in &specs[ci].columns {
                let cname = normalize_match_name(&col.target_name);
                if cname == *alias_b
                    || cname == *alias_t
                    || cname == format!("id {alias_b}")
                    || cname == format!("{alias_b} id")
                {
                    // Escolhe melhor coluna-chave na origem pai `pi`: preferência `uid`, `id` ou maior interseção.
                    let child_vals = source_col_sets
                        .get(ci)
                        .and_then(|v| v.get(col.source_index));
                    let mut best_pcol = 0usize;
                    let mut best_score = 0isize;
                    for pcol in &specs[pi].columns {
                        let pname = normalize_match_name(&pcol.target_name);
                        let pset = source_col_sets
                            .get(pi)
                            .and_then(|v| v.get(pcol.source_index));
                        let overlap = match (child_vals, pset) {
                            (Some(cv), Some(pv)) => cv.iter().filter(|k| pv.contains(*k)).count(),
                            _ => 0,
                        };
                        let name_bonus: isize = if pname == "uid" {
                            5
                        } else if pname == "id" || pname == "codigo" {
                            3
                        } else {
                            0
                        };
                        let score = (overlap as isize) * 10 + name_bonus;
                        if score > best_score {
                            best_score = score;
                            best_pcol = pcol.source_index;
                        }
                    }
                    if specs[pi].columns.is_empty() {
                        continue;
                    }
                    found = Some((pi, col.source_index, best_pcol));
                    break;
                }
            }
            if found.is_some() {
                break;
            }
        }
        if let Some((pi, lcol, pcol)) = found {
            specs[ci].role = MultiSourceRole::ChildOfImported {
                parent_source_idx: pi,
            };
            specs[ci].link_source_col_idx = Some(lcol);
            specs[ci].parent_key_col_idx = Some(pcol);
        }
    }
}

/// Sugere automaticamente relações pai/filho e colunas de ligação entre múltiplas origens (I39, I40, E42).
pub fn suggest_multi_source_relations(path: &Path, specs: &mut [MultiSourceSpec]) {
    if specs.len() <= 1 {
        return;
    }
    let refs: Vec<ExcelSourceRef> = specs.iter().map(|s| s.source.clone()).collect();
    let Ok(grids) = load_grids_single_pass(path, &refs) else {
        return;
    };
    let mut index_sources = Vec::with_capacity(specs.len());
    for (sp, grid_opt) in specs.iter().zip(grids) {
        let mut col_keys: Vec<Vec<String>> = vec![Vec::new(); sp.columns.len()];
        let mut total_rows = 0usize;
        if let Some(grid) = grid_opt {
            if grid.range.height() > 0 {
                let (data_start, _, _) = grid.data_start_and_headers(
                    sp.has_header,
                    sp.header_row_1based,
                    Locale::PtBr
                        .strings()
                        .schema_defaults
                        .fallback_column_prefix
                        .as_str(),
                );
                let rel_c0 = grid.c0.saturating_sub(grid.sc);
                let rel_c1 = grid.c1.saturating_sub(grid.sc);
                let max_r = grid
                    .r1
                    .saturating_sub(grid.sr)
                    .min(grid.range.height().saturating_sub(1));
                for rr in data_start..=max_r {
                    if row_is_empty(&grid.range, rr, rel_c0, rel_c1) {
                        continue;
                    }
                    total_rows += 1;
                    for (ci, keys) in col_keys.iter_mut().enumerate() {
                        let k = grid
                            .range
                            .get((rr, rel_c0 + ci))
                            .map(normalized_link_key_from_cell)
                            .unwrap_or_default();
                        keys.push(k);
                    }
                }
            }
        }
        index_sources.push(SourceLinkColumns {
            total_rows,
            col_keys,
        });
    }
    let index = MultiSourceLinkIndex {
        sources: index_sources,
        parent_key_sets: HashMap::new(),
    };
    suggest_multi_source_relations_with_index(&index, specs);
}

/// Valida a integridade da coluna de ligação usando o índice em memória (`HashSet` em cache).
#[must_use]
pub fn validate_multi_source_link_with_index(
    index: &mut MultiSourceLinkIndex,
    child_idx: usize,
    child: &MultiSourceSpec,
    parent_idx: usize,
    parent: &MultiSourceSpec,
) -> LinkValidationSummary {
    let (Some(link_ci), Some(pkey_ci)) = (child.link_source_col_idx, child.parent_key_col_idx)
    else {
        return LinkValidationSummary::default();
    };
    let parent_key_available = parent.columns.iter().any(|c| c.source_index == pkey_ci);
    let Some(parent_keys) = index.parent_key_set(parent_idx, pkey_ci) else {
        return LinkValidationSummary::default();
    };
    let Some(child_src) = index.sources.get(child_idx) else {
        return LinkValidationSummary::default();
    };

    let mut out = LinkValidationSummary {
        parent_key_available,
        ..Default::default()
    };
    if let Some(link_col) = child_src.col_keys.get(link_ci) {
        for k in link_col {
            out.total_child_rows += 1;
            if k.is_empty() {
                out.empty_link_rows += 1;
                out.orphan_rows += 1;
            } else if parent_keys.contains(k) {
                out.matched_rows += 1;
            } else {
                out.orphan_rows += 1;
            }
        }
    } else if child_src.total_rows > 0 {
        out.total_child_rows = child_src.total_rows;
        out.empty_link_rows = child_src.total_rows;
        out.orphan_rows = child_src.total_rows;
    }
    out
}

/// Valida a integridade da coluna de ligação entre origem filha e origem pai (I40, I41, I44).
#[must_use]
pub fn validate_multi_source_link(
    path: &Path,
    child: &MultiSourceSpec,
    parent: &MultiSourceSpec,
) -> LinkValidationSummary {
    let (Some(link_ci), Some(pkey_ci)) = (child.link_source_col_idx, child.parent_key_col_idx)
    else {
        return LinkValidationSummary::default();
    };
    let Ok(mut grids) =
        load_grids_single_pass(path, &[parent.source.clone(), child.source.clone()])
    else {
        return LinkValidationSummary::default();
    };
    let (Some(pgrid), Some(cgrid)) = (grids[0].take(), grids[1].take()) else {
        return LinkValidationSummary::default();
    };
    let parent_key_available = parent.columns.iter().any(|c| c.source_index == pkey_ci);

    let mut parent_keys = HashSet::new();
    if pgrid.range.height() > 0 {
        let col_fb = Locale::PtBr
            .strings()
            .schema_defaults
            .fallback_column_prefix
            .as_str();
        let (p_start, _, _) =
            pgrid.data_start_and_headers(parent.has_header, parent.header_row_1based, col_fb);
        let p_c0 = pgrid.c0.saturating_sub(pgrid.sc);
        let p_c1 = pgrid.c1.saturating_sub(pgrid.sc);
        let p_max_r = pgrid
            .r1
            .saturating_sub(pgrid.sr)
            .min(pgrid.range.height().saturating_sub(1));
        for rr in p_start..=p_max_r {
            if row_is_empty(&pgrid.range, rr, p_c0, p_c1) {
                continue;
            }
            if let Some(cell) = pgrid.range.get((rr, p_c0 + pkey_ci)) {
                let k = normalized_link_key_from_cell(cell);
                if !k.is_empty() {
                    parent_keys.insert(k);
                }
            }
        }
    }

    let mut out = LinkValidationSummary {
        parent_key_available,
        ..Default::default()
    };
    if cgrid.range.height() > 0 {
        let col_fb = Locale::PtBr
            .strings()
            .schema_defaults
            .fallback_column_prefix
            .as_str();
        let (c_start, _, _) =
            cgrid.data_start_and_headers(child.has_header, child.header_row_1based, col_fb);
        let c_c0 = cgrid.c0.saturating_sub(cgrid.sc);
        let c_c1 = cgrid.c1.saturating_sub(cgrid.sc);
        let c_max_r = cgrid
            .r1
            .saturating_sub(cgrid.sr)
            .min(cgrid.range.height().saturating_sub(1));
        for rr in c_start..=c_max_r {
            if row_is_empty(&cgrid.range, rr, c_c0, c_c1) {
                continue;
            }
            out.total_child_rows += 1;
            let k = cgrid
                .range
                .get((rr, c_c0 + link_ci))
                .map(normalized_link_key_from_cell)
                .unwrap_or_default();
            if k.is_empty() {
                out.empty_link_rows += 1;
                out.orphan_rows += 1;
            } else if parent_keys.contains(&k) {
                out.matched_rows += 1;
            } else {
                out.orphan_rows += 1;
            }
        }
    }
    out
}

/// Ordena origens topologicamente dos pais para os filhos (I42, I43).
fn topological_source_order(
    specs: &[MultiSourceSpec],
    locale: Locale,
) -> Result<Vec<usize>, ImportExportError> {
    let n = specs.len();
    let mut visited = vec![0u8; n]; // 0=unvisited, 1=visiting, 2=done
    let mut order = Vec::with_capacity(n);

    fn visit(
        idx: usize,
        specs: &[MultiSourceSpec],
        visited: &mut [u8],
        order: &mut Vec<usize>,
        locale: Locale,
    ) -> Result<(), ImportExportError> {
        match visited[idx] {
            2 => return Ok(()),
            1 => {
                return Err(ImportExportError::Excel(
                    locale.strings().excel.err_hierarchy_cycle.clone(),
                ));
            }
            _ => {}
        }
        visited[idx] = 1;
        if let MultiSourceRole::ChildOfImported { parent_source_idx } = specs[idx].role {
            if parent_source_idx < specs.len() {
                visit(parent_source_idx, specs, visited, order, locale)?;
            }
        }
        visited[idx] = 2;
        order.push(idx);
        Ok(())
    }

    for i in 0..n {
        visit(i, specs, &mut visited, &mut order, locale)?;
    }
    Ok(order)
}

/// Importa múltiplas tabelas/abas em um novo documento hierárquico com N níveis (I34–I46).
#[allow(clippy::too_many_arguments)]
pub fn import_excel_multi_new_document(
    path: &Path,
    title: &str,
    specs: &[MultiSourceSpec],
    currency_symbol: &str,
    is_en: bool,
    progress: &dyn Fn(usize, usize),
    cancel: &AtomicBool,
) -> Result<ExcelImportReport, ImportExportError> {
    let loc = Locale::from_is_en(is_en);
    let loc_s = loc.strings();
    let ex = &loc_s.excel;
    reject_legacy_xls_if_needed(path)?;
    if cancel.load(Ordering::Relaxed) {
        return Err(ImportExportError::Cancelled);
    }

    let root_indices: Vec<usize> = specs
        .iter()
        .enumerate()
        .filter_map(|(i, s)| matches!(s.role, MultiSourceRole::Root).then_some(i))
        .collect();
    if root_indices.len() != 1 {
        return Err(ImportExportError::Excel(ex.err_single_root_rule.clone()));
    }

    let order = topological_source_order(specs, loc)?;
    let root_idx = root_indices[0];
    let root_block_name = if specs[root_idx].block_name.trim().is_empty() {
        specs[root_idx].source.display_name.clone()
    } else {
        specs[root_idx].block_name.trim().to_string()
    };

    let mut schema = Schema::new_empty_with_root_name(&root_block_name);
    let mut source_type_ids: Vec<TypeId> = vec![schema.root_type; specs.len()];
    let mut source_collection_fields: Vec<Option<FieldId>> = vec![None; specs.len()];
    let mut source_parent_type: Vec<Option<TypeId>> = vec![None; specs.len()];
    let mut source_field_maps: Vec<Vec<(usize, FieldId, ExcelColumnTypeChoice)>> =
        vec![Vec::new(); specs.len()];
    let mut source_key_field: Vec<Option<FieldId>> = vec![None; specs.len()];

    // 1. Constrói tipos e colunas na ordem topológica (I41–I43).
    for &idx in &order {
        let sp = &specs[idx];
        let block_name = if sp.block_name.trim().is_empty() {
            sp.source.display_name.clone()
        } else {
            sp.block_name.trim().to_string()
        };
        let tid = if idx == root_idx {
            schema.root_type
        } else if let MultiSourceRole::ChildOfImported { parent_source_idx } = sp.role {
            let ptid = source_type_ids[parent_source_idx];
            let new_tid = TypeId::new();
            let td = TypeDef {
                id: new_tid,
                name: block_name.clone(),
                fields: Vec::new(),
            };
            let list_field = FieldDef::list(block_name.clone(), new_tid);
            let list_fid = list_field.id;
            schema.types.insert(new_tid, td);
            if let Some(ptd) = schema.type_def_mut(ptid) {
                ptd.fields.push(list_field);
            }
            source_collection_fields[idx] = Some(list_fid);
            source_parent_type[idx] = Some(ptid);
            new_tid
        } else {
            schema.root_type
        };
        source_type_ids[idx] = tid;

        let link_col_discard = if matches!(sp.role, MultiSourceRole::ChildOfImported { .. })
            && !sp.keep_unmatched_link_as_data
        {
            sp.link_source_col_idx
        } else {
            None
        };

        let mut used_names = HashSet::new();
        let mut scalar_fields = Vec::new();
        for c in sp.columns.iter().filter(|c| c.include) {
            if link_col_discard == Some(c.source_index) {
                // Descartada após ligar pai/filho (I41).
                continue;
            }
            let base = if c.target_name.trim().is_empty() {
                c.source_name.trim()
            } else {
                c.target_name.trim()
            };
            let base = if base.is_empty() {
                loc_s.schema_defaults.fallback_column_prefix.as_str()
            } else {
                base
            };
            let mut fname = base.to_string();
            let mut suffix = 2usize;
            while !used_names.insert(fname.to_lowercase()) {
                fname = format!("{base} {suffix}");
                suffix += 1;
            }
            let mut fdef = FieldDef::scalar(fname, c.choice.scalar_kind());
            fdef.format = c.choice.default_format(currency_symbol, is_en);
            let fid = fdef.id;
            scalar_fields.push(fdef);
            source_field_maps[idx].push((c.source_index, fid, c.choice));
        }

        if let Some(td) = schema.type_def_mut(tid) {
            td.fields.extend(scalar_fields);
        }
    }

    // Identifica FieldId correspondente à coluna-chave de cada origem usada como pai por algum filho (I44).
    for sp in specs {
        if let MultiSourceRole::ChildOfImported { parent_source_idx } = sp.role {
            if let Some(pkey_src_idx) = sp.parent_key_col_idx {
                if let Some((_, fid, _)) = source_field_maps[parent_source_idx]
                    .iter()
                    .find(|(si, _, _)| *si == pkey_src_idx)
                {
                    source_key_field[parent_source_idx] = Some(*fid);
                }
            }
        }
    }

    let mut doc = Document::from_parts(title, schema);
    let default_year = NaiveDate::current_system_year();
    let mut warnings = Vec::new();
    let mut total_rows_imported = 0usize;
    let mut total_cols_imported = 0usize;
    for fm in &source_field_maps {
        total_cols_imported += fm.len();
    }

    // Mapa por origem: valor normalizado da chave -> RecordId criado (I39, I42).
    let mut key_maps: Vec<HashMap<String, RecordId>> = vec![HashMap::new(); specs.len()];
    let mut first_parent_rid_by_source: Vec<Option<RecordId>> = vec![None; specs.len()];
    // Coleta quais origens pais precisam indexar suas linhas por `parent_key_col_idx`.
    let mut needed_parent_key_cols: Vec<Vec<usize>> = vec![Vec::new(); specs.len()];
    for sp in specs {
        if let MultiSourceRole::ChildOfImported { parent_source_idx } = sp.role {
            if let Some(pk) = sp.parent_key_col_idx {
                if !needed_parent_key_cols[parent_source_idx].contains(&pk) {
                    needed_parent_key_cols[parent_source_idx].push(pk);
                }
            }
        }
    }

    let source_refs: Vec<ExcelSourceRef> = specs.iter().map(|s| s.source.clone()).collect();
    let mut grids = load_grids_single_pass(path, &source_refs)?;

    let total_sources = order.len().max(1);
    for (step_s, &idx) in order.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            return Err(ImportExportError::Cancelled);
        }
        progress(step_s, total_sources);

        let sp = &specs[idx];
        let Some(grid) = grids[idx].take() else {
            continue;
        };
        if grid.range.height() == 0 {
            continue;
        }
        let (data_start, _, _) = grid.data_start_and_headers(
            sp.has_header,
            sp.header_row_1based,
            loc_s.schema_defaults.fallback_column_prefix.as_str(),
        );
        let rel_c0 = grid.c0.saturating_sub(grid.sc);
        let rel_c1 = grid.c1.saturating_sub(grid.sc);
        let max_rel_r = grid
            .r1
            .saturating_sub(grid.sr)
            .min(grid.range.height().saturating_sub(1));

        let tid = source_type_ids[idx];
        let mut ignored_orphans = 0usize;
        let mut created_empty_parents = 0usize;

        for rr in data_start..=max_rel_r {
            if row_is_empty(&grid.range, rr, rel_c0, rel_c1) {
                continue;
            }
            if cancel.load(Ordering::Relaxed) {
                return Err(ImportExportError::Cancelled);
            }

            let target_parent = match sp.role {
                MultiSourceRole::Root | MultiSourceRole::ChildOfExisting { .. } => None,
                MultiSourceRole::ChildOfImported { parent_source_idx } => {
                    let link_key = sp
                        .link_source_col_idx
                        .and_then(|lci| grid.range.get((rr, rel_c0 + lci)))
                        .map(normalized_link_key_from_cell)
                        .unwrap_or_default();
                    let raw_link_val = sp
                        .link_source_col_idx
                        .and_then(|lci| grid.range.get((rr, rel_c0 + lci)))
                        .map(cell_to_preview_string)
                        .unwrap_or_default();

                    if let Some(&pid) = (!link_key.is_empty())
                        .then(|| key_maps[parent_source_idx].get(&link_key))
                        .flatten()
                    {
                        let cfid = source_collection_fields[idx].expect("collection_field");
                        Some((pid, cfid))
                    } else {
                        match sp.orphan_policy {
                            OrphanPolicy::Error => {
                                return Err(ImportExportError::Excel(fmt3(
                                    &ex.err_orphan_row_key,
                                    grid.sr + rr + 1,
                                    &sp.block_name,
                                    &raw_link_val,
                                )));
                            }
                            OrphanPolicy::Ignore => {
                                ignored_orphans += 1;
                                continue;
                            }
                            OrphanPolicy::CreateEmptyParent => {
                                // Cria pai vazio e preenche coluna-chave do pai quando houver (I44).
                                let new_pid = RecordId::new();
                                let parent_tid = source_type_ids[parent_source_idx];
                                let mut p_sub = RecordSubtree::new_empty(new_pid, parent_tid);
                                if let Some(pk_fid) = source_key_field[parent_source_idx] {
                                    if !raw_link_val.trim().is_empty() {
                                        let kind = doc
                                            .schema
                                            .find_field(pk_fid)
                                            .and_then(|(_, f)| f.scalar_kind())
                                            .unwrap_or(ScalarKind::Text);
                                        let v = parse_raw_for_kind(
                                            raw_link_val.trim(),
                                            kind,
                                            default_year,
                                        );
                                        if !v.is_null() {
                                            p_sub.scalar_values.insert(pk_fid, v);
                                        }
                                    }
                                }
                                let p_parent = match specs[parent_source_idx].role {
                                    MultiSourceRole::ChildOfImported {
                                        parent_source_idx: gp_idx,
                                    } => {
                                        let gp_rid = ensure_first_parent_for_source(
                                            &mut doc,
                                            specs,
                                            &source_type_ids,
                                            &source_collection_fields,
                                            &mut first_parent_rid_by_source,
                                            gp_idx,
                                        );
                                        gp_rid.zip(source_collection_fields[parent_source_idx])
                                    }
                                    _ => None,
                                };
                                if specs[parent_source_idx].role != MultiSourceRole::Root
                                    && p_parent.is_none()
                                {
                                    ignored_orphans += 1;
                                    continue;
                                }
                                let p_insert_idx = match p_parent {
                                    Some((gp_rid, cfid)) => doc
                                        .record(gp_rid)
                                        .map(|r| r.children(cfid).len())
                                        .unwrap_or(0),
                                    None => doc.root_records.len(),
                                };
                                doc.insert_subtree_at(p_parent, p_insert_idx, p_sub);
                                first_parent_rid_by_source[parent_source_idx]
                                    .get_or_insert(new_pid);
                                if !link_key.is_empty() {
                                    key_maps[parent_source_idx].insert(link_key.clone(), new_pid);
                                }
                                if first_parent_rid_by_source[parent_source_idx].is_none() {
                                    first_parent_rid_by_source[parent_source_idx] = Some(new_pid);
                                }
                                created_empty_parents += 1;
                                total_rows_imported += 1;
                                let cfid = source_collection_fields[idx].expect("collection_field");
                                Some((new_pid, cfid))
                            }
                        }
                    }
                }
            };

            let rid = RecordId::new();
            let mut sub = RecordSubtree::new_empty(rid, tid);
            for &(src_col_idx, fid, choice) in &source_field_maps[idx] {
                if let Some(cell) = grid.range.get((rr, rel_c0 + src_col_idx)) {
                    if !cell.is_error() {
                        let val = convert_calamine_cell(cell, choice, default_year);
                        if !val.is_null() {
                            sub.scalar_values.insert(fid, val);
                        }
                    }
                }
            }
            for &pk_col_idx in &needed_parent_key_cols[idx] {
                if let Some(cell) = grid.range.get((rr, rel_c0 + pk_col_idx)) {
                    let k = normalized_link_key_from_cell(cell);
                    if !k.is_empty() {
                        key_maps[idx].entry(k).or_insert(rid);
                    }
                }
            }

            let insert_idx = match target_parent {
                Some((pid, cfid)) => doc.record(pid).map(|r| r.children(cfid).len()).unwrap_or(0),
                None => doc.root_records.len(),
            };
            doc.insert_subtree_at(target_parent, insert_idx, sub);
            if first_parent_rid_by_source[idx].is_none() {
                first_parent_rid_by_source[idx] = Some(rid);
            }
            total_rows_imported += 1;
        }

        if ignored_orphans > 0 {
            warnings.push(fmt2(
                &ex.warn_orphans_ignored,
                &sp.block_name,
                ignored_orphans,
            ));
        }
        if created_empty_parents > 0 {
            warnings.push(fmt2(
                &ex.warn_empty_parents_created,
                &sp.block_name,
                created_empty_parents,
            ));
        }
    }

    progress(total_sources, total_sources);
    Ok(ExcelImportReport {
        document: doc,
        rows_imported: total_rows_imported,
        cols_imported: total_cols_imported,
        warnings,
    })
}

fn ensure_first_parent_for_source(
    doc: &mut Document,
    specs: &[MultiSourceSpec],
    source_type_ids: &[TypeId],
    source_collection_fields: &[Option<FieldId>],
    first_parent_rid_by_source: &mut [Option<RecordId>],
    src_idx: usize,
) -> Option<RecordId> {
    if let Some(existing) = first_parent_rid_by_source[src_idx] {
        return Some(existing);
    }
    let parent_opt = match specs[src_idx].role {
        MultiSourceRole::Root => None,
        MultiSourceRole::ChildOfImported { parent_source_idx } => {
            let pid = ensure_first_parent_for_source(
                doc,
                specs,
                source_type_ids,
                source_collection_fields,
                first_parent_rid_by_source,
                parent_source_idx,
            )?;
            let cfid = source_collection_fields[src_idx]?;
            Some((pid, cfid))
        }
        MultiSourceRole::ChildOfExisting { .. } => return None,
    };
    let rid = RecordId::new();
    let tid = source_type_ids[src_idx];
    let sub = RecordSubtree::new_empty(rid, tid);
    let idx = match parent_opt {
        Some((pid, cfid)) => doc.record(pid).map(|r| r.children(cfid).len()).unwrap_or(0),
        None => doc.root_records.len(),
    };
    doc.insert_subtree_at(parent_opt, idx, sub);
    first_parent_rid_by_source[src_idx] = Some(rid);
    Some(rid)
}

/// Constrói lote atômico de incremento para múltiplas origens no documento atual (I28, I29, I47).
#[allow(clippy::too_many_arguments)]
pub fn build_multi_append_import_plan(
    doc: &Document,
    path: &Path,
    specs: &[MultiSourceSpec],
    selected_root_parent: Option<RecordId>,
    currency_symbol: &str,
    is_en: bool,
    progress: &dyn Fn(usize, usize),
    cancel: &AtomicBool,
) -> Result<MultiAppendOutcome, ImportExportError> {
    let loc = Locale::from_is_en(is_en);
    let loc_s = loc.strings();
    let ex = &loc_s.excel;
    reject_legacy_xls_if_needed(path)?;
    if cancel.load(Ordering::Relaxed) {
        return Err(ImportExportError::Cancelled);
    }

    let order = topological_source_order(specs, loc)?;
    let mut ops = Vec::new();
    let mut override_ops = Vec::new();
    let mut inserted_ids = Vec::new();
    let mut inserted_by_block = Vec::new();
    let mut created_column_count = 0usize;
    let mut warnings = Vec::new();

    // Índice de registros existentes + recém-inseridos por `source_idx` -> chave normalizada -> RecordId.
    let mut key_maps: Vec<HashMap<String, RecordId>> = vec![HashMap::new(); specs.len()];
    let mut source_target_types: Vec<TypeId> = vec![doc.schema.root_type; specs.len()];
    for (i, sp) in specs.iter().enumerate() {
        let fallback_tid = match sp.role {
            MultiSourceRole::ChildOfExisting { target_type, .. } => target_type,
            _ => doc.schema.root_type,
        };
        source_target_types[i] = sp.existing_target_type.unwrap_or(fallback_tid);
    }

    let source_refs: Vec<ExcelSourceRef> = specs.iter().map(|s| s.source.clone()).collect();
    let mut grids = load_grids_single_pass(path, &source_refs)?;

    let total_sources = order.len().max(1);
    let default_year = NaiveDate::current_system_year();

    for (step_s, &idx) in order.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            return Err(ImportExportError::Cancelled);
        }
        progress(step_s, total_sources);
        let sp = &specs[idx];
        let target_type = source_target_types[idx];
        let Some(td) = doc.schema.type_def(target_type) else {
            return Err(ImportExportError::TypeNotFound);
        };
        let Some(grid) = grids[idx].take() else {
            continue;
        };
        if grid.range.height() == 0 {
            continue;
        }
        let (data_start, _, _) = grid.data_start_and_headers(
            sp.has_header,
            sp.header_row_1based,
            loc_s.schema_defaults.fallback_column_prefix.as_str(),
        );
        let rel_c0 = grid.c0.saturating_sub(grid.sc);
        let rel_c1 = grid.c1.saturating_sub(grid.sc);
        let max_rel_r = grid
            .r1
            .saturating_sub(grid.sr)
            .min(grid.range.height().saturating_sub(1));

        // Colunas mapeadas + novas colunas a criar antes de inserir linhas.
        let mut used_names: HashSet<String> = td
            .fields
            .iter()
            .map(|f| f.name.trim().to_lowercase())
            .collect();
        let mut new_field_index = td.fields.len();
        let mut col_targets: Vec<(usize, FieldId, ExcelColumnTypeChoice, bool, bool)> = Vec::new();
        for ac in &sp.append_columns {
            if !ac.include || sp.link_source_col_idx == Some(ac.source_index) {
                continue;
            }
            match ac.action {
                AppendColumnAction::Ignore => {}
                AppendColumnAction::MapToExisting(fid) => {
                    if let Some(fdef) = td.field(fid) {
                        col_targets.push((
                            ac.source_index,
                            fid,
                            ac.choice,
                            fdef.is_calculated(),
                            ac.formula_policy == FormulaImportPolicy::ReplaceWithValue,
                        ));
                    }
                }
                AppendColumnAction::CreateNewColumn => {
                    let base = if ac.target_name.trim().is_empty() {
                        loc_s.schema_defaults.fallback_column_prefix.clone()
                    } else {
                        ac.target_name.trim().to_string()
                    };
                    let mut final_name = base.clone();
                    let mut n = 2usize;
                    while !used_names.insert(final_name.to_lowercase()) {
                        final_name = format!("{base} {n}");
                        n += 1;
                    }
                    let mut fdef = FieldDef::scalar(final_name, ac.choice.scalar_kind());
                    fdef.format = ac.choice.default_format(currency_symbol, is_en);
                    let fid = fdef.id;
                    ops.push(Operation::Schema(SchemaOp::AddField {
                        type_id: target_type,
                        field: fdef,
                        index: new_field_index,
                    }));
                    new_field_index += 1;
                    created_column_count += 1;
                    col_targets.push((ac.source_index, fid, ac.choice, false, false));
                }
            }
        }

        // Indexa registros já existentes quando esta origem é pai de outra na importação.
        let child_needs_parent_key: Vec<usize> = specs
            .iter()
            .filter_map(|child| match child.role {
                MultiSourceRole::ChildOfImported { parent_source_idx }
                    if parent_source_idx == idx =>
                {
                    child.parent_key_col_idx
                }
                _ => None,
            })
            .collect();
        if !child_needs_parent_key.is_empty() {
            for r in doc.iter_records().filter(|r| r.type_id == target_type) {
                key_maps[idx]
                    .entry(r.id.0.to_string().to_lowercase())
                    .or_insert(r.id);
                for &pk_src_idx in &child_needs_parent_key {
                    if let Some((_, fid, _, _, _)) = col_targets
                        .iter()
                        .find(|(si, _, _, _, _)| *si == pk_src_idx)
                    {
                        let raw = r.get_scalar(*fid).to_raw_string().trim().to_lowercase();
                        if !raw.is_empty() {
                            key_maps[idx].entry(raw).or_insert(r.id);
                        }
                    }
                }
            }
        }

        let parent_cfid = doc.schema.parent_of_type(target_type).map(|(_, cf)| cf);
        let mut child_offsets: HashMap<RecordId, usize> = HashMap::new();
        let mut root_offset = doc.root_records.len();
        let mut block_inserted = 0usize;

        for rr in data_start..=max_rel_r {
            if row_is_empty(&grid.range, rr, rel_c0, rel_c1) {
                continue;
            }
            let target_parent_id: Option<RecordId> = match sp.role {
                MultiSourceRole::Root => None,
                MultiSourceRole::ChildOfExisting { .. } => {
                    if let Some(pid) = selected_root_parent {
                        Some(pid)
                    } else {
                        warnings.push(fmt1(&ex.err_missing_selected_parent, &sp.block_name));
                        break;
                    }
                }
                MultiSourceRole::ChildOfImported { parent_source_idx } => {
                    let link_key = sp
                        .link_source_col_idx
                        .and_then(|lci| grid.range.get((rr, rel_c0 + lci)))
                        .map(normalized_link_key_from_cell)
                        .unwrap_or_default();
                    if let Some(&pid) = (!link_key.is_empty())
                        .then(|| key_maps[parent_source_idx].get(&link_key))
                        .flatten()
                    {
                        Some(pid)
                    } else {
                        match sp.orphan_policy {
                            OrphanPolicy::Error => {
                                return Err(ImportExportError::Excel(fmt2(
                                    &ex.err_orphan_row,
                                    grid.sr + rr + 1,
                                    &sp.block_name,
                                )));
                            }
                            OrphanPolicy::Ignore | OrphanPolicy::CreateEmptyParent => continue,
                        }
                    }
                }
            };

            let rid = RecordId::new();
            let mut sub = RecordSubtree::new_empty(rid, target_type);
            for &(src_idx, fid, choice, is_calc, replace_formula) in &col_targets {
                if is_calc && !replace_formula {
                    continue;
                }
                if let Some(cell) = grid.range.get((rr, rel_c0 + src_idx)) {
                    if !cell.is_error() {
                        let val = convert_calamine_cell(cell, choice, default_year);
                        if is_calc {
                            if !val.is_null() {
                                override_ops.push(Operation::Data(DataOp::SetCellOverride {
                                    address: CellAddress::new(rid, fid),
                                    override_val: CellOverride::Literal(val),
                                }));
                            }
                        } else if !val.is_null() {
                            sub.scalar_values.insert(fid, val);
                        }
                    }
                }
            }
            for &pk_src_idx in &child_needs_parent_key {
                if let Some(cell) = grid.range.get((rr, rel_c0 + pk_src_idx)) {
                    let k = normalized_link_key_from_cell(cell);
                    if !k.is_empty() {
                        key_maps[idx].entry(k).or_insert(rid);
                    }
                }
            }

            if let (Some(cfid), Some(pid)) = (parent_cfid, target_parent_id) {
                let pos = child_offsets.entry(pid).or_insert_with(|| {
                    doc.record(pid).map(|r| r.children(cfid).len()).unwrap_or(0)
                });
                let cur = *pos;
                *pos += 1;
                ops.push(Operation::Data(DataOp::InsertChildRecord {
                    parent_id: pid,
                    collection_field: cfid,
                    record: sub,
                    index: cur,
                }));
            } else if target_type == doc.schema.root_type {
                ops.push(Operation::Data(DataOp::InsertRecord {
                    record: sub,
                    index: root_offset,
                }));
                root_offset += 1;
            } else {
                continue;
            }
            inserted_ids.push(rid);
            block_inserted += 1;
        }
        inserted_by_block.push((td.name.clone(), block_inserted));
    }

    ops.extend(override_ops);
    progress(total_sources, total_sources);
    Ok(MultiAppendOutcome {
        operations: ops,
        inserted_record_ids: inserted_ids,
        inserted_by_block,
        created_column_count,
        warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn reject_legacy_xls_extension() {
        let err = inspect_excel_sheets(&PathBuf::from("legado.xls")).unwrap_err();
        assert!(matches!(err, ImportExportError::UnsupportedXlsFormat));
    }

    #[test]
    fn roundtrip_new_document_and_header_offset_and_cancel() {
        let dir = std::env::temp_dir();
        let path = dir.join(format!(
            "nestor_xl_imp_test_{}.xlsx",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));

        let mut wb = rust_xlsxwriter::Workbook::new();
        let ws = wb.add_worksheet();
        ws.set_name("Vendas").unwrap();
        // Bordas vazias antes da tabela + cabeçalho na linha 3 (1-based)
        ws.write_string(2, 1, "Produto").unwrap();
        ws.write_string(2, 2, "").unwrap();
        ws.write_string(2, 3, "Produto").unwrap();
        ws.write_string(2, 4, "Qtde").unwrap();
        ws.write_string(2, 5, "Data").unwrap();
        ws.write_string(3, 1, "Caderno").unwrap();
        ws.write_string(3, 2, "Obs").unwrap();
        ws.write_string(3, 3, "Dup").unwrap();
        ws.write_number(3, 4, 10.0).unwrap();
        let dt = rust_xlsxwriter::ExcelDateTime::from_ymd(2026, 5, 14).unwrap();
        let date_fmt = rust_xlsxwriter::Format::new().set_num_format("dd/mm/yyyy");
        ws.write_datetime_with_format(3, 5, &dt, &date_fmt).unwrap();
        // Linha vazia no meio ignorada (I14)
        ws.write_string(5, 1, "Caneta").unwrap();
        ws.write_number(5, 4, 3.0).unwrap();
        wb.save(&path).unwrap();

        let sheets = inspect_excel_sheets(&path).unwrap();
        assert_eq!(sheets.len(), 1);
        assert_eq!(sheets[0].name, "Vendas");
        assert_eq!(sheets[0].first_row_1based, 3);
        assert_eq!(sheets[0].first_col_1based, 2);

        let prev = preview_excel_sheet(&path, "Vendas", true, None, "Coluna").unwrap();
        assert_eq!(prev.total_data_rows, 2);
        let names: Vec<&str> = prev
            .columns
            .iter()
            .map(|c| c.target_name.as_str())
            .collect();
        assert_eq!(
            names,
            vec!["Produto", "Coluna 2", "Produto 2", "Qtde", "Data"]
        );
        assert_eq!(prev.columns[3].choice, ExcelColumnTypeChoice::Integer);
        assert_eq!(prev.columns[4].choice, ExcelColumnTypeChoice::Date);

        let cancel = AtomicBool::new(false);
        let rep = import_excel_new_document(
            &path,
            "Vendas",
            "Vendas",
            true,
            None,
            &prev.columns,
            "R$",
            false,
            &|_, _| {},
            &cancel,
        )
        .unwrap();
        assert_eq!(rep.rows_imported, 2);
        assert_eq!(rep.cols_imported, 5);
        assert_eq!(rep.document.root_records.len(), 2);

        // Cancelamento antes de iniciar retorna Cancelled
        let cancel_now = AtomicBool::new(true);
        let cancelled = import_excel_new_document(
            &path,
            "Vendas",
            "Vendas",
            true,
            None,
            &prev.columns,
            "R$",
            false,
            &|_, _| {},
            &cancel_now,
        );
        assert!(matches!(cancelled, Err(ImportExportError::Cancelled)));

        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn append_import_matches_normalized_preserves_formulas_and_undoes() {
        use nestor_core::synthetic::build_demo_document;
        use nestor_core::UndoHistory;

        let (mut doc, ids) = build_demo_document();
        let mut calc_field = FieldDef::scalar("Subtotal", ScalarKind::Number);
        let calc_fid = calc_field.id;
        calc_field.formula = Some(format!(
            "=@F({}) * @F({})",
            ids.item_qtde.0, ids.item_unit.0
        ));
        doc.schema
            .type_def_mut(ids.item_type)
            .unwrap()
            .fields
            .push(calc_field);

        let path = std::env::temp_dir().join(format!(
            "nestor_xl_append_test_{}.xlsx",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut wb = rust_xlsxwriter::Workbook::new();
        let ws = wb.add_worksheet();
        ws.set_name("Itens").unwrap();
        // Sem acento/maiúsculas (I22) + coluna nova + coluna calculada
        ws.write_string(0, 0, "produto").unwrap();
        ws.write_string(0, 1, "unitario").unwrap();
        ws.write_string(0, 2, "Subtotal").unwrap();
        ws.write_string(0, 3, "ObsExtra").unwrap();
        ws.write_string(1, 0, "Webcam 4K").unwrap();
        ws.write_number(1, 1, 500.0).unwrap();
        ws.write_number(1, 2, 9999.0).unwrap();
        ws.write_string(1, 3, "Urgente").unwrap();
        wb.save(&path).unwrap();

        let prev = preview_excel_sheet(&path, "Itens", true, None, "Coluna").unwrap();
        let mappings = build_append_mappings(&doc, ids.item_type, &prev.columns);
        assert_eq!(
            mappings[0].action,
            AppendColumnAction::MapToExisting(ids.item_prod)
        );
        assert_eq!(
            mappings[1].action,
            AppendColumnAction::MapToExisting(ids.item_unit)
        );
        assert_eq!(
            mappings[2].action,
            AppendColumnAction::MapToExisting(calc_fid)
        );
        assert_eq!(mappings[3].action, AppendColumnAction::CreateNewColumn);

        let p0 = doc.root_records[0];
        let spec = AppendImportSpec {
            sheet_name: "Itens".to_string(),
            has_header: true,
            header_row_1based: None,
            target_type: ids.item_type,
            parent_id: Some(p0),
            position: InsertPosition::EndOfBlock,
            replace_all_formulas: false,
            currency_symbol: "R$".to_string(),
            is_en: false,
            columns: mappings,
        };
        let cancel = AtomicBool::new(false);
        let outcome = build_append_import_plan(&doc, &path, &spec, &|_, _| {}, &cancel).unwrap();
        assert_eq!(outcome.inserted_record_ids.len(), 1);
        assert_eq!(outcome.created_column_count, 1);
        assert_eq!(outcome.replaced_formula_count, 0);

        let mut hist = UndoHistory::new();
        let before_total = doc.total_records();
        hist.apply(&mut doc, Operation::Batch(outcome.operations), "Importar")
            .unwrap();
        assert_eq!(doc.total_records(), before_total + 1);
        let new_id = outcome.inserted_record_ids[0];
        // Fórmula mantida (nenhum override literal gravado)
        assert!(!doc
            .cell_overrides
            .contains_key(&CellAddress::new(new_id, calc_fid)));

        // Desfazer em um único passo (I29)
        hist.undo(&mut doc).unwrap();
        assert_eq!(doc.total_records(), before_total);

        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn multi_table_3_level_import_discards_link_cols_and_handles_orphans() {
        let path = std::env::temp_dir().join(format!(
            "nestor_xl_multi3_test_{}.xlsx",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));

        let mut wb = rust_xlsxwriter::Workbook::new();
        // Nível 1: Pedido (com objeto tabela Excel `tbPedido`)
        let ws_p = wb.add_worksheet();
        ws_p.set_name("Pedido").unwrap();
        ws_p.write_string(0, 0, "Codigo").unwrap();
        ws_p.write_string(0, 1, "Cliente").unwrap();
        ws_p.write_string(1, 0, "P1").unwrap();
        ws_p.write_string(1, 1, "Acme").unwrap();
        let t_p = rust_xlsxwriter::Table::new().set_name("tbPedido");
        ws_p.add_table(0, 0, 1, 1, &t_p).unwrap();

        // Nível 2: Itens (liga ao Pedido por "Pedido"; + 1 órfão "P-ORFAO")
        let ws_i = wb.add_worksheet();
        ws_i.set_name("Itens").unwrap();
        ws_i.write_string(0, 0, "Pedido").unwrap();
        ws_i.write_string(0, 1, "ItemCod").unwrap();
        ws_i.write_string(0, 2, "Produto").unwrap();
        ws_i.write_string(1, 0, "P1").unwrap();
        ws_i.write_string(1, 1, "I1").unwrap();
        ws_i.write_string(1, 2, "Mouse").unwrap();
        ws_i.write_string(2, 0, "P-ORFAO").unwrap();
        ws_i.write_string(2, 1, "I2").unwrap();
        ws_i.write_string(2, 2, "Teclado").unwrap();
        let t_i = rust_xlsxwriter::Table::new().set_name("tbItens");
        ws_i.add_table(0, 0, 2, 2, &t_i).unwrap();

        // Nível 3: Lotes (neto, liga a Itens por "Itens")
        let ws_l = wb.add_worksheet();
        ws_l.set_name("Lotes").unwrap();
        ws_l.write_string(0, 0, "Itens").unwrap();
        ws_l.write_string(0, 1, "Lote").unwrap();
        ws_l.write_string(1, 0, "I1").unwrap();
        ws_l.write_string(1, 1, "L-2026-A").unwrap();
        let t_l = rust_xlsxwriter::Table::new().set_name("tbLotes");
        ws_l.add_table(0, 0, 1, 1, &t_l).unwrap();

        wb.save(&path).unwrap();

        let sources = inspect_excel_sources(&path).unwrap();
        let table_sources: Vec<ExcelSourceInfo> = sources
            .iter()
            .filter(|s| s.source.kind == ExcelSourceKind::Table)
            .cloned()
            .collect();
        assert_eq!(table_sources.len(), 3);

        let mut specs: Vec<MultiSourceSpec> = table_sources
            .iter()
            .enumerate()
            .map(|(idx, s)| {
                let prev = preview_excel_source(&path, &s.source, true, None, "Coluna").unwrap();
                let clean_name = s
                    .source
                    .table_name
                    .as_deref()
                    .map(|t| t.strip_prefix("tb").unwrap_or(t))
                    .unwrap_or(&s.source.sheet_name)
                    .to_string();
                MultiSourceSpec {
                    source: s.source.clone(),
                    block_name: clean_name,
                    has_header: true,
                    header_row_1based: None,
                    role: if idx == 0 {
                        MultiSourceRole::Root
                    } else {
                        MultiSourceRole::ChildOfImported {
                            parent_source_idx: idx - 1,
                        }
                    },
                    columns: prev.columns,
                    existing_target_type: None,
                    append_columns: Vec::new(),
                    link_source_col_idx: None,
                    parent_key_col_idx: None,
                    keep_unmatched_link_as_data: false,
                    orphan_policy: OrphanPolicy::CreateEmptyParent,
                }
            })
            .collect();

        suggest_multi_source_relations(&path, &mut specs);
        assert_eq!(specs[1].link_source_col_idx, Some(0));
        assert_eq!(specs[1].parent_key_col_idx, Some(0));
        assert_eq!(specs[2].link_source_col_idx, Some(0));
        assert_eq!(specs[2].parent_key_col_idx, Some(1));

        let val_it = validate_multi_source_link(&path, &specs[1], &specs[0]);
        assert_eq!(val_it.matched_rows, 1);
        assert_eq!(val_it.orphan_rows, 1);

        // Verifica que o carregador em passagem única + índice em memória produz resultados idênticos.
        let refs: Vec<ExcelSourceRef> = table_sources.iter().map(|s| s.source.clone()).collect();
        let (previews, mut link_idx) =
            load_multi_source_previews_and_index(&path, &refs, true, None, "Coluna").unwrap();
        assert_eq!(previews.len(), 3);
        let mut idx_specs: Vec<MultiSourceSpec> = table_sources
            .iter()
            .zip(previews)
            .enumerate()
            .map(|(idx, (s, prev))| {
                let clean_name = s
                    .source
                    .table_name
                    .as_deref()
                    .map(|t| t.strip_prefix("tb").unwrap_or(t))
                    .unwrap_or(&s.source.sheet_name)
                    .to_string();
                MultiSourceSpec {
                    source: s.source.clone(),
                    block_name: clean_name,
                    has_header: true,
                    header_row_1based: None,
                    role: if idx == 0 {
                        MultiSourceRole::Root
                    } else {
                        MultiSourceRole::ChildOfImported {
                            parent_source_idx: 0,
                        }
                    },
                    columns: prev.columns,
                    existing_target_type: None,
                    append_columns: Vec::new(),
                    link_source_col_idx: None,
                    parent_key_col_idx: None,
                    keep_unmatched_link_as_data: false,
                    orphan_policy: OrphanPolicy::CreateEmptyParent,
                }
            })
            .collect();
        suggest_multi_source_relations_with_index(&link_idx, &mut idx_specs);
        assert_eq!(idx_specs[1].link_source_col_idx, Some(0));
        assert_eq!(idx_specs[1].parent_key_col_idx, Some(0));
        assert_eq!(idx_specs[2].link_source_col_idx, Some(0));
        assert_eq!(idx_specs[2].parent_key_col_idx, Some(1));
        let idx_val_it = validate_multi_source_link_with_index(
            &mut link_idx,
            1,
            &idx_specs[1],
            0,
            &idx_specs[0],
        );
        assert_eq!(idx_val_it.matched_rows, val_it.matched_rows);
        assert_eq!(idx_val_it.orphan_rows, val_it.orphan_rows);
        assert_eq!(idx_val_it.total_child_rows, val_it.total_child_rows);
        let idx_val_lote = validate_multi_source_link_with_index(
            &mut link_idx,
            2,
            &idx_specs[2],
            1,
            &idx_specs[1],
        );
        assert_eq!(idx_val_lote.matched_rows, 1);
        assert_eq!(idx_val_lote.orphan_rows, 0);

        let cancel = AtomicBool::new(false);
        let rep = import_excel_multi_new_document(
            &path,
            "PedidosMulti",
            &specs,
            "R$",
            false,
            &|_, _| {},
            &cancel,
        )
        .unwrap();

        // 1 Pedido P1 + 1 Pedido criado por órfão P-ORFAO = 2 raízes; 2 Itens; 1 Lote => 5 registros (I42–I44).
        assert_eq!(rep.document.root_records.len(), 2);
        assert_eq!(rep.document.total_records(), 5);
        // Colunas de ligação descartadas do schema dos filhos (I41).
        let itens_tid = rep
            .document
            .schema
            .types
            .values()
            .find(|t| t.name == "Itens")
            .unwrap()
            .id;
        let itens_field_names: Vec<&str> = rep
            .document
            .schema
            .type_def(itens_tid)
            .unwrap()
            .scalar_fields()
            .map(|f| f.name.as_str())
            .collect();
        assert_eq!(itens_field_names, vec!["ItemCod", "Produto"]);

        // D07: validar que cada operação multi-fonte abre o workbook apenas 1 vez (single-pass)
        reset_workbook_open_calls();
        let _ = validate_multi_source_link(&path, &specs[1], &specs[0]);
        assert_eq!(reset_workbook_open_calls(), 1);

        let cancel2 = AtomicBool::new(false);
        let _ = import_excel_multi_new_document(
            &path,
            "PedidosMultiCheck",
            &specs,
            "R$",
            false,
            &|_, _| {},
            &cancel2,
        )
        .unwrap();
        assert_eq!(reset_workbook_open_calls(), 1);

        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn multi_source_orphan_error_reports_real_excel_row_including_grid_sr_l08() {
        use rust_xlsxwriter::Workbook;
        let path =
            std::env::temp_dir().join(format!("nestor_l08_orphan_sr_{}.xlsx", std::process::id()));
        let mut wb = Workbook::new();
        {
            let ws1 = wb.add_worksheet().set_name("Pedidos").unwrap();
            ws1.write_string(0, 0, "Codigo").unwrap();
            ws1.write_string(1, 0, "P1").unwrap();
        }
        {
            // Deixa 4 linhas vazias acima (sr = 4 -> cabeçalho na linha 5 do Excel, órfão na linha 6).
            let ws2 = wb.add_worksheet().set_name("Itens").unwrap();
            ws2.write_string(4, 0, "PedRef").unwrap();
            ws2.write_string(4, 1, "Produto").unwrap();
            ws2.write_string(5, 0, "P999").unwrap();
            ws2.write_string(5, 1, "Mouse").unwrap();
        }
        wb.save(&path).unwrap();

        let sources = inspect_excel_sources(&path).unwrap();
        let ped_src = sources
            .iter()
            .find(|s| s.source.sheet_name == "Pedidos")
            .unwrap();
        let item_src = sources
            .iter()
            .find(|s| s.source.sheet_name == "Itens")
            .unwrap();
        let ped_prev = preview_excel_source(&path, &ped_src.source, true, None, "Col").unwrap();
        let item_prev = preview_excel_source(&path, &item_src.source, true, None, "Col").unwrap();

        let specs = vec![
            MultiSourceSpec {
                source: ped_src.source.clone(),
                block_name: "Pedidos".into(),
                has_header: true,
                header_row_1based: None,
                role: MultiSourceRole::Root,
                link_source_col_idx: None,
                parent_key_col_idx: None,
                orphan_policy: OrphanPolicy::Error,
                columns: ped_prev.columns,
                existing_target_type: None,
                append_columns: Vec::new(),
                keep_unmatched_link_as_data: false,
            },
            MultiSourceSpec {
                source: item_src.source.clone(),
                block_name: "Itens".into(),
                has_header: true,
                header_row_1based: None,
                role: MultiSourceRole::ChildOfImported {
                    parent_source_idx: 0,
                },
                link_source_col_idx: Some(0),
                parent_key_col_idx: Some(0),
                orphan_policy: OrphanPolicy::Error,
                columns: item_prev.columns,
                existing_target_type: None,
                append_columns: Vec::new(),
                keep_unmatched_link_as_data: false,
            },
        ];
        let cancel = AtomicBool::new(false);
        let err = import_excel_multi_new_document(
            &path,
            "OrphanSr",
            &specs,
            "R$",
            false,
            &|_, _| {},
            &cancel,
        )
        .unwrap_err()
        .to_string();
        assert!(
            err.contains(" 6 "),
            "número de linha órfã deveria incluir grid.sr (linha real 6), veio: {err}"
        );

        let _ = std::fs::remove_file(path);
    }
}
