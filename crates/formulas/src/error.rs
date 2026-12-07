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

//! Códigos de erro do motor de fórmulas (F33).
//!
//! Mapeia códigos localizados (`#TIPO!`/`#TYPE!`, `#NOME?`/`#NAME?`, `#CICLO!`/`#CYCLE!`,
//! `#N/D`/`#N/A`) para o mesmo enum, preservando propagação de erro na avaliação (`docs/07-formulas.md`).

use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FormulaError {
    DivZero,
    Ref,
    Type,
    Name,
    NotFound,
    Cycle,
    Value,
    Num,
}

impl FormulaError {
    #[must_use]
    pub const fn code_pt_br(self) -> &'static str {
        match self {
            Self::DivZero => "#DIV/0!",
            Self::Ref => "#REF!",
            Self::Type => "#TIPO!",
            Self::Name => "#NOME?",
            Self::NotFound => "#N/D",
            Self::Cycle => "#CICLO!",
            Self::Value => "#VALOR!",
            Self::Num => "#NUM!",
        }
    }

    #[must_use]
    pub const fn code_en(self) -> &'static str {
        match self {
            Self::DivZero => "#DIV/0!",
            Self::Ref => "#REF!",
            Self::Type => "#TYPE!",
            Self::Name => "#NAME?",
            Self::NotFound => "#N/A",
            Self::Cycle => "#CYCLE!",
            Self::Value => "#VALUE!",
            Self::Num => "#NUM!",
        }
    }

    #[must_use]
    pub const fn code(self, is_en: bool) -> &'static str {
        if is_en {
            self.code_en()
        } else {
            self.code_pt_br()
        }
    }

    #[must_use]
    pub const fn description_pt_br(self) -> &'static str {
        match self {
            Self::DivZero => "Divisão por zero.",
            Self::Ref => "Referência a coluna ou bloco excluído ou inválido.",
            Self::Type => "Tipo de dado incompatível com a operação ou função.",
            Self::Name => "Nome de função, coluna ou bloco não reconhecido.",
            Self::NotFound => "Valor procurado não encontrado.",
            Self::Cycle => "Referência circular detectada entre fórmulas.",
            Self::Value => "Argumento ou valor inválido na expressão.",
            Self::Num => "Resultado numérico fora do domínio ou dos limites suportados.",
        }
    }

    #[must_use]
    pub const fn description_en(self) -> &'static str {
        match self {
            Self::DivZero => "Division by zero.",
            Self::Ref => "Reference to a deleted or invalid column or block.",
            Self::Type => "Incompatible data type for this operation or function.",
            Self::Name => "Unrecognized function, column, or block name.",
            Self::NotFound => "Lookup value not found.",
            Self::Cycle => "Circular reference detected between formulas.",
            Self::Value => "Invalid argument or value in expression.",
            Self::Num => "Numeric result out of domain or supported bounds.",
        }
    }

    #[must_use]
    pub const fn description(self, is_en: bool) -> &'static str {
        if is_en {
            self.description_en()
        } else {
            self.description_pt_br()
        }
    }

    #[must_use]
    pub fn from_code_str(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_uppercase().as_str() {
            "#DIV/0!" => Some(Self::DivZero),
            "#REF!" => Some(Self::Ref),
            "#TIPO!" | "#TYPE!" => Some(Self::Type),
            "#NOME?" | "#NAME?" => Some(Self::Name),
            "#N/D" | "#N/A" => Some(Self::NotFound),
            "#CICLO!" | "#CYCLE!" => Some(Self::Cycle),
            "#VALOR!" | "#VALUE!" => Some(Self::Value),
            "#NUM!" => Some(Self::Num),
            _ => None,
        }
    }
}

impl fmt::Display for FormulaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code_pt_br())
    }
}
