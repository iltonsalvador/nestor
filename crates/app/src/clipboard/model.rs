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

//! Tipos de dados da área de transferência interna e planejamento de colagem.

use nestor_core::{
    CellAddress, CellOverride, FieldId, Format, Operation, RecordId, RecordSubtree, ScalarKind,
    SheetId, TypeId, Value,
};
use nestor_view::Selection;
use std::collections::HashMap;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ClipboardOpKind {
    Copy,
    Cut,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum PasteSpecialMode {
    /// Cola valor (e formatação quando a origem for interna).
    All,
    /// Cola somente valores avaliados (sem formatação nem fórmulas).
    ValuesOnly,
    /// Cola somente fórmulas de células que possuíam fórmula.
    FormulasOnly,
    /// Cola somente formatação (requer origem interna).
    FormatOnly,
}

/// Snapshot tipado de uma única célula na área de transferência interna.
#[derive(Clone, Debug)]
pub struct CopiedCell {
    pub source_addr: CellAddress,
    pub value: Value,
    /// Fórmula canônica (se veio de `CellOverride::Formula` ou coluna calculada).
    pub formula: Option<String>,
    /// Formatação resolvida/explícita da célula (apenas se houver algum campo estilizado).
    pub format: Option<Format>,
}

/// Snapshot completo de um registro com todos os seus descendentes, formatos e exceções.
#[derive(Clone, Debug)]
pub struct CopiedSubtree {
    pub subtree: RecordSubtree,
    pub cell_formats: HashMap<CellAddress, Format>,
    pub cell_overrides: HashMap<CellAddress, CellOverride>,
}

/// Snapshot de colunas selecionadas de um bloco (apenas linhas visíveis na ordem exibida).
#[derive(Clone, Debug)]
pub struct CopiedColumnBlock {
    pub source_type: TypeId,
    pub fields: Vec<FieldId>,
    /// Matriz `[linha_visível][coluna]`.
    pub rows: Vec<Vec<CopiedCell>>,
    pub source_addrs: Vec<CellAddress>,
}

/// Carga útil rica armazenada na área de transferência interna do Nestor.
#[derive(Clone, Debug)]
pub enum ClipboardPayload {
    Cell(CopiedCell),
    Range {
        /// Matriz `[linha][coluna]`; `None` indica continuação de célula de pai já contabilizada.
        rows: Vec<Vec<Option<CopiedCell>>>,
        source_addrs: Vec<CellAddress>,
    },
    Records {
        source_type: TypeId,
        subtrees: Vec<CopiedSubtree>,
        source_ids: Vec<RecordId>,
    },
    Columns {
        blocks: Vec<CopiedColumnBlock>,
    },
}

/// Estado completo de uma cópia ou recorte interno (sincronizado com o TSV gravado no SO).
#[derive(Clone, Debug)]
pub struct InternalClipboard {
    pub source_sheet_id: SheetId,
    pub op: ClipboardOpKind,
    pub tsv_text: String,
    pub payload: ClipboardPayload,
    pub origin_selection: Selection,
}

/// Origem resolvida no momento de colar (interna rica ou TSV externo de Excel/LibreOffice).
#[derive(Clone, Debug)]
pub enum PasteSource {
    Internal(Box<InternalClipboard>),
    ExternalTsv(Vec<Vec<String>>),
}

/// Incompatibilidade de tipo encontrada na pré-validação antes de aplicar a colagem.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PasteTypeIssue {
    pub address: CellAddress,
    pub column_name: String,
    pub raw_value: String,
    pub expected_kind: ScalarKind,
}

/// Resumo retornado ao usuário após uma colagem concluída.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct PasteSummary {
    pub changed_cells: usize,
    pub skipped_calc: usize,
    pub skipped_invalid: usize,
    pub created_records: usize,
    pub cut_cleared: bool,
}

/// Erro de pré-condição estrutural na colagem (nada é alterado).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PasteError {
    EmptyClipboard,
    FormatOnlyRequiresInternal,
    FormulasOnlyRequiresInternal,
    IncompatibleRecordSchema {
        source_block: String,
        target_block: String,
    },
    MismatchedColumnRowCounts {
        source_rows: usize,
        target_rows: usize,
    },
    IncompatibleShape {
        source_shape: String,
        target_shape: String,
    },
    CutTargetInsideSource,
    NoEditableTarget,
}

/// Resultado do planejamento de colagem (puro, sem mutar `Document`).
#[derive(Clone, Debug)]
pub enum PastePlanOutput {
    Ready {
        operations: Vec<Operation>,
        /// Quando o recorte adiado (`Ctrl+X`) veio de **outra aba**, contém `(source_sheet_id, clear_ops)`
        /// para que destino e origem sejam aplicados em 1 único passo global de Undo/Redo (`T25`).
        source_cut_clear_ops: Option<(SheetId, Vec<Operation>)>,
        summary: PasteSummary,
    },
    ValidationConflict {
        issues: Vec<PasteTypeIssue>,
        valid_count: usize,
    },
    Error(PasteError),
}
