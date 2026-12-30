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

//! Exportação hierárquica de documentos Nestor para `.xlsx` via `rust_xlsxwriter`.
//!
//! Gera um único arquivo com uma sheet e um `ListObject` (`tbPascalCase`) por bloco,
//! coluna de ligação nos filhos, valores avaliados de fórmulas, tipos nativos do Excel,
//! formatação apenas do tipo de dado por coluna e gravação atômica via `.tmp` + `rename`
//! (`requisitos-exportacao-excel.md`, Ondas 1 e 2).

use crate::excel_import::{deduplicate_headers, normalize_match_name};
use crate::ImportExportError;
use nestor_core::{
    CellAddress, CurrencyPosition, DateFormat, Document, FieldDef, FieldId, Format, NegativeStyle,
    NumberFormat, RecordId, ScalarKind, TypeId, UniquePolicy, UniqueScope, Value,
};
use nestor_formulas::{AllRecordsScope, EvalCache};
use nestor_i18n::{fmt1, fmt2, fmt3, Locale};
use nestor_view::{ViewCache, ViewState};
use rust_xlsxwriter::{
    ExcelDateTime, Format as XlsxFormat, Table, TableColumn, TableStyle, Workbook, Worksheet,
};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

/// Estratégia de chave sintética quando o bloco pai não possui coluna única válida (E32–E34).
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum ParentKeyFallback {
    #[default]
    Uid,
    SequentialId,
}

pub const EXCEL_MAX_ROWS: usize = 1_048_576;
pub const EXCEL_MAX_COLS: usize = 16_384;
pub const EXCEL_MAX_CELL_CHARS: usize = 32_767;

/// Opções de exportação `.xlsx` (Ondas 1–6).
#[derive(Clone, Debug, Default)]
pub struct ExcelExportOptions {
    pub is_en: bool,
    pub locale: Option<Locale>,
    pub only_visible_records: bool,
    pub only_visible_columns: bool,
    pub exclude_calculated_fields: bool,
    /// Subconjunto opcional de blocos marcados (E24); `None` exporta todos os blocos.
    pub selected_blocks: Option<HashSet<TypeId>>,
    /// Subconjunto opcional de colunas marcadas por bloco (E25); `None` exporta todas.
    pub selected_fields: Option<HashMap<TypeId, HashSet<FieldId>>>,
    /// Chave alternativa escolhida quando não há coluna exclusiva única (E32, E34).
    pub parent_key_fallback: ParentKeyFallback,
    /// Escolha explícita de coluna-chave por bloco pai (`Some(None)` força `uid`/`id`, E30).
    pub explicit_parent_keys: HashMap<TypeId, Option<FieldId>>,
    /// Ativa gravação em fluxo (`constant_memory`) mesmo em blocos menores (E44).
    pub low_memory: bool,
    /// Trunca células/linhas além dos limites do Excel ao exportar (E45).
    pub truncate_to_excel_limits: bool,
    /// Inclui coluna `uid` também nos blocos folha para mesclagem exata de ida e volta (E43, I117).
    pub export_uid_for_all_blocks: bool,
}

impl ExcelExportOptions {
    #[must_use]
    pub fn resolved_locale(&self) -> Locale {
        self.locale
            .unwrap_or_else(|| Locale::from_is_en(self.is_en))
    }
}

/// Resolução da chave de ligação de um bloco pai para seus filhos (E30–E36).
#[derive(Clone, Debug)]
pub struct ParentKeyDecision {
    pub parent_type_id: TypeId,
    pub parent_block_name: String,
    /// Campo usado como chave (`None` quando recorre a `uid` ou `id` sequencial).
    pub key_field_id: Option<FieldId>,
    pub key_col_name: String,
    pub fallback_used: Option<ParentKeyFallback>,
    pub disqualified_non_unique: bool,
    pub empty_key_count: usize,
    pub candidates: Vec<(FieldId, String)>,
}

/// Prévia de avisos antes de iniciar a exportação `.xlsx` (E26, E28, E30–E35).
#[derive(Clone, Debug, Default)]
pub struct ExcelExportPreflight {
    /// Quantidade de células com valor fixo ou fórmula própria em colunas calculadas omitidas (E26).
    pub omitted_override_cells: usize,
    /// Blocos marcados cujo bloco pai foi desmarcado (E28).
    pub orphaned_checked_blocks: Vec<String>,
    /// Resoluções de chave para cada bloco que possui filhos exportáveis (E30–E35).
    pub parent_keys: Vec<ParentKeyDecision>,
    /// Avisos de limites do Excel (`1.048.576` linhas, `16.384` colunas, `32.767` caracteres, E45).
    pub limit_warnings: Vec<String>,
}

/// Analisa as opções de exportação e gera avisos preventivos para a UI (E26, E28, E30–E35).
#[must_use]
pub fn preflight_excel_export(doc: &Document, opts: &ExcelExportOptions) -> ExcelExportPreflight {
    let mut out = ExcelExportPreflight::default();
    let ordered = doc.schema.preorder_types();

    if opts.exclude_calculated_fields {
        for addr in doc.cell_overrides.keys() {
            if let Some((tid, fdef)) = doc.schema.find_field(addr.field_id) {
                let block_selected = opts
                    .selected_blocks
                    .as_ref()
                    .is_none_or(|s| s.contains(&tid));
                let col_selected = opts
                    .selected_fields
                    .as_ref()
                    .and_then(|m| m.get(&tid))
                    .is_none_or(|s| s.contains(&addr.field_id));
                if block_selected && col_selected && fdef.is_calculated() {
                    out.omitted_override_cells += 1;
                }
            }
        }
    }

    if let Some(sel_blocks) = &opts.selected_blocks {
        for (tid, _) in &ordered {
            if !sel_blocks.contains(tid) {
                continue;
            }
            if let Some((parent_tid, _)) = doc.schema.parent_of_type(*tid) {
                if !sel_blocks.contains(&parent_tid) {
                    if let Some(td) = doc.schema.type_def(*tid) {
                        out.orphaned_checked_blocks.push(td.name.clone());
                    }
                }
            }
        }
    }

    let eval_cache = EvalCache::new(doc);
    let mut seen_parents = HashSet::new();
    for (tid, _) in &ordered {
        let block_selected = opts
            .selected_blocks
            .as_ref()
            .is_none_or(|s| s.contains(tid));
        if !block_selected {
            continue;
        }
        if let Some((parent_tid, _)) = doc.schema.parent_of_type(*tid) {
            if seen_parents.insert(parent_tid) {
                out.parent_keys.push(resolve_parent_key(
                    doc,
                    None,
                    Some(&eval_cache),
                    parent_tid,
                    opts,
                ));
            }
        }
    }

    out.limit_warnings = check_excel_limits(doc, &ordered, opts);
    out
}

fn check_excel_limits(
    doc: &Document,
    ordered: &[(TypeId, Option<FieldId>)],
    opts: &ExcelExportOptions,
) -> Vec<String> {
    let ex = &opts.resolved_locale().strings().excel;
    let mut warns = Vec::new();
    for (tid, _) in ordered {
        let block_selected = opts
            .selected_blocks
            .as_ref()
            .is_none_or(|s| s.contains(tid));
        if !block_selected {
            continue;
        }
        let Some(td) = doc.schema.type_def(*tid) else {
            continue;
        };
        let row_cnt = doc.iter_records().filter(|r| r.type_id == *tid).count();
        let col_cnt = td.scalar_fields().count() + 1;
        if row_cnt >= EXCEL_MAX_ROWS {
            warns.push(fmt3(
                &ex.err_export_rows_limit,
                &td.name,
                row_cnt,
                EXCEL_MAX_ROWS,
            ));
        }
        if col_cnt > EXCEL_MAX_COLS {
            warns.push(fmt3(
                &ex.err_export_cols_limit,
                &td.name,
                col_cnt,
                EXCEL_MAX_COLS,
            ));
        }
    }
    let mut long_cells = 0usize;
    for rec in doc.iter_records() {
        for v in rec.scalar_values.values() {
            if let Value::Text(s) = v {
                if s.chars().count() > EXCEL_MAX_CELL_CHARS {
                    long_cells += 1;
                }
            }
        }
    }
    if long_cells > 0 {
        warns.push(fmt2(
            &ex.warn_export_long_cells,
            long_cells,
            EXCEL_MAX_CELL_CHARS,
        ));
    }
    warns
}

