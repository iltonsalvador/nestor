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

//! Parser, validador, tradutor canônico↔local e avaliador de formatos personalizados estilo Excel.
//!
//! Códigos personalizados são gravados no `.eda` em forma canônica (estilo Excel EN:
//! `.` decimal, `,` milhar, `yyyy`, `[Red]`) e traduzidos para o idioma da UI na edição
//! via `canonical_to_localized` / `localized_to_canonical` para que arquivos sejam portáveis.

use crate::{format_decimal_with_locale, FormattedValue, NumberLocale};
use nestor_core::{ColorRgba, Decimal, NaiveDate, Value};
use nestor_i18n::{fmt1, Locale};
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CustomFormatError {
    Empty,
    UnclosedQuote,
    UnclosedBracket,
    TooManySections,
    InvalidBracketToken(String),
    EmptySectionPattern,
}

impl CustomFormatError {
    #[must_use]
    pub fn message_for_locale(&self, locale: Locale) -> String {
        let f = &locale.strings().format;
        match self {
            Self::Empty => f.err_empty_code.clone(),
            Self::UnclosedQuote => f.err_unclosed_quote.clone(),
            Self::UnclosedBracket => f.err_unclosed_bracket.clone(),
            Self::TooManySections => f.err_too_many_sections.clone(),
            Self::InvalidBracketToken(tok) => fmt1(&f.err_invalid_bracket_token, tok),
            Self::EmptySectionPattern => f.err_missing_placeholder.clone(),
        }
    }
}

impl fmt::Display for CustomFormatError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message_for_locale(Locale::En))
    }
}

impl std::error::Error for CustomFormatError {}

#[derive(Clone, Debug, PartialEq, Eq)]
enum CondOp {
    Gt,
    Lt,
    Ge,
    Le,
    Eq,
    Ne,
}

#[derive(Clone, Debug)]
struct Condition {
    op: CondOp,
    rhs: Decimal,
}

impl Condition {
    fn matches(&self, n: Decimal) -> bool {
        match self.op {
            CondOp::Gt => n > self.rhs,
            CondOp::Lt => n < self.rhs,
            CondOp::Ge => n >= self.rhs,
            CondOp::Le => n <= self.rhs,
            CondOp::Eq => n == self.rhs,
            CondOp::Ne => n != self.rhs,
        }
    }
}

#[derive(Clone, Debug, Default)]
struct ParsedSection {
    raw: String,
    color: Option<ColorRgba>,
    condition: Option<Condition>,
    has_at: bool,
    has_date_tokens: bool,
    has_num_tokens: bool,
}

/// Valida um código de formato em forma canônica (invariante de idioma).
pub fn validate_custom_format(canonical: &str) -> Result<(), CustomFormatError> {
    let sections = parse_sections(canonical)?;
    if sections.is_empty() {
        return Err(CustomFormatError::Empty);
    }
    Ok(())
}

/// Converte um código digitado no idioma da UI (`pt-BR` ou `en`) para a forma canônica invariante.
///
/// Literais entre aspas ficam intactos; apenas tokens fora de aspas (`aaaa`, cores,
/// separadores vizinhos a `0`/`#`/`?`) são normalizados.
fn uses_a_year_token(locale: Locale) -> bool {
    matches!(locale, Locale::PtBr | Locale::Es | Locale::Fr)
}

#[must_use]
pub fn localized_to_canonical(localized: &str, locale: NumberLocale) -> String {
    let swap_sep = locale.decimal_sep == ',';
    if !swap_sep && !uses_a_year_token(locale.locale) {
        return localized.to_string();
    }
    transform_tokens(localized, true, swap_sep, locale.locale)
}

/// Converte código canônico (salvo no .eda) para exibição/edição no idioma atual.
#[must_use]
pub fn canonical_to_localized(canonical: &str, locale: NumberLocale) -> String {
    let swap_sep = locale.decimal_sep == ',';
    if !swap_sep && !uses_a_year_token(locale.locale) {
        return canonical.to_string();
    }
    transform_tokens(canonical, false, swap_sep, locale.locale)
}

