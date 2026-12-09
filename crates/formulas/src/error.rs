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

use nestor_i18n::{FormulaErrorEntry, Locale};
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
    const ALL: [Self; 8] = [
        Self::DivZero,
        Self::Ref,
        Self::Type,
        Self::Name,
        Self::NotFound,
        Self::Cycle,
        Self::Value,
        Self::Num,
    ];

    fn entry(self, locale: Locale) -> &'static FormulaErrorEntry {
        let errs = &locale.strings().formulas.errors;
        match self {
            Self::DivZero => &errs.div_zero,
            Self::Ref => &errs.r#ref,
            Self::Type => &errs.r#type,
            Self::Name => &errs.name,
            Self::NotFound => &errs.not_found,
            Self::Cycle => &errs.cycle,
            Self::Value => &errs.value,
            Self::Num => &errs.num,
        }
    }

    #[must_use]
    pub fn code_pt_br(self) -> &'static str {
        self.entry(Locale::PtBr).code.as_str()
    }

    #[must_use]
    pub fn code_en(self) -> &'static str {
        self.entry(Locale::En).code.as_str()
    }

    #[must_use]
    pub fn code_for_locale(self, locale: Locale) -> &'static str {
        self.entry(locale).code.as_str()
    }

    #[must_use]
    pub fn code(self, is_en: bool) -> &'static str {
        self.code_for_locale(if is_en { Locale::En } else { Locale::PtBr })
    }

    #[must_use]
    pub fn description_pt_br(self) -> &'static str {
        self.entry(Locale::PtBr).description.as_str()
    }

    #[must_use]
    pub fn description_en(self) -> &'static str {
        self.entry(Locale::En).description.as_str()
    }

    #[must_use]
    pub fn description_for_locale(self, locale: Locale) -> &'static str {
        self.entry(locale).description.as_str()
    }

    #[must_use]
    pub fn description(self, is_en: bool) -> &'static str {
        self.description_for_locale(if is_en { Locale::En } else { Locale::PtBr })
    }

    #[must_use]
    pub fn from_code_str(raw: &str) -> Option<Self> {
        let norm = raw.trim().to_uppercase();
        for err in Self::ALL {
            for &loc in Locale::all() {
                if err.entry(loc).code.trim().to_uppercase() == norm {
                    return Some(err);
                }
            }
        }
        None
    }
}

impl fmt::Display for FormulaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code_pt_br())
    }
}
