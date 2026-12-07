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

//! Estruturas de formatação compartilhadas entre núcleo, persistência e formatação.
//!
//! Cada campo de `Format` é `Option` para que a formatação por célula sobrescreva
//! seletivamente apenas as propriedades alteradas em relação à coluna (`docs/03-modelo-e-arquitetura.md`).

use serde::{Deserialize, Serialize};

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Alignment {
    Left,
    Center,
    Right,
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum NegativeStyle {
    #[default]
    Minus,
    Parens,
    RedMinus,
    RedParens,
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CurrencyPosition {
    #[default]
    Prefix,
    Suffix,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum BoolFormat {
    YesNo,
    TrueFalse,
    Checkbox,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SpecialFormat {
    Cpf,
    Cnpj,
    Cep,
    PhoneBr,
    Url,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum NumberFormat {
    General,
    Integer,
    Decimal(u8),
    Thousands {
        decimals: u8,
        #[serde(default)]
        negative: NegativeStyle,
    },
    Percent {
        decimals: u8,
    },
    Scientific {
        decimals: u8,
    },
    Currency {
        symbol: String,
        decimals: u8,
        #[serde(default)]
        position: CurrencyPosition,
        #[serde(default)]
        negative: NegativeStyle,
    },
    Accounting {
        symbol: String,
        decimals: u8,
    },
    Fraction,
    Custom {
        canonical: String,
    },
}

impl NumberFormat {
    #[must_use]
    pub fn currency(symbol: impl Into<String>, decimals: u8) -> Self {
        Self::Currency {
            symbol: symbol.into(),
            decimals,
            position: CurrencyPosition::Prefix,
            negative: NegativeStyle::Minus,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DateFormat {
    PtBr,
    PtBrShortYear,
    DayMonthNameYear,
    LongPtBr,
    WeekdayDayMonth,
    MonthShortYear,
    YearOnly,
    Iso,
    MonthYear,
    TimeHm,
    TimeHms,
    DateTimePtBr,
    DurationHms,
    Custom { canonical: String },
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ColorRgba(pub [u8; 4]);

impl ColorRgba {
    #[must_use]
    pub const fn new(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self([r, g, b, a])
    }
}

/// Formatação parcial de coluna ou exceção de célula.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Format {
    pub alignment: Option<Alignment>,
    pub number_format: Option<NumberFormat>,
    pub date_format: Option<DateFormat>,
    pub bold: Option<bool>,
    pub italic: Option<bool>,
    pub foreground: Option<ColorRgba>,
    pub background: Option<ColorRgba>,
    pub wrap: Option<bool>,
    pub monospace: Option<bool>,
    #[serde(default)]
    pub bool_format: Option<BoolFormat>,
    #[serde(default)]
    pub special_format: Option<SpecialFormat>,
    #[serde(default)]
    pub force_text: Option<bool>,
    #[serde(default)]
    pub custom_format: Option<String>,
}

impl Format {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.alignment.is_none()
            && self.number_format.is_none()
            && self.date_format.is_none()
            && self.bold.is_none()
            && self.italic.is_none()
            && self.foreground.is_none()
            && self.background.is_none()
            && self.wrap.is_none()
            && self.monospace.is_none()
            && self.bool_format.is_none()
            && self.special_format.is_none()
            && self.force_text.is_none()
            && self.custom_format.is_none()
    }

    /// Combina esta formatação sobre uma base, preservando propriedades definidas aqui.
    ///
    /// Aplicado na ordem `célula.over(coluna)` para que a exceção pontual vença sem
    /// perder as demais regras da coluna.
    #[must_use]
    pub fn over(&self, base: &Self) -> Self {
        Self {
            alignment: self.alignment.or(base.alignment),
            number_format: self
                .number_format
                .clone()
                .or_else(|| base.number_format.clone()),
            date_format: self
                .date_format
                .clone()
                .or_else(|| base.date_format.clone()),
            bold: self.bold.or(base.bold),
            italic: self.italic.or(base.italic),
            foreground: self.foreground.or(base.foreground),
            background: self.background.or(base.background),
            wrap: self.wrap.or(base.wrap),
            monospace: self.monospace.or(base.monospace),
            bool_format: self.bool_format.or(base.bool_format),
            special_format: self.special_format.or(base.special_format),
            force_text: self.force_text.or(base.force_text),
            custom_format: self
                .custom_format
                .clone()
                .or_else(|| base.custom_format.clone()),
        }
    }
}
