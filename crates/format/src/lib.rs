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

//! Formatação de valores, precedência coluna/célula e parser pt-BR / en.

pub use nestor_core::format_model::{Alignment, ColorRgba, DateFormat, Format, NumberFormat};
use nestor_core::{parse_raw_for_kind, Decimal, NaiveDate, ScalarKind, Value};

/// Convenções locais de formatação numérica e booleana.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct NumberLocale {
    pub decimal_sep: char,
    pub thousands_sep: char,
    pub bool_true: &'static str,
    pub bool_false: &'static str,
}

impl NumberLocale {
    pub const PT_BR: Self = Self {
        decimal_sep: ',',
        thousands_sep: '.',
        bool_true: "Sim",
        bool_false: "Não",
    };

    pub const EN: Self = Self {
        decimal_sep: '.',
        thousands_sep: ',',
        bool_true: "Yes",
        bool_false: "No",
    };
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
}

/// Resolve formato efetivo: `célula ?? coluna ?? padrão do tipo`.
#[must_use]
pub fn resolve_format(
    cell: Option<&Format>,
    column: Option<&Format>,
    kind: ScalarKind,
) -> ResolvedFormat {
    let default_align = match kind {
        ScalarKind::Number => Alignment::Right,
        ScalarKind::Date | ScalarKind::Boolean => Alignment::Center,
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
            .and_then(|x| x.date_format)
            .or_else(|| col.and_then(|x| x.date_format))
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
    }
}

/// Formata um valor escalar para exibição na grade segundo o formato resolvido (padrão pt-BR).
#[must_use]
pub fn format_value(value: &Value, fmt: &ResolvedFormat) -> String {
    format_value_with_locale(value, fmt, NumberLocale::PT_BR)
}

/// Formata um valor escalar usando a convenção numérica/booleana informada.
#[must_use]
pub fn format_value_with_locale(
    value: &Value,
    fmt: &ResolvedFormat,
    locale: NumberLocale,
) -> String {
    match value {
        Value::Null => String::new(),
        Value::Text(s) => s.clone(),
        Value::Boolean(b) => {
            if *b {
                locale.bool_true.to_string()
            } else {
                locale.bool_false.to_string()
            }
        }
        Value::Date(d) => format_date(*d, fmt.date_format),
        Value::Number(n) => format_number_with_locale(*n, &fmt.number_format, locale),
        Value::Invalid { raw, .. } => raw.clone(),
    }
}

#[must_use]
pub fn format_date(date: NaiveDate, fmt: DateFormat) -> String {
    match fmt {
        DateFormat::PtBr => date.format_pt_br(),
        DateFormat::Iso => date.format_iso(),
        DateFormat::MonthYear => date.format_month_year(),
    }
}

#[must_use]
pub fn format_number(n: Decimal, fmt: &NumberFormat) -> String {
    format_number_with_locale(n, fmt, NumberLocale::PT_BR)
}

#[must_use]
pub fn format_number_with_locale(n: Decimal, fmt: &NumberFormat, locale: NumberLocale) -> String {
    match fmt {
        NumberFormat::General => format_decimal_with_locale(n, None, locale),
        NumberFormat::Integer => format_decimal_with_locale(n.round_dp(0), Some(0), locale),
        NumberFormat::Decimal(dp) => format_decimal_with_locale(n.round_dp(*dp), Some(*dp), locale),
        NumberFormat::Currency { symbol, decimals } => {
            let rounded = n.round_dp(*decimals);
            let neg = rounded.is_negative();
            let abs = if neg {
                Decimal::from_parts(rounded.mantissa().abs(), rounded.scale())
                    .unwrap_or(Decimal::ZERO)
            } else {
                rounded
            };
            let body = format_decimal_with_locale(abs, Some(*decimals), locale);
            if neg {
                format!("-{symbol} {body}")
            } else {
                format!("{symbol} {body}")
            }
        }
    }
}

/// Formata um `Decimal` com separador de milhar `.` e vírgula decimal `,` (padrão pt-BR).
#[must_use]
pub fn format_decimal_pt_br(n: Decimal, fixed_decimals: Option<u8>) -> String {
    format_decimal_with_locale(n, fixed_decimals, NumberLocale::PT_BR)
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

    let int_with_sep = insert_thousands_sep(int_part, locale.thousands_sep);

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn precedence_cell_over_column_over_default() {
        let col = Format {
            bold: Some(false),
            alignment: Some(Alignment::Left),
            number_format: Some(NumberFormat::Currency {
                symbol: "R$".into(),
                decimals: 2,
            }),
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
            number_format: NumberFormat::Currency {
                symbol: "R$".into(),
                decimals: 2,
            },
            ..resolve_format(None, None, ScalarKind::Number)
        };
        assert_eq!(format_value(&neg, &cur_fmt), "-R$ 2.500,75");
        assert_eq!(
            format_value_with_locale(
                &neg,
                &ResolvedFormat {
                    number_format: NumberFormat::Currency {
                        symbol: "$".into(),
                        decimals: 2,
                    },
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
}
