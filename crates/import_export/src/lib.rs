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

//! Importação e exportação em JSON, CSV e colagem tabular (TSV).
//!
//! Mantém o núcleo `nestor_core` desacoplado de parsers de intercâmbio e aplica limites
//! de tamanho na leitura para evitar alocações excessivas (`docs/05-persistencia-e-intercambio.md`).

pub mod csv;
pub mod excel_export;
pub mod excel_extras;
pub mod excel_import;
pub mod excel_merge;
pub mod excel_validation;
pub mod json;
pub mod tsv;

pub use csv::{
    export_csv_block, export_csv_block_with_options, import_csv_new_document,
    import_csv_new_document_with_col_prefix, inspect_csv, CsvExportResult, CsvPreview,
};
pub use excel_export::{
    allocate_xlsx_names, export_document_to_xlsx, export_workbook_to_xlsx, preflight_excel_export,
    sanitize_xml_text, significant_digit_count, ExcelExportOptions, ExcelExportPreflight,
    ExcelExportResult, ExportSanitizeStats, ExportedBlockMeta, MultiSheetExportInput,
    ParentKeyDecision, ParentKeyFallback, EXCEL_MAX_CELL_CHARS, EXCEL_MAX_COLS, EXCEL_MAX_ROWS,
};
pub use excel_extras::{
    build_import_blocks_from_eda_plan, decode_text_bytes_auto, detect_delimited_separator,
    extract_xlsx_comments_and_hyperlinks, import_clipboard_table_new_document,
    import_delimited_with_options, SheetAnnotations,
};
pub use excel_import::{
    build_append_import_plan, build_append_mappings, build_multi_append_import_plan,
    count_append_key_duplicates, import_excel_multi_new_document, import_excel_new_document,
    inspect_excel_sheets, inspect_excel_sources, inspect_target_field_formula_kind,
    load_multi_source_previews_and_index, normalize_match_name, preview_excel_sheet,
    preview_excel_source, suggest_multi_source_relations,
    suggest_multi_source_relations_with_index, validate_multi_source_link,
    validate_multi_source_link_with_index, AppendColumnAction, AppendDuplicateCheck,
    AppendImportColumn, AppendImportOutcome, AppendImportSpec, ExcelColumnMapping,
    ExcelColumnTypeChoice, ExcelImportReport, ExcelSheetInfo, ExcelSheetPreview, ExcelSourceInfo,
    ExcelSourceKind, ExcelSourceRef, FormulaImportPolicy, InsertPosition, LinkValidationSummary,
    MultiAppendOutcome, MultiSourceLinkIndex, MultiSourceRole, MultiSourceSpec, OrphanPolicy,
    SourceLinkColumns,
};
pub use excel_merge::{
    build_merge_column_configs, build_merge_import_plan, merge_diffs_to_csv,
    merge_diffs_to_csv_localized, suggest_merge_keys, MergeColumnConfig, MergeDiffItem,
    MergeDiffKind, MergeDuplicateDocPolicy, MergeDuplicateSheetPolicy, MergeExistingPolicy,
    MergeKeyColumn, MergeMissingPolicy, MergeNewPolicy, MergeOutcome, MergeSourceSpec,
};
pub use excel_validation::{
    build_export_reimport_profile, check_uniqueness_violations, export_profile_json,
    import_profile_json, is_likely_total_row, make_import_history_entry, preview_excel_sheet_dirty,
    read_xlsx_hidden_rows_and_cols, reconcile_profile_with_sheet, validation_errors_to_csv,
    validation_errors_to_csv_localized, DirtyPreviewExtras, DirtySheetOptions, ImportErrorPolicy,
    ImportProfileConfig, ImportValidationError, ProfileColumnConfig, ProfileReconcileReport,
    ProfileSourceConfig, ValidationSeverity,
};
pub use json::{
    export_json, export_workbook_json, import_json, inspect_json, inspect_json_with_locale,
    inspect_json_with_root_name, ImportReport, JsonImportOptions, JsonPreview, MAX_IMPORT_BYTES,
};
pub use tsv::{
    build_paste_batch, format_typed_value_for_tsv, parse_tsv_matrix, selection_to_tsv,
    selection_to_tsv_with_locale, PastePlan,
};

use thiserror::Error;

#[derive(Debug, Error)]
pub enum ImportExportError {
    #[error("arquivo excede o limite máximo permitido ({limit} bytes)")]
    SizeLimitExceeded { limit: usize },
    #[error("JSON inválido: {0}")]
    Json(#[from] serde_json::Error),
    #[error("estrutura JSON não suportada para importação: {0}")]
    UnsupportedStructure(String),
    #[error("CSV inválido: {0}")]
    InvalidCsv(String),
    #[error("tipo de registro não encontrado no schema")]
    TypeNotFound,
    #[error("arquivos .xls antigos não são suportados; salve a planilha como .xlsx no Excel e tente novamente")]
    UnsupportedXlsFormat,
    #[error("arquivo protegido por senha não é suportado")]
    PasswordProtected,
    #[error("operação cancelada pelo usuário")]
    Cancelled,
    #[error("erro ao processar planilha Excel: {0}")]
    Excel(String),
    #[error("erro de entrada/saída: {0}")]
    Io(#[from] std::io::Error),
}