/// Metadados por bloco exportado usados para gerar perfil de reimportação (E38–E42).
#[derive(Clone, Debug)]
pub struct ExportedBlockMeta {
    pub type_id: TypeId,
    pub sheet_name: String,
    pub table_name: String,
    pub parent_link_col: Option<String>,
    pub key_col_name: Option<String>,
    pub headers: Vec<String>,
}

/// Contadores de sanitização/robustez registrados no log da exportação (E49–E54).
#[derive(Clone, Debug, Default)]
pub struct ExportSanitizeStats {
    pub sanitized_control_chars: usize,
    pub dates_before_1900_as_text: usize,
    pub long_numbers_as_text: usize,
    pub truncated_cells: usize,
}

/// Resumo final da exportação `.xlsx` (E16, E49–E54).
#[derive(Clone, Debug)]
pub struct ExcelExportResult {
    pub sheets_exported: usize,
    pub tables_exported: usize,
    pub rows_exported: usize,
    pub warnings: Vec<String>,
    pub sanitize_stats: ExportSanitizeStats,
    pub exported_blocks: Vec<ExportedBlockMeta>,
    pub export_log: Vec<String>,
}

/// Entrada de uma aba para exportação multi-abas `.xlsx` (`T26`, `T27`).
pub struct MultiSheetExportInput<'a> {
    pub sheet_name: &'a str,
    pub doc: &'a Document,
    pub view: &'a ViewState,
    pub cache: Option<&'a ViewCache>,
}

/// Pares `(nomes_de_sheet_por_bloco, nomes_de_tabela_por_bloco)` alocados por aba (`T27`).
pub type AllocatedXlsxNames = (Vec<HashMap<TypeId, String>>, Vec<HashMap<TypeId, String>>);

/// Aloca nomes válidos e globalmente únicos (case-insensitive) de planilhas Excel (`<= 31` chars)
/// e de tabelas `ListObject` (`tb...`) para 1 ou várias abas do Nestor (`T27`).
///
/// - Quando `sheets.len() == 1`, preserva integralmente `<Bloco>` e `tb<BlocoPascal>`.
/// - Quando `sheets.len() > 1`, desambigua proporcionalmente `<Aba> - <Bloco>` (respeitando o
///   limite de 31 caracteres do Excel) e gera `ListObject` globalmente único `tb<Aba>_<Bloco>`.
#[must_use]
pub fn allocate_xlsx_names(
    sheets: &[(&str, &Document)],
    fallback_block: &str,
) -> AllocatedXlsxNames {
    let multi = sheets.len() > 1;
    let mut used_sheets = HashSet::new();
    let mut used_tables = HashSet::new();
    let mut out_sheets = Vec::with_capacity(sheets.len());
    let mut out_tables = Vec::with_capacity(sheets.len());

    for (tab_name, doc) in sheets {
        let mut s_map = HashMap::new();
        let mut t_map = HashMap::new();
        for (tid, _) in doc.schema.preorder_types() {
            let block_name = doc
                .schema
                .type_def(tid)
                .map(|t| t.name.as_str())
                .unwrap_or(fallback_block);
            let raw_sheet = if multi {
                let clean_tab: String = tab_name
                    .chars()
                    .filter(|&c| !matches!(c, '\\' | '/' | '?' | '*' | '[' | ']' | ':'))
                    .collect::<String>()
                    .trim()
                    .trim_matches('\'')
                    .to_string();
                let clean_blk: String = block_name
                    .chars()
                    .filter(|&c| !matches!(c, '\\' | '/' | '?' | '*' | '[' | ']' | ':'))
                    .collect::<String>()
                    .trim()
                    .trim_matches('\'')
                    .to_string();
                let tab_part = if clean_tab.is_empty() {
                    fallback_block
                } else {
                    clean_tab.as_str()
                };
                let blk_part = if clean_blk.is_empty() {
                    fallback_block
                } else {
                    clean_blk.as_str()
                };
                // 31 chars max: " - " = 3 chars -> 28 chars disponíveis distribuídos proporcionalmente
                let tab_len = tab_part.chars().count();
                let blk_len = blk_part.chars().count();
                if tab_len + 3 + blk_len <= 31 {
                    format!("{tab_part} - {blk_part}")
                } else {
                    let tab_budget = if blk_len < 14 {
                        28usize.saturating_sub(blk_len)
                    } else if tab_len < 14 {
                        tab_len
                    } else {
                        14
                    };
                    let blk_budget = 28usize.saturating_sub(tab_budget);
                    format!(
                        "{} - {}",
                        truncate_chars(tab_part, tab_budget),
                        truncate_chars(blk_part, blk_budget)
                    )
                }
            } else {
                block_name.to_string()
            };
            let raw_table = if multi {
                format!("{tab_name}_{block_name}")
            } else {
                block_name.to_string()
            };
            let sname = sanitize_sheet_name(&raw_sheet, &mut used_sheets);
            let tname = to_table_name(&raw_table, &mut used_tables);
            s_map.insert(tid, sname);
            t_map.insert(tid, tname);
        }
        out_sheets.push(s_map);
        out_tables.push(t_map);
    }

    (out_sheets, out_tables)
}

/// Exporta uma ou várias abas do Nestor para `.xlsx` de forma atômica (`.tmp` → `rename`, `T26`, `T27`).
pub fn export_workbook_to_xlsx(
    sheets: &[MultiSheetExportInput<'_>],
    dest_path: &Path,
    opts: &ExcelExportOptions,
    progress: &dyn Fn(usize, usize),
    cancel: &AtomicBool,
) -> Result<ExcelExportResult, ImportExportError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(ImportExportError::Cancelled);
    }
    let tmp_path = nestor_core::atomic_fs::reserve_unique_temp_path(dest_path, false)?;

    let write_res = (|| -> Result<ExcelExportResult, ImportExportError> {
        let loc_strings = opts.resolved_locale().strings();
        let ex = &loc_strings.excel;
        let fallback_block = loc_strings.address_bar.fallback_block.as_str();
        let name_pairs: Vec<(&str, &Document)> =
            sheets.iter().map(|s| (s.sheet_name, s.doc)).collect();
        let (all_sheet_names, all_table_names) = allocate_xlsx_names(&name_pairs, fallback_block);

        let is_multi = sheets.len() > 1;
        let per_sheet_types: Vec<Vec<(TypeId, Option<FieldId>)>> = sheets
            .iter()
            .map(|s| {
                s.doc
                    .schema
                    .preorder_types()
                    .into_iter()
                    .filter(|(tid, _)| {
                        if is_multi {
                            true
                        } else {
                            opts.selected_blocks
                                .as_ref()
                                .is_none_or(|set| set.contains(tid))
                        }
                    })
                    .collect()
            })
            .collect();

        let total_blocks: usize = per_sheet_types.iter().map(Vec::len).sum::<usize>().max(1);
        let mut workbook = Workbook::new();
        let header_fmt = XlsxFormat::new().set_bold();
        let mut total_rows_exported = 0usize;
        let mut total_sheets_exported = 0usize;
        let mut warnings = Vec::new();
        let mut stats = ExportSanitizeStats::default();
        let mut exported_blocks = Vec::new();
        let mut export_log = Vec::new();
        let mut progress_done = 0usize;

        export_log.push(format!(
            "Start export: tabs={}, blocks={}, only_visible_records={}, only_visible_cols={}, exclude_calc={}, low_memory={}",
            sheets.len(),
            total_blocks,
            opts.only_visible_records,
            opts.only_visible_columns,
            opts.exclude_calculated_fields,
            opts.low_memory
        ));

        for (s_idx, sheet_in) in sheets.iter().enumerate() {
            let effective_opts = if is_multi {
                let mut o = opts.clone();
                o.selected_blocks = None;
                o.selected_fields = None;
                o
            } else {
                opts.clone()
            };
            let exported_here = write_document_blocks_to_xlsx(
                &mut workbook,
                &header_fmt,
                sheet_in.doc,
                sheet_in.view,
                sheet_in.cache,
                &per_sheet_types[s_idx],
                &all_sheet_names[s_idx],
                &all_table_names[s_idx],
                &effective_opts,
                progress,
                &mut progress_done,
                total_blocks,
                cancel,
                &mut total_rows_exported,
                &mut warnings,
                &mut stats,
                &mut exported_blocks,
                &mut export_log,
            )?;
            total_sheets_exported += exported_here;
        }

        if stats.sanitized_control_chars > 0 {
            warnings.push(fmt1(
                &ex.warn_export_xml_stripped,
                stats.sanitized_control_chars,
            ));
        }
        if stats.dates_before_1900_as_text > 0 {
            warnings.push(fmt1(
                &ex.warn_export_pre1900_dates,
                stats.dates_before_1900_as_text,
            ));
        }
        if stats.long_numbers_as_text > 0 {
            warnings.push(fmt1(
                &ex.warn_export_long_numbers,
                stats.long_numbers_as_text,
            ));
        }
        if stats.truncated_cells > 0 {
            warnings.push(fmt1(&ex.warn_export_cells_truncated, stats.truncated_cells));
        }
        export_log.push(format!(
            "Done export: {} sheets, {} rows exported, {} warnings",
            total_sheets_exported,
            total_rows_exported,
            warnings.len()
        ));

        progress(total_blocks, total_blocks);
        workbook
            .save(&tmp_path)
            .map_err(|e| ImportExportError::Excel(e.to_string()))?;

        Ok(ExcelExportResult {
            sheets_exported: total_sheets_exported,
            tables_exported: total_sheets_exported,
            rows_exported: total_rows_exported,
            warnings,
            sanitize_stats: stats,
            exported_blocks,
            export_log,
        })
    })();

    match write_res {
        Ok(res) => {
            if let Ok(f) = fs::File::open(&tmp_path) {
                let _ = f.sync_all();
            }
            if let Err(err) = nestor_core::atomic_fs::replace_file_atomic(&tmp_path, dest_path) {
                let _ = fs::remove_file(&tmp_path);
                return Err(err.into());
            }
            Ok(res)
        }
        Err(e) => {
            let _ = fs::remove_file(&tmp_path);
            Err(e)
        }
    }
}

