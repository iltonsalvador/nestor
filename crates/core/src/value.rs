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
//!
//! Separa o valor armazenado de sua formatação visual e preserva entradas inválidas
//! em `Value::Invalid` para que alterações de tipo de coluna sejam reversíveis sem
//! perda silenciosa de dados (`docs/03-modelo-e-arquitetura.md`).

use crate::date::NaiveDate;
use crate::decimal::Decimal;
use crate::schema::ScalarKind;
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;

/// Valor escalar armazenado em uma célula.
///
/// Subtipos temporais (`Date`, `Time`, `DateTime`, `Duration`) compartilham a coluna
/// `ScalarKind::Date` no schema para permitir misturar/converter granularidades sem
/// multiplicar tipos de coluna na interface.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Value {
    #[default]
    Null,
    Text(String),
    Number(Decimal),
    Date(NaiveDate),
    /// Hora do dia em segundos desde 00:00:00 (0..=86399).
    Time(u32),
    /// Data e hora do dia em segundos (0..=86399).
    DateTime {
        date: NaiveDate,
        seconds: u32,
    },
    /// Duração com sinal em segundos totais (ex.: 32:15:00).
    Duration(i64),
    Boolean(bool),
    /// Preserva texto original quando uma conversão ou entrada falha validação.
    Invalid {
        raw: String,
        target: ScalarKind,
    },
}

/// Exceção explícita em célula de uma coluna calculada (F03).
///
/// Armazenada fora de `Record::scalar_values` para distinguir célula calculada
/// normalmente (ausente no mapa) de célula sobrescrita manualmente (`docs/07-formulas.md`).
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CellOverride {
    Literal(Value),
    Formula(String),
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
            (Self::Time(s), ScalarKind::Date) => Self::Time(*s),
            (Self::DateTime { date, seconds }, ScalarKind::Date) => Self::DateTime {
                date: *date,
                seconds: *seconds,
            },
            (Self::Duration(secs), ScalarKind::Date) => Self::Duration(*secs),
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
            (Self::Time(s), ScalarKind::Number) => Self::Invalid {
                raw: format_time_hms(*s),
                target,
            },
            (Self::DateTime { .. } | Self::Duration(_), ScalarKind::Number) => Self::Invalid {
                raw: self.to_raw_string(),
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
            (
                Self::Date(_) | Self::Time(_) | Self::DateTime { .. } | Self::Duration(_),
                ScalarKind::Boolean,
            ) => Self::Invalid {
                raw: self.to_raw_string(),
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
            Self::Time(s) => format_time_hms(*s),
            Self::DateTime { date, seconds } => {
                format!("{} {}", date.format_pt_br(), format_time_hm(*seconds))
            }
            Self::Duration(secs) => format_duration_hms(*secs),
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
    ///
    /// Células vazias ficam ao final por convenção tabular; textos usam `to_lowercase`
    /// para ordenação case-insensitive previsível na grade.
    #[must_use]
    pub fn cmp_for_sort(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Self::Null, Self::Null) => Ordering::Equal,
            (Self::Null, _) => Ordering::Greater,
            (_, Self::Null) => Ordering::Less,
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
            (a, b) => a
                .to_raw_string()
                .to_lowercase()
                .cmp(&b.to_raw_string().to_lowercase()),
        }
    }
}

/// Formata segundos do dia em `HH:MM`.
#[must_use]
pub fn format_time_hm(seconds: u32) -> String {
    let clamped = seconds % 86_400;
    let h = clamped / 3600;
    let m = (clamped % 3600) / 60;
    format!("{h:02}:{m:02}")
}

/// Formata segundos do dia em `HH:MM:SS`.
#[must_use]
pub fn format_time_hms(seconds: u32) -> String {
    let clamped = seconds % 86_400;
    let h = clamped / 3600;
    let m = (clamped % 3600) / 60;
    let s = clamped % 60;
    format!("{h:02}:{m:02}:{s:02}")
}

/// Formata duração em segundos totais como `[H]:MM:SS`.
#[must_use]
pub fn format_duration_hms(seconds: i64) -> String {
    let neg = seconds < 0;
    let abs = seconds.unsigned_abs();
    let h = abs / 3600;
    let m = (abs % 3600) / 60;
    let s = abs % 60;
    if neg {
        format!("-{h}:{m:02}:{s:02}")
    } else {
        format!("{h}:{m:02}:{s:02}")
    }
}

/// Interpreta texto `HH:MM` ou `HH:MM:SS` em segundos desde meia-noite (`0..=86399`).
#[must_use]
pub fn parse_time_seconds(raw: &str) -> Option<u32> {
    let s = raw.trim();
    let parts: Vec<&str> = s.split(':').collect();
    if !(2..=3).contains(&parts.len()) {
        return None;
    }
    let h: u32 = parts[0].trim().parse().ok()?;
    let m: u32 = parts[1].trim().parse().ok()?;
    let sec: u32 = if parts.len() == 3 {
        parts[2].trim().parse().ok()?
    } else {
        0
    };
    if h >= 24 || m >= 60 || sec >= 60 {
        return None;
    }
    Some(h * 3600 + m * 60 + sec)
}

/// Interpreta duração `[H]:MM(:SS)` (aceitando horas >= 24 e sinal `-`) em segundos totais.
#[must_use]
pub fn parse_duration_seconds(raw: &str) -> Option<i64> {
    let trimmed = raw.trim();
    let (neg, body) = if let Some(rest) = trimmed.strip_prefix('-') {
        (true, rest.trim())
    } else {
        (false, trimmed)
    };
    let parts: Vec<&str> = body.split(':').collect();
    if !(2..=3).contains(&parts.len()) {
        return None;
    }
    let h: i64 = parts[0].trim().parse().ok()?;
    let m: i64 = parts[1].trim().parse().ok()?;
    let sec: i64 = if parts.len() == 3 {
        parts[2].trim().parse().ok()?
    } else {
        0
    };
    if h < 0 || !(0..60).contains(&m) || !(0..60).contains(&sec) {
        return None;
    }
    let total = h
        .checked_mul(3600)?
        .checked_add(m.checked_mul(60)?)?
        .checked_add(sec)?;
    if neg {
        total.checked_neg()
    } else {
        Some(total)
    }
}

/// Interpreta data e hora combinados (`dd/mm/aaaa hh:mm(:ss)` ou `YYYY-MM-DD(T| )hh:mm(:ss)`).
#[must_use]
pub fn parse_datetime_value(raw: &str, default_year: i32) -> Option<(NaiveDate, u32)> {
    let s = raw.trim();
    let (d_str, t_str) = s.split_once('T').or_else(|| s.split_once(' '))?;
    let date = NaiveDate::parse_user_input(d_str.trim(), default_year).ok()?;
    let seconds = parse_time_seconds(t_str.trim())?;
    Some((date, seconds))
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
        ScalarKind::Date => {
            if let Some((date, seconds)) = parse_datetime_value(trimmed, default_year) {
                Value::DateTime { date, seconds }
            } else if let Ok(d) = NaiveDate::parse_user_input(trimmed, default_year) {
                Value::Date(d)
            } else if let Some(sec) = parse_time_seconds(trimmed) {
                Value::Time(sec)
            } else if let Some(dur) = parse_duration_seconds(trimmed) {
                Value::Duration(dur)
            } else {
                Value::Invalid {
                    raw: raw.to_string(),
                    target,
                }
            }
        }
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
