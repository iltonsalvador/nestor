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

pub mod csv;
pub mod json;
pub mod tsv;

pub use csv::{
    export_csv_block, import_csv_new_document, import_csv_new_document_with_col_prefix,
    inspect_csv, CsvExportResult, CsvPreview,
};
pub use json::{
    export_json, import_json, inspect_json, inspect_json_with_root_name, ImportReport,
    JsonImportOptions, JsonPreview, MAX_IMPORT_BYTES,
};
pub use tsv::{
    build_paste_batch, parse_tsv_matrix, selection_to_tsv, selection_to_tsv_with_locale, PastePlan,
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
}
