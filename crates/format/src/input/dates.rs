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

//! Parsing temporal flexível estilo Excel (datas abreviadas, meses por nome, horas e durações).

use crate::NumberLocale;
use nestor_core::{
    parse_duration_seconds, parse_time_seconds, DateFormat, Format, NaiveDate, ScalarKind, Value,
};

pub(super) fn parse_date_input(
    raw: &str,
    effective_fmt: Option<&Format>,
    locale: NumberLocale,
    default_year: i32,
) -> Value {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Value::Null;
    }

    if let Some(df) = effective_fmt.and_then(|f| f.date_format.as_ref()) {
        if let Some(v) = parse_for_specific_date_format(trimmed, df, locale, default_year) {
            return v;
        }
    }

    if let Some((date, seconds)) = parse_flexible_datetime(trimmed, locale, default_year) {
        return Value::DateTime { date, seconds };
    }
    if let Some(d) = parse_flexible_date(trimmed, locale, default_year) {
        return Value::Date(d);
    }
    if let Some(secs) = parse_flexible_time(trimmed) {
        return Value::Time(secs);
    }
    if let Some(dur) = parse_flexible_duration(trimmed) {
        return Value::Duration(dur);
    }
    Value::Invalid {
        raw: raw.to_string(),
        target: ScalarKind::Date,
    }
}

fn parse_for_specific_date_format(
    trimmed: &str,
    df: &DateFormat,
    locale: NumberLocale,
    default_year: i32,
) -> Option<Value> {
    match df {
        DateFormat::TimeHm | DateFormat::TimeHms => parse_flexible_time(trimmed).map(Value::Time),
        DateFormat::DurationHms => parse_flexible_duration(trimmed).map(Value::Duration),
        DateFormat::DateTimePtBr => parse_flexible_datetime(trimmed, locale, default_year)
            .map(|(date, seconds)| Value::DateTime { date, seconds })
            .or_else(|| {
                parse_flexible_date(trimmed, locale, default_year)
                    .map(|date| Value::DateTime { date, seconds: 0 })
            }),
        DateFormat::MonthYear | DateFormat::MonthShortYear => {
            parse_month_year_input(trimmed).map(Value::Date)
        }
        DateFormat::YearOnly => parse_year_only_input(trimmed).map(Value::Date),
        _ => None,
    }
}

fn parse_year_only_input(trimmed: &str) -> Option<NaiveDate> {
    if trimmed.len() == 4 && trimmed.bytes().all(|b| b.is_ascii_digit()) {
        let y: i32 = trimmed.parse().ok()?;
        if (1900..=2999).contains(&y) {
            return NaiveDate::from_ymd(y, 1, 1).ok();
        }
    }
    None
}

fn parse_month_year_input(trimmed: &str) -> Option<NaiveDate> {
    let sep = if trimmed.contains('/') {
        '/'
    } else if trimmed.contains('-') {
        '-'
    } else if trimmed.contains(' ') {
        ' '
    } else {
        return None;
    };
    let parts: Vec<&str> = trimmed.split(sep).map(str::trim).collect();
    if parts.len() != 2 {
        return None;
    }
    // `2026-08`
    if parts[0].len() == 4 && parts[0].bytes().all(|b| b.is_ascii_digit()) {
        let y: i32 = parts[0].parse().ok()?;
        let m = parse_month_token(parts[1])?;
        return NaiveDate::from_ymd(y, m, 1).ok();
    }
    // `08/2026`, `8/26`, `ago/2026`, `ago/26`
    let m = parse_month_token(parts[0])?;
    let y = parse_year_token(parts[1])?;
    NaiveDate::from_ymd(y, m, 1).ok()
}

/// Interpreta data flexível: `25/8`, `25-8`, `25.8`, `25/08/26`, `25/08/2026`, `2026-08-25`,
/// `25/ago`, `25-ago-26`, `25 de agosto de 2026`, `ago/2026`.
#[must_use]
pub fn parse_flexible_date(
    trimmed: &str,
    _locale: NumberLocale,
    default_year: i32,
) -> Option<NaiveDate> {
    if let Ok(d) = NaiveDate::parse_iso(trimmed) {
        return Some(d);
    }
    if let Some(d) = parse_long_text_date(trimmed, default_year) {
        return Some(d);
    }
    let sep = if trimmed.contains('/') {
        '/'
    } else if trimmed.contains('-') {
        '-'
    } else if trimmed.contains('.') {
        '.'
    } else if trimmed.contains(' ') {
        ' '
    } else {
        return None;
    };

    let parts: Vec<&str> = trimmed
        .split(sep)
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .collect();

    match parts.len() {
        2 => parse_two_part_date(parts[0], parts[1], default_year),
        3 => parse_three_part_date(parts[0], parts[1], parts[2]),
        _ => None,
    }
}

