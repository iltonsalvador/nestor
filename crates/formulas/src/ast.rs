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

//! AST bruto (com spans para editor) e AST compilado com IDs estáveis.
//!
//! A separação entre `ParsedNode` (nomes e spans em bytes para colorização e autocomplete)
//! e `CompiledExpr` (`FieldId`/`TypeId` resolvidos) permite renomear colunas sem quebrar
//! fórmulas salvas em forma canônica (`docs/07-formulas.md`).

use crate::catalog::FuncId;
use crate::error::FormulaError;
use nestor_core::{Decimal, FieldId, SheetId, TypeId};
use serde::{Deserialize, Serialize};

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

impl Span {
    #[must_use]
    pub const fn new(start: usize, end: usize) -> Self {
        Self { start, end }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum FormulaLocale {
    Canonical,
    PtBr,
    En,
    Es,
    Fr,
    ZhCn,
}

impl FormulaLocale {
    #[must_use]
    pub const fn from_i18n(locale: nestor_i18n::Locale) -> Self {
        match locale {
            nestor_i18n::Locale::PtBr => Self::PtBr,
            nestor_i18n::Locale::En => Self::En,
            nestor_i18n::Locale::Es => Self::Es,
            nestor_i18n::Locale::Fr => Self::Fr,
            nestor_i18n::Locale::ZhCn => Self::ZhCn,
        }
    }

    #[must_use]
    pub const fn i18n_locale(self) -> nestor_i18n::Locale {
        match self {
            Self::PtBr => nestor_i18n::Locale::PtBr,
            Self::En | Self::Canonical => nestor_i18n::Locale::En,
            Self::Es => nestor_i18n::Locale::Es,
            Self::Fr => nestor_i18n::Locale::Fr,
            Self::ZhCn => nestor_i18n::Locale::ZhCn,
        }
    }

    /// Idiomas que usam `,` como separador decimal e `;` como separador de argumentos.
    #[must_use]
    pub const fn uses_decimal_comma(self) -> bool {
        matches!(self, Self::PtBr | Self::Es | Self::Fr)
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum UnaryOp {
    Plus,
    Minus,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum BinaryOp {
    Add,
    Sub,
    Mul,
    Div,
    Pow,
    Concat,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParsedLiteral {
    Number(Decimal),
    Text(String),
    Boolean(bool),
    Error(FormulaError),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParsedExprKind {
    Literal(ParsedLiteral),
    SameRowField(String),
    ScopedField {
        block_path: Vec<String>,
        column: String,
    },
    CrossSheetField {
        sheet_name: String,
        block_path: Vec<String>,
        column: String,
    },
    BareIdent(String),
    CanonicalField(FieldId),
    CanonicalScoped {
        type_id: TypeId,
        field_id: FieldId,
    },
    CanonicalCrossSheet {
        sheet_id: SheetId,
        type_id: TypeId,
        field_id: FieldId,
    },
    CanonicalCollection(FieldId),
    Unary {
        op: UnaryOp,
        expr: Box<ParsedNode>,
    },
    Percent(Box<ParsedNode>),
    Binary {
        op: BinaryOp,
        left: Box<ParsedNode>,
        right: Box<ParsedNode>,
    },
    Group(Box<ParsedNode>),
    Call {
        name: String,
        name_span: Span,
        args: Vec<ParsedNode>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedNode {
    pub span: Span,
    pub kind: ParsedExprKind,
}

/// Referência resolvida a coluna ou coleção no `CompiledExpr`.
///
/// `UnresolvedRef` preserva fórmulas cujo alvo foi excluído do schema para que exibam
/// `#REF!` em vez de perder o restante da expressão.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FieldRef {
    SameRow(FieldId),
    Scoped {
        target_type: TypeId,
        field_id: FieldId,
    },
    Collection(FieldId),
    UnresolvedRef,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CompiledExpr {
    Number(Decimal),
    Text(String),
    Boolean(bool),
    Error(FormulaError),
    Ref(FieldRef),
    All {
        target_type: TypeId,
        field_id: FieldId,
    },
    AllUnresolved,
    AllCrossSheet {
        sheet_id: SheetId,
        target_type: TypeId,
        field_id: FieldId,
    },
    AllCrossSheetUnresolved,
    SameParent {
        target_type: TypeId,
        field_id: FieldId,
    },
    SameParentUnresolved,
    Unary {
        op: UnaryOp,
        expr: Box<CompiledExpr>,
    },
    Percent(Box<CompiledExpr>),
    Binary {
        op: BinaryOp,
        left: Box<CompiledExpr>,
        right: Box<CompiledExpr>,
    },
    Call {
        func: FuncId,
        args: Vec<CompiledExpr>,
    },
}
