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

//! Formatação de valores, precedência coluna/célula, catálogo completo, formato personalizado e parser pt-BR / en.
//!
//! Opera apenas sobre `Value` e `Format` de `nestor_core`, resolvendo cada propriedade
//! na ordem `célula -> coluna -> padrão do ScalarKind` (`docs/03-modelo-e-arquitetura.md`).
//! Inclui `NumberLocale` para separar exibição pt-BR/en da forma canônica persistida.

pub mod custom;

pub use custom::{
    apply_custom_format, canonical_to_localized, localized_to_canonical, month_full, month_short,
    validate_custom_format, weekday_full, weekday_short, CustomFormatError,
};
pub use nestor_core::format_model::{
    Alignment, BoolFormat, ColorRgba, CurrencyPosition, DateFormat, Format, NegativeStyle,
    NumberFormat, SpecialFormat,
};
use nestor_core::{
    format_duration_hms, format_time_hm, format_time_hms, parse_datetime_value,
    parse_duration_seconds, parse_raw_for_kind, parse_time_seconds, Decimal, NaiveDate, ScalarKind,
    Value,
};
use nestor_i18n::{fmt3, Locale};

/// Convenções locais de formatação numérica e booleana.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct NumberLocale {
    pub decimal_sep: char,
    pub thousands_sep: char,
    pub locale: Locale,
}

impl NumberLocale {
    pub const PT_BR: Self = Self {
        decimal_sep: ',',
        thousands_sep: '.',
        locale: Locale::PtBr,
    };

    pub const EN: Self = Self {
        decimal_sep: '.',
        thousands_sep: ',',
        locale: Locale::En,
    };

    #[must_use]
    pub const fn from_locale(locale: Locale) -> Self {
        match locale {
            Locale::PtBr | Locale::Es => Self {
                decimal_sep: ',',
                thousands_sep: '.',
                locale,
            },
            Locale::Fr => Self {
                decimal_sep: ',',
                thousands_sep: ' ',
                locale,
            },
            Locale::En | Locale::ZhCn => Self {
                decimal_sep: '.',
                thousands_sep: ',',
                locale,
            },
        }
    }

    #[must_use]
    pub fn bool_true(self) -> &'static str {
        self.locale.strings().format.yes_label.as_str()
    }

    #[must_use]
    pub fn bool_false(self) -> &'static str {
        self.locale.strings().format.no_label.as_str()
    }

    /// Detecta separadores a partir das variáveis de ambiente do sistema (`NESTOR_LANG`, `LC_NUMERIC`, `LC_ALL`, `LANG`), cacheado em `OnceLock`.
    #[must_use]
    pub fn from_system() -> Self {
        static CACHED: std::sync::OnceLock<NumberLocale> = std::sync::OnceLock::new();
        *CACHED.get_or_init(|| {
            let raw = std::env::var("NESTOR_LANG")
                .or_else(|_| std::env::var("LC_NUMERIC"))
                .or_else(|_| std::env::var("LC_ALL"))
                .or_else(|_| std::env::var("LANG"))
                .unwrap_or_default();
            Self::from_env_tag(&raw)
        })
    }

    #[must_use]
    pub fn from_env_tag(raw: &str) -> Self {
        if let Some(loc) = Locale::from_tag(raw) {
            Self::from_locale(loc)
        } else {
            Self::EN
        }
    }
}

/// Resultado visual detalhado da formatação de uma célula.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FormattedValue {
    pub text: String,
    pub color_override: Option<ColorRgba>,
    pub is_checkbox: Option<bool>,
    pub is_link: bool,
    pub accounting_prefix: Option<String>,
}

impl FormattedValue {
    #[must_use]
    pub fn plain(text: String) -> Self {
        Self {
            text,
            ..Self::default()
        }
    }
}

/// Formatação efetiva resolvida propriedade a propriedade.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedFormat {
    pub alignment: Alignment,
    pub number_format: NumberFormat,
    pub date_format: DateFormat,
    pub bold: bool,
    pub italic: bool,
    pub foreground: Option<ColorRgba>,
    pub background: Option<ColorRgba>,
    pub wrap: bool,
    pub monospace: bool,
    pub bool_format: Option<BoolFormat>,
    pub special_format: Option<SpecialFormat>,
    pub force_text: bool,
    pub custom_format: Option<String>,
}