fn parse_two_part_date(p0: &str, p1: &str, default_year: i32) -> Option<NaiveDate> {
    // Ex.: `ago/2026` ou `ago/26`
    if parse_month_name(p0).is_some() {
        if let Some(y) = parse_year_token(p1) {
            if let Some(m) = parse_month_name(p0) {
                return NaiveDate::from_ymd(y, m, 1).ok();
            }
        }
    }
    // Ex.: `25/8`, `25/ago`, `25-8`
    let day: u8 = p0.parse().ok()?;
    let month = parse_month_token(p1)?;
    NaiveDate::from_ymd(default_year, month, day).ok()
}

fn parse_three_part_date(p0: &str, p1: &str, p2: &str) -> Option<NaiveDate> {
    // `YYYY/MM/DD` ou `YYYY-MM-DD`
    if p0.len() == 4 && p0.bytes().all(|b| b.is_ascii_digit()) {
        let y: i32 = p0.parse().ok()?;
        let m = parse_month_token(p1)?;
        let d: u8 = p2.parse().ok()?;
        return NaiveDate::from_ymd(y, m, d).ok();
    }
    // `DD/MM/YYYY`, `DD/MM/YY`, `25/ago/2026`, `25-ago-26`
    let d: u8 = p0.parse().ok()?;
    let m = parse_month_token(p1)?;
    let y = parse_year_token(p2)?;
    NaiveDate::from_ymd(y, m, d).ok()
}

/// Aceita formas extensas como `25 de agosto de 2026` ou `25 de agosto`.
fn parse_long_text_date(trimmed: &str, default_year: i32) -> Option<NaiveDate> {
    let tokens: Vec<&str> = trimmed
        .split_whitespace()
        .filter(|w| !w.eq_ignore_ascii_case("de"))
        .collect();
    if tokens.len() == 2 {
        let day: u8 = tokens[0].trim_end_matches(',').parse().ok()?;
        let month = parse_month_name(tokens[1])?;
        return NaiveDate::from_ymd(default_year, month, day).ok();
    }
    if tokens.len() == 3 {
        let day: u8 = tokens[0].trim_end_matches(',').parse().ok()?;
        let month = parse_month_name(tokens[1].trim_end_matches(','))?;
        let year = parse_year_token(tokens[2])?;
        return NaiveDate::from_ymd(year, month, day).ok();
    }
    None
}

fn parse_year_token(tok: &str) -> Option<i32> {
    if !tok.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let val: i32 = tok.parse().ok()?;
    match tok.len() {
        2 => Some(2000 + val),
        4 if (1900..=2999).contains(&val) => Some(val),
        _ => None,
    }
}

fn parse_month_token(tok: &str) -> Option<u8> {
    if let Ok(m) = tok.parse::<u8>() {
        return (1..=12).contains(&m).then_some(m);
    }
    parse_month_name(tok)
}

fn parse_month_name(tok: &str) -> Option<u8> {
    let clean = tok
        .trim()
        .trim_end_matches('.')
        .to_lowercase()
        .replace('ç', "c")
        .replace(['á', 'à', 'â', 'ã'], "a")
        .replace(['é', 'ê'], "e")
        .replace('í', "i")
        .replace(['ó', 'ô', 'õ'], "o")
        .replace('ú', "u");
    match clean.as_str() {
        "jan" | "janeiro" | "january" | "ene" | "enero" | "janv" | "janvier" => Some(1),
        "fev" | "fevereiro" | "feb" | "february" | "febrero" | "fevr" | "fevrier" => Some(2),
        "mar" | "marco" | "march" | "marzo" | "mars" => Some(3),
        "abr" | "abril" | "apr" | "april" | "avr" | "avril" => Some(4),
        "mai" | "maio" | "may" | "mayo" => Some(5),
        "jun" | "junho" | "june" | "junio" | "juin" => Some(6),
        "jul" | "julho" | "july" | "julio" | "juil" | "juillet" => Some(7),
        "ago" | "agosto" | "aug" | "august" | "aout" => Some(8),
        "set" | "setembro" | "sep" | "sept" | "september" | "septiembre" | "septembre" => Some(9),
        "out" | "outubro" | "oct" | "october" | "octubre" | "octobre" => Some(10),
        "nov" | "novembro" | "november" | "noviembre" | "novembre" => Some(11),
        "dez" | "dezembro" | "dec" | "december" | "dic" | "diciembre" | "decembre" => Some(12),
        _ => None,
    }
}

