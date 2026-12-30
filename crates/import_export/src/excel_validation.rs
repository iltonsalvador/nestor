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

//! Validação por linha, tratamento de planilhas "sujas", perfis versionados e logs
//! para importação Excel/planilhas (`I65`–`I92`, `I101`–`I106`, `I115`–`I126`, `E38`–`E42`).

use crate::excel_import::{
    cell_to_preview_string, deduplicate_headers, normalize_match_name, reject_legacy_xls_if_needed,
    row_is_empty, trimmed_bounds, ExcelColumnMapping, ExcelColumnTypeChoice, ExcelSheetPreview,
    ExcelSourceKind, ExcelSourceRef,
};
use crate::ImportExportError;
use calamine::{open_workbook, Data, Range, Reader, Xlsx};
use nestor_core::{Document, RecordId, TypeId, UniquePolicy, UniqueScope, Value};
use nestor_i18n::{fmt1, Locale};
use quick_xml::events::Event;
use quick_xml::Reader as XmlReader;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::path::Path;
use zip::ZipArchive;

/// Severidade de um item do relatório de validação (I66, I68, I126).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ValidationSeverity {
    Error,
    Warning,
}

/// Política ao encontrar erros de validação em linhas da planilha (I67).
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportErrorPolicy {
    #[default]
    AbortAll,
    ImportValidOnly,
}

/// Item individual do relatório navegável de validação (I68–I69).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportValidationError {
    pub source: String,
    pub row_1based: usize,
    pub col_name: String,
    pub raw_value: String,
    pub reason: String,
    pub severity: ValidationSeverity,
}

/// Exporta relatório de erros de validação para CSV UTF-8 no idioma especificado (`I69`).
#[must_use]
pub fn validation_errors_to_csv_localized(
    errors: &[ImportValidationError],
    delimiter: char,
    locale: Locale,
) -> String {
    let ex = &locale.strings().excel;
    let mut out = fmt1(&ex.csv_val_header, delimiter);
    for e in errors {
        let sev = match e.severity {
            ValidationSeverity::Error => &ex.csv_val_error,
            ValidationSeverity::Warning => &ex.csv_val_warning,
        };
        let fields = [
            csv_cell(&e.source, delimiter),
            e.row_1based.to_string(),
            csv_cell(&e.col_name, delimiter),
            csv_cell(&e.raw_value, delimiter),
            csv_cell(&e.reason, delimiter),
            sev.clone(),
        ];
        out.push_str(&fields.join(&delimiter.to_string()));
        out.push('\n');
    }
    out
}

/// Exporta relatório de erros de validação para CSV UTF-8 com BOM/escape padrão (I69).
#[must_use]
pub fn validation_errors_to_csv(errors: &[ImportValidationError], delimiter: char) -> String {
    validation_errors_to_csv_localized(errors, delimiter, Locale::from_is_en(delimiter == ','))
}

pub(crate) fn csv_cell(s: &str, delimiter: char) -> String {
    csv_cell_with_options(s, delimiter, true)
}

pub(crate) fn csv_cell_with_options(s: &str, delimiter: char, neutralize_formulas: bool) -> String {
    let neutralized;
    let effective = if neutralize_formulas
        && s.chars()
            .next()
            .is_some_and(|c| matches!(c, '=' | '+' | '-' | '@' | '\t' | '\r'))
    {
        neutralized = format!("'{s}");
        neutralized.as_str()
    } else {
        s
    };
    if effective.contains(delimiter)
        || effective.contains('"')
        || effective.contains('\n')
        || effective.contains('\r')
    {
        format!("\"{}\"", effective.replace('"', "\"\""))
    } else {
        effective.to_string()
    }
}

/// Normaliza e valida um caminho relativo dentro do pacote ZIP, bloqueando `..` escapando da raiz,
/// bytes nulos ou prefixos de drive (`[L02]`).
pub(crate) fn safe_zip_entry_path(base_dir: &str, target: &str) -> Option<String> {
    let trimmed = target.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return None;
    }
    let normalized = trimmed.replace('\\', "/");
    if normalized.contains(':') {
        return None;
    }
    let mut stack: Vec<&str> = if normalized.starts_with('/') {
        Vec::new()
    } else {
        base_dir.split('/').filter(|s| !s.is_empty()).collect()
    };
    for seg in normalized.trim_start_matches('/').split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                stack.pop()?;
            }
            other => stack.push(other),
        }
    }
    if stack.is_empty() {
        None
    } else {
        Some(stack.join("/"))
    }
}

/// Opções para planilhas reais/sujas (`I86`–`I92`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DirtySheetOptions {
    /// Expande células mescladas repetindo o valor superior esquerdo (`I86`).
    pub expand_merged_cells: bool,
    /// Combina duas linhas consecutivas de cabeçalho no formato `"Grupo – Campo"` (`I87`).
    pub merge_double_header: bool,
    /// Ignora automaticamente linhas com rótulo `"Total"` / `"Subtotal"` (`I88`).
    pub ignore_total_rows: bool,
    /// Ignora linhas ocultas do XML da planilha `.xlsx` (`I89`).
    pub ignore_hidden_rows: bool,
    /// Preserva números/códigos com zeros à esquerda como texto (`I91`).
    pub preserve_leading_zeros_text: bool,
}

impl Default for DirtySheetOptions {
    fn default() -> Self {
        Self {
            expand_merged_cells: true,
            merge_double_header: false,
            ignore_total_rows: true,
            ignore_hidden_rows: true,
            preserve_leading_zeros_text: true,
        }
    }
}

/// Diagnóstico da pré-leitura de planilhas sujas (`I86`–`I90`).
#[derive(Clone, Debug, Default)]
pub struct DirtyPreviewExtras {
    pub preview: Option<ExcelSheetPreview>,
    pub merged_cells_expanded: usize,
    pub ignored_total_rows: usize,
    pub ignored_hidden_rows: usize,
}