fn transform_tokens(src: &str, to_canonical: bool, swap_sep: bool, locale: Locale) -> String {
    let mut out = String::with_capacity(src.len() + 8);
    let chars: Vec<char> = src.chars().collect();
    let mut i = 0usize;
    let mut in_quotes = false;
    let year_uses_a = uses_a_year_token(locale);
    while i < chars.len() {
        let ch = chars[i];
        if ch == '"' {
            in_quotes = !in_quotes;
            out.push(ch);
            i += 1;
            continue;
        }
        if in_quotes {
            out.push(ch);
            i += 1;
            continue;
        }
        if ch == '[' {
            if let Some(end_rel) = chars[i..].iter().position(|&c| c == ']') {
                let inner: String = chars[i + 1..i + end_rel].iter().collect();
                let mapped = map_bracket_token(&inner, to_canonical, swap_sep, locale);
                out.push('[');
                out.push_str(&mapped);
                out.push(']');
                i += end_rel + 1;
                continue;
            }
        }
        // Em datas (PT/ES/FR): aaaa <-> yyyy, aa <-> yy fora de aspas (preservando am/pm).
        if year_uses_a {
            let next_ampm = chars
                .get(i + 1)
                .is_some_and(|c| matches!(c.to_ascii_lowercase(), 'm' | 'p'));
            if to_canonical && (ch == 'a' || ch == 'A') && !next_ampm {
                out.push(if ch == 'A' { 'Y' } else { 'y' });
                i += 1;
                continue;
            }
            if !to_canonical && (ch == 'y' || ch == 'Y') {
                out.push(if ch == 'Y' { 'A' } else { 'a' });
                i += 1;
                continue;
            }
        }
        // Separadores numéricos entre marcadores #, 0, ? (ou dentro de números).
        if swap_sep && (prev_is_num_token(&chars, i) || next_is_num_token(&chars, i)) {
            if ch == ',' {
                out.push('.');
                i += 1;
                continue;
            }
            if ch == '.' {
                out.push(',');
                i += 1;
                continue;
            }
        }
        out.push(ch);
        i += 1;
    }
    out
}

fn prev_is_num_token(chars: &[char], idx: usize) -> bool {
    idx > 0 && matches!(chars[idx - 1], '0' | '#' | '?')
}

fn next_is_num_token(chars: &[char], idx: usize) -> bool {
    idx + 1 < chars.len() && matches!(chars[idx + 1], '0' | '#' | '?')
}

fn localized_color_name(canon_lower: &str, locale: Locale) -> Option<&'static str> {
    Some(match (locale, canon_lower) {
        (Locale::PtBr, "red") => "Vermelho",
        (Locale::PtBr, "green") => "Verde",
        (Locale::PtBr, "blue") => "Azul",
        (Locale::PtBr, "gray" | "grey") => "Cinza",
        (Locale::PtBr, "yellow") => "Amarelo",
        (Locale::PtBr, "black") => "Preto",
        (Locale::PtBr, "white") => "Branco",
        (Locale::PtBr, "cyan") => "Ciano",
        (Locale::Es, "red") => "Rojo",
        (Locale::Es, "green") => "Verde",
        (Locale::Es, "blue") => "Azul",
        (Locale::Es, "gray" | "grey") => "Gris",
        (Locale::Es, "yellow") => "Amarillo",
        (Locale::Es, "black") => "Negro",
        (Locale::Es, "white") => "Blanco",
        (Locale::Es, "cyan") => "Cian",
        (Locale::Fr, "red") => "Rouge",
        (Locale::Fr, "green") => "Vert",
        (Locale::Fr, "blue") => "Bleu",
        (Locale::Fr, "gray" | "grey") => "Gris",
        (Locale::Fr, "yellow") => "Jaune",
        (Locale::Fr, "black") => "Noir",
        (Locale::Fr, "white") => "Blanc",
        (Locale::Fr, "cyan") => "Cyan",
        (_, "red") => "Red",
        (_, "green") => "Green",
        (_, "blue") => "Blue",
        (_, "gray" | "grey") => "Gray",
        (_, "yellow") => "Yellow",
        (_, "black") => "Black",
        (_, "white") => "White",
        (_, "cyan") => "Cyan",
        _ => return None,
    })
}