/// Exporta o documento para `.xlsx` de forma atômica (`.tmp` → `rename`, E02–E23, E52).
pub fn export_document_to_xlsx(
    doc: &Document,
    view: &ViewState,
    cache: Option<&ViewCache>,
    dest_path: &Path,
    opts: &ExcelExportOptions,
    progress: &dyn Fn(usize, usize),
    cancel: &AtomicBool,
) -> Result<ExcelExportResult, ImportExportError> {
    let single = [MultiSheetExportInput {
        sheet_name: &doc.title,
        doc,
        view,
        cache,
    }];
    export_workbook_to_xlsx(&single, dest_path, opts, progress, cancel)
}

#[allow(clippy::too_many_arguments)]
fn write_document_blocks_to_xlsx(
    workbook: &mut Workbook,
    header_fmt: &XlsxFormat,
    doc: &Document,
    view: &ViewState,
    cache: Option<&ViewCache>,
    ordered_types: &[(TypeId, Option<FieldId>)],
    sheet_names: &HashMap<TypeId, String>,
    table_names: &HashMap<TypeId, String>,
    opts: &ExcelExportOptions,
    progress: &dyn Fn(usize, usize),
    progress_done: &mut usize,
    total_blocks: usize,
    cancel: &AtomicBool,
    total_rows_exported: &mut usize,
    warnings: &mut Vec<String>,
    stats: &mut ExportSanitizeStats,
    exported_blocks: &mut Vec<ExportedBlockMeta>,
    export_log: &mut Vec<String>,
) -> Result<usize, ImportExportError> {
    let fallback_eval;
    let eval_ref = if cache.is_none() {
        fallback_eval = Some(EvalCache::new(doc));
        fallback_eval.as_ref()
    } else {
        None
    };
    let loc_strings = opts.resolved_locale().strings();
    let ex = &loc_strings.excel;
    let hidden_cols = if opts.only_visible_columns {
        view.hidden_fields_by_collapsed_groups(&doc.schema)
    } else {
        HashSet::new()
    };
    let mut col_fmt_cache: HashMap<FieldId, XlsxFormat> = HashMap::new();
    let fallback_col_prefix = loc_strings.schema_defaults.fallback_column_prefix.as_str();

    let mut parent_decisions: HashMap<TypeId, ParentKeyDecision> = HashMap::new();
    for (tid, via_field) in ordered_types {
        if via_field.is_some() {
            if let Some((parent_tid, _)) = doc.schema.parent_of_type(*tid) {
                parent_decisions
                    .entry(parent_tid)
                    .or_insert_with(|| resolve_parent_key(doc, cache, eval_ref, parent_tid, opts));
            }
        }
    }

    // Mapa pai RecordId -> id sequencial (E34), calculado na ordem exportada do bloco pai.
    let mut parent_seq_ids: HashMap<RecordId, usize> = HashMap::new();
    for (parent_tid, dec) in &parent_decisions {
        if dec.fallback_used == Some(ParentKeyFallback::SequentialId) {
            let parent_rids =
                collect_block_records_in_order(doc, cache, *parent_tid, opts.only_visible_records);
            for (i, pid) in parent_rids.into_iter().enumerate() {
                parent_seq_ids.insert(pid, i + 1);
            }
        }
    }

    let mut sheets_here = 0usize;
    for (tid, via_field) in ordered_types {
        if cancel.load(Ordering::Relaxed) {
            return Err(ImportExportError::Cancelled);
        }
        progress(*progress_done, total_blocks);
        *progress_done += 1;

        let Some(td) = doc.schema.type_def(*tid) else {
            continue;
        };
        let sname = sheet_names[tid].clone();
        let tname = table_names[tid].clone();

        let own_synthetic_key = parent_decisions
            .get(tid)
            .and_then(|d| d.fallback_used)
            .or_else(|| {
                opts.export_uid_for_all_blocks
                    .then_some(ParentKeyFallback::Uid)
            });

        let parent_link_info = via_field.and_then(|_| {
            doc.schema.parent_of_type(*tid).map(|(parent_tid, _)| {
                let parent_sheet = sheet_names
                    .get(&parent_tid)
                    .cloned()
                    .unwrap_or_else(|| ex.fallback_parent_col.clone());
                let dec = parent_decisions.get(&parent_tid).expect("parent_decision");
                (parent_tid, parent_sheet, dec.clone())
            })
        });

        if let Some(dec) = parent_decisions.get(tid) {
            if dec.empty_key_count > 0 {
                warnings.push(fmt3(
                    &ex.warn_export_empty_parent_keys,
                    &dec.parent_block_name,
                    dec.empty_key_count,
                    &dec.key_col_name,
                ));
            }
        }

        let selected_cols_for_type = opts.selected_fields.as_ref().and_then(|m| m.get(tid));
        let mut export_fields: Vec<&FieldDef> = td
            .scalar_fields()
            .filter(|f| selected_cols_for_type.is_none_or(|set| set.contains(&f.id)))
            .filter(|f| !hidden_cols.contains(&f.id))
            .filter(|f| !(opts.exclude_calculated_fields && f.is_calculated()))
            .collect();

        // I07: nunca descartar coluna real cujo nome coincida com a aba pai ou com a chave sintética;
        // desambigua os cabeçalhos sintéticos.
        let reserved_data_names: HashSet<String> = export_fields
            .iter()
            .map(|f| normalize_match_name(&f.name))
            .collect();

        let synthetic_col_name = match own_synthetic_key {
            Some(ParentKeyFallback::Uid) => Some("uid"),
            Some(ParentKeyFallback::SequentialId) => Some("id"),
            None => None,
        };

        let mut raw_headers = Vec::new();
        if let Some(syn_name) = synthetic_col_name {
            raw_headers.push(disambiguate_synthetic_header(
                syn_name,
                "_",
                true,
                &reserved_data_names,
                &raw_headers,
            ));
        }
        let own_syn_active = raw_headers.len();
        if let Some((_, ref parent_name, _)) = parent_link_info {
            raw_headers.push(disambiguate_synthetic_header(
                parent_name,
                "_pai",
                false,
                &reserved_data_names,
                &raw_headers,
            ));
        }
        for f in &export_fields {
            raw_headers.push(f.name.clone());
        }
        let mut headers = deduplicate_headers(&raw_headers, fallback_col_prefix);

        let mut rows_rids =
            collect_block_records_in_order(doc, cache, *tid, opts.only_visible_records);
        if opts.truncate_to_excel_limits && rows_rids.len() >= EXCEL_MAX_ROWS {
            let before = rows_rids.len();
            rows_rids.truncate(EXCEL_MAX_ROWS - 1);
            warnings.push(fmt3(
                &ex.warn_export_rows_truncated,
                &td.name,
                before,
                EXCEL_MAX_ROWS - 1,
            ));
        }
        if opts.truncate_to_excel_limits && headers.len() > EXCEL_MAX_COLS {
            warnings.push(fmt2(&ex.err_export_cols_exceeded, &td.name, EXCEL_MAX_COLS));
            headers.truncate(EXCEL_MAX_COLS);
            export_fields.truncate(EXCEL_MAX_COLS);
        }

        // E44: usa gravação em fluxo (`constant_memory`) em blocos grandes ou quando solicitado.
        let use_streaming = opts.low_memory || rows_rids.len() >= 2_000;
        let ws = if use_streaming {
            workbook
                .add_worksheet_with_constant_memory()
                .map_err(|e| ImportExportError::Excel(e.to_string()))?
        } else {
            workbook.add_worksheet()
        };
        ws.set_name(&sname)
            .map_err(|e| ImportExportError::Excel(e.to_string()))?;
        ws.set_freeze_panes(1, 0)
            .map_err(|e| ImportExportError::Excel(e.to_string()))?;

        // Largura aproximada das colunas a partir de `view.column_widths` / `f.width` (E20).
        let mut col_offset = 0u16;
        if own_syn_active > 0 {
            let _ = ws.set_column_width(col_offset, 38.0);
            col_offset += 1;
        }
        if parent_link_info.is_some() {
            let _ = ws.set_column_width(col_offset, 24.0);
            col_offset += 1;
        }
        let parent_link_col = if parent_link_info.is_some() {
            Some(own_syn_active as u16)
        } else {
            None
        };
        for (i, f) in export_fields.iter().enumerate() {
            let px = f
                .width
                .map(|w| w as f32)
                .or_else(|| view.column_widths.get(&f.id).copied())
                .unwrap_or(130.0);
            let chars = (px / 7.2).clamp(8.0, 60.0) as f64;
            let _ = ws.set_column_width(col_offset + i as u16, chars);

            col_fmt_cache.entry(f.id).or_insert_with(|| {
                let sk = f.scalar_kind().unwrap_or(ScalarKind::Text);
                let mut xfmt = XlsxFormat::new();
                if let Some(num_fmt) = map_nestor_format_to_excel(sk, &f.format, !opts.is_en) {
                    xfmt = xfmt.set_num_format(num_fmt);
                }
                xfmt
            });
        }

        // Linha de cabeçalho (A1 em diante, negrito neutro, E04, E21).
        let mut clean_headers = Vec::with_capacity(headers.len());
        for (ci, h) in headers.iter().enumerate() {
            let (clean_h, ctrl_cnt) = sanitize_xml_text(h);
            stats.sanitized_control_chars += ctrl_cnt;
            ws.write_string_with_format(0, ci as u16, &clean_h, header_fmt)
                .map_err(|e| ImportExportError::Excel(e.to_string()))?;
            clean_headers.push(clean_h);
        }

        // Linhas de dados agrupadas por pai (E11–E13, E19, E23, E30–E34, E48–E53).
        for (row_idx, &rid) in rows_rids.iter().enumerate() {
            if row_idx % 128 == 0 && cancel.load(Ordering::Relaxed) {
                return Err(ImportExportError::Cancelled);
            }
            let excel_row = (row_idx + 1) as u32;
            if own_syn_active > 0 {
                match own_synthetic_key {
                    Some(ParentKeyFallback::Uid) => {
                        ws.write_string(excel_row, 0, rid.0.to_string())
                            .map_err(|e| ImportExportError::Excel(e.to_string()))?;
                    }
                    Some(ParentKeyFallback::SequentialId) => {
                        ws.write_number(excel_row, 0, (row_idx + 1) as f64)
                            .map_err(|e| ImportExportError::Excel(e.to_string()))?;
                    }
                    None => {}
                }
            }
            if let (Some(link_col), Some((_parent_tid, _, dec))) =
                (parent_link_col, &parent_link_info)
            {
                if let Some((pid, _)) = doc.record(rid).and_then(|r| r.parent) {
                    if let Some(kfid) = dec.key_field_id {
                        let kaddr = CellAddress::new(pid, kfid);
                        let kval = eval_core_value(doc, cache, eval_ref, kaddr, opts.is_en);
                        let kfmt = col_fmt_cache.get(&kfid);
                        write_excel_cell(
                            ws,
                            excel_row,
                            link_col,
                            &kval,
                            kfmt,
                            opts.truncate_to_excel_limits,
                            stats,
                        )?;
                    } else if dec.fallback_used == Some(ParentKeyFallback::SequentialId) {
                        let seq = parent_seq_ids.get(&pid).copied().unwrap_or(0);
                        if seq > 0 {
                            ws.write_number(excel_row, link_col, seq as f64)
                                .map_err(|e| ImportExportError::Excel(e.to_string()))?;
                        }
                    } else {
                        ws.write_string(excel_row, link_col, pid.0.to_string())
                            .map_err(|e| ImportExportError::Excel(e.to_string()))?;
                    }
                }
            }

            for (fi, f) in export_fields.iter().enumerate() {
                let addr = CellAddress::new(rid, f.id);
                let val = eval_core_value(doc, cache, eval_ref, addr, opts.is_en);
                let fmt_opt = col_fmt_cache.get(&f.id);
                write_excel_cell(
                    ws,
                    excel_row,
                    col_offset + fi as u16,
                    &val,
                    fmt_opt,
                    opts.truncate_to_excel_limits,
                    stats,
                )?;
            }
        }

        // Adiciona ListObject cobrindo A1..última coluna (E04, E05, E52).
        if !headers.is_empty() {
            let last_col = (headers.len() - 1) as u16;
            // Excel / rust_xlsxwriter exigem ao menos 1 linha de dados na tabela (E52).
            let last_row = if rows_rids.is_empty() {
                1
            } else {
                rows_rids.len() as u32
            };
            let tcols: Vec<TableColumn> = clean_headers
                .iter()
                .map(|h| TableColumn::new().set_header(h))
                .collect();
            let table = Table::new()
                .set_name(&tname)
                .set_style(TableStyle::Light1)
                .set_columns(&tcols);
            ws.add_table(0, 0, last_row, last_col, &table)
                .map_err(|e| ImportExportError::Excel(e.to_string()))?;
        }

        let own_key_col = parent_decisions
            .get(tid)
            .map(|d| d.key_col_name.clone())
            .or_else(|| {
                td.scalar_fields()
                    .find(|f| f.unique_policy != UniquePolicy::None)
                    .map(|f| f.name.clone())
            });
        let parent_link_hdr = parent_link_col.and_then(|c| headers.get(c as usize).cloned());
        exported_blocks.push(ExportedBlockMeta {
            type_id: *tid,
            sheet_name: sname.clone(),
            table_name: tname.clone(),
            parent_link_col: parent_link_hdr,
            key_col_name: own_key_col,
            headers: headers.clone(),
        });
        export_log.push(format!(
            "Sheet '{sname}' (table '{tname}'): {} rows, {} cols, streaming={use_streaming}",
            rows_rids.len(),
            headers.len()
        ));

        *total_rows_exported += rows_rids.len();
        sheets_here += 1;
    }

    Ok(sheets_here)
}

