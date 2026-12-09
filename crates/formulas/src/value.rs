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

//! Tipo de avaliação do motor de fórmulas (`EvalValue`), separado do `Value` persistido (F29).
//!
//! Inclui `Error(FormulaError)` e `List(Vec<EvalValue>)` para avaliação intermediária e
//! propagação de erros sem poluir os valores armazenados no `Document` (`docs/07-formulas.md`).

use crate::error::FormulaError;
use nestor_core::{format_duration_hms, format_time_hms, Decimal, NaiveDate, Value};
use nestor_i18n::{fmt1, Locale};
use std::cmp::Ordering;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum EvalValue {
    #[default]
    Null,
    Text(String),
    Number(Decimal),
    Boolean(bool),
    Date(NaiveDate),
    Time(u32),
    DateTime {
        date: NaiveDate,
        seconds: u32,
    },
    Duration(i64),
    Error(FormulaError),
    List(Vec<EvalValue>),
}

/// Chave hashável para índice de correspondência exata (`O(1)` em `BUSCAR` e `SOMASE`).
///
/// Textos são normalizados em minúsculas na construção da chave (`to_lookup_key`) para
/// que buscas exatas sejam case-insensitive como em planilhas.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum LookupKey {
    Null,
    Text(String),
    Number(Decimal),
    Boolean(bool),
    Date(NaiveDate),
    Time(u32),
    DateTime { date: NaiveDate, seconds: u32 },
    Duration(i64),
}

impl EvalValue {
    #[must_use]
    pub const fn is_null(&self) -> bool {
        matches!(self, Self::Null)
    }

    #[must_use]
    pub const fn is_error(&self) -> bool {
        matches!(self, Self::Error(_))
    }

    #[must_use]
    pub const fn as_error(&self) -> Option<FormulaError> {
        match self {
            Self::Error(e) => Some(*e),
            _ => None,
        }
    }

    #[must_use]
    pub fn from_core_value(v: &Value) -> Self {
        match v {
            Value::Null => Self::Null,
            Value::Text(s) => Self::Text(s.clone()),
            Value::Number(d) => Self::Number(*d),
            Value::Date(d) => Self::Date(*d),
            Value::Time(s) => Self::Time(*s),
            Value::DateTime { date, seconds } => Self::DateTime {
                date: *date,
                seconds: *seconds,
            },
            Value::Duration(secs) => Self::Duration(*secs),
            Value::Boolean(b) => Self::Boolean(*b),
            Value::Invalid { .. } => Self::Error(FormulaError::Value),
        }
    }

    /// Converte para `Value` escalar consumível por formatadores, filtros e exportadores.
    #[must_use]
    pub fn to_core_value(&self) -> Value {
        self.to_core_value_locale(false)
    }

    #[must_use]
    pub fn to_core_value_for_locale(&self, locale: Locale) -> Value {
        match self {
            Self::Null => Value::Null,
            Self::Text(s) => Value::Text(s.clone()),
            Self::Number(d) => Value::Number(*d),
            Self::Boolean(b) => Value::Boolean(*b),
            Self::Date(d) => Value::Date(*d),
            Self::Time(s) => Value::Time(*s),
            Self::DateTime { date, seconds } => Value::DateTime {
                date: *date,
                seconds: *seconds,
            },
            Self::Duration(secs) => Value::Duration(*secs),
            Self::Error(e) => Value::Text(e.code_for_locale(locale).to_string()),
            Self::List(items) => Value::Text(fmt1(
                &locale.strings().formulas.keywords.list_display,
                items.len(),
            )),
        }
    }

    #[must_use]
    pub fn to_core_value_locale(&self, is_en: bool) -> Value {
        self.to_core_value_for_locale(if is_en { Locale::En } else { Locale::PtBr })
    }

    #[must_use]
    pub fn to_lookup_key(&self) -> Option<LookupKey> {
        match self {
            Self::Null => Some(LookupKey::Null),
            Self::Text(s) => Some(LookupKey::Text(s.to_lowercase())),
            Self::Number(d) => Some(LookupKey::Number(*d)),
            Self::Boolean(b) => Some(LookupKey::Boolean(*b)),
            Self::Date(d) => Some(LookupKey::Date(*d)),
            Self::Time(s) => Some(LookupKey::Time(*s)),
            Self::DateTime { date, seconds } => Some(LookupKey::DateTime {
                date: *date,
                seconds: *seconds,
            }),
            Self::Duration(secs) => Some(LookupKey::Duration(*secs)),
            Self::Error(_) | Self::List(_) => None,
        }
    }

    /// Concatenação textual (`&` e `CONCATENAR`).
    #[must_use]
    pub fn to_concat_string_for_locale(&self, locale: Locale) -> String {
        let uses_comma = locale.uses_decimal_comma();
        match self {
            Self::Null => String::new(),
            Self::Text(s) => s.clone(),
            Self::Number(d) => {
                if uses_comma {
                    d.to_string_canonical().replace('.', ",")
                } else {
                    d.to_string_canonical()
                }
            }
            Self::Boolean(b) => {
                let kw = &locale.strings().formulas.keywords;
                if *b {
                    kw.bool_true.clone()
                } else {
                    kw.bool_false.clone()
                }
            }
            Self::Date(d) => {
                if uses_comma {
                    d.format_pt_br()
                } else {
                    d.format_iso()
                }
            }
            Self::Time(s) => format_time_hms(*s),
            Self::DateTime { date, seconds } => {
                let d_str = if uses_comma {
                    date.format_pt_br()
                } else {
                    date.format_iso()
                };
                format!("{d_str} {}", format_time_hms(*seconds))
            }
            Self::Duration(secs) => format_duration_hms(*secs),
            Self::Error(e) => e.code_for_locale(locale).to_string(),
            Self::List(items) => format!("[{}]", items.len()),
        }
    }

    /// Concatenação textual (`&` e `CONCATENAR`).
    #[must_use]
    pub fn to_concat_string(&self, is_en: bool) -> String {
        self.to_concat_string_for_locale(if is_en { Locale::En } else { Locale::PtBr })
    }

    /// Ordenação estável: valores válidos -> erros -> `Null` sempre por último (F37).
    #[must_use]
    pub fn cmp_for_sort(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Self::Null, Self::Null) => Ordering::Equal,
            (Self::Null, _) => Ordering::Greater,
            (_, Self::Null) => Ordering::Less,
            (Self::Error(a), Self::Error(b)) => a.code_pt_br().cmp(b.code_pt_br()),
            (Self::Error(_), _) => Ordering::Greater,
            (_, Self::Error(_)) => Ordering::Less,
            (Self::Number(a), Self::Number(b)) => a.cmp(b),
            (Self::Date(a), Self::Date(b)) => a.cmp(b),
            (Self::Time(a), Self::Time(b)) => a.cmp(b),
            (
                Self::DateTime {
                    date: da,
                    seconds: sa,
                },
                Self::DateTime {
                    date: db,
                    seconds: sb,
                },
            ) => da.cmp(db).then_with(|| sa.cmp(sb)),
            (Self::Duration(a), Self::Duration(b)) => a.cmp(b),
            (Self::Boolean(a), Self::Boolean(b)) => a.cmp(b),
            (Self::Text(a), Self::Text(b)) => a.to_lowercase().cmp(&b.to_lowercase()),
            _ => self
                .to_concat_string(false)
                .to_lowercase()
                .cmp(&other.to_concat_string(false).to_lowercase()),
        }
    }
}
