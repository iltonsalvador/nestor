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

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnderlineStyle {
    #[default]
    None,
    Single,
    Double,
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextScript {
    #[default]
    Normal,
    Superscript,
    Subscript,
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
    #[serde(default)]
    pub font_family: Option<String>,
    /// Tamanho da fonte em décimos de ponto (ex.: `120` = `12,0 pt`; faixa `60..=720`).
    #[serde(default)]
    pub font_size: Option<u16>,
    pub bold: Option<bool>,
    pub italic: Option<bool>,
    #[serde(default)]
    pub underline: Option<UnderlineStyle>,
    #[serde(default)]
    pub strikethrough: Option<bool>,
    #[serde(default)]
    pub script: Option<TextScript>,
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
    /// Quando `Some(true)`, a célula ignora regras de barra de dados / preenchimento da coluna.
    #[serde(default)]
    pub ignore_data_bar: Option<bool>,
}

impl Format {
    /// Limite mínimo de tamanho de fonte por célula (6,0 pt).
    pub const MIN_FONT_SIZE_TENTHS: u16 = 60;
    /// Limite máximo de tamanho de fonte por célula (72,0 pt).
    pub const MAX_FONT_SIZE_TENTHS: u16 = 720;

    /// Converte pontos (`f32`) para décimos de ponto com clamp seguro (`6,0..=72,0 pt`).
    #[must_use]
    pub fn font_size_from_pt(pt: f32) -> u16 {
        let clamped = if pt.is_finite() {
            pt.clamp(6.0, 72.0)
        } else {
            12.0
        };
        (clamped * 10.0).round() as u16
    }

    /// Retorna o tamanho de fonte em pontos (`f32`), quando definido.
    #[must_use]
    pub fn font_size_pt(&self) -> Option<f32> {
        self.font_size.map(|v| f32::from(v) / 10.0)
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.alignment.is_none()
            && self.number_format.is_none()
            && self.date_format.is_none()
            && self.font_family.is_none()
            && self.font_size.is_none()
            && self.bold.is_none()
            && self.italic.is_none()
            && self.underline.is_none()
            && self.strikethrough.is_none()
            && self.script.is_none()
            && self.foreground.is_none()
            && self.background.is_none()
            && self.wrap.is_none()
            && self.monospace.is_none()
            && self.bool_format.is_none()
            && self.special_format.is_none()
            && self.force_text.is_none()
            && self.custom_format.is_none()
            && self.ignore_data_bar.is_none()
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
            font_family: self
                .font_family
                .clone()
                .or_else(|| base.font_family.clone()),
            font_size: self.font_size.or(base.font_size),
            bold: self.bold.or(base.bold),
            italic: self.italic.or(base.italic),
            underline: self.underline.or(base.underline),
            strikethrough: self.strikethrough.or(base.strikethrough),
            script: self.script.or(base.script),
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
            ignore_data_bar: self.ignore_data_bar.or(base.ignore_data_bar),
        }
    }
}