fn eval_core_value(
    doc: &Document,
    cache: Option<&ViewCache>,
    eval_ref: Option<&EvalCache>,
    addr: CellAddress,
    is_en: bool,
) -> Value {
    match cache {
        Some(c) => c
            .eval_cell_locale(doc, addr, is_en)
            .to_core_value_locale(is_en),
        None => eval_ref
            .expect("eval_ref")
            .eval_cell(doc, &AllRecordsScope, addr, is_en)
            .to_core_value_locale(is_en),
    }
}

/// Remove caracteres de controle ilegais em XML 1.0 e retorna `(texto_limpo, qtd_removidos)` (E49).
#[must_use]
pub fn sanitize_xml_text(raw: &str) -> (String, usize) {
    let mut removed = 0usize;
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        let valid = matches!(ch, '\t' | '\n' | '\r')
            || (' '..='\u{D7FF}').contains(&ch)
            || ('\u{E000}'..='\u{FFFD}').contains(&ch)
            || ('\u{10000}'..='\u{10FFFF}').contains(&ch);
        if valid {
            out.push(ch);
        } else {
            removed += 1;
        }
    }
    (out, removed)
}

/// Conta dígitos significativos de um `Decimal` para preservar números longos (>15 dígitos) como texto (E51).
#[must_use]
pub fn significant_digit_count(d: nestor_core::Decimal) -> usize {
    let abs = d.mantissa().unsigned_abs();
    if abs == 0 {
        return 1;
    }
    let s = abs.to_string();
    s.trim_matches('0').len().max(1)
}

fn prepare_excel_text(raw: &str, truncate_long: bool, stats: &mut ExportSanitizeStats) -> String {
    let (clean, ctrl) = sanitize_xml_text(raw);
    stats.sanitized_control_chars += ctrl;
    if truncate_long && clean.chars().count() > EXCEL_MAX_CELL_CHARS {
        stats.truncated_cells += 1;
        clean.chars().take(EXCEL_MAX_CELL_CHARS).collect()
    } else {
        clean
    }
}

