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

use serde::{Deserialize, Serialize};

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Alignment {
    Left,
    Center,
    Right,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum NumberFormat {
    General,
    Integer,
    Decimal(u8),
    Currency { symbol: String, decimals: u8 },
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DateFormat {
    PtBr,
    Iso,
    MonthYear,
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
    }

    /// Combina esta formatação sobre uma base, preservando propriedades definidas aqui.
    #[must_use]
    pub fn over(&self, base: &Self) -> Self {
        Self {
            alignment: self.alignment.or(base.alignment),
            number_format: self
                .number_format
                .clone()
                .or_else(|| base.number_format.clone()),
            date_format: self.date_format.or(base.date_format),
            bold: self.bold.or(base.bold),
            italic: self.italic.or(base.italic),
            foreground: self.foreground.or(base.foreground),
            background: self.background.or(base.background),
            wrap: self.wrap.or(base.wrap),
            monospace: self.monospace.or(base.monospace),
        }
    }
}