/// Resolve formato efetivo: `célula ?? coluna ?? padrão do tipo` (R117).
///
/// Cada atributo é resolvido individualmente para permitir que a célula altere, por
/// exemplo, apenas a cor de fundo sem perder o formato numérico definido na coluna.
#[must_use]
pub fn resolve_format(
    cell: Option<&Format>,
    column: Option<&Format>,
    kind: ScalarKind,
) -> ResolvedFormat {
    let default_align = match kind {
        ScalarKind::Number | ScalarKind::Date => Alignment::Right,
        ScalarKind::Boolean => Alignment::Center,
        ScalarKind::Text => Alignment::Left,
    };

    let c = cell;
    let col = column;

    ResolvedFormat {
        alignment: c
            .and_then(|x| x.alignment)
            .or_else(|| col.and_then(|x| x.alignment))
            .unwrap_or(default_align),
        number_format: c
            .and_then(|x| x.number_format.clone())
            .or_else(|| col.and_then(|x| x.number_format.clone()))
            .unwrap_or(NumberFormat::General),
        date_format: c
            .and_then(|x| x.date_format.clone())
            .or_else(|| col.and_then(|x| x.date_format.clone()))
            .unwrap_or(DateFormat::PtBr),
        bold: c
            .and_then(|x| x.bold)
            .or_else(|| col.and_then(|x| x.bold))
            .unwrap_or(false),
        italic: c
            .and_then(|x| x.italic)
            .or_else(|| col.and_then(|x| x.italic))
            .unwrap_or(false),
        foreground: c
            .and_then(|x| x.foreground)
            .or_else(|| col.and_then(|x| x.foreground)),
        background: c
            .and_then(|x| x.background)
            .or_else(|| col.and_then(|x| x.background)),
        wrap: c
            .and_then(|x| x.wrap)
            .or_else(|| col.and_then(|x| x.wrap))
            .unwrap_or(false),
        monospace: c
            .and_then(|x| x.monospace)
            .or_else(|| col.and_then(|x| x.monospace))
            .unwrap_or(false),
        bool_format: c
            .and_then(|x| x.bool_format)
            .or_else(|| col.and_then(|x| x.bool_format)),
        special_format: c
            .and_then(|x| x.special_format)
            .or_else(|| col.and_then(|x| x.special_format)),
        force_text: c
            .and_then(|x| x.force_text)
            .or_else(|| col.and_then(|x| x.force_text))
            .unwrap_or(false),
        custom_format: c
            .and_then(|x| x.custom_format.clone())
            .or_else(|| col.and_then(|x| x.custom_format.clone())),
    }
}

/// Formata um valor escalar para exibição na grade segundo o formato resolvido (padrão pt-BR).
#[must_use]
pub fn format_value(value: &Value, fmt: &ResolvedFormat) -> String {
    format_value_with_locale(value, fmt, NumberLocale::PT_BR)
}

/// Formata um valor escalar usando a convenção informada (apenas texto).
#[must_use]
pub fn format_value_with_locale(
    value: &Value,
    fmt: &ResolvedFormat,
    locale: NumberLocale,
) -> String {
    let styled = format_value_styled(value, fmt, locale);
    if let Some(prefix) = styled.accounting_prefix {
        format!("{prefix} {}", styled.text)
    } else {
        styled.text
    }
}

/// Formata um valor escalar retornando também metadados visuais (cor negativa, checkbox, link, contábil).
#[must_use]
pub fn format_value_styled(
    value: &Value,
    fmt: &ResolvedFormat,
    locale: NumberLocale,
) -> FormattedValue {
    if matches!(value, Value::Null) {
        if fmt.bool_format == Some(BoolFormat::Checkbox) {
            return FormattedValue {
                text: String::new(),
                is_checkbox: Some(false),
                ..FormattedValue::default()
            };
        }
        return FormattedValue::plain(String::new());
    }
    if let Value::Invalid { raw, .. } = value {
        return FormattedValue::plain(raw.clone());
    }

    if let Some(canon) = &fmt.custom_format {
        return apply_custom_format(value, canon, locale);
    }
    if let NumberFormat::Custom { canonical } = &fmt.number_format {
        return apply_custom_format(value, canonical, locale);
    }
    if let DateFormat::Custom { canonical } = &fmt.date_format {
        return apply_custom_format(value, canonical, locale);
    }

    if fmt.force_text {
        return FormattedValue::plain(value.to_raw_string());
    }

    if let Some(spec) = fmt.special_format {
        return format_special(value, spec);
    }

    match value {
        Value::Null => FormattedValue::plain(String::new()),
        Value::Text(s) => {
            if is_safe_hyperlink_url(s) {
                FormattedValue {
                    text: s.clone(),
                    is_link: true,
                    ..FormattedValue::default()
                }
            } else {
                FormattedValue::plain(s.clone())
            }
        }
        Value::Boolean(b) => format_boolean(*b, fmt.bool_format, locale),
        Value::Date(d) => {
            FormattedValue::plain(format_date_with_locale(*d, &fmt.date_format, locale))
        }
        Value::Time(secs) => {
            let txt = match fmt.date_format {
                DateFormat::TimeHm => format_time_hm(*secs),
                DateFormat::TimeHms => format_time_hms(*secs),
                _ => format_time_hm(*secs),
            };
            FormattedValue::plain(txt)
        }
        Value::DateTime { date, seconds } => {
            let d_str = match fmt.date_format {
                DateFormat::Iso => format!("{}T{}", date.format_iso(), format_time_hms(*seconds)),
                _ => format!("{} {}", date.format_pt_br(), format_time_hm(*seconds)),
            };
            FormattedValue::plain(d_str)
        }
        Value::Duration(secs) => FormattedValue::plain(format_duration_hms(*secs)),
        Value::Number(n) => format_number_styled(*n, &fmt.number_format, locale),
        Value::Invalid { raw, .. } => FormattedValue::plain(raw.clone()),
    }
}