fn write_excel_cell(
    ws: &mut Worksheet,
    row: u32,
    col: u16,
    val: &Value,
    fmt: Option<&XlsxFormat>,
    truncate_long: bool,
    stats: &mut ExportSanitizeStats,
) -> Result<(), ImportExportError> {
    let map_err = |e: rust_xlsxwriter::XlsxError| ImportExportError::Excel(e.to_string());
    match val {
        Value::Null => Ok(()),
        Value::Text(s) => {
            // Grava sempre como string literal (nunca fórmula, E12/E48) + remove controle XML (E49).
            let txt = prepare_excel_text(s, truncate_long, stats);
            if let Some(f) = fmt {
                ws.write_string_with_format(row, col, &txt, f)
                    .map_err(map_err)?;
            } else {
                ws.write_string(row, col, &txt).map_err(map_err)?;
            }
            Ok(())
        }
        Value::Number(d) => {
            if significant_digit_count(*d) > 15 {
                // E51: >15 dígitos significativos saem como texto para não perder precisão IEEE-754.
                stats.long_numbers_as_text += 1;
                let txt = d.to_string();
                ws.write_string(row, col, &txt).map_err(map_err)?;
                return Ok(());
            }
            let n = d.to_f64();
            if n.is_finite() {
                if let Some(f) = fmt {
                    ws.write_number_with_format(row, col, n, f)
                        .map_err(map_err)?;
                } else {
                    ws.write_number(row, col, n).map_err(map_err)?;
                }
            }
            Ok(())
        }
        Value::Boolean(b) => {
            if let Some(f) = fmt {
                ws.write_boolean_with_format(row, col, *b, f)
                    .map_err(map_err)?;
            } else {
                ws.write_boolean(row, col, *b).map_err(map_err)?;
            }
            Ok(())
        }
        Value::Date(d) => {
            if d.year >= 1900 {
                if let Ok(dt) = ExcelDateTime::from_ymd(d.year as u16, d.month, d.day) {
                    if let Some(f) = fmt {
                        ws.write_datetime_with_format(row, col, &dt, f)
                            .map_err(map_err)?;
                    } else {
                        let def_fmt = XlsxFormat::new().set_num_format("dd/mm/yyyy");
                        ws.write_datetime_with_format(row, col, &dt, &def_fmt)
                            .map_err(map_err)?;
                    }
                    return Ok(());
                }
            }
            stats.dates_before_1900_as_text += 1;
            ws.write_string(row, col, d.format_pt_br())
                .map_err(map_err)?;
            Ok(())
        }
        Value::DateTime { date, seconds } => {
            let h = ((seconds % 86_400) / 3600) as u8;
            let m = ((seconds % 3600) / 60) as u8;
            let s = (seconds % 60) as u8;
            if date.year >= 1900 {
                if let Ok(dt) = ExcelDateTime::from_ymd(date.year as u16, date.month, date.day)
                    .and_then(|base| base.and_hms(u16::from(h), m, s))
                {
                    if let Some(f) = fmt {
                        ws.write_datetime_with_format(row, col, &dt, f)
                            .map_err(map_err)?;
                    } else {
                        let def_fmt = XlsxFormat::new().set_num_format("dd/mm/yyyy hh:mm");
                        ws.write_datetime_with_format(row, col, &dt, &def_fmt)
                            .map_err(map_err)?;
                    }
                    return Ok(());
                }
            }
            stats.dates_before_1900_as_text += 1;
            ws.write_string(row, col, val.to_raw_string())
                .map_err(map_err)?;
            Ok(())
        }
        Value::Time(seconds) => {
            let h = ((seconds % 86_400) / 3600) as u8;
            let m = ((seconds % 3600) / 60) as u8;
            let s = (seconds % 60) as u8;
            if let Ok(dt) = ExcelDateTime::from_hms(u16::from(h), m, s) {
                if let Some(f) = fmt {
                    ws.write_datetime_with_format(row, col, &dt, f)
                        .map_err(map_err)?;
                } else {
                    let def_fmt = XlsxFormat::new().set_num_format("hh:mm:ss");
                    ws.write_datetime_with_format(row, col, &dt, &def_fmt)
                        .map_err(map_err)?;
                }
                return Ok(());
            }
            ws.write_string(row, col, val.to_raw_string())
                .map_err(map_err)?;
            Ok(())
        }
        Value::Duration(_) | Value::Invalid { .. } => {
            let txt = prepare_excel_text(&val.to_raw_string(), truncate_long, stats);
            ws.write_string(row, col, &txt).map_err(map_err)?;
            Ok(())
        }
    }
}

/// Escolhe e valida a chave de ligação do bloco pai conforme E30–E35.
fn resolve_parent_key(
    doc: &Document,
    cache: Option<&ViewCache>,
    eval_ref: Option<&EvalCache>,
    parent_tid: TypeId,
    opts: &ExcelExportOptions,
) -> ParentKeyDecision {
    let parent_block_name = doc
        .schema
        .type_def(parent_tid)
        .map(|t| t.name.clone())
        .unwrap_or_else(|| {
            opts.resolved_locale()
                .strings()
                .excel
                .fallback_parent_col
                .clone()
        });
    let mut candidates: Vec<(FieldId, String)> = Vec::new();
    if let Some(td) = doc.schema.type_def(parent_tid) {
        for f in td.scalar_fields() {
            if f.unique_policy != UniquePolicy::None && f.unique_scope == UniqueScope::Block {
                candidates.push((f.id, f.name.clone()));
            }
        }
    }

    let parent_rids =
        collect_block_records_in_order(doc, cache, parent_tid, opts.only_visible_records);
    let check_field = |fid: FieldId| -> (bool, usize) {
        let mut seen = HashSet::new();
        let mut empties = 0usize;
        let mut all_unique = true;
        for &pid in &parent_rids {
            let val = eval_core_value(doc, cache, eval_ref, CellAddress::new(pid, fid), opts.is_en);
            let raw = val.to_raw_string().trim().to_lowercase();
            if raw.is_empty() {
                empties += 1;
            } else if !seen.insert(raw) {
                all_unique = false;
            }
        }
        (all_unique, empties)
    };

    let mut disqualified_non_unique = false;
    let chosen_fid = if let Some(explicit_opt) = opts.explicit_parent_keys.get(&parent_tid) {
        *explicit_opt
    } else {
        let mut picked = None;
        for &(cid, _) in &candidates {
            let (is_uniq, _) = check_field(cid);
            if is_uniq {
                picked = Some(cid);
                break;
            }
            disqualified_non_unique = true;
        }
        picked
    };

    if let Some(fid) = chosen_fid {
        let (is_uniq, empties) = check_field(fid);
        if is_uniq {
            let fname = doc
                .schema
                .type_def(parent_tid)
                .and_then(|t| t.field(fid))
                .map(|f| f.name.clone())
                .unwrap_or_else(|| "chave".to_string());
            return ParentKeyDecision {
                parent_type_id: parent_tid,
                parent_block_name,
                key_field_id: Some(fid),
                key_col_name: fname,
                fallback_used: None,
                disqualified_non_unique,
                empty_key_count: empties,
                candidates,
            };
        }
        disqualified_non_unique = true;
    }

    let fb = opts.parent_key_fallback;
    let fb_name = match fb {
        ParentKeyFallback::Uid => "uid".to_string(),
        ParentKeyFallback::SequentialId => "id".to_string(),
    };
    ParentKeyDecision {
        parent_type_id: parent_tid,
        parent_block_name,
        key_field_id: None,
        key_col_name: fb_name,
        fallback_used: Some(fb),
        disqualified_non_unique,
        empty_key_count: 0,
        candidates,
    }
}

fn collect_block_records_in_order(
    doc: &Document,
    cache: Option<&ViewCache>,
    target_type: TypeId,
    only_visible_records: bool,
) -> Vec<RecordId> {
    let mut out = Vec::new();
    match (only_visible_records, cache) {
        (true, Some(c)) => {
            for &rid in &c.visible_roots {
                collect_visible_grouped(doc, c, rid, target_type, &mut out);
            }
        }
        _ => {
            for &rid in &doc.root_records {
                collect_all_grouped(doc, rid, target_type, &mut out);
            }
        }
    }
    out
}

fn collect_all_grouped(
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
        for lf in td.list_fields() {
            for &cid in rec.children(lf.id) {
                collect_all_grouped(doc, cid, target_type, out);
            }
        }
    }
}

