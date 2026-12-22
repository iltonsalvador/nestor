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

//! Parsing numérico flexível estilo Excel (percentual, moeda, parênteses, científico e fração).

use super::ParsedCellInput;
use crate::NumberLocale;
use nestor_core::{Decimal, Format, NumberFormat, ScalarKind, Value};

fn is_general_number_format(fmt: Option<&Format>) -> bool {
    match fmt.and_then(|f| f.number_format.as_ref()) {
        None | Some(NumberFormat::General) => fmt.and_then(|f| f.custom_format.as_ref()).is_none(),
        _ => false,
    }
}

pub(super) fn parse_number_input(
    raw: &str,
    effective_fmt: Option<&Format>,
    locale: NumberLocale,
) -> ParsedCellInput {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return ParsedCellInput {
            value: Value::Null,
            suggested_format: None,
        };
    }

    let is_pct_fmt = matches!(
        effective_fmt.and_then(|f| f.number_format.as_ref()),
        Some(NumberFormat::Percent { .. })
    );
    let has_pct_suffix = trimmed.ends_with('%');

    if is_pct_fmt || has_pct_suffix {
        let body = trimmed.strip_suffix('%').unwrap_or(trimmed).trim();
        if let Some(d) = parse_flexible_decimal(body, locale) {
            let frac = d.div_rounded(Decimal::from_i64(100), 10).unwrap_or(d);
            let suggested_format = if !is_pct_fmt && is_general_number_format(effective_fmt) {
                let dp = count_decimal_digits(body, locale).min(4);
                Some(Format {
                    number_format: Some(NumberFormat::Percent { decimals: dp }),
                    ..Format::default()
                })
            } else {
                None
            };
            return ParsedCellInput {
                value: Value::Number(frac),
                suggested_format,
            };
        }
        return ParsedCellInput {
            value: Value::Invalid {
                raw: raw.to_string(),
                target: ScalarKind::Number,
            },
            suggested_format: None,
        };
    }

    let is_fraction_fmt = matches!(
        effective_fmt.and_then(|f| f.number_format.as_ref()),
        Some(NumberFormat::Fraction)
    );
    if is_fraction_fmt || trimmed.contains(' ') && trimmed.contains('/') {
        if let Some(d) = parse_fraction_decimal(trimmed) {
            return ParsedCellInput {
                value: Value::Number(d),
                suggested_format: None,
            };
        }
    }

    let (currency_sym, without_curr) = extract_currency_symbol(trimmed);
    if let Some(d) = parse_flexible_decimal(without_curr, locale) {
        let suggested_format = currency_sym
            .filter(|_| is_general_number_format(effective_fmt))
            .map(|sym| Format {
                number_format: Some(NumberFormat::currency(sym, 2)),
                ..Format::default()
            });
        return ParsedCellInput {
            value: Value::Number(d),
            suggested_format,
        };
    }

    ParsedCellInput {
        value: Value::Invalid {
            raw: raw.to_string(),
            target: ScalarKind::Number,
        },
        suggested_format: None,
    }
}

pub(super) fn extract_currency_symbol(s: &str) -> (Option<&'static str>, &str) {
    let trimmed = s.trim();
    let probe = trimmed
        .strip_prefix('(')
        .and_then(|r| r.strip_suffix(')'))
        .map_or(trimmed, str::trim);
    let probe = probe.strip_prefix('-').map_or(probe, str::trim);
    for (pat, canonical) in [
        ("US$", "US$"),
        ("us$", "US$"),
        ("R$", "R$"),
        ("r$", "R$"),
        ("€", "€"),
        ("£", "£"),
        ("$", "$"),
    ] {
        if probe.starts_with(pat) || probe.ends_with(pat) {
            return (Some(canonical), trimmed);
        }
    }
    (None, trimmed)
}

fn strip_currency_prefixes(s: &str) -> &str {
    let trimmed = s.trim();
    for pat in ["US$", "us$", "R$", "r$", "€", "£", "$"] {
        if let Some(rest) = trimmed.strip_prefix(pat) {
            return rest.trim();
        }
        if let Some(rest) = trimmed.strip_suffix(pat) {
            return rest.trim();
        }
    }
    trimmed
}

