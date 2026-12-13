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

//! Tipo de data de calendário independente da formatação visual.
//!
//! Armazena apenas `(ano, mês, dia)` sem fuso horário para evitar deslocamentos de
//! dia ao serializar ou abrir arquivos em fusos diferentes; a apresentação visual fica
//! a cargo de `DateFormat`.

use serde::{Deserialize, Serialize};
use std::fmt;
use std::time::{SystemTime, UNIX_EPOCH};
use thiserror::Error;

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum DateError {
    #[error("data inválida: '{0}'")]
    InvalidDate(String),
}

/// Data de calendário gregoriano (ano, mês 1..=12, dia 1..=31).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct NaiveDate {
    pub year: i32,
    pub month: u8,
    pub day: u8,
}

impl NaiveDate {
    pub fn from_ymd(year: i32, month: u8, day: u8) -> Result<Self, DateError> {
        if !(1..=12).contains(&month) || day == 0 || day > days_in_month(year, month) {
            return Err(DateError::InvalidDate(format!(
                "{day:02}/{month:02}/{year:04}"
            )));
        }
        Ok(Self { year, month, day })
    }

    /// Converte data ISO (`YYYY-MM-DD`).
    pub fn parse_iso(raw: &str) -> Result<Self, DateError> {
        let s = raw.trim();
        let parts: Vec<&str> = s.split('-').collect();
        if parts.len() != 3 {
            return Err(DateError::InvalidDate(raw.to_string()));
        }
        let year: i32 = parts[0]
            .parse()
            .map_err(|_| DateError::InvalidDate(raw.to_string()))?;
        let month: u8 = parts[1]
            .parse()
            .map_err(|_| DateError::InvalidDate(raw.to_string()))?;
        let day: u8 = parts[2]
            .parse()
            .map_err(|_| DateError::InvalidDate(raw.to_string()))?;
        Self::from_ymd(year, month, day)
    }

    /// Interpreta entrada de usuário (`dd/mm/aaaa`, `d/m` usando `default_year`, ou `YYYY-MM-DD`).
    ///
    /// Anos com 2 dígitos são mapeados para o século XXI (`+ 2000`) por conveniência de digitação.
    pub fn parse_user_input(raw: &str, default_year: i32) -> Result<Self, DateError> {
        let s = raw.trim();
        if s.contains('-') {
            return Self::parse_iso(s);
        }
        let parts: Vec<&str> = s.split('/').collect();
        match parts.len() {
            2 => {
                let day: u8 = parts[0]
                    .trim()
                    .parse()
                    .map_err(|_| DateError::InvalidDate(raw.to_string()))?;
                let month: u8 = parts[1]
                    .trim()
                    .parse()
                    .map_err(|_| DateError::InvalidDate(raw.to_string()))?;
                Self::from_ymd(default_year, month, day)
            }
            3 => {
                let day: u8 = parts[0]
                    .trim()
                    .parse()
                    .map_err(|_| DateError::InvalidDate(raw.to_string()))?;
                let month: u8 = parts[1]
                    .trim()
                    .parse()
                    .map_err(|_| DateError::InvalidDate(raw.to_string()))?;
                let mut year: i32 = parts[2]
                    .trim()
                    .parse()
                    .map_err(|_| DateError::InvalidDate(raw.to_string()))?;
                if parts[2].trim().len() == 2 {
                    year += 2000;
                }
                Self::from_ymd(year, month, day)
            }
            _ => Err(DateError::InvalidDate(raw.to_string())),
        }
    }

    #[must_use]
    pub fn format_iso(self) -> String {
        format!("{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }

    #[must_use]
    pub fn format_pt_br(self) -> String {
        format!("{:02}/{:02}/{:04}", self.day, self.month, self.year)
    }

    #[must_use]
    pub fn format_month_year(self) -> String {
        format!("{:02}/{:04}", self.month, self.year)
    }

    /// Retorna o ano UTC aproximado atual do sistema.
    #[must_use]
    pub fn current_system_year() -> i32 {
        Self::today_utc().year
    }

    /// Converte a data em dias desde 1970-01-01 (algoritmo de Howard Hinnant).
    #[must_use]
    pub const fn to_epoch_days(self) -> i64 {
        days_from_civil(self.year, self.month, self.day)
    }

    /// Reconstrói uma data válida a partir de dias desde 1970-01-01.
    pub fn from_epoch_days(days: i64) -> Result<Self, DateError> {
        let (year, month, day) = try_civil_from_days(days)
            .ok_or_else(|| DateError::InvalidDate(format!("days:{days}")))?;
        Self::from_ymd(year, month, day)
    }

    /// Retorna a data UTC atual do sistema.
    #[must_use]
    pub fn today_utc() -> Self {
        Self::now_utc().0
    }

    /// Retorna `(data, segundos_do_dia)` UTC atual do sistema.
    #[must_use]
    pub fn now_utc() -> (Self, u32) {
        let secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let days = secs.div_euclid(86_400);
        let rem = secs.rem_euclid(86_400) as u32;
        let (y, m, d) = civil_from_days(days);
        let date = Self {
            year: y,
            month: m,
            day: d,
        };
        (date, rem)
    }

    /// Soma `months` (positivo ou negativo) ajustando o dia ao último dia do mês destino quando necessário (`DATAM`).
    pub fn add_months_clamped(self, months: i32) -> Result<Self, DateError> {
        let total_months = i64::from(self.year)
            .checked_mul(12)
            .and_then(|y| y.checked_add(i64::from(self.month - 1)))
            .and_then(|m| m.checked_add(i64::from(months)))
            .ok_or_else(|| DateError::InvalidDate(self.format_iso()))?;
        let new_year = i32::try_from(total_months.div_euclid(12))
            .map_err(|_| DateError::InvalidDate(self.format_iso()))?;
        let new_month = (total_months.rem_euclid(12) + 1) as u8;
        let max_day = days_in_month(new_year, new_month);
        let new_day = self.day.min(max_day);
        Self::from_ymd(new_year, new_month, new_day)
    }
}

/// Algoritmo de Howard Hinnant para converter `(ano, mês, dia)` em dias desde 1970-01-01.
const fn days_from_civil(y: i32, m: u8, d: u8) -> i64 {
    let y = y as i64 - if m <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let m_i = m as i64;
    let doy = (153 * (m_i + if m_i > 2 { -3 } else { 9 }) + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

impl fmt::Display for NaiveDate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.format_iso())
    }
}

#[must_use]
pub const fn is_leap_year(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0)
}

#[must_use]
pub const fn days_in_month(year: i32, month: u8) -> u8 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(year) {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

/// Versão segura contra overflow de `civil_from_days`, retornando `None` fora da faixa de `i32` ano.
fn try_civil_from_days(z: i64) -> Option<(i32, u8, u8)> {
    const MIN_DAYS: i64 = days_from_civil(i32::MIN + 1, 1, 1);
    const MAX_DAYS: i64 = days_from_civil(i32::MAX - 1, 12, 31);
    if !(MIN_DAYS..=MAX_DAYS).contains(&z) {
        return None;
    }
    Some(civil_from_days(z))
}

/// Algoritmo de Howard Hinnant para converter dias desde 1970-01-01 em `(ano, mês, dia)`.
fn civil_from_days(z: i64) -> (i32, u8, u8) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    let year = y + if m <= 2 { 1 } else { 0 };
    (year as i32, m as u8, d as u8)
}