fn collect_visible_grouped(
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
        for lf in td.list_fields() {
            for &cid in cache.children_for(doc, rid, lf.id) {
                collect_visible_grouped(doc, cache, cid, target_type, out);
            }
        }
    }
}

/// Sanitiza nomes de sheet segundo regras do Excel (`<=31` chars, sem `\ / ? * [ ] :` ou `'` nas pontas, E06).
#[must_use]
pub fn sanitize_sheet_name(raw: &str, used_lower: &mut HashSet<String>) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|&c| !matches!(c, '\\' | '/' | '?' | '*' | '[' | ']' | ':'))
        .collect();
    let trimmed = cleaned.trim().trim_matches('\'').trim();
    let base = if trimmed.is_empty() {
        Locale::PtBr.strings().address_bar.fallback_block.as_str()
    } else {
        trimmed
    };

    let mut suffix_num = 1usize;
    loop {
        let candidate = if suffix_num == 1 {
            truncate_chars(base, 31)
        } else {
            let suf = format!(" {suffix_num}");
            let max_base = 31usize.saturating_sub(suf.chars().count());
            format!("{}{}", truncate_chars(base, max_base), suf)
        };
        if used_lower.insert(candidate.to_lowercase()) {
            return candidate;
        }
        suffix_num += 1;
    }
}

/// Constrói identificador `tbPascalCase` válido e único no workbook (E05, E07).
#[must_use]
pub fn to_table_name(raw: &str, used_lower: &mut HashSet<String>) -> String {
    let mut pascal = String::from("tb");
    let mut upper_next = true;
    for ch in raw.chars() {
        let folded = fold_ascii_char(ch);
        if folded.is_ascii_alphanumeric() {
            if upper_next {
                pascal.push(folded.to_ascii_uppercase());
                upper_next = false;
            } else {
                pascal.push(folded);
            }
        } else {
            upper_next = true;
        }
    }
    if pascal.len() <= 2 {
        pascal = "tbBloco".to_string();
    }
    let mut candidate = pascal.clone();
    let mut n = 2usize;
    while !used_lower.insert(candidate.to_lowercase()) {
        candidate = format!("{pascal}{n}");
        n += 1;
    }
    candidate
}

fn disambiguate_synthetic_header(
    base: &str,
    tag: &str,
    as_prefix: bool,
    reserved_data_names: &HashSet<String>,
    already_emitted: &[String],
) -> String {
    let is_taken = |cand: &str| {
        let norm = normalize_match_name(cand);
        reserved_data_names.contains(&norm)
            || already_emitted
                .iter()
                .any(|h| normalize_match_name(h) == norm)
    };
    if !is_taken(base) {
        return base.to_string();
    }
    let first = if as_prefix {
        format!("{tag}{base}")
    } else {
        format!("{base}{tag}")
    };
    if !is_taken(&first) {
        return first;
    }
    for n in 2..=1000usize {
        let cand = format!("{first}_{n}");
        if !is_taken(&cand) {
            return cand;
        }
    }
    first
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    s.chars().take(max_chars).collect()
}

fn fold_ascii_char(ch: char) -> char {
    match ch {
        'á' | 'à' | 'â' | 'ã' | 'ä' | 'å' => 'a',
        'Á' | 'À' | 'Â' | 'Ã' | 'Ä' | 'Å' => 'A',
        'é' | 'è' | 'ê' | 'ë' => 'e',
        'É' | 'È' | 'Ê' | 'Ë' => 'E',
        'í' | 'ì' | 'î' | 'ï' => 'i',
        'Í' | 'Ì' | 'Î' | 'Ï' => 'I',
        'ó' | 'ò' | 'ô' | 'õ' | 'ö' => 'o',
        'Ó' | 'Ò' | 'Ô' | 'Õ' | 'Ö' => 'O',
        'ú' | 'ù' | 'û' | 'ü' => 'u',
        'Ú' | 'Ù' | 'Û' | 'Ü' => 'U',
        'ç' => 'c',
        'Ç' => 'C',
        'ñ' => 'n',
        'Ñ' => 'N',
        _ => ch,
    }
}

/// Traduz `NumberFormat`/`DateFormat`/`custom_format` da coluna para máscara Excel (E18, E19, E23).
#[must_use]
pub fn map_nestor_format_to_excel(
    sk: ScalarKind,
    fmt: &Format,
    _prefer_pt_br: bool,
) -> Option<String> {
    if let Some(custom) = &fmt.custom_format {
        if !custom.trim().is_empty() {
            return Some(custom.clone());
        }
    }
    match sk {
        ScalarKind::Number => {
            let nf = fmt.number_format.as_ref().unwrap_or(&NumberFormat::General);
            match nf {
                NumberFormat::General => None,
                NumberFormat::Integer => Some("0".to_string()),
                NumberFormat::Decimal(d) => Some(excel_decimal_pattern(*d, false)),
                NumberFormat::Thousands { decimals, negative } => {
                    let pos = excel_decimal_pattern(*decimals, true);
                    Some(apply_negative_style(&pos, *negative))
                }
                NumberFormat::Percent { decimals } => {
                    let dec = if *decimals == 0 {
                        "0".to_string()
                    } else {
                        format!("0.{}", "0".repeat(*decimals as usize))
                    };
                    Some(format!("{dec}%"))
                }
                NumberFormat::Scientific { decimals } => {
                    let dec = if *decimals == 0 {
                        "0".to_string()
                    } else {
                        format!("0.{}", "0".repeat(*decimals as usize))
                    };
                    Some(format!("{dec}E+00"))
                }
                NumberFormat::Currency {
                    symbol,
                    decimals,
                    position,
                    negative,
                } => {
                    let base = excel_decimal_pattern(*decimals, true);
                    let quoted_sym = format!("\"{}\"", symbol.replace('"', ""));
                    let pos = match position {
                        CurrencyPosition::Prefix => format!("{quoted_sym} {base}"),
                        CurrencyPosition::Suffix => format!("{base} {quoted_sym}"),
                    };
                    Some(apply_negative_style(&pos, *negative))
                }
                NumberFormat::Accounting { symbol, decimals } => {
                    let base = excel_decimal_pattern(*decimals, true);
                    let quoted_sym = format!("\"{}\"", symbol.replace('"', ""));
                    Some(format!("_({quoted_sym}* {base}_);_({quoted_sym}* ({base});_({quoted_sym}* \"-\"??_);_(@_)"))
                }
                NumberFormat::Fraction => Some("# ?/?".to_string()),
                NumberFormat::Custom { canonical } => Some(canonical.clone()),
            }
        }
        ScalarKind::Date => {
            let df = fmt.date_format.as_ref().unwrap_or(&DateFormat::PtBr);
            let pattern = match df {
                DateFormat::PtBr => "dd/mm/yyyy",
                DateFormat::PtBrShortYear => "dd/mm/yy",
                DateFormat::DayMonthNameYear => "d mmm yyyy",
                DateFormat::LongPtBr => "dd \"de\" mmmm \"de\" yyyy",
                DateFormat::WeekdayDayMonth => "ddd, dd/mm",
                DateFormat::MonthShortYear => "mmm/yy",
                DateFormat::YearOnly => "yyyy",
                DateFormat::Iso => "yyyy-mm-dd",
                DateFormat::MonthYear => "mm/yyyy",
                DateFormat::TimeHm => "hh:mm",
                DateFormat::TimeHms => "hh:mm:ss",
                DateFormat::DateTimePtBr => "dd/mm/yyyy hh:mm",
                DateFormat::DurationHms => "[h]:mm:ss",
                DateFormat::Custom { canonical } => canonical.as_str(),
            };
            Some(pattern.to_string())
        }
        ScalarKind::Text => {
            if fmt.force_text == Some(true) {
                Some("@".to_string())
            } else {
                None
            }
        }
        ScalarKind::Boolean => None,
    }
}

fn excel_decimal_pattern(decimals: u8, thousands: bool) -> String {
    let prefix = if thousands { "#,##0" } else { "0" };
    if decimals == 0 {
        prefix.to_string()
    } else {
        format!("{prefix}.{}", "0".repeat(decimals as usize))
    }
}