fn canonical_color_from_localized(low: &str, locale: Locale) -> Option<&'static str> {
    match locale {
        Locale::PtBr => match low {
            "vermelho" => Some("Red"),
            "verde" => Some("Green"),
            "azul" => Some("Blue"),
            "cinza" => Some("Gray"),
            "amarelo" => Some("Yellow"),
            "preto" => Some("Black"),
            "branco" => Some("White"),
            "ciano" => Some("Cyan"),
            _ => None,
        },
        Locale::Es => match low {
            "rojo" => Some("Red"),
            "verde" => Some("Green"),
            "azul" => Some("Blue"),
            "gris" => Some("Gray"),
            "amarillo" => Some("Yellow"),
            "negro" => Some("Black"),
            "blanco" => Some("White"),
            "cian" => Some("Cyan"),
            _ => None,
        },
        Locale::Fr => match low {
            "rouge" => Some("Red"),
            "vert" => Some("Green"),
            "bleu" => Some("Blue"),
            "gris" => Some("Gray"),
            "jaune" => Some("Yellow"),
            "noir" => Some("Black"),
            "blanc" => Some("White"),
            "cyan" => Some("Cyan"),
            _ => None,
        },
        Locale::En | Locale::ZhCn => None,
    }
}

fn map_bracket_token(inner: &str, to_canonical: bool, swap_sep: bool, locale: Locale) -> String {
    let low = inner.trim().to_ascii_lowercase();
    if to_canonical {
        if let Some(canon) = canonical_color_from_localized(&low, locale) {
            return canon.to_string();
        }
        if swap_sep && (low.starts_with('>') || low.starts_with('<') || low.starts_with('=')) {
            return inner.replace(',', ".");
        }
        inner.to_string()
    } else {
        if let Some(loc_name) = localized_color_name(&low, locale) {
            return loc_name.to_string();
        }
        if swap_sep && (low.starts_with('>') || low.starts_with('<') || low.starts_with('=')) {
            return inner.replace('.', ",");
        }
        inner.to_string()
    }
}

/// Aplica formato personalizado canônico sobre um `Value`.
#[must_use]
pub fn apply_custom_format(value: &Value, canonical: &str, locale: NumberLocale) -> FormattedValue {
    let Ok(sections) = parse_sections(canonical) else {
        return FormattedValue::plain(value.to_raw_string());
    };
    match value {
        Value::Null => FormattedValue::plain(String::new()),
        Value::Invalid { raw, .. } => FormattedValue::plain(raw.clone()),
        Value::Text(s) => {
            if let Some(sec) = sections.get(3) {
                FormattedValue {
                    text: format_text_section(&sec.raw, s),
                    color_override: sec.color,
                    ..FormattedValue::default()
                }
            } else if let Some(sec) = sections.first().filter(|sec| sec.has_at) {
                FormattedValue {
                    text: format_text_section(&sec.raw, s),
                    color_override: sec.color,
                    ..FormattedValue::default()
                }
            } else {
                FormattedValue::plain(s.clone())
            }
        }
        Value::Boolean(b) => {
            let s = if *b {
                locale.bool_true()
            } else {
                locale.bool_false()
            };
            FormattedValue::plain(s.to_string())
        }
        Value::Date(d) => {
            let sec = &sections[0];
            FormattedValue {
                text: format_datetime_section(&sec.raw, Some(*d), None, None, locale),
                color_override: sec.color,
                ..FormattedValue::default()
            }
        }
        Value::Time(secs) => {
            let sec = &sections[0];
            FormattedValue {
                text: format_datetime_section(&sec.raw, None, Some(*secs), None, locale),
                color_override: sec.color,
                ..FormattedValue::default()
            }
        }
        Value::DateTime { date, seconds } => {
            let sec = &sections[0];
            FormattedValue {
                text: format_datetime_section(&sec.raw, Some(*date), Some(*seconds), None, locale),
                color_override: sec.color,
                ..FormattedValue::default()
            }
        }
        Value::Duration(secs) => {
            let sec = &sections[0];
            FormattedValue {
                text: format_datetime_section(&sec.raw, None, None, Some(*secs), locale),
                color_override: sec.color,
                ..FormattedValue::default()
            }
        }
        Value::Number(n) => apply_numeric_sections(&sections, *n, locale),
    }
}

