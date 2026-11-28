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

//! Valores tipados de células, conversão reversível e ordenação.

use crate::date::NaiveDate;
use crate::decimal::Decimal;
use crate::schema::ScalarKind;
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;

/// Valor escalar armazenado em uma célula.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Value {
    #[default]
    Null,
    Text(String),
    Number(Decimal),
    Date(NaiveDate),
    Boolean(bool),
    /// Preserva texto original quando uma conversão ou entrada falha validação.
    Invalid {
        raw: String,
        target: ScalarKind,
    },
}

impl Value {
    #[must_use]
    pub const fn is_null(&self) -> bool {
        matches!(self, Self::Null)
    }

    #[must_use]
    pub const fn is_invalid(&self) -> bool {
        matches!(self, Self::Invalid { .. })
    }

    #[must_use]
    pub fn as_number(&self) -> Option<Decimal> {
        match self {
            Self::Number(d) => Some(*d),
            _ => None,
        }
    }

    /// Converte este valor para outro `ScalarKind`, preservando o texto em `Value::Invalid` se falhar.
    #[must_use]
    pub fn convert_to(&self, target: ScalarKind, default_year: i32) -> Self {
        match (self, target) {
            (Self::Null, _) => Self::Null,
            (Self::Text(s), ScalarKind::Text) => Self::Text(s.clone()),
            (Self::Number(d), ScalarKind::Number) => Self::Number(*d),
            (Self::Date(d), ScalarKind::Date) => Self::Date(*d),
            (Self::Boolean(b), ScalarKind::Boolean) => Self::Boolean(*b),
            (Self::Invalid { raw, .. }, t) => parse_raw_for_kind(raw, t, default_year),
            (_, ScalarKind::Text) => Self::Text(self.to_raw_string()),
            (Self::Text(s), ScalarKind::Number) => {
                parse_raw_for_kind(s, ScalarKind::Number, default_year)
            }
            (Self::Boolean(b), ScalarKind::Number) => {
                Self::Number(Decimal::from_i64(if *b { 1 } else { 0 }))
            }
            (Self::Date(d), ScalarKind::Number) => Self::Invalid {
                raw: d.format_pt_br(),
                target,
            },
            (Self::Text(s), ScalarKind::Date) => {
                parse_raw_for_kind(s, ScalarKind::Date, default_year)
            }
            (Self::Number(n), ScalarKind::Date) => Self::Invalid {
                raw: n.to_string_canonical(),
                target,
            },
            (Self::Boolean(b), ScalarKind::Date) => Self::Invalid {
                raw: if *b { "Sim" } else { "Não" }.to_string(),
                target,
            },
            (Self::Text(s), ScalarKind::Boolean) => {
                parse_raw_for_kind(s, ScalarKind::Boolean, default_year)
            }
            (Self::Number(n), ScalarKind::Boolean) => {
                if n.is_zero() {
                    Self::Boolean(false)
                } else if *n == Decimal::from_i64(1) {
                    Self::Boolean(true)
                } else {
                    Self::Invalid {
                        raw: n.to_string_canonical(),
                        target,
                    }
                }
            }
            (Self::Date(d), ScalarKind::Boolean) => Self::Invalid {
                raw: d.format_pt_br(),
                target,
            },
        }
    }

    /// Representação textual bruta (canônica/editável) do valor.
    #[must_use]
    pub fn to_raw_string(&self) -> String {
        match self {
            Self::Null => String::new(),
            Self::Text(s) => s.clone(),
            Self::Number(d) => d.to_string_canonical(),
            Self::Date(d) => d.format_pt_br(),
            Self::Boolean(b) => {
                if *b {
                    "Sim".to_string()
                } else {
                    "Não".to_string()
                }
            }
            Self::Invalid { raw, .. } => raw.clone(),
        }
    }

    /// Comparação determinística para ordenação (`Null` sempre por último em crescente).
    #[must_use]
    pub fn cmp_for_sort(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Self::Null, Self::Null) => Ordering::Equal,
            (Self::Null, _) => Ordering::Greater,
            (_, Self::Null) => Ordering::Less,
            (Self::Number(a), Self::Number(b)) => a.cmp(b),
            (Self::Date(a), Self::Date(b)) => a.cmp(b),
            (Self::Boolean(a), Self::Boolean(b)) => a.cmp(b),
            (Self::Text(a), Self::Text(b)) => a.to_lowercase().cmp(&b.to_lowercase()),
            (a, b) => a
                .to_raw_string()
                .to_lowercase()
                .cmp(&b.to_raw_string().to_lowercase()),
        }
    }
}

/// Interpreta texto bruto para um `ScalarKind`, preservando em `Value::Invalid` se inválido.
#[must_use]
pub fn parse_raw_for_kind(raw: &str, target: ScalarKind, default_year: i32) -> Value {
    let trimmed = raw.trim();
    if trimmed.is_empty() && target != ScalarKind::Text {
        return Value::Null;
    }
    match target {
        ScalarKind::Text => {
            if raw.is_empty() {
                Value::Null
            } else {
                Value::Text(raw.to_string())
            }
        }
        ScalarKind::Number => match Decimal::parse_user_input(trimmed) {
            Ok(d) => Value::Number(d),
            Err(_) => Value::Invalid {
                raw: raw.to_string(),
                target,
            },
        },
        ScalarKind::Date => match NaiveDate::parse_user_input(trimmed, default_year) {
            Ok(d) => Value::Date(d),
            Err(_) => Value::Invalid {
                raw: raw.to_string(),
                target,
            },
        },
        ScalarKind::Boolean => match trimmed.to_lowercase().as_str() {
            "true" | "1" | "sim" | "s" | "verdadeiro" | "v" | "yes" => Value::Boolean(true),
            "false" | "0" | "nao" | "não" | "n" | "falso" | "f" | "no" => Value::Boolean(false),
            _ => Value::Invalid {
                raw: raw.to_string(),
                target,
            },
        },
    }
}