pub(crate) const MAX_XML_BYTES: usize = 32 * 1024 * 1024;
const MAX_MERGED_CELLS_EXPANDED: usize = 500_000;

pub(crate) fn read_zip_entry_limited<R: std::io::Read>(
    entry: R,
    max_bytes: usize,
) -> Result<String, ImportExportError> {
    let mut buf = Vec::new();
    let mut limited = entry.take(max_bytes as u64 + 1);
    std::io::Read::read_to_end(&mut limited, &mut buf)?;
    if buf.len() > max_bytes {
        return Err(ImportExportError::SizeLimitExceeded { limit: max_bytes });
    }
    String::from_utf8(buf)
        .map_err(|e| ImportExportError::Excel(format!("invalid UTF-8 XML entry: {e}")))
}

/// Lê índices 0-based das linhas e colunas ocultas em uma aba `.xlsx` via `zip` + `quick-xml` (I89).
#[must_use]
pub fn read_xlsx_hidden_rows_and_cols(
    path: &Path,
    sheet_name: &str,
) -> (HashSet<usize>, HashSet<usize>) {
    let mut hidden_rows = HashSet::new();
    let mut hidden_cols = HashSet::new();
    let Ok(meta) = std::fs::metadata(path) else {
        return (hidden_rows, hidden_cols);
    };
    if meta.len() > crate::MAX_IMPORT_BYTES as u64 {
        return (hidden_rows, hidden_cols);
    }
    let Ok(file) = File::open(path) else {
        return (hidden_rows, hidden_cols);
    };
    let Ok(mut archive) = ZipArchive::new(file) else {
        return (hidden_rows, hidden_cols);
    };

    let Some(sheet_xml_path) = resolve_sheet_xml_path(&mut archive, sheet_name) else {
        return (hidden_rows, hidden_cols);
    };

    let Ok(xml_entry) = archive.by_name(&sheet_xml_path) else {
        return (hidden_rows, hidden_cols);
    };
    let Ok(xml) = read_zip_entry_limited(xml_entry, MAX_XML_BYTES) else {
        return (hidden_rows, hidden_cols);
    };

    let mut reader = XmlReader::from_str(&xml);
    let mut buf = Vec::new();
    while let Ok(ev) = reader.read_event_into(&mut buf) {
        match ev {
            Event::Start(e) | Event::Empty(e) => {
                if e.name().as_ref() == "row" {
                    let mut row_num: Option<usize> = None;
                    let mut is_hidden = false;
                    for attr in e.attributes().flatten() {
                        match attr.key.as_ref() {
                            "r" => {
                                row_num = attr.value.as_ref().parse::<usize>().ok();
                            }
                            "hidden" => {
                                is_hidden =
                                    attr.value.as_ref() == "1" || attr.value.as_ref() == "true";
                            }
                            _ => {}
                        }
                    }
                    if is_hidden {
                        if let Some(r) = row_num.filter(|&n| n >= 1) {
                            hidden_rows.insert(r - 1);
                        }
                    }
                } else if e.name().as_ref() == "col" {
                    let mut min_c: Option<usize> = None;
                    let mut max_c: Option<usize> = None;
                    let mut is_hidden = false;
                    for attr in e.attributes().flatten() {
                        match attr.key.as_ref() {
                            "min" => {
                                min_c = attr.value.as_ref().parse::<usize>().ok();
                            }
                            "max" => {
                                max_c = attr.value.as_ref().parse::<usize>().ok();
                            }
                            "hidden" => {
                                is_hidden =
                                    attr.value.as_ref() == "1" || attr.value.as_ref() == "true";
                            }
                            _ => {}
                        }
                    }
                    if is_hidden {
                        if let (Some(a), Some(b)) = (min_c, max_c) {
                            let end = b.min(a.saturating_add(1024)).min(crate::EXCEL_MAX_COLS);
                            for c in a..=end {
                                if c >= 1 {
                                    hidden_cols.insert(c - 1);
                                }
                            }
                        }
                    }
                }
            }
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }

    (hidden_rows, hidden_cols)
}

pub(crate) fn resolve_sheet_xml_path(
    archive: &mut ZipArchive<File>,
    sheet_name: &str,
) -> Option<String> {
    let wb_entry = archive.by_name("xl/workbook.xml").ok()?;
    let wb_xml = read_zip_entry_limited(wb_entry, MAX_XML_BYTES).ok()?;
    let mut rid_target: Option<String> = None;
    let mut reader = XmlReader::from_str(&wb_xml);
    let mut buf = Vec::new();
    while let Ok(ev) = reader.read_event_into(&mut buf) {
        match ev {
            Event::Start(e) | Event::Empty(e) if e.name().as_ref() == "sheet" => {
                let mut nm = None;
                let mut rid = None;
                for attr in e.attributes().flatten() {
                    if attr.key.as_ref() == "name" {
                        nm = Some(attr.value.to_string());
                    } else if attr.key.as_ref().ends_with(":id") || attr.key.as_ref() == "r:id" {
                        rid = Some(attr.value.to_string());
                    }
                }
                if nm.as_deref() == Some(sheet_name) {
                    rid_target = rid;
                    break;
                }
            }
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }
    let rid = rid_target?;

    let rels_entry = archive.by_name("xl/_rels/workbook.xml.rels").ok()?;
    let rels_xml = read_zip_entry_limited(rels_entry, MAX_XML_BYTES).ok()?;
    let mut r_reader = XmlReader::from_str(&rels_xml);
    buf.clear();
    while let Ok(ev) = r_reader.read_event_into(&mut buf) {
        match ev {
            Event::Start(e) | Event::Empty(e) if e.name().as_ref() == "Relationship" => {
                let mut id = None;
                let mut target = None;
                for attr in e.attributes().flatten() {
                    match attr.key.as_ref() {
                        "Id" => id = Some(attr.value.to_string()),
                        "Target" => target = Some(attr.value.to_string()),
                        _ => {}
                    }
                }
                if id.as_deref() == Some(&rid) {
                    if let Some(t) = target {
                        return safe_zip_entry_path("xl", &t);
                    }
                }
            }
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }
    None
}

/// Retorna se uma linha parece ser linha de total/subtotal pelo primeiro rótulo textual (`I88`).
#[must_use]
pub fn is_likely_total_row(
    range: &Range<Data>,
    rel_r: usize,
    rel_c0: usize,
    rel_c1: usize,
) -> bool {
    for c in rel_c0..=rel_c1 {
        if let Some(cell) = range.get((rel_r, c)) {
            let s = cell_to_preview_string(cell);
            let low = normalize_match_name(&s);
            if !low.is_empty() {
                return matches!(
                    low.as_str(),
                    "total" | "totais" | "subtotal" | "subtotais" | "total geral" | "grand total"
                );
            }
        }
    }
    false
}

/// Gera prévia de uma aba aplicando opções de planilhas sujas (`I86`–`I92`).
pub fn preview_excel_sheet_dirty(
    path: &Path,
    sheet_name: &str,
    has_header: bool,
    header_row_1based: Option<usize>,
    fallback_col_prefix: &str,
    dirty: &DirtySheetOptions,
) -> Result<DirtyPreviewExtras, ImportExportError> {
    reject_legacy_xls_if_needed(path)?;
    let mut xlsx =
        open_workbook::<Xlsx<_>, _>(path).map_err(|e| ImportExportError::Excel(e.to_string()))?;
    let mut range = xlsx
        .worksheet_range(sheet_name)
        .map_err(|e| ImportExportError::Excel(e.to_string()))?;

    let Some(((r0, c0), (r1, c1))) = trimmed_bounds(&range) else {
        return Ok(DirtyPreviewExtras::default());
    };
    let (sr, sc) = range
        .start()
        .map_or((0usize, 0usize), |(r, c)| (r as usize, c as usize));

    let mut merged_cells_expanded = 0usize;
    if dirty.expand_merged_cells {
        let regions: Vec<(u32, u32, u32, u32)> = xlsx
            .merge_cells_by_sheet_name(sheet_name)
            .unwrap_or_default()
            .into_iter()
            .map(|dims| (dims.start.0, dims.start.1, dims.end.0, dims.end.1))
            .collect();
        let max_abs_r = sr + range.height().saturating_sub(1);
        let max_abs_c = sc + range.width().saturating_sub(1);
        'regions: for (mr0, mc0, mr1, mc1) in regions {
            let mr0_u = mr0 as usize;
            let mc0_u = mc0 as usize;
            if mr0_u < sr || mc0_u < sc || mr0_u > max_abs_r || mc0_u > max_abs_c {
                continue;
            }
            let top_rel_r = mr0_u - sr;
            let top_rel_c = mc0_u - sc;
            if let Some(top_val) = range.get((top_rel_r, top_rel_c)).cloned() {
                if !matches!(top_val, Data::Empty) {
                    let r_end = (mr1 as usize).min(max_abs_r);
                    let c_end = (mc1 as usize).min(max_abs_c);
                    for rr in mr0_u..=r_end {
                        for cc in mc0_u..=c_end {
                            if rr == mr0_u && cc == mc0_u {
                                continue;
                            }
                            let rel_r = rr - sr;
                            let rel_c = cc - sc;
                            if matches!(range.get((rel_r, rel_c)), Some(Data::Empty) | None) {
                                range.set_value((rr as u32, cc as u32), top_val.clone());
                                merged_cells_expanded += 1;
                                if merged_cells_expanded >= MAX_MERGED_CELLS_EXPANDED {
                                    break 'regions;
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    let (hidden_rows, hidden_cols) = if dirty.ignore_hidden_rows {
        read_xlsx_hidden_rows_and_cols(path, sheet_name)
    } else {
        (HashSet::new(), HashSet::new())
    };

    let effective_header_1based = header_row_1based.unwrap_or(r0 + 1).max(r0 + 1).min(r1 + 1);
    let header_idx_in_range = (effective_header_1based - 1).saturating_sub(sr);
    let data_start_row = if has_header {
        if dirty.merge_double_header && header_idx_in_range < r1.saturating_sub(sr) {
            header_idx_in_range + 2
        } else {
            header_idx_in_range + 1
        }
    } else {
        r0.saturating_sub(sr)
    };

    let rel_c0 = c0 - sc;
    let rel_c1 = c1 - sc;
    let visible_cols: Vec<usize> = (rel_c0..=rel_c1)
        .filter(|rel_c| {
            let abs_c = sc + *rel_c;
            !dirty.ignore_hidden_rows || !hidden_cols.contains(&abs_c)
        })
        .collect();

    let raw_headers: Vec<String> = visible_cols
        .iter()
        .enumerate()
        .map(|(vi, &rel_c)| {
            if !has_header {
                format!("{fallback_col_prefix} {}", vi + 1)
            } else {
                let h1 = range
                    .get((header_idx_in_range, rel_c))
                    .map(cell_to_preview_string)
                    .unwrap_or_default();
                if dirty.merge_double_header {
                    let h2 = range
                        .get((header_idx_in_range + 1, rel_c))
                        .map(cell_to_preview_string)
                        .unwrap_or_default();
                    match (h1.trim().is_empty(), h2.trim().is_empty()) {
                        (false, false) if h1.trim() != h2.trim() => {
                            format!("{} – {}", h1.trim(), h2.trim())
                        }
                        (_, false) => h2.trim().to_string(),
                        _ => h1.trim().to_string(),
                    }
                } else {
                    h1
                }
            }
        })
        .collect();
    let dedup_headers = deduplicate_headers(&raw_headers, fallback_col_prefix);

    let max_rel_r = r1 - sr;
    let mut non_empty_rows = Vec::new();
    let mut ignored_total_rows = 0usize;
    let mut ignored_hidden_rows = 0usize;
    let mut total_data_rows = 0usize;

    for rr in data_start_row..=max_rel_r {
        if row_is_empty(&range, rr, rel_c0, rel_c1) {
            continue;
        }
        let abs_r = sr + rr;
        if dirty.ignore_hidden_rows && hidden_rows.contains(&abs_r) {
            ignored_hidden_rows += 1;
            continue;
        }
        if dirty.ignore_total_rows && is_likely_total_row(&range, rr, rel_c0, rel_c1) {
            ignored_total_rows += 1;
            continue;
        }
        total_data_rows += 1;
        if non_empty_rows.len() < 500 {
            non_empty_rows.push(rr);
        }
    }

    let columns: Vec<ExcelColumnMapping> = visible_cols
        .iter()
        .enumerate()
        .map(|(vi, &rel_c)| {
            let mut has_leading_zero_str = false;
            if dirty.preserve_leading_zeros_text {
                for &rr in non_empty_rows.iter().take(100) {
                    if let Some(Data::String(s)) = range.get((rr, rel_c)) {
                        let t = s.trim();
                        if t.len() >= 2
                            && t.starts_with('0')
                            && t.chars().all(|c| c.is_ascii_digit())
                        {
                            has_leading_zero_str = true;
                            break;
                        }
                    }
                }
            }
            let choice = if has_leading_zero_str {
                ExcelColumnTypeChoice::GeneralText
            } else {
                crate::excel_import::infer_column_choice(&range, &non_empty_rows, rel_c)
            };
            ExcelColumnMapping {
                source_index: rel_c - rel_c0,
                source_name: raw_headers[vi].clone(),
                target_name: dedup_headers[vi].clone(),
                choice,
                include: true,
            }
        })
        .collect();

    let sample_rows = non_empty_rows
        .iter()
        .take(50)
        .map(|&rr| {
            visible_cols
                .iter()
                .map(|&rel_c| {
                    range
                        .get((rr, rel_c))
                        .map(cell_to_preview_string)
                        .unwrap_or_default()
                })
                .collect()
        })
        .collect();

    Ok(DirtyPreviewExtras {
        preview: Some(ExcelSheetPreview {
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
        }),
        merged_cells_expanded,
        ignored_total_rows,
        ignored_hidden_rows,
    })
}

/// Linha candidata para validação de unicidade (`(linha_1based, pai, pares_campo_valor)`).
pub type IncomingUniquenessRow = (usize, Option<RecordId>, Vec<(nestor_core::FieldId, Value)>);

/// Valida violação de coluna com regra de valor exclusivo (`UniquePolicy`, `I126`, `I66`).
pub fn check_uniqueness_violations(
    doc: &Document,
    target_type: TypeId,
    incoming_rows: &[IncomingUniquenessRow],
    source_name: &str,
) -> Vec<ImportValidationError> {
    let mut errors = Vec::new();
    let Some(td) = doc.schema.type_def(target_type) else {
        return errors;
    };

    for f in td.scalar_fields() {
        if f.unique_policy == UniquePolicy::None {
            continue;
        }
        let sev = match f.unique_policy {
            UniquePolicy::Enforce => ValidationSeverity::Error,
            UniquePolicy::Warn => ValidationSeverity::Warning,
            UniquePolicy::None => continue,
        };
        let mut seen_global: HashSet<String> = HashSet::new();
        let mut seen_by_parent: HashMap<Option<RecordId>, HashSet<String>> = HashMap::new();

        for rec in doc.iter_records().filter(|r| r.type_id == target_type) {
            let k = rec.get_scalar(f.id).to_raw_string().trim().to_lowercase();
            if k.is_empty() {
                continue;
            }
            match f.unique_scope {
                UniqueScope::Block => {
                    seen_global.insert(k);
                }
                UniqueScope::WithinParent => {
                    let p = rec.parent.map(|(pid, _)| pid);
                    seen_by_parent.entry(p).or_default().insert(k);
                }
            }
        }

        for (row_1based, parent_opt, vals) in incoming_rows {
            if let Some((_, val)) = vals.iter().find(|(fid, _)| *fid == f.id) {
                let raw = val.to_raw_string();
                let k = raw.trim().to_lowercase();
                if k.is_empty() {
                    continue;
                }
                let is_dup = match f.unique_scope {
                    UniqueScope::Block => !seen_global.insert(k),
                    UniqueScope::WithinParent => {
                        !seen_by_parent.entry(*parent_opt).or_default().insert(k)
                    }
                };
                if is_dup {
                    let ex = &Locale::PtBr.strings().excel;
                    errors.push(ImportValidationError {
                        source: source_name.to_string(),
                        row_1based: *row_1based,
                        col_name: f.name.clone(),
                        raw_value: raw,
                        reason: if f.unique_policy == UniquePolicy::Enforce {
                            ex.err_unique_enforce.clone()
                        } else {
                            ex.warn_unique_dup.clone()
                        },
                        severity: sev,
                    });
                }
            }
        }
    }
    errors
}

/// Configuração serializável e versionada de um perfil de importação (`I77`–`I81`, `I101`–`I119`, `E38`–`E42`).
///
/// Nunca armazena caminho de arquivo nem valores de amostra (`I103`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ImportProfileConfig {
    pub version: u32,
    pub mode: String,
    /// UUID opcional da aba de destino em arquivos multi-abas (`.eda` v7, `T31`).
    #[serde(default)]
    pub target_sheet_uuid: Option<String>,
    /// Nome legível da aba de destino em arquivos multi-abas (`T31`).
    #[serde(default)]
    pub target_sheet_name: Option<String>,
    pub sources: Vec<ProfileSourceConfig>,
    pub error_policy: ImportErrorPolicy,
    pub dirty_options: DirtySheetOptions,
    pub replace_all_formulas: bool,
    /// Salvaguarda (`I123`): mesmo salva, nunca ativa exclusão automática sem confirmação explícita na UI.
    pub delete_missing_requested: bool,
}

impl Default for ImportProfileConfig {
    fn default() -> Self {
        Self {
            version: 2,
            mode: "append".to_string(),
            target_sheet_uuid: None,
            target_sheet_name: None,
            sources: Vec::new(),
            error_policy: ImportErrorPolicy::AbortAll,
            dirty_options: DirtySheetOptions::default(),
            replace_all_formulas: false,
            delete_missing_requested: false,
        }
    }
}

/// Configuração de cada origem dentro de um `ImportProfileConfig` (`I101`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProfileSourceConfig {
    pub source_kind: String,
    pub sheet_name: String,
    pub table_name: Option<String>,
    pub target_block_name: String,
    pub has_header: bool,
    pub header_row_1based: Option<usize>,
    pub parent_link_col_name: Option<String>,
    pub parent_key_col_name: Option<String>,
    pub merge_key_cols: Vec<String>,
    pub merge_existing_policy: String,
    pub merge_new_policy: String,
    pub case_insensitive_keys: bool,
    pub columns: Vec<ProfileColumnConfig>,
}

impl Default for ProfileSourceConfig {
    fn default() -> Self {
        Self {
            source_kind: "sheet".to_string(),
            sheet_name: String::new(),
            table_name: None,
            target_block_name: String::new(),
            has_header: true,
            header_row_1based: None,
            parent_link_col_name: None,
            parent_key_col_name: None,
            merge_key_cols: Vec::new(),
            merge_existing_policy: "overwrite_non_empty".to_string(),
            merge_new_policy: "create".to_string(),
            case_insensitive_keys: true,
            columns: Vec::new(),
        }
    }
}

/// Mapeamento por nome de cada coluna salva em um perfil (`I101`, `I116`, `I119`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProfileColumnConfig {
    pub source_name: String,
    pub target_col_name: Option<String>,
    pub include: bool,
    pub allow_update: bool,
    pub create_if_missing: bool,
    pub col_type: String,
    pub replace_formula: bool,
}

impl Default for ProfileColumnConfig {
    fn default() -> Self {
        Self {
            source_name: String::new(),
            target_col_name: None,
            include: true,
            allow_update: true,
            create_if_missing: false,
            col_type: "general".to_string(),
            replace_formula: false,
        }
    }
}

/// Resultado da reconciliação entre um perfil salvo e as colunas atuais da planilha (`I80`, `I119`).
#[derive(Clone, Debug, Default)]
pub struct ProfileReconcileReport {
    /// Colunas existentes na planilha que o perfil não conhecia (aparecem desmarcadas `I119`).
    pub new_sheet_columns: Vec<String>,
    /// Colunas esperadas pelo perfil que não apareceram na planilha (`I80`).
    pub missing_sheet_columns: Vec<String>,
    /// Colunas do perfil cujo destino não existe mais no schema do `.eda` (`I104`).
    pub missing_schema_targets: Vec<String>,
    /// Origem esperada encontrada? (`I80`).
    pub source_matched: bool,
}

/// Reconcilia um perfil salvo com os cabeçalhos atuais da planilha e o schema do documento (`I80`, `I104`, `I119`).
#[must_use]
pub fn reconcile_profile_with_sheet(
    doc: &Document,
    profile_src: &ProfileSourceConfig,
    sheet_cols: &[ExcelColumnMapping],
    available_sources: &[ExcelSourceRef],
) -> ProfileReconcileReport {
    let source_matched = available_sources.iter().any(|s| {
        if profile_src.source_kind == "table" && s.kind == ExcelSourceKind::Table {
            s.table_name.as_deref() == profile_src.table_name.as_deref()
        } else {
            s.sheet_name == profile_src.sheet_name
        }
    });

    let sheet_norm: HashSet<String> = sheet_cols
        .iter()
        .map(|c| normalize_match_name(&c.source_name))
        .collect();
    let prof_norm: HashSet<String> = profile_src
        .columns
        .iter()
        .map(|c| normalize_match_name(&c.source_name))
        .collect();

    let new_sheet_columns: Vec<String> = sheet_cols
        .iter()
        .filter(|c| !prof_norm.contains(&normalize_match_name(&c.source_name)))
        .map(|c| c.source_name.clone())
        .collect();

    let missing_sheet_columns: Vec<String> = profile_src
        .columns
        .iter()
        .filter(|c| !sheet_norm.contains(&normalize_match_name(&c.source_name)))
        .map(|c| c.source_name.clone())
        .collect();

    let mut missing_schema_targets = Vec::new();
    let target_td = doc.schema.types.values().find(|t| {
        normalize_match_name(&t.name) == normalize_match_name(&profile_src.target_block_name)
    });
    for pc in &profile_src.columns {
        if let Some(tname) = &pc.target_col_name {
            let exists = target_td.is_some_and(|td| {
                td.scalar_fields()
                    .any(|f| normalize_match_name(&f.name) == normalize_match_name(tname))
            });
            if !exists {
                missing_schema_targets.push(tname.clone());
            }
        }
    }

    ProfileReconcileReport {
        new_sheet_columns,
        missing_sheet_columns,
        missing_schema_targets,
        source_matched,
    }
}

/// Exporta perfil para JSON portátil sem caminhos nem valores de amostra (`I103`, `I104`).
pub fn export_profile_json(cfg: &ImportProfileConfig) -> Result<String, ImportExportError> {
    serde_json::to_string_pretty(cfg).map_err(|e| ImportExportError::Excel(e.to_string()))
}

/// Importa perfil JSON portátil com tolerância a versão/campos novos e nunca ativa exclusão (`I102`, `I104`, `I123`).
pub fn import_profile_json(raw: &str) -> Result<ImportProfileConfig, ImportExportError> {
    let mut cfg: ImportProfileConfig =
        serde_json::from_str(raw).map_err(|e| ImportExportError::Excel(e.to_string()))?;
    // Salvaguarda I123: nunca ativa exclusão automaticamente ao carregar perfil.
    cfg.delete_missing_requested = false;
    Ok(cfg)
}

/// Gera a configuração inicial de perfil de reimportação após exportação Excel (`E38`–`E42`).
#[must_use]
pub fn build_export_reimport_profile(
    doc: &Document,
    exported_blocks: &[crate::excel_export::ExportedBlockMeta],
    exclude_calculated_fields: bool,
) -> ImportProfileConfig {
    let sources = exported_blocks
        .iter()
        .map(|meta| {
            let tid = meta.type_id;
            let sheet_name = &meta.sheet_name;
            let table_name = &meta.table_name;
            let parent_link = &meta.parent_link_col;
            let key_col = &meta.key_col_name;
            let col_names = &meta.headers;
            let block_name = doc
                .schema
                .type_def(tid)
                .map(|t| t.name.clone())
                .unwrap_or_else(|| sheet_name.clone());
            let cols = col_names
                .iter()
                .map(|cn| {
                    let is_calc = doc.schema.type_def(tid).is_some_and(|td| {
                        td.scalar_fields()
                            .any(|f| f.name == *cn && f.is_calculated())
                    });
                    ProfileColumnConfig {
                        source_name: cn.clone(),
                        target_col_name: Some(cn.clone()),
                        include: !(exclude_calculated_fields && is_calc),
                        allow_update: !is_calc,
                        create_if_missing: false,
                        col_type: "general".to_string(),
                        replace_formula: false,
                    }
                })
                .collect();
            ProfileSourceConfig {
                source_kind: "table".to_string(),
                sheet_name: sheet_name.clone(),
                table_name: Some(table_name.clone()),
                target_block_name: block_name,
                has_header: true,
                header_row_1based: Some(1),
                parent_link_col_name: parent_link.clone(),
                parent_key_col_name: key_col.clone(),
                merge_key_cols: key_col.iter().cloned().collect(),
                merge_existing_policy: "overwrite_non_empty".to_string(),
                merge_new_policy: "create".to_string(),
                case_insensitive_keys: true,
                columns: cols,
            }
        })
        .collect();
    ImportProfileConfig {
        version: 2,
        mode: "merge".to_string(),
        target_sheet_uuid: None,
        target_sheet_name: None,
        sources,
        error_policy: ImportErrorPolicy::AbortAll,
        dirty_options: DirtySheetOptions::default(),
        replace_all_formulas: false,
        delete_missing_requested: false,
    }
}

/// Constrói entrada simples de histórico de importação (`I124`, sem caminho absoluto da origem).
#[must_use]
#[allow(clippy::too_many_arguments)]
pub fn make_import_history_entry(
    source_path: &Path,
    mode: &str,
    target_blocks: Vec<String>,
    inserted: usize,
    updated: usize,
    deleted: usize,
    ignored: usize,
    errors: usize,
    profile_used: Option<String>,
    backup_path: Option<&Path>,
) -> nestor_core::ImportHistoryEntry {
    let source_file = source_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("planilha.xlsx")
        .to_string();
    let backup_file = backup_path
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .map(str::to_string);
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    nestor_core::ImportHistoryEntry {
        id: uuid_like_id(secs),
        occurred_at: format!("unix:{secs}"),
        source_file,
        mode: mode.to_string(),
        sheet_id: None,
        sheet_name: None,
        target_blocks,
        inserted,
        updated,
        deleted,
        ignored,
        errors,
        profile_used,
        backup_file,
    }
}

fn uuid_like_id(secs: u64) -> String {
    format!("{}-{}", RecordId::new().0, secs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use nestor_core::synthetic::build_demo_document;

    #[test]
    fn dirty_sheet_handles_merged_double_header_totals_hidden_and_leading_zeros() {
        let path = std::env::temp_dir().join(format!(
            "nestor_xl_dirty_{}.xlsx",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut wb = rust_xlsxwriter::Workbook::new();
        let ws = wb.add_worksheet();
        ws.set_name("Dados").unwrap();
        // Cabeçalho duplo (I87)
        ws.write_string(0, 0, "Produto").unwrap();
        ws.write_string(0, 1, "Código").unwrap();
        ws.write_string(1, 0, "Grupo").unwrap();
        ws.write_string(1, 1, "CEP").unwrap();
        // Linha 2: mesclada verticalmente 2..=3 na col 0 + CEP com zero à esquerda (I86, I91)
        ws.merge_range(2, 0, 3, 0, "Eletrônicos", &rust_xlsxwriter::Format::new())
            .unwrap();
        ws.write_string(2, 1, "01001000").unwrap();
        ws.write_string(3, 1, "02002000").unwrap();
        // Linha 4: oculta (I89)
        ws.write_string(4, 0, "Oculto").unwrap();
        ws.write_string(4, 1, "09999999").unwrap();
        ws.set_row_hidden(4).unwrap();
        // Linha 5: total (I88)
        ws.write_string(5, 0, "Total").unwrap();
        ws.write_number(5, 1, 99.0).unwrap();
        wb.save(&path).unwrap();

        let dirty = DirtySheetOptions {
            expand_merged_cells: true,
            merge_double_header: true,
            ignore_total_rows: true,
            ignore_hidden_rows: true,
            preserve_leading_zeros_text: true,
        };
        let extra =
            preview_excel_sheet_dirty(&path, "Dados", true, Some(1), "Coluna", &dirty).unwrap();
        assert_eq!(extra.merged_cells_expanded, 1);
        assert_eq!(extra.ignored_hidden_rows, 1);
        assert_eq!(extra.ignored_total_rows, 1);
        let prev = extra.preview.unwrap();
        assert_eq!(prev.total_data_rows, 2);
        assert_eq!(prev.columns[0].target_name, "Produto – Grupo");
        assert_eq!(prev.columns[1].target_name, "Código – CEP");
        assert_eq!(prev.columns[1].choice, ExcelColumnTypeChoice::GeneralText);
        assert_eq!(prev.sample_rows[1][0], "Eletrônicos");

        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn profile_json_ignores_unknown_fields_and_clears_delete_flag() {
        let raw = r#"{
            "version": 99,
            "mode": "merge",
            "delete_missing_requested": true,
            "future_unknown_field": 123,
            "sources": [
                {
                    "sheet_name": "Pedido",
                    "target_block_name": "Pedido",
                    "columns": [
                        {"source_name": "Cliente", "target_col_name": "Cliente", "include": true}
                    ]
                }
            ]
        }"#;
        let cfg = import_profile_json(raw).unwrap();
        assert!(!cfg.delete_missing_requested); // I123
        assert_eq!(cfg.sources.len(), 1);

        let (doc, _) = build_demo_document();
        let sheet_cols = vec![
            ExcelColumnMapping {
                source_index: 0,
                source_name: "Cliente".into(),
                target_name: "Cliente".into(),
                choice: ExcelColumnTypeChoice::GeneralText,
                include: true,
            },
            ExcelColumnMapping {
                source_index: 1,
                source_name: "ColunaExtra".into(),
                target_name: "ColunaExtra".into(),
                choice: ExcelColumnTypeChoice::GeneralText,
                include: true,
            },
        ];
        let rep = reconcile_profile_with_sheet(
            &doc,
            &cfg.sources[0],
            &sheet_cols,
            &[ExcelSourceRef::sheet("Pedido")],
        );
        assert!(rep.source_matched);
        assert_eq!(rep.new_sheet_columns, vec!["ColunaExtra".to_string()]);
        assert!(rep.missing_sheet_columns.is_empty());
        assert!(rep.missing_schema_targets.is_empty());
    }

    #[test]
    fn read_xlsx_hidden_rows_and_cols_handles_u64_overflow_without_panic() {
        use std::io::Write;
        let path = std::env::temp_dir().join(format!(
            "nestor_xl_col_overflow_{}.xlsx",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        {
            let f = File::create(&path).unwrap();
            let mut zw = zip::ZipWriter::new(f);
            let opt = zip::write::SimpleFileOptions::default();
            zw.start_file("xl/workbook.xml", opt).unwrap();
            zw.write_all(br#"<?xml version="1.0" encoding="UTF-8"?><workbook><sheets><sheet name="Dados" r:id="rId1"/></sheets></workbook>"#).unwrap();
            zw.start_file("xl/_rels/workbook.xml.rels", opt).unwrap();
            zw.write_all(br#"<?xml version="1.0" encoding="UTF-8"?><Relationships><Relationship Id="rId1" Target="worksheets/sheet1.xml"/></Relationships>"#).unwrap();
            zw.start_file("xl/worksheets/sheet1.xml", opt).unwrap();
            zw.write_all(br#"<?xml version="1.0" encoding="UTF-8"?><worksheet><cols><col min="18446744073709551000" max="18446744073709551005" hidden="1"/></cols></worksheet>"#).unwrap();
            zw.finish().unwrap();
        }
        let (_rows, cols) = read_xlsx_hidden_rows_and_cols(&path, "Dados");
        let _ = std::fs::remove_file(&path);
        assert!(cols.is_empty());
    }

    #[test]
    fn giant_merge_cell_clamped_and_fast() {
        use std::io::{Read, Write};
        let path = std::env::temp_dir().join(format!(
            "nestor_xl_giant_merge_{}.xlsx",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let raw_path = std::env::temp_dir().join(format!(
            "nestor_xl_giant_merge_raw_{}.xlsx",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut wb = rust_xlsxwriter::Workbook::new();
        let ws = wb.add_worksheet();
        ws.set_name("Dados").unwrap();
        ws.write_string(0, 0, "Col").unwrap();
        ws.write_string(1, 0, "Val").unwrap();
        wb.save(&raw_path).unwrap();

        // Copia o xlsx injetando <mergeCells><mergeCell ref="A1:XFD2000"/></mergeCells>
        {
            let in_f = File::open(&raw_path).unwrap();
            let mut zr = ZipArchive::new(in_f).unwrap();
            let out_f = File::create(&path).unwrap();
            let mut zw = zip::ZipWriter::new(out_f);
            let opt = zip::write::SimpleFileOptions::default();
            for i in 0..zr.len() {
                let mut entry = zr.by_index(i).unwrap();
                let name = entry.name().unwrap().to_string();
                let mut buf = Vec::new();
                entry.read_to_end(&mut buf).unwrap();
                if name == "xl/worksheets/sheet1.xml" {
                    let s = String::from_utf8(buf).unwrap();
                    let patched = s.replace(
                        "</sheetData>",
                        "</sheetData><mergeCells count=\"1\"><mergeCell ref=\"A1:XFD1048576\"/></mergeCells>",
                    );
                    buf = patched.into_bytes();
                }
                zw.start_file(&name, opt).unwrap();
                zw.write_all(&buf).unwrap();
            }
            zw.finish().unwrap();
        }
        let _ = std::fs::remove_file(&raw_path);

        let t0 = std::time::Instant::now();
        let res = preview_excel_sheet_dirty(
            &path,
            "Dados",
            true,
            Some(1),
            "Coluna",
            &DirtySheetOptions::default(),
        );
        let dt = t0.elapsed();
        let _ = std::fs::remove_file(&path);
        assert!(res.is_ok(), "preview failed: {res:?}");
        assert!(
            dt < std::time::Duration::from_secs(1),
            "giant mergeCell took {dt:?}"
        );
    }

    #[test]
    fn csv_hardening_and_zip_path_traversal_guard_l02() {
        use crate::csv::{export_csv_block, export_csv_block_with_options};
        use crate::excel_merge::{merge_diffs_to_csv_localized, MergeDiffItem, MergeDiffKind};
        use nestor_core::synthetic::build_demo_document;

        // 1. Relatórios de validação e diff neutralizam fórmulas por padrão
        let errs = vec![ImportValidationError {
            source: "=cmd|'/C calc'!A0".into(),
            row_1based: 2,
            col_name: "+Col".into(),
            raw_value: "@SUM(1,2)".into(),
            reason: "-err".into(),
            severity: ValidationSeverity::Error,
        }];
        let err_csv = validation_errors_to_csv_localized(&errs, ';', Locale::PtBr);
        assert!(err_csv.contains("'=cmd|'/C calc'!A0"));
        assert!(err_csv.contains("'+Col"));
        assert!(err_csv.contains("'@SUM(1,2)"));
        assert!(err_csv.contains("'-err"));

        let diffs = vec![MergeDiffItem {
            block_name: "Pedido".into(),
            row_1based: 3,
            record_id: None,
            col_name: "Obs".into(),
            kind: MergeDiffKind::Update,
            old_value: "-old".into(),
            new_value: "=HYPERLINK(\"x\")".into(),
        }];
        let diff_csv = merge_diffs_to_csv_localized(&diffs, ';', Locale::PtBr);
        assert!(diff_csv.contains("'-old"));
        assert!(diff_csv.contains("\"'=HYPERLINK(\"\"x\"\")\""));

        // 2. Exportação CSV de dados mantém neutralização desligada por padrão, mas opcional
        let (mut doc, ids) = build_demo_document();
        let r0 = doc.root_records[0];
        doc.record_mut(r0)
            .unwrap()
            .set_scalar(ids.ped_cliente, Value::Text("=1+1".into()));
        let default_csv = export_csv_block(&doc, None, ids.root_type, ';').unwrap();
        assert!(default_csv.csv_text.contains(";=1+1;"));
        let hardened_csv =
            export_csv_block_with_options(&doc, None, ids.root_type, ';', true).unwrap();
        assert!(hardened_csv.csv_text.contains(";'=1+1;"));

        // 3. Guarda canônica contra path traversal em entradas ZIP
        assert_eq!(
            safe_zip_entry_path("xl", "worksheets/sheet1.xml").as_deref(),
            Some("xl/worksheets/sheet1.xml")
        );
        assert_eq!(
            safe_zip_entry_path("xl/worksheets", "../comments1.xml").as_deref(),
            Some("xl/comments1.xml")
        );
        assert_eq!(
            safe_zip_entry_path("xl", "/xl/worksheets/sheet2.xml").as_deref(),
            Some("xl/worksheets/sheet2.xml")
        );
        assert!(safe_zip_entry_path("xl", "../../etc/passwd").is_none());
        assert!(safe_zip_entry_path("xl/worksheets", "../../../secret").is_none());
        assert!(safe_zip_entry_path("xl", "C:\\Windows\\win.ini").is_none());
        assert!(safe_zip_entry_path("xl", "bad\0entry.xml").is_none());
    }

    #[test]
    fn preview_dirty_sheet_uses_real_type_inference_for_decimals_dates_and_bools() {
        use rust_xlsxwriter::Workbook;

        let dir = std::env::temp_dir().join(format!("nestor_l03_val_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let xlsx_path = dir.join("dirty_types.xlsx");

        let mut wb = Workbook::new();
        let ws = wb.add_worksheet();
        ws.write_string(0, 0, "Valor").unwrap();
        ws.write_string(0, 1, "Ativo").unwrap();
        ws.write_string(0, 2, "Data").unwrap();
        ws.write_string(0, 3, "CEP").unwrap();
        ws.write_number(1, 0, 12.5).unwrap();
        ws.write_boolean(1, 1, true).unwrap();
        ws.write_string(1, 2, "2026-05-10").unwrap();
        ws.write_string(1, 3, "01020").unwrap();
        wb.save(&xlsx_path).unwrap();

        let dirty = DirtySheetOptions {
            preserve_leading_zeros_text: true,
            ..DirtySheetOptions::default()
        };
        let prev =
            preview_excel_sheet_dirty(&xlsx_path, "Sheet1", true, None, "Col", &dirty).unwrap();
        let sheet_prev = prev.preview.unwrap();
        assert_eq!(sheet_prev.columns[0].choice, ExcelColumnTypeChoice::Decimal);
        assert_eq!(sheet_prev.columns[1].choice, ExcelColumnTypeChoice::Boolean);
        assert_eq!(sheet_prev.columns[2].choice, ExcelColumnTypeChoice::Date);
        assert_eq!(
            sheet_prev.columns[3].choice,
            ExcelColumnTypeChoice::GeneralText
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