fn apply_numeric_sections(
    sections: &[ParsedSection],
    n: Decimal,
    locale: NumberLocale,
) -> FormattedValue {
    // 1) Se alguma seção tiver condição explícita, tenta casar pela condição.
    let has_conditions = sections.iter().any(|s| s.condition.is_some());
    let (sec, show_sign) = if has_conditions {
        if let Some(matched) = sections
            .iter()
            .find(|s| s.condition.as_ref().is_some_and(|c| c.matches(n)))
        {
            (matched, matched.condition.is_none() && n.is_negative())
        } else if let Some(fallback) = sections.iter().find(|s| s.condition.is_none() && !s.has_at)
        {
            (fallback, n.is_negative())
        } else {
            (&sections[0], n.is_negative())
        }
    } else {
        match sections.len() {
            1 => (&sections[0], n.is_negative()),
            2 => {
                if n.is_negative() {
                    (&sections[1], false)
                } else {
                    (&sections[0], false)
                }
            }
            _ => {
                if n.is_zero() {
                    (&sections[2], false)
                } else if n.is_negative() {
                    (&sections[1], false)
                } else {
                    (&sections[0], false)
                }
            }
        }
    };

    let mag = if n.is_negative() {
        Decimal::from_parts(n.mantissa().abs(), n.scale()).unwrap_or(Decimal::ZERO)
    } else {
        n
    };

    let rendered = format_numeric_pattern(&sec.raw, mag, n.is_negative() && show_sign, locale);
    FormattedValue {
        text: rendered,
        color_override: sec.color,
        ..FormattedValue::default()
    }
}

fn parse_sections(canonical: &str) -> Result<Vec<ParsedSection>, CustomFormatError> {
    let trimmed = canonical.trim();
    if trimmed.is_empty() {
        return Err(CustomFormatError::Empty);
    }
    let mut raw_sections = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut in_brackets = false;
    for ch in trimmed.chars() {
        match ch {
            '"' => {
                in_quotes = !in_quotes;
                cur.push(ch);
            }
            '[' if !in_quotes => {
                if in_brackets {
                    return Err(CustomFormatError::UnclosedBracket);
                }
                in_brackets = true;
                cur.push(ch);
            }
            ']' if !in_quotes => {
                if !in_brackets {
                    return Err(CustomFormatError::InvalidBracketToken("]".into()));
                }
                in_brackets = false;
                cur.push(ch);
            }
            ';' if !in_quotes && !in_brackets => {
                raw_sections.push(std::mem::take(&mut cur));
            }
            _ => cur.push(ch),
        }
    }
    if in_quotes {
        return Err(CustomFormatError::UnclosedQuote);
    }
    if in_brackets {
        return Err(CustomFormatError::UnclosedBracket);
    }
    raw_sections.push(cur);
    if raw_sections.len() > 4 {
        return Err(CustomFormatError::TooManySections);
    }

    let mut out = Vec::with_capacity(raw_sections.len());
    for raw in raw_sections {
        out.push(parse_one_section(&raw)?);
    }
    Ok(out)
}

fn parse_one_section(raw: &str) -> Result<ParsedSection, CustomFormatError> {
    let mut sec = ParsedSection {
        raw: raw.to_string(),
        ..ParsedSection::default()
    };
    let chars: Vec<char> = raw.chars().collect();
    let mut i = 0usize;
    let mut in_quotes = false;
    let mut has_literal = false;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '"' {
            in_quotes = !in_quotes;
            has_literal = true;
            i += 1;
            continue;
        }
        if in_quotes {
            i += 1;
            continue;
        }
        if ch == '[' {
            let end_rel = chars[i..]
                .iter()
                .position(|&c| c == ']')
                .ok_or(CustomFormatError::UnclosedBracket)?;
            let inner: String = chars[i + 1..i + end_rel].iter().collect();
            let low = inner.trim().to_ascii_lowercase();
            if low == "h" || low == "hh" {
                sec.has_date_tokens = true;
            } else if let Some(col) = parse_color_name(&low) {
                sec.color = Some(col);
            } else if let Some(cond) = parse_condition_token(inner.trim()) {
                sec.condition = Some(cond);
            } else {
                return Err(CustomFormatError::InvalidBracketToken(inner));
            }
            i += end_rel + 1;
            continue;
        }
        match ch {
            '@' => sec.has_at = true,
            '0' | '#' | '?' | '%' => sec.has_num_tokens = true,
            'd' | 'm' | 'y' | 'h' | 's' | 'D' | 'M' | 'Y' | 'H' | 'S' => {
                sec.has_date_tokens = true;
            }
            _ => {}
        }
        i += 1;
    }
    if !sec.has_num_tokens && !sec.has_date_tokens && !sec.has_at && !has_literal {
        return Err(CustomFormatError::EmptySectionPattern);
    }
    Ok(sec)
}

