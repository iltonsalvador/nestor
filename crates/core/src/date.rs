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
        let secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let days = secs.div_euclid(86_400);
        civil_from_days(days).0
    }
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