/// Interpreta hora flexível: `8:5`, `14:30`, `14:30:15`, `14h30`, `14h`, `2:30 pm`, `2:30am`.
#[must_use]
pub fn parse_flexible_time(raw: &str) -> Option<u32> {
    let trimmed = raw.trim();
    if let Some(secs) = parse_time_seconds(trimmed) {
        return Some(secs);
    }
    let lower = trimmed.to_ascii_lowercase();
    if let Some(h_idx) = lower.find('h') {
        let h: u32 = lower[..h_idx].trim().parse().ok()?;
        let rest = lower[h_idx + 1..].trim().trim_end_matches("min");
        let m: u32 = if rest.is_empty() {
            0
        } else {
            rest.trim().parse().ok()?
        };
        if h < 24 && m < 60 {
            return Some(h * 3600 + m * 60);
        }
    }
    parse_ampm_time(&lower)
}

fn parse_ampm_time(lower: &str) -> Option<u32> {
    let (is_pm, body) = if let Some(b) = lower.strip_suffix("pm") {
        (true, b.trim())
    } else {
        let b = lower.strip_suffix("am")?;
        (false, b.trim())
    };
    let parts: Vec<&str> = body.split(':').collect();
    if !(1..=3).contains(&parts.len()) {
        return None;
    }
    let raw_h: u32 = parts[0].trim().parse().ok()?;
    let m: u32 = parts.get(1).map_or(Ok(0), |p| p.trim().parse()).ok()?;
    let s: u32 = parts.get(2).map_or(Ok(0), |p| p.trim().parse()).ok()?;
    if !(1..=12).contains(&raw_h) || m >= 60 || s >= 60 {
        return None;
    }
    let h = match (is_pm, raw_h) {
        (false, 12) => 0,
        (true, 12) => 12,
        (true, x) => x + 12,
        (false, x) => x,
    };
    Some(h * 3600 + m * 60 + s)
}

/// Interpreta duração `[H]:MM(:SS)` ou `12h30` / `-5h`.
#[must_use]
pub fn parse_flexible_duration(raw: &str) -> Option<i64> {
    let trimmed = raw.trim();
    if let Some(secs) = parse_duration_seconds(trimmed) {
        return Some(secs);
    }
    let (neg, body) = match trimmed.strip_prefix('-') {
        Some(rest) => (true, rest.trim()),
        None => (false, trimmed),
    };
    let lower = body.to_ascii_lowercase();
    let h_idx = lower.find('h')?;
    let h: i64 = lower[..h_idx].trim().parse().ok()?;
    let rest = lower[h_idx + 1..].trim().trim_end_matches("min");
    let m: i64 = if rest.is_empty() {
        0
    } else {
        rest.trim().parse().ok()?
    };
    if h < 0 || !(0..60).contains(&m) {
        return None;
    }
    let total = h.checked_mul(3600)?.checked_add(m.checked_mul(60)?)?;
    if neg {
        total.checked_neg()
    } else {
        Some(total)
    }
}

/// Interpreta data e hora combinados (`25/8 14:30`, `2026-08-25T14:30:15`, `25/ago 9h30`).
#[must_use]
pub fn parse_flexible_datetime(
    raw: &str,
    locale: NumberLocale,
    default_year: i32,
) -> Option<(NaiveDate, u32)> {
    let s = raw.trim();
    let (d_str, t_str) = s.split_once('T').or_else(|| s.rsplit_once(' '))?;
    let seconds = parse_flexible_time(t_str.trim())?;
    let date = parse_flexible_date(d_str.trim(), locale, default_year)?;
    Some((date, seconds))
}