fn parse_color_name(low: &str) -> Option<ColorRgba> {
    match low {
        "red" | "vermelho" => Some(ColorRgba::new(196, 43, 28, 255)),
        "green" | "verde" => Some(ColorRgba::new(22, 128, 57, 255)),
        "blue" | "azul" => Some(ColorRgba::new(37, 99, 235, 255)),
        "gray" | "grey" | "cinza" => Some(ColorRgba::new(107, 114, 128, 255)),
        "yellow" | "amarelo" => Some(ColorRgba::new(180, 115, 0, 255)),
        "black" | "preto" => Some(ColorRgba::new(24, 24, 27, 255)),
        "white" | "branco" => Some(ColorRgba::new(245, 245, 245, 255)),
        "cyan" | "ciano" => Some(ColorRgba::new(13, 148, 136, 255)),
        _ => None,
    }
}

fn parse_condition_token(s: &str) -> Option<Condition> {
    let (op, rest) = if let Some(r) = s.strip_prefix(">=") {
        (CondOp::Ge, r)
    } else if let Some(r) = s.strip_prefix("<=") {
        (CondOp::Le, r)
    } else if let Some(r) = s.strip_prefix("<>") {
        (CondOp::Ne, r)
    } else if let Some(r) = s.strip_prefix('>') {
        (CondOp::Gt, r)
    } else if let Some(r) = s.strip_prefix('<') {
        (CondOp::Lt, r)
    } else {
        let r = s.strip_prefix('=')?;
        (CondOp::Eq, r)
    };
    let normalized = rest.trim().replace(',', ".");
    let rhs = Decimal::parse_canonical(&normalized).ok()?;
    Some(Condition { op, rhs })
}

fn format_text_section(raw: &str, value: &str) -> String {
    let mut stripped = String::new();
    let chars: Vec<char> = raw.chars().collect();
    let mut i = 0usize;
    let mut in_quotes = false;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '"' {
            in_quotes = !in_quotes;
            i += 1;
            continue;
        }
        if !in_quotes && ch == '[' {
            if let Some(end_rel) = chars[i..].iter().position(|&c| c == ']') {
                i += end_rel + 1;
                continue;
            }
        }
        if !in_quotes && ch == '@' {
            stripped.push_str(value);
        } else {
            stripped.push(ch);
        }
        i += 1;
    }
    stripped
}

fn format_numeric_pattern(
    raw: &str,
    abs_val: Decimal,
    prepend_minus: bool,
    locale: NumberLocale,
) -> String {
    let clean = strip_brackets(raw);
    let (prefix, core, suffix, percent_count, has_sci, has_thousands, decimals) =
        inspect_numeric_pattern(&clean);

    let scaled = if percent_count > 0 {
        let mult = Decimal::from_i64(100_i64.saturating_pow(percent_count as u32));
        abs_val.checked_mul(mult).unwrap_or(abs_val)
    } else {
        abs_val
    };

    let num_body = if core.is_empty() {
        String::new()
    } else if has_sci {
        format_scientific_number(scaled, decimals.unwrap_or(2), locale)
    } else if has_thousands {
        let target_dp = decimals;
        let rounded = match target_dp {
            Some(dp) => scaled.round_dp(dp),
            None => scaled,
        };
        format_decimal_with_locale(rounded, target_dp, locale)
    } else {
        let target_dp = decimals;
        let rounded = match target_dp {
            Some(dp) => scaled.round_dp(dp),
            None => scaled,
        };
        let without_thousands = NumberLocale {
            thousands_sep: '\0',
            ..locale
        };
        format_decimal_no_thousands(rounded, target_dp, without_thousands)
    };

    let mut out = String::new();
    if prepend_minus && !prefix.starts_with('-') {
        out.push('-');
    }
    out.push_str(&prefix);
    out.push_str(&num_body);
    out.push_str(&suffix);
    out
}

fn format_decimal_no_thousands(
    n: Decimal,
    fixed_decimals: Option<u8>,
    locale: NumberLocale,
) -> String {
    let full = format_decimal_with_locale(
        n,
        fixed_decimals,
        NumberLocale {
            thousands_sep: '\u{FFFF}',
            ..locale
        },
    );
    full.replace('\u{FFFF}', "")
}