/// Interpreta número flexível: parênteses contábeis `(150,00)`, sinais, moeda, notação científica e decimal.
#[must_use]
pub fn parse_flexible_decimal(raw: &str, locale: NumberLocale) -> Option<Decimal> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }

    let (neg_parens, unwrapped) = if let Some(inner) = s
        .strip_prefix('(')
        .and_then(|r| r.strip_suffix(')'))
        .map(str::trim)
    {
        (true, inner)
    } else {
        (false, s)
    };

    let (neg_sign, after_sign) = if let Some(rest) = unwrapped.strip_prefix('-') {
        (true, rest.trim())
    } else if let Some(rest) = unwrapped.strip_prefix('+') {
        (false, rest.trim())
    } else {
        (false, unwrapped)
    };

    let body = strip_currency_prefixes(after_sign);
    // Suporta também `R$ (150,00)` ou `R$ -150,00`
    let (neg_inner, clean_body) = if let Some(inner) = body
        .strip_prefix('(')
        .and_then(|r| r.strip_suffix(')'))
        .map(str::trim)
    {
        (true, inner)
    } else if let Some(rest) = body.strip_prefix('-') {
        (true, rest.trim())
    } else {
        (false, body)
    };

    let is_neg = neg_parens ^ neg_sign ^ neg_inner;
    let parsed = if clean_body.contains(['e', 'E']) {
        parse_scientific_decimal(clean_body)?
    } else {
        let _ = locale;
        Decimal::parse_user_input(clean_body).ok()?
    };

    if is_neg && !parsed.is_zero() {
        Decimal::from_parts(parsed.mantissa().checked_neg()?, parsed.scale()).ok()
    } else {
        Some(parsed)
    }
}

fn parse_scientific_decimal(body: &str) -> Option<Decimal> {
    let idx = body.find(['e', 'E'])?;
    let mant_str = body[..idx].trim();
    let exp_str = body[idx + 1..].trim();
    let exp: i32 = exp_str.parse().ok()?;
    if !(-18..=18).contains(&exp) {
        return None;
    }
    let mant = Decimal::parse_user_input(mant_str).ok()?;
    if exp == 0 || mant.is_zero() {
        return Some(mant);
    }
    let factor_pow = 10_i128.checked_pow(exp.unsigned_abs())?;
    if exp > 0 {
        let mult = Decimal::from_parts(factor_pow, 0).ok()?;
        mant.checked_mul(mult).ok()
    } else {
        let new_scale = u8::try_from(i32::from(mant.scale()) - exp).ok()?;
        Decimal::from_parts(mant.mantissa(), new_scale).ok()
    }
}

fn parse_fraction_decimal(trimmed: &str) -> Option<Decimal> {
    let (neg, body) = if let Some(rest) = trimmed.strip_prefix('-') {
        (true, rest.trim())
    } else {
        (false, trimmed)
    };
    let (whole, frac_part) = match body.split_once(' ') {
        Some((w, f)) => (w.trim().parse::<i64>().ok()?, f.trim()),
        None => (0_i64, body),
    };
    let (num_s, den_s) = frac_part.split_once('/')?;
    let num: i64 = num_s.trim().parse().ok()?;
    let den: i64 = den_s.trim().parse().ok()?;
    if den <= 0 || num < 0 || whole < 0 {
        return None;
    }
    let total_num = whole.checked_mul(den)?.checked_add(num)?;
    let val = Decimal::from_i64(total_num)
        .div_rounded(Decimal::from_i64(den), 10)
        .ok()?;
    if neg && !val.is_zero() {
        Decimal::from_parts(val.mantissa().checked_neg()?, val.scale()).ok()
    } else {
        Some(val)
    }
}

pub(super) fn count_decimal_digits(body: &str, locale: NumberLocale) -> u8 {
    let s = body.trim();
    let sep = if s.contains(locale.decimal_sep) {
        locale.decimal_sep
    } else if s.contains(',') {
        ','
    } else if s.contains('.') {
        '.'
    } else {
        return 0;
    };
    s.rsplit_once(sep)
        .map(|(_, frac)| frac.chars().take_while(|c| c.is_ascii_digit()).count() as u8)
        .unwrap_or(0)
}