fn apply_negative_style(pos: &str, neg: NegativeStyle) -> String {
    match neg {
        NegativeStyle::Minus => format!("{pos};-{pos}"),
        NegativeStyle::Parens => format!("{pos};({pos})"),
        NegativeStyle::RedMinus => format!("{pos};[Red]-{pos}"),
        NegativeStyle::RedParens => format!("{pos};[Red]({pos})"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use calamine::{open_workbook_auto, Reader};
    use nestor_core::synthetic::build_demo_document;

    #[test]
    fn sheet_and_table_name_sanitization_matches_excel_rules() {
        let mut used_s = HashSet::new();
        let s1 = sanitize_sheet_name("'/Pedidos: [2026]/\\", &mut used_s);
        assert!(!s1.contains(['/', '\\', ':', '[', ']']));
        assert!(!s1.starts_with('\'') && !s1.ends_with('\''));

        let long1 = sanitize_sheet_name(
            "Nome Muito Longo De Bloco Para Excel Que Passa 31",
            &mut used_s,
        );
        let long2 = sanitize_sheet_name(
            "Nome Muito Longo De Bloco Para Excel Que Passa 31",
            &mut used_s,
        );
        assert!(long1.chars().count() <= 31);
        assert!(long2.chars().count() <= 31);
        assert_ne!(long1.to_lowercase(), long2.to_lowercase());

        let mut used_t = HashSet::new();
        assert_eq!(
            to_table_name("Itens do pedido", &mut used_t),
            "tbItensDoPedido"
        );
        assert_eq!(
            to_table_name("Itens do pedido", &mut used_t),
            "tbItensDoPedido2"
        );
        assert_eq!(to_table_name("???", &mut used_t), "tbBloco");
    }

    #[test]
    fn export_demo_document_creates_sheets_tables_parent_links_and_empty_blocks() {
        let (doc, _ids) = build_demo_document();
        let view = ViewState::new();
        let cache = ViewCache::build(&doc, &view);

        let path = std::env::temp_dir().join(format!(
            "nestor_xl_exp_test_{}.xlsx",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let cancel = AtomicBool::new(false);
        let res = export_document_to_xlsx(
            &doc,
            &view,
            Some(&cache),
            &path,
            &ExcelExportOptions::default(),
            &|_, _| {},
            &cancel,
        )
        .unwrap();

        assert_eq!(res.sheets_exported, 5);
        assert_eq!(res.tables_exported, 5);
        assert!(res.rows_exported > 0);

        let mut wb = open_workbook_auto(&path).unwrap();
        let sheets = wb.sheet_names();
        assert_eq!(
            sheets,
            vec!["Pedido", "Itens", "Lotes", "Pagamentos", "Anexos"]
        );
        // Bloco filho Itens tem coluna `uid` (por ser pai de Lotes, E32) e coluna de ligação "Pedido" (E09).
        let itens_range = wb.worksheet_range("Itens").unwrap();
        assert_eq!(
            itens_range.get((0, 0)).map(|d| d.to_string()),
            Some("uid".to_string())
        );
        assert_eq!(
            itens_range.get((0, 1)).map(|d| d.to_string()),
            Some("Pedido".to_string())
        );

        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn export_selective_blocks_columns_and_preflight_warnings() {
        use nestor_core::synthetic::build_demo_document;

        let (mut doc, ids) = build_demo_document();
        let mut calc_f = FieldDef::scalar("SubtotalCalc", ScalarKind::Number);
        let calc_fid = calc_f.id;
        calc_f.formula = Some(format!(
            "=@F({}) * @F({})",
            ids.item_qtde.0, ids.item_unit.0
        ));
        doc.schema
            .type_def_mut(ids.item_type)
            .unwrap()
            .fields
            .push(calc_f);
        let item0 = doc
            .record(doc.root_records[0])
            .unwrap()
            .children(ids.ped_itens)[0];
        doc.cell_overrides.insert(
            CellAddress::new(item0, calc_fid),
            nestor_core::CellOverride::Literal(Value::Number(nestor_core::Decimal::from_i64(777))),
        );

        let mut selected_blocks = HashSet::new();
        // Desmarca Pedido (pai) e marca apenas Itens (E28)
        selected_blocks.insert(ids.item_type);
        let opts = ExcelExportOptions {
            exclude_calculated_fields: true,
            selected_blocks: Some(selected_blocks),
            ..ExcelExportOptions::default()
        };

        let pre = preflight_excel_export(&doc, &opts);
        assert_eq!(pre.omitted_override_cells, 1);
        assert_eq!(pre.orphaned_checked_blocks, vec!["Itens".to_string()]);

        let path = std::env::temp_dir().join(format!(
            "nestor_xl_sel_test_{}.xlsx",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let cancel = AtomicBool::new(false);
        let view = ViewState::new();
        let cache = ViewCache::build(&doc, &view);
        let res =
            export_document_to_xlsx(&doc, &view, Some(&cache), &path, &opts, &|_, _| {}, &cancel)
                .unwrap();
        assert_eq!(res.sheets_exported, 1);
        let wb = open_workbook_auto(&path).unwrap();
        assert_eq!(wb.sheet_names(), vec!["Itens"]);

        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn export_uses_unique_block_key_and_falls_back_to_uid_on_duplicates() {
        let (mut doc, ids) = build_demo_document();
        // Sem chave única configurada, usa fallback `uid` no pai (E32).
        let pre_no_key = preflight_excel_export(&doc, &ExcelExportOptions::default());
        let ped_dec = pre_no_key
            .parent_keys
            .iter()
            .find(|d| d.parent_type_id == ids.root_type)
            .unwrap();
        assert_eq!(ped_dec.fallback_used, Some(ParentKeyFallback::Uid));

        // Marca `Cliente` como único no bloco -> se houver duplicado, desqualifica e mantém `uid` (E31/E32).
        doc.schema
            .type_def_mut(ids.root_type)
            .unwrap()
            .field_mut(ids.ped_cliente)
            .unwrap()
            .unique_policy = UniquePolicy::Warn;
        // Garante valores distintos nos pedidos de demonstração para validar escolha E30.
        let r0 = doc.root_records[0];
        let r1 = doc.root_records[1];
        doc.record_mut(r0)
            .unwrap()
            .set_scalar(ids.ped_cliente, Value::Text("CLI-UNICO-1".into()));
        doc.record_mut(r1)
            .unwrap()
            .set_scalar(ids.ped_cliente, Value::Text("CLI-UNICO-2".into()));
        // Atualiza quaisquer outros root records com valor único.
        let other_roots: Vec<RecordId> = doc.root_records.clone();
        for (i, rid) in other_roots.into_iter().enumerate() {
            doc.record_mut(rid)
                .unwrap()
                .set_scalar(ids.ped_cliente, Value::Text(format!("CLI-{i}")));
        }

        let pre_uniq = preflight_excel_export(&doc, &ExcelExportOptions::default());
        let ped_dec_uniq = pre_uniq
            .parent_keys
            .iter()
            .find(|d| d.parent_type_id == ids.root_type)
            .unwrap();
        assert_eq!(ped_dec_uniq.key_field_id, Some(ids.ped_cliente));
        assert_eq!(ped_dec_uniq.fallback_used, None);
    }

    #[test]
    fn export_wave6_streaming_sanitizes_formulas_xml_dates_and_long_numbers() {
        let mut doc = Document::new_empty("Robustez");
        let rt = doc.schema.root_type;
        let f_txt = FieldDef::scalar("Txt", ScalarKind::Text);
        let f_dt = FieldDef::scalar("Dt", ScalarKind::Date);
        let f_num = FieldDef::scalar("Num", ScalarKind::Number);
        let (tid_txt, tid_dt, tid_num) = (f_txt.id, f_dt.id, f_num.id);
        {
            let td = doc.schema.type_def_mut(rt).unwrap();
            td.fields.push(f_txt);
            td.fields.push(f_dt);
            td.fields.push(f_num);
        }
        let rid = RecordId::new();
        let mut sub = nestor_core::RecordSubtree::new_empty(rid, rt);
        sub.scalar_values.insert(
            tid_txt,
            Value::Text("=SUM(A1)\u{0007}ok".into()), // E48 + E49
        );
        sub.scalar_values.insert(
            tid_dt,
            Value::Date(nestor_core::NaiveDate::from_ymd(1850, 3, 15).unwrap()), // E50
        );
        sub.scalar_values.insert(
            tid_num,
            Value::Number(nestor_core::Decimal::from_parts(123_456_789_012_345_678, 0).unwrap()), // E51: 18 digits -> text
        );
        doc.insert_subtree_at(None, 0, sub);

        let path = std::env::temp_dir().join(format!(
            "nestor_xl_w6_test_{}.xlsx",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let cancel = AtomicBool::new(false);
        let view = ViewState::new();
        let opts = ExcelExportOptions {
            low_memory: true, // E44
            ..ExcelExportOptions::default()
        };
        let res =
            export_document_to_xlsx(&doc, &view, None, &path, &opts, &|_, _| {}, &cancel).unwrap();
        assert_eq!(res.sanitize_stats.sanitized_control_chars, 1);
        assert_eq!(res.sanitize_stats.dates_before_1900_as_text, 1);
        assert_eq!(res.sanitize_stats.long_numbers_as_text, 1);
        assert!(!res.export_log.is_empty());

        let mut wb = open_workbook_auto(&path).unwrap();
        let rng = wb.worksheet_range("Registros").unwrap();
        assert_eq!(
            rng.get((1, 0)).map(|d| d.to_string()),
            Some("=SUM(A1)ok".to_string())
        );
        assert_eq!(
            rng.get((1, 1)).map(|d| d.to_string()),
            Some("15/03/1850".to_string())
        );
        assert_eq!(
            rng.get((1, 2)).map(|d| d.to_string()),
            Some("123456789012345678".to_string())
        );

        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn export_truncates_headers_above_excel_max_cols_and_sanitizes_table_headers() {
        use nestor_core::{DataOp, Operation, RecordSubtree, Schema, UndoHistory};
        use std::io::Read;
        use std::sync::atomic::AtomicBool;

        let mut schema = Schema::new_empty_with_root_name("Dados");
        let root_tid = schema.root_type;
        let mut fields = Vec::with_capacity(EXCEL_MAX_COLS + 5);
        for idx in 0..(EXCEL_MAX_COLS + 5) {
            let name = if idx == 0 {
                "Col\x01Ctrl".to_string()
            } else {
                format!("C{idx}")
            };
            fields.push(FieldDef::scalar(name, ScalarKind::Text));
        }
        let first_fid = fields[0].id;
        schema.type_def_mut(root_tid).unwrap().fields = fields;

        let mut doc = Document::from_parts("Limites", schema);
        let mut sub = RecordSubtree::new_empty(RecordId::new(), root_tid);
        sub.scalar_values
            .insert(first_fid, Value::Text("ok".into()));
        let mut hist = UndoHistory::new();
        hist.apply(
            &mut doc,
            Operation::Data(DataOp::InsertRecord {
                record: sub,
                index: 0,
            }),
            "insert",
        )
        .unwrap();

        let dir = std::env::temp_dir().join(format!(
            "nestor_l03_export_{}_{}",
            std::process::id(),
            RecordId::new()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let out_path = dir.join("wide.xlsx");
        let view = ViewState::new();
        let cancel = AtomicBool::new(false);

        let stats = export_document_to_xlsx(
            &doc,
            &view,
            None,
            &out_path,
            &ExcelExportOptions {
                truncate_to_excel_limits: true,
                ..ExcelExportOptions::default()
            },
            &|_, _| {},
            &cancel,
        )
        .unwrap();
        assert!(!stats.warnings.is_empty());

        let file = std::fs::File::open(&out_path).unwrap();
        let mut zip = zip::ZipArchive::new(file).unwrap();
        let mut table_xml = String::new();
        zip.by_name("xl/tables/table1.xml")
            .unwrap()
            .read_to_string(&mut table_xml)
            .unwrap();
        assert!(
            !table_xml.contains('\x01') && table_xml.contains("ColCtrl"),
            "table1.xml manteve controle em tableColumn: {table_xml}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn export_preserves_child_column_matching_parent_sheet_name_i07() {
        use nestor_core::{RecordSubtree, Schema, TypeDef};
        let mut schema = Schema::new_empty_with_root_name("Pedido");
        let root_tid = schema.root_type;
        let mut ped_num = FieldDef::scalar("Numero", ScalarKind::Text);
        ped_num.unique_policy = nestor_core::UniquePolicy::Enforce;
        let ped_num_id = ped_num.id;

        let item_same_as_parent = FieldDef::scalar("Pedido", ScalarKind::Text);
        let item_same_id = item_same_as_parent.id;
        let item_prod = FieldDef::scalar("Produto", ScalarKind::Text);
        let item_prod_id = item_prod.id;
        let item_td = TypeDef::new("Itens", vec![item_same_as_parent, item_prod]);
        let item_tid = item_td.id;
        schema.types.insert(item_tid, item_td);

        let list_f = FieldDef::list("Itens", item_tid);
        let list_fid = list_f.id;
        schema.type_def_mut(root_tid).unwrap().fields.push(ped_num);
        schema.type_def_mut(root_tid).unwrap().fields.push(list_f);

        let mut doc = Document::from_parts("ColisaoNome", schema);
        let mut child_sub = RecordSubtree::new_empty(RecordId::new(), item_tid);
        child_sub
            .scalar_values
            .insert(item_same_id, Value::Text("DADO-REAL-FILHO".into()));
        child_sub
            .scalar_values
            .insert(item_prod_id, Value::Text("Mouse".into()));
        let mut root_sub = RecordSubtree::new_empty(RecordId::new(), root_tid);
        root_sub
            .scalar_values
            .insert(ped_num_id, Value::Text("PED-99".into()));
        root_sub.children.insert(list_fid, vec![child_sub]);
        doc.insert_subtree_at(None, 0, root_sub);

        let path = std::env::temp_dir().join(format!(
            "nestor_xl_col_collide_{}.xlsx",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let view = ViewState::new();
        let res = export_document_to_xlsx(
            &doc,
            &view,
            None,
            &path,
            &ExcelExportOptions::default(),
            &|_, _| {},
            &AtomicBool::new(false),
        )
        .unwrap();

        let item_meta = res
            .exported_blocks
            .iter()
            .find(|b| b.type_id == item_tid)
            .unwrap();
        assert_ne!(item_meta.parent_link_col.as_deref(), Some("Pedido"));

        let mut wb = open_workbook_auto(&path).unwrap();
        let rng = wb.worksheet_range("Itens").unwrap();
        let headers: Vec<String> = (0..rng.width())
            .map(|c| rng.get((0, c)).map(|d| d.to_string()).unwrap_or_default())
            .collect();
        let row1: Vec<String> = (0..rng.width())
            .map(|c| rng.get((1, c)).map(|d| d.to_string()).unwrap_or_default())
            .collect();
        assert!(
            headers.iter().any(|h| h == "Pedido") && row1.iter().any(|v| v == "DADO-REAL-FILHO"),
            "coluna real 'Pedido' foi descartada: headers={headers:?} row1={row1:?}"
        );
        assert!(row1.iter().any(|v| v == "PED-99"));

        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn multi_sheet_xlsx_export_disambiguates_long_names_and_homonymous_blocks_t26_t27() {
        let (doc_a, _) = nestor_core::synthetic::build_demo_document();
        let (doc_b, _) = nestor_core::synthetic::build_demo_document();
        let view_a = ViewState::new();
        let view_b = ViewState::new();

        let path = std::env::temp_dir().join(format!(
            "nestor_multitab_xlsx_{}.xlsx",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let inputs = [
            MultiSheetExportInput {
                sheet_name: "Relatorio Financeiro 2026 Filial Norte",
                doc: &doc_a,
                view: &view_a,
                cache: None,
            },
            MultiSheetExportInput {
                sheet_name: "Relatorio Financeiro 2026 Filial Sul",
                doc: &doc_b,
                view: &view_b,
                cache: None,
            },
        ];
        let res = export_workbook_to_xlsx(
            &inputs,
            &path,
            &ExcelExportOptions::default(),
            &|_, _| {},
            &AtomicBool::new(false),
        )
        .unwrap();

        let expected_blocks =
            doc_a.schema.preorder_types().len() + doc_b.schema.preorder_types().len();
        assert_eq!(res.sheets_exported, expected_blocks);
        assert_eq!(res.tables_exported, expected_blocks);

        // Todos os nomes de sheet <= 31 chars e unicos (case-insensitive)
        let mut seen_sheets = HashSet::new();
        let mut seen_tables = HashSet::new();
        for meta in &res.exported_blocks {
            assert!(
                meta.sheet_name.chars().count() <= 31,
                "sheet '{}' ultrapassou 31 chars",
                meta.sheet_name
            );
            assert!(
                seen_sheets.insert(meta.sheet_name.to_lowercase()),
                "sheet duplicada: {}",
                meta.sheet_name
            );
            assert!(
                seen_tables.insert(meta.table_name.to_lowercase()),
                "ListObject duplicado: {}",
                meta.table_name
            );
        }

        // Reabre com calamine e verifica todas as sheets legíveis
        let wb = open_workbook_auto(&path).unwrap();
        assert_eq!(wb.sheet_names().len(), expected_blocks);
        let _ = std::fs::remove_file(path);
    }
}