pub(crate) fn format_scientific_number(n: Decimal, decimals: u8, locale: NumberLocale) -> String {
    let f = n.to_string_canonical().parse::<f64>().unwrap_or(0.0);
    if f == 0.0 {
        let frac = if decimals == 0 {
            String::new()
        } else {
            format!("{}{}", locale.decimal_sep, "0".repeat(decimals as usize))
        };
        return format!("0{frac}E+00");
    }
    let neg = f < 0.0;
    let abs = f.abs();
    let exp = abs.log10().floor() as i32;
    let mant = abs / 10_f64.powi(exp);
    let dp = decimals as usize;
    let formatted_mant = format!("{mant:.dp$}").replace('.', &locale.decimal_sep.to_string());
    let sign = if exp >= 0 { '+' } else { '-' };
    let sign_prefix = if neg { "-" } else { "" };
    format!("{sign_prefix}{formatted_mant}E{sign}{:02}", exp.abs())
}

fn strip_brackets(raw: &str) -> String {
    let chars: Vec<char> = raw.chars().collect();
    let mut out = String::with_capacity(raw.len());
    let mut i = 0usize;
    let mut in_quotes = false;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '"' {
            in_quotes = !in_quotes;
            out.push(ch);
            i += 1;
            continue;
        }
        if !in_quotes && ch == '[' {
            if let Some(end_rel) = chars[i..].iter().position(|&c| c == ']') {
                i += end_rel + 1;
                continue;
            }
        }
        out.push(ch);
        i += 1;
    }
    out
}

fn inspect_numeric_pattern(clean: &str) -> (String, String, String, usize, bool, bool, Option<u8>) {
    let chars: Vec<char> = clean.chars().collect();
    let mut first_ph = None;
    let mut last_ph = 0usize;
    let mut in_quotes = false;
    for (idx, &ch) in chars.iter().enumerate() {
        if ch == '"' {
            in_quotes = !in_quotes;
            continue;
        }
        if !in_quotes && matches!(ch, '0' | '#' | '?') {
            if first_ph.is_none() {
                first_ph = Some(idx);
            }
            last_ph = idx;
        }
    }
    let Some(first) = first_ph else {
        return (
            unquote_literal(clean),
            String::new(),
            String::new(),
            0,
            false,
            false,
            None,
        );
    };
    let prefix = unquote_literal(&chars[..first].iter().collect::<String>());
    let core: String = chars[first..=last_ph].iter().collect();
    let suffix_raw: String = chars[last_ph + 1..].iter().collect();
    let has_sci = suffix_raw.to_ascii_lowercase().starts_with("e+")
        || suffix_raw.to_ascii_lowercase().starts_with("e-")
        || core.to_ascii_lowercase().contains("e+")
        || core.to_ascii_lowercase().contains("e-");
    let clean_suffix = if has_sci && suffix_raw.to_ascii_lowercase().starts_with("e") {
        let after_exp = suffix_raw
            .trim_start_matches(['e', 'E', '+', '-', '0', '#'])
            .to_string();
        unquote_literal(&after_exp)
    } else {
        unquote_literal(&suffix_raw)
    };
    let percent_count = count_unquoted_char(clean, '%');
    let has_thousands = core.contains(',');
    let decimals = core
        .split_once('.')
        .map(|(_, frac)| {
            frac.chars()
                .filter(|c| matches!(c, '0' | '#' | '?'))
                .count()
                .min(8) as u8
        })
        .or(Some(0));

    (
        prefix,
        core,
        clean_suffix,
        percent_count,
        has_sci,
        has_thousands,
        decimals,
    )
}

fn unquote_literal(s: &str) -> String {
    s.replace(['"', '\\'], "")
}

fn count_unquoted_char(s: &str, target: char) -> usize {
    let mut in_quotes = false;
    let mut count = 0usize;
    for ch in s.chars() {
        if ch == '"' {
            in_quotes = !in_quotes;
        } else if !in_quotes && ch == target {
            count += 1;
        }
    }
    count
}