fn format_boolean(b: bool, bf: Option<BoolFormat>, locale: NumberLocale) -> FormattedValue {
    let f = &locale.locale.strings().format;
    match bf.unwrap_or(BoolFormat::YesNo) {
        BoolFormat::YesNo => FormattedValue::plain(if b {
            locale.bool_true().to_string()
        } else {
            locale.bool_false().to_string()
        }),
        BoolFormat::TrueFalse => FormattedValue::plain(if b {
            f.true_label.clone()
        } else {
            f.false_label.clone()
        }),
        BoolFormat::Checkbox => FormattedValue {
            text: if b {
                locale.bool_true().to_string()
            } else {
                locale.bool_false().to_string()
            },
            is_checkbox: Some(b),
            ..FormattedValue::default()
        },
    }
}

fn format_special(value: &Value, spec: SpecialFormat) -> FormattedValue {
    let raw = match value {
        Value::Text(s) => s.clone(),
        other => other.to_raw_string(),
    };
    let digits: String = raw.chars().filter(|c| c.is_ascii_digit()).collect();
    match spec {
        SpecialFormat::Cpf => {
            let txt = if digits.len() == 11 {
                format!(
                    "{}.{}.{}-{}",
                    &digits[0..3],
                    &digits[3..6],
                    &digits[6..9],
                    &digits[9..11]
                )
            } else {
                raw
            };
            FormattedValue::plain(txt)
        }
        SpecialFormat::Cnpj => {
            let txt = if digits.len() == 14 {
                format!(
                    "{}.{}.{}/{}-{}",
                    &digits[0..2],
                    &digits[2..5],
                    &digits[5..8],
                    &digits[8..12],
                    &digits[12..14]
                )
            } else {
                raw
            };
            FormattedValue::plain(txt)
        }
        SpecialFormat::Cep => {
            let txt = if digits.len() == 8 {
                format!("{}-{}", &digits[0..5], &digits[5..8])
            } else {
                raw
            };
            FormattedValue::plain(txt)
        }
        SpecialFormat::PhoneBr => {
            let txt = if digits.len() == 11 {
                format!("({}) {}-{}", &digits[0..2], &digits[2..7], &digits[7..11])
            } else if digits.len() == 10 {
                format!("({}) {}-{}", &digits[0..2], &digits[2..6], &digits[6..10])
            } else {
                raw
            };
            FormattedValue::plain(txt)
        }
        SpecialFormat::Url => {
            let safe = is_safe_hyperlink_url(&raw);
            FormattedValue {
                text: raw,
                is_link: safe,
                ..FormattedValue::default()
            }
        }
    }
}

/// Valida estritamente URLs clicáveis permitindo apenas `http://`, `https://` e `mailto:`
/// sem caracteres de controle (`[L02]`).
#[must_use]
pub fn is_safe_hyperlink_url(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(|c| c.is_control()) {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    if let Some(rest) = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"))
    {
        return !rest.is_empty() && !rest.starts_with('/');
    }
    if let Some(rest) = lower.strip_prefix("mailto:") {
        return !rest.is_empty() && !rest.starts_with('/');
    }
    false
}

#[must_use]
pub fn format_date(date: NaiveDate, fmt: &DateFormat) -> String {
    format_date_with_locale(date, fmt, NumberLocale::PT_BR)
}

#[must_use]
pub fn format_date_with_locale(date: NaiveDate, fmt: &DateFormat, locale: NumberLocale) -> String {
    let loc = locale.locale;
    match fmt {
        DateFormat::PtBr => date.format_pt_br(),
        DateFormat::PtBrShortYear => {
            format!(
                "{:02}/{:02}/{:02}",
                date.day,
                date.month,
                date.year.rem_euclid(100)
            )
        }
        DateFormat::DayMonthNameYear => format!(
            "{:02}/{}/{:04}",
            date.day,
            custom::month_short_for_locale(date.month, loc),
            date.year
        ),
        DateFormat::LongPtBr => fmt3(
            &loc.strings().format.long_date_pattern,
            format!("{:02}", date.day),
            custom::month_full_for_locale(date.month, loc),
            format!("{:04}", date.year),
        ),
        DateFormat::WeekdayDayMonth => {
            format!(
                "{}, {:02}/{:02}",
                custom::weekday_short_for_locale(date, loc),
                date.day,
                date.month
            )
        }
        DateFormat::MonthShortYear => {
            format!(
                "{}/{:04}",
                custom::month_short_for_locale(date.month, loc),
                date.year
            )
        }
        DateFormat::YearOnly => format!("{:04}", date.year),
        DateFormat::Iso => date.format_iso(),
        DateFormat::MonthYear => date.format_month_year(),
        DateFormat::TimeHm | DateFormat::TimeHms | DateFormat::DurationHms => date.format_pt_br(),
        DateFormat::DateTimePtBr => format!("{} 00:00", date.format_pt_br()),
        DateFormat::Custom { canonical } => {
            apply_custom_format(&Value::Date(date), canonical, locale).text
        }
    }
}

#[must_use]
pub fn format_number(n: Decimal, fmt: &NumberFormat) -> String {
    format_number_with_locale(n, fmt, NumberLocale::PT_BR)
}

#[must_use]
pub fn format_number_with_locale(n: Decimal, fmt: &NumberFormat, locale: NumberLocale) -> String {
    let styled = format_number_styled(n, fmt, locale);
    if let Some(prefix) = styled.accounting_prefix {
        format!("{prefix} {}", styled.text)
    } else {
        styled.text
    }
}

#[must_use]
pub fn format_number_styled(
    n: Decimal,
    fmt: &NumberFormat,
    locale: NumberLocale,
) -> FormattedValue {
    match fmt {
        NumberFormat::General => {
            FormattedValue::plain(format_decimal_no_thousands(n, None, locale))
        }
        NumberFormat::Integer => {
            FormattedValue::plain(format_decimal_with_locale(n.round_dp(0), Some(0), locale))
        }
        NumberFormat::Decimal(dp) => FormattedValue::plain(format_decimal_no_thousands(
            n.round_dp(*dp),
            Some(*dp),
            locale,
        )),
        NumberFormat::Thousands { decimals, negative } => {
            let rounded = n.round_dp(*decimals);
            apply_negative_style_to_body(
                rounded,
                format_decimal_with_locale(abs_decimal(rounded), Some(*decimals), locale),
                *negative,
            )
        }
        NumberFormat::Percent { decimals } => {
            let scaled = n.checked_mul(Decimal::from_i64(100)).unwrap_or(n);
            let rounded = scaled.round_dp(*decimals);
            let body = format_decimal_no_thousands(rounded, Some(*decimals), locale);
            FormattedValue::plain(format!("{body}%"))
        }
        NumberFormat::Scientific { decimals } => {
            FormattedValue::plain(custom::format_scientific_number(n, *decimals, locale))
        }
        NumberFormat::Currency {
            symbol,
            decimals,
            position,
            negative,
        } => {
            let rounded = n.round_dp(*decimals);
            let neg = rounded.is_negative();
            let abs = abs_decimal(rounded);
            let num_body = format_decimal_with_locale(abs, Some(*decimals), locale);
            let combined = match position {
                CurrencyPosition::Prefix => format!("{symbol} {num_body}"),
                CurrencyPosition::Suffix => format!("{num_body} {symbol}"),
            };
            if !neg {
                FormattedValue::plain(combined)
            } else {
                format_negative_decorated(&combined, *negative)
            }
        }
        NumberFormat::Accounting { symbol, decimals } => {
            let rounded = n.round_dp(*decimals);
            let neg = rounded.is_negative();
            let abs = abs_decimal(rounded);
            let body = format_decimal_with_locale(abs, Some(*decimals), locale);
            let text = if neg { format!("({body})") } else { body };
            FormattedValue {
                text,
                color_override: if neg {
                    Some(ColorRgba::new(196, 43, 28, 255))
                } else {
                    None
                },
                accounting_prefix: Some(symbol.clone()),
                ..FormattedValue::default()
            }
        }
        NumberFormat::Fraction => FormattedValue::plain(format_fraction(n)),
        NumberFormat::Custom { canonical } => {
            apply_custom_format(&Value::Number(n), canonical, locale)
        }
    }
}

fn abs_decimal(n: Decimal) -> Decimal {
    if n.is_negative() {
        Decimal::from_parts(n.mantissa().abs(), n.scale()).unwrap_or(Decimal::ZERO)
    } else {
        n
    }
}

fn apply_negative_style_to_body(
    n: Decimal,
    abs_body: String,
    style: NegativeStyle,
) -> FormattedValue {
    if !n.is_negative() || abs_body == "0" {
        return FormattedValue::plain(abs_body);
    }
    format_negative_decorated(&abs_body, style)
}

fn format_negative_decorated(abs_body: &str, style: NegativeStyle) -> FormattedValue {
    let red = Some(ColorRgba::new(196, 43, 28, 255));
    match style {
        NegativeStyle::Minus => FormattedValue::plain(format!("-{abs_body}")),
        NegativeStyle::Parens => FormattedValue::plain(format!("({abs_body})")),
        NegativeStyle::RedMinus => FormattedValue {
            text: format!("-{abs_body}"),
            color_override: red,
            ..FormattedValue::default()
        },
        NegativeStyle::RedParens => FormattedValue {
            text: format!("({abs_body})"),
            color_override: red,
            ..FormattedValue::default()
        },
    }
}

fn format_fraction(n: Decimal) -> String {
    let val = n.to_string_canonical().parse::<f64>().unwrap_or(0.0);
    if val == 0.0 {
        return "0".to_string();
    }
    let neg = val < 0.0;
    let abs = val.abs();
    let whole = abs.floor() as i64;
    let frac = abs - whole as f64;
    if frac < 1e-6 {
        return if neg {
            format!("-{whole}")
        } else {
            whole.to_string()
        };
    }
    let mut best_num = 0_i64;
    let mut best_den = 1_i64;
    let mut best_err = f64::MAX;
    for den in 2_i64..=64 {
        let num = (frac * den as f64).round() as i64;
        if num == 0 || num >= den {
            continue;
        }
        let err = (frac - (num as f64 / den as f64)).abs();
        if err < best_err {
            best_err = err;
            best_num = num;
            best_den = den;
        }
    }
    let sign = if neg { "-" } else { "" };
    if best_num == 0 {
        format!("{sign}{whole}")
    } else if whole == 0 {
        format!("{sign}{best_num}/{best_den}")
    } else {
        format!("{sign}{whole} {best_num}/{best_den}")
    }
}

/// Formata um `Decimal` com separador de milhar `.` e vírgula decimal `,` (padrão pt-BR).
#[must_use]
pub fn format_decimal_pt_br(n: Decimal, fixed_decimals: Option<u8>) -> String {
    format_decimal_with_locale(n, fixed_decimals, NumberLocale::PT_BR)
}

fn format_decimal_no_thousands(
    n: Decimal,
    fixed_decimals: Option<u8>,
    locale: NumberLocale,
) -> String {
    format_decimal_with_locale(
        n,
        fixed_decimals,
        NumberLocale {
            thousands_sep: '\0',
            ..locale
        },
    )
}

/// Formata um `Decimal` segundo o `NumberLocale`.
#[must_use]
pub fn format_decimal_with_locale(
    n: Decimal,
    fixed_decimals: Option<u8>,
    locale: NumberLocale,
) -> String {
    let neg = n.is_negative();
    let canonical = n.to_string_canonical();
    let unsigned = canonical.strip_prefix('-').unwrap_or(&canonical);
    let (int_part, frac_part) = match unsigned.split_once('.') {
        Some((i, f)) => (i, f),
        None => (unsigned, ""),
    };

    let int_with_sep = if locale.thousands_sep == '\0' {
        int_part.to_string()
    } else {
        insert_thousands_sep(int_part, locale.thousands_sep)
    };

    let final_frac = match fixed_decimals {
        Some(0) => String::new(),
        Some(dp) => {
            let dp_usize = dp as usize;
            if frac_part.len() >= dp_usize {
                frac_part[..dp_usize].to_string()
            } else {
                format!("{frac_part}{}", "0".repeat(dp_usize - frac_part.len()))
            }
        }
        None => frac_part.to_string(),
    };

    let body = if final_frac.is_empty() {
        int_with_sep
    } else {
        format!("{int_with_sep}{}{final_frac}", locale.decimal_sep)
    };

    if neg && body != "0" {
        format!("-{body}")
    } else {
        body
    }
}

fn insert_thousands_sep(digits: &str, sep: char) -> String {
    if digits.len() <= 3 {
        return digits.to_string();
    }
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (idx, ch) in digits.chars().rev().enumerate() {
        if idx > 0 && idx % 3 == 0 {
            out.push(sep);
        }
        out.push(ch);
    }
    out.chars().rev().collect()
}

/// Interpreta entrada do usuário conforme o tipo escalar da coluna.
#[must_use]
pub fn parse_user_input(raw: &str, kind: ScalarKind, default_year: i32) -> Value {
    parse_raw_for_kind(raw, kind, default_year)
}

/// Interpreta entrada do usuário levando em conta o formato da coluna (ex.: Percentual, Especiais, Hora/Duração).
#[must_use]
pub fn parse_user_input_with_format(
    raw: &str,
    kind: ScalarKind,
    column_fmt: Option<&Format>,
    default_year: i32,
) -> Value {
    let trimmed = raw.trim();
    if let Some(fmt) = column_fmt {
        if fmt.force_text == Some(true) || kind == ScalarKind::Text {
            if raw.is_empty() {
                return Value::Null;
            }
            if let Some(spec) = fmt.special_format {
                match spec {
                    SpecialFormat::Cpf
                    | SpecialFormat::Cnpj
                    | SpecialFormat::Cep
                    | SpecialFormat::PhoneBr => {
                        let digits: String =
                            trimmed.chars().filter(|c| c.is_ascii_digit()).collect();
                        return if digits.is_empty() {
                            Value::Text(raw.to_string())
                        } else {
                            Value::Text(digits)
                        };
                    }
                    SpecialFormat::Url => return Value::Text(trimmed.to_string()),
                }
            }
            return Value::Text(raw.to_string());
        }

        if kind == ScalarKind::Number {
            if trimmed.is_empty() {
                return Value::Null;
            }
            if let Some(NumberFormat::Percent { .. }) = fmt.number_format {
                let without_pct = trimmed.strip_suffix('%').unwrap_or(trimmed).trim();
                if let Ok(d) = Decimal::parse_user_input(without_pct) {
                    let frac = d.div_rounded(Decimal::from_i64(100), 6).unwrap_or(d);
                    return Value::Number(frac);
                }
                return Value::Invalid {
                    raw: raw.to_string(),
                    target: ScalarKind::Number,
                };
            }
            // Aceita símbolo '%' mesmo em colunas gerais se digitado explicitamente.
            if let Some(body) = trimmed.strip_suffix('%') {
                if let Ok(d) = Decimal::parse_user_input(body.trim()) {
                    let frac = d.div_rounded(Decimal::from_i64(100), 6).unwrap_or(d);
                    return Value::Number(frac);
                }
            }
        }

        if kind == ScalarKind::Date {
            if trimmed.is_empty() {
                return Value::Null;
            }
            if let Some(df) = &fmt.date_format {
                match df {
                    DateFormat::TimeHm | DateFormat::TimeHms => {
                        if let Some(secs) = parse_time_seconds(trimmed) {
                            return Value::Time(secs);
                        }
                    }
                    DateFormat::DurationHms => {
                        if let Some(secs) = parse_duration_seconds(trimmed) {
                            return Value::Duration(secs);
                        }
                    }
                    DateFormat::DateTimePtBr => {
                        if let Some((date, seconds)) = parse_datetime_value(trimmed, default_year) {
                            return Value::DateTime { date, seconds };
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    parse_raw_for_kind(raw, kind, default_year)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn precedence_cell_over_column_over_default() {
        let col = Format {
            bold: Some(false),
            alignment: Some(Alignment::Left),
            number_format: Some(NumberFormat::currency("R$", 2)),
            ..Format::default()
        };
        let cell = Format {
            bold: Some(true),
            background: Some(ColorRgba::new(255, 244, 206, 255)),
            ..Format::default()
        };

        let resolved = resolve_format(Some(&cell), Some(&col), ScalarKind::Number);
        assert!(resolved.bold);
        assert_eq!(resolved.alignment, Alignment::Left);
        assert_eq!(
            resolved.background,
            Some(ColorRgba::new(255, 244, 206, 255))
        );
        let val = Value::Number(Decimal::parse_canonical("1234.5").unwrap());
        assert_eq!(format_value(&val, &resolved), "R$ 1.234,50");
    }

    #[test]
    fn pt_br_number_and_date_formatting() {
        let fmt = resolve_format(None, None, ScalarKind::Date);
        let d = NaiveDate::from_ymd(2026, 11, 5).unwrap();
        assert_eq!(format_value(&Value::Date(d), &fmt), "05/11/2026");

        let neg = Value::Number(Decimal::parse_canonical("-2500.75").unwrap());
        let cur_fmt = ResolvedFormat {
            number_format: NumberFormat::currency("R$", 2),
            ..resolve_format(None, None, ScalarKind::Number)
        };
        assert_eq!(format_value(&neg, &cur_fmt), "-R$ 2.500,75");
        assert_eq!(
            format_value_with_locale(
                &neg,
                &ResolvedFormat {
                    number_format: NumberFormat::currency("$", 2),
                    ..cur_fmt
                },
                NumberLocale::EN
            ),
            "-$ 2,500.75"
        );
        assert_eq!(
            format_value_with_locale(&Value::Boolean(true), &fmt, NumberLocale::EN),
            "Yes"
        );
    }

    #[test]
    fn catalog_percent_specials_dates_and_tolerant_input() {
        // R98: 25% -> 0.25 -> "25,00%"
        let pct_col = Format {
            number_format: Some(NumberFormat::Percent { decimals: 2 }),
            ..Format::default()
        };
        let v = parse_user_input_with_format("25", ScalarKind::Number, Some(&pct_col), 2026);
        assert_eq!(v, Value::Number(Decimal::parse_canonical("0.25").unwrap()));
        let res = resolve_format(None, Some(&pct_col), ScalarKind::Number);
        assert_eq!(format_value(&v, &res), "25,00%");

        // R104: CPF com máscara na exibição e dígitos armazenados
        let cpf_col = Format {
            special_format: Some(SpecialFormat::Cpf),
            ..Format::default()
        };
        let cpf_val =
            parse_user_input_with_format("123.456.789-01", ScalarKind::Text, Some(&cpf_col), 2026);
        assert_eq!(cpf_val, Value::Text("12345678901".into()));
        let cpf_res = resolve_format(None, Some(&cpf_col), ScalarKind::Text);
        assert_eq!(format_value(&cpf_val, &cpf_res), "123.456.789-01");

        // R102: datas estendidas e duração
        let d = NaiveDate::from_ymd(2026, 11, 10).unwrap();
        assert_eq!(
            format_date_with_locale(d, &DateFormat::DayMonthNameYear, NumberLocale::PT_BR),
            "10/nov/2026"
        );
        assert_eq!(
            format_date_with_locale(d, &DateFormat::LongPtBr, NumberLocale::PT_BR),
            "10 de novembro de 2026"
        );
        assert_eq!(format_duration_hms(32 * 3600 + 15 * 60), "32:15:00");
    }

    #[test]
    fn system_number_locale_falls_back_to_en_and_parses_tags_d06() {
        assert_eq!(NumberLocale::from_env_tag(""), NumberLocale::EN);
        assert_eq!(NumberLocale::from_env_tag("C"), NumberLocale::EN);
        assert_eq!(NumberLocale::from_env_tag("en_US.UTF-8"), NumberLocale::EN);
        assert_eq!(
            NumberLocale::from_env_tag("pt_BR.UTF-8"),
            NumberLocale::PT_BR
        );
        assert_eq!(
            NumberLocale::from_env_tag("fr_FR.UTF-8"),
            NumberLocale::from_locale(Locale::Fr)
        );
        assert_eq!(NumberLocale::from_system(), NumberLocale::from_system());
    }

    #[test]
    fn safe_hyperlink_url_allows_only_http_https_mailto_without_controls_l02() {
        assert!(is_safe_hyperlink_url("https://example.com/a?x=1"));
        assert!(is_safe_hyperlink_url("HTTP://example.com"));
        assert!(is_safe_hyperlink_url("mailto:suporte@example.org"));

        assert!(!is_safe_hyperlink_url("javascript:alert(1)"));
        assert!(!is_safe_hyperlink_url("file:///etc/passwd"));
        assert!(!is_safe_hyperlink_url("https://evil.com\nX-Injected: 1"));
        assert!(!is_safe_hyperlink_url("http://"));

        let url_col = Format {
            special_format: Some(SpecialFormat::Url),
            ..Format::default()
        };
        let bad = format_value_styled(
            &Value::Text("javascript:alert(1)".into()),
            &resolve_format(None, Some(&url_col), ScalarKind::Text),
            NumberLocale::PT_BR,
        );
        assert!(!bad.is_link);
        let mail = format_value_styled(
            &Value::Text("mailto:a@b.com".into()),
            &resolve_format(None, Some(&url_col), ScalarKind::Text),
            NumberLocale::PT_BR,
        );
        assert!(mail.is_link);
    }

    #[test]
    fn number_formats_currency_accounting_scientific_and_negative_styles_l07() {
        let neg = Decimal::parse_canonical("-1234.5").unwrap();
        let thou_paren = Format {
            number_format: Some(NumberFormat::Thousands {
                decimals: 2,
                negative: NegativeStyle::RedParens,
            }),
            ..Format::default()
        };
        let s = format_value_styled(
            &Value::Number(neg),
            &resolve_format(None, Some(&thou_paren), ScalarKind::Number),
            NumberLocale::PT_BR,
        );
        assert_eq!(s.text, "(1.234,50)");
        assert!(s.color_override.is_some());

        let dec3 = Format {
            number_format: Some(NumberFormat::Decimal(3)),
            ..Format::default()
        };
        assert_eq!(
            format_value_with_locale(
                &Value::Number(Decimal::parse_canonical("12.3").unwrap()),
                &resolve_format(None, Some(&dec3), ScalarKind::Number),
                NumberLocale::PT_BR,
            ),
            "12,300"
        );

        let acct = Format {
            number_format: Some(NumberFormat::Accounting {
                symbol: "R$".into(),
                decimals: 2,
            }),
            ..Format::default()
        };
        let acct_res = format_value_styled(
            &Value::Number(Decimal::parse_canonical("50").unwrap()),
            &resolve_format(None, Some(&acct), ScalarKind::Number),
            NumberLocale::EN,
        );
        assert_eq!(acct_res.accounting_prefix.as_deref(), Some("R$"));
        assert_eq!(acct_res.text, "50.00");

        let sci = Format {
            number_format: Some(NumberFormat::Scientific { decimals: 2 }),
            ..Format::default()
        };
        let sci_txt = format_value_with_locale(
            &Value::Number(Decimal::parse_canonical("1500").unwrap()),
            &resolve_format(None, Some(&sci), ScalarKind::Number),
            NumberLocale::EN,
        );
        assert_eq!(sci_txt, "1.50E+03");
    }

    #[test]
    fn date_formats_and_bool_variants_cover_five_locales_l07() {
        let d = NaiveDate::from_ymd(2026, 3, 5).unwrap();
        assert_eq!(
            format_date_with_locale(d, &DateFormat::PtBr, NumberLocale::PT_BR),
            "05/03/2026"
        );
        assert_eq!(
            format_date_with_locale(d, &DateFormat::PtBrShortYear, NumberLocale::EN),
            "05/03/26"
        );
        assert_eq!(
            format_date_with_locale(d, &DateFormat::Iso, NumberLocale::EN),
            "2026-03-05"
        );
        assert_eq!(
            format_date_with_locale(
                d,
                &DateFormat::MonthYear,
                NumberLocale::from_locale(Locale::Es)
            ),
            "03/2026"
        );
        assert_eq!(
            format_date_with_locale(
                d,
                &DateFormat::LongPtBr,
                NumberLocale::from_locale(Locale::Fr)
            ),
            "05 mars 2026"
        );

        let b_yesno = Format {
            bool_format: Some(BoolFormat::YesNo),
            ..Format::default()
        };
        let res_fr = format_value_with_locale(
            &Value::Boolean(true),
            &resolve_format(None, Some(&b_yesno), ScalarKind::Boolean),
            NumberLocale::from_locale(Locale::Fr),
        );
        assert_eq!(res_fr, Locale::Fr.strings().format.yes_label);

        let b_tf = Format {
            bool_format: Some(BoolFormat::TrueFalse),
            ..Format::default()
        };
        assert_eq!(
            format_value_with_locale(
                &Value::Boolean(false),
                &resolve_format(None, Some(&b_tf), ScalarKind::Boolean),
                NumberLocale::EN,
            ),
            "False"
        );
    }

    #[test]
    fn custom_format_conditions_four_sections_and_errors_l07() {
        let code = "[>100][Green]#,##0.0;[Red](#,##0.0);\"-\";\"txt:\"@";
        let hi = apply_custom_format(
            &Value::Number(Decimal::parse_canonical("250.25").unwrap()),
            code,
            NumberLocale::PT_BR,
        );
        assert_eq!(hi.text, "250,3");
        assert!(hi.color_override.is_some());

        let txt = apply_custom_format(&Value::Text("OK".into()), code, NumberLocale::PT_BR);
        assert_eq!(txt.text, "txt:OK");

        assert!(validate_custom_format("0;0;0;0;0").is_err());
        assert!(validate_custom_format("[unclosed").is_err());
        assert!(validate_custom_format("0;;").is_err());
    }
}