fn format_datetime_section(
    raw: &str,
    date: Option<NaiveDate>,
    time_secs: Option<u32>,
    duration_secs: Option<i64>,
    locale: NumberLocale,
) -> String {
    let loc = locale.locale;
    let chars: Vec<char> = raw.chars().collect();
    let mut out = String::new();
    let mut i = 0usize;
    let mut in_quotes = false;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '"' {
            in_quotes = !in_quotes;
            i += 1;
            continue;
        }
        if in_quotes {
            out.push(ch);
            i += 1;
            continue;
        }
        if ch == '[' {
            if let Some(end_rel) = chars[i..].iter().position(|&c| c == ']') {
                let inner: String = chars[i + 1..i + end_rel].iter().collect();
                if inner.eq_ignore_ascii_case("h") || inner.eq_ignore_ascii_case("hh") {
                    let h = if let Some(dur) = duration_secs {
                        dur / 3600
                    } else if let Some(s) = time_secs {
                        (s / 3600) as i64
                    } else {
                        0
                    };
                    out.push_str(&h.to_string());
                }
                i += end_rel + 1;
                continue;
            }
        }
        let low = ch.to_ascii_lowercase();
        if matches!(low, 'y' | 'm' | 'd' | 'h' | 's') {
            let mut len = 1usize;
            while i + len < chars.len() && chars[i + len].to_ascii_lowercase() == low {
                len += 1;
            }
            match low {
                'y' => {
                    if let Some(d) = date {
                        if len <= 2 {
                            out.push_str(&format!("{:02}", d.year.rem_euclid(100)));
                        } else {
                            out.push_str(&format!("{:04}", d.year));
                        }
                    }
                }
                'd' => {
                    if let Some(d) = date {
                        match len {
                            1 => out.push_str(&d.day.to_string()),
                            2 => out.push_str(&format!("{:02}", d.day)),
                            3 => out.push_str(weekday_short_for_locale(d, loc)),
                            _ => out.push_str(weekday_full_for_locale(d, loc)),
                        }
                    }
                }
                'm' => {
                    // Pode ser mês (se houver data ou padrão de data) ou minutos (após h/:).
                    let prev_time_ctx = out.ends_with(':');
                    if prev_time_ctx || date.is_none() {
                        let mins = if let Some(dur) = duration_secs {
                            (dur.unsigned_abs() % 3600) / 60
                        } else if let Some(s) = time_secs {
                            ((s % 3600) / 60) as u64
                        } else {
                            0
                        };
                        if len == 1 {
                            out.push_str(&mins.to_string());
                        } else {
                            out.push_str(&format!("{mins:02}"));
                        }
                    } else if let Some(d) = date {
                        match len {
                            1 => out.push_str(&d.month.to_string()),
                            2 => out.push_str(&format!("{:02}", d.month)),
                            3 => out.push_str(month_short_for_locale(d.month, loc)),
                            _ => out.push_str(month_full_for_locale(d.month, loc)),
                        }
                    }
                }
                'h' => {
                    let hrs = if let Some(dur) = duration_secs {
                        dur.unsigned_abs() / 3600
                    } else if let Some(s) = time_secs {
                        (s / 3600) as u64
                    } else {
                        0
                    };
                    if len == 1 {
                        out.push_str(&hrs.to_string());
                    } else {
                        out.push_str(&format!("{hrs:02}"));
                    }
                }
                's' => {
                    let secs = if let Some(dur) = duration_secs {
                        dur.unsigned_abs() % 60
                    } else if let Some(s) = time_secs {
                        (s % 60) as u64
                    } else {
                        0
                    };
                    if len == 1 {
                        out.push_str(&secs.to_string());
                    } else {
                        out.push_str(&format!("{secs:02}"));
                    }
                }
                _ => {}
            }
            i += len;
            continue;
        }
        out.push(ch);
        i += 1;
    }
    out
}

/// Nome abreviado do mês para o idioma especificado.
#[must_use]
pub fn month_short_for_locale(month: u8, locale: Locale) -> &'static str {
    if (1..=12).contains(&month) {
        locale.strings().format.months_short[(month - 1) as usize].as_str()
    } else {
        "?"
    }
}

/// Nome abreviado do mês.
#[must_use]
pub fn month_short(month: u8, pt_br: bool) -> &'static str {
    month_short_for_locale(month, Locale::from_is_en(!pt_br))
}

/// Nome completo do mês para o idioma especificado.
#[must_use]
pub fn month_full_for_locale(month: u8, locale: Locale) -> &'static str {
    if (1..=12).contains(&month) {
        locale.strings().format.months_full[(month - 1) as usize].as_str()
    } else {
        "?"
    }
}

/// Nome completo do mês.
#[must_use]
pub fn month_full(month: u8, pt_br: bool) -> &'static str {
    month_full_for_locale(month, Locale::from_is_en(!pt_br))
}

/// Dia da semana (0 = domingo .. 6 = sábado) via algoritmo de Sakamoto.
#[must_use]
pub fn weekday_index(d: NaiveDate) -> usize {
    const T: [i32; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let mut y = d.year;
    if d.month < 3 {
        y -= 1;
    }
    let m = d.month as usize;
    let idx = (y + y / 4 - y / 100 + y / 400 + T[m - 1] + d.day as i32).rem_euclid(7);
    idx as usize
}

#[must_use]
pub fn weekday_short_for_locale(d: NaiveDate, locale: Locale) -> &'static str {
    let idx = weekday_index(d);
    locale.strings().format.weekdays_short[idx].as_str()
}

#[must_use]
pub fn weekday_short(d: NaiveDate, pt_br: bool) -> &'static str {
    weekday_short_for_locale(d, Locale::from_is_en(!pt_br))
}

#[must_use]
pub fn weekday_full_for_locale(d: NaiveDate, locale: Locale) -> &'static str {
    let idx = weekday_index(d);
    locale.strings().format.weekdays_full[idx].as_str()
}

#[must_use]
pub fn weekday_full(d: NaiveDate, pt_br: bool) -> &'static str {
    weekday_full_for_locale(d, Locale::from_is_en(!pt_br))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_format_validation_and_roundtrip_localization() {
        let loc_pt = "\"R$\" #.##0,00;[Vermelho]-#.##0,00;\"—\";@";
        let canon = localized_to_canonical(loc_pt, NumberLocale::PT_BR);
        assert_eq!(canon, "\"R$\" #,##0.00;[Red]-#,##0.00;\"—\";@");
        assert!(validate_custom_format(&canon).is_ok());
        assert_eq!(canonical_to_localized(&canon, NumberLocale::PT_BR), loc_pt);

        assert!(validate_custom_format("").is_err());
        assert!(validate_custom_format("\"unclosed").is_err());
        assert!(validate_custom_format("[UnknownToken]0.00").is_err());
    }

    #[test]
    fn custom_format_sections_and_colors() {
        let canon = "\"R$\" #,##0.00;[Red](#,##0.00);\"Zero\"";
        let pos = apply_custom_format(
            &Value::Number(Decimal::parse_canonical("1250.5").unwrap()),
            canon,
            NumberLocale::PT_BR,
        );
        assert_eq!(pos.text, "R$ 1.250,50");
        assert!(pos.color_override.is_none());

        let neg = apply_custom_format(
            &Value::Number(Decimal::parse_canonical("-42.1").unwrap()),
            canon,
            NumberLocale::PT_BR,
        );
        assert_eq!(neg.text, "(42,10)");
        assert!(neg.color_override.is_some());

        let zero = apply_custom_format(&Value::Number(Decimal::ZERO), canon, NumberLocale::PT_BR);
        assert_eq!(zero.text, "Zero");
    }

    #[test]
    fn custom_format_token_localization_depends_on_locale_not_decimal_sep_l05() {
        // Locale::En com decimal_sep = ',' deve trocar separadores numéricos, mas manter [Red] e yyyy em inglês.
        let en_comma = NumberLocale {
            decimal_sep: ',',
            thousands_sep: '.',
            locale: Locale::En,
        };
        assert_eq!(
            canonical_to_localized("[Red]#,##0.00;yyyy-mm-dd", en_comma),
            "[Red]#.##0,00;yyyy-mm-dd"
        );
        assert_eq!(
            localized_to_canonical("[Red]#.##0,00;yyyy-mm-dd", en_comma),
            "[Red]#,##0.00;yyyy-mm-dd"
        );

        // Locale::Es e Locale::Fr localizam nomes de cores e ano conforme seu próprio idioma.
        let es = NumberLocale::from_locale(Locale::Es);
        let loc_es = canonical_to_localized("[Red]#,##0.00;yyyy-mm-dd", es);
        assert_eq!(loc_es, "[Rojo]#.##0,00;aaaa-mm-dd");
        assert_eq!(
            localized_to_canonical(&loc_es, es),
            "[Red]#,##0.00;yyyy-mm-dd"
        );

        let fr = NumberLocale::from_locale(Locale::Fr);
        let loc_fr = canonical_to_localized("[Red]#,##0.00;yyyy-mm-dd", fr);
        assert_eq!(loc_fr, "[Rouge]#.##0,00;aaaa-mm-dd");
        assert_eq!(
            localized_to_canonical(&loc_fr, fr),
            "[Red]#,##0.00;yyyy-mm-dd"
        );
    }
}
