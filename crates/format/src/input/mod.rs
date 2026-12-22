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

//! Interpretação inteligente de entrada do usuário estilo Excel e inferência de tipo/formato.
//!
//! - Ajusta entradas abreviadas ao formato da coluna/célula (ex.: `25/8` → `25/08/<ano>`,
//!   `25` em `%` → `0,25` exibido como `25,00%`, `12,346` em `0,00` → preserva `12.346` e exibe `12,35`).
//! - Em formato `Geral`, reconhece símbolos explícitos (`25%`, `R$ 150`) sugerindo o formato na célula.
//! - Fornece `format_value_for_edit` (para `F2` e barra de endereço, evitando dupla divisão em `%`)
//!   e inferência automática para colunas recém-inseridas ou solicitada sob demanda pelo usuário.

mod dates;
mod infer;
mod numbers;

pub use dates::{
    parse_flexible_date, parse_flexible_datetime, parse_flexible_duration, parse_flexible_time,
};
pub use infer::{
    infer_column_from_values, infer_value_and_format, merge_inferred_format_into_column,
};
pub use numbers::parse_flexible_decimal;

use crate::{format_decimal_no_thousands, NumberLocale, ResolvedFormat};
use dates::parse_date_input;
use nestor_core::{
    format_duration_hms, format_time_hm, format_time_hms, BoolFormat, DateFormat, Decimal, Format,
    NumberFormat, ScalarKind, SpecialFormat, Value,
};
use numbers::parse_number_input;

/// Resultado da interpretação de texto digitado em uma célula.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedCellInput {
    pub value: Value,
    /// Formato sugerido para aplicar automaticamente à célula quando o usuário digitou
    /// marcador explícito (ex.: `25%`, `R$ 150`) em uma célula de formato `Geral`.
    pub suggested_format: Option<Format>,
}

/// Resultado da inferência de tipo e formato para uma coluna inteira (botão sob demanda).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InferredColumnPlan {
    pub kind: ScalarKind,
    pub format: Format,
    /// Pares `(índice_no_slice, novo_valor)` para células cujo valor mudou.
    pub updates: Vec<(usize, Value)>,
    pub invalid_count: usize,
}

/// Interpreta texto digitado considerando o `ScalarKind`, o formato efetivo (`célula ?? coluna`)
/// e a localidade ativa.
#[must_use]
pub fn parse_cell_input(
    raw: &str,
    kind: ScalarKind,
    effective_fmt: Option<&Format>,
    locale: NumberLocale,
    default_year: i32,
) -> ParsedCellInput {
    if effective_fmt.is_some_and(|f| f.force_text == Some(true)) {
        return ParsedCellInput {
            value: if raw.is_empty() {
                Value::Null
            } else {
                Value::Text(raw.to_string())
            },
            suggested_format: None,
        };
    }

    if let Some(spec) = effective_fmt.and_then(|f| f.special_format) {
        return ParsedCellInput {
            value: parse_special_input(raw, spec),
            suggested_format: None,
        };
    }

    let target_kind = resolve_effective_kind(kind, effective_fmt);
    match target_kind {
        ScalarKind::Text => ParsedCellInput {
            value: if raw.is_empty() {
                Value::Null
            } else {
                Value::Text(raw.to_string())
            },
            suggested_format: None,
        },
        ScalarKind::Number => parse_number_input(raw, effective_fmt, locale),
        ScalarKind::Date => ParsedCellInput {
            value: parse_date_input(raw, effective_fmt, locale, default_year),
            suggested_format: None,
        },
        ScalarKind::Boolean => ParsedCellInput {
            value: parse_boolean_input(raw),
            suggested_format: None,
        },
    }
}

/// Determina o `ScalarKind` efetivo para interpretação:
/// - Colunas tipadas (`Number`, `Date`, `Boolean`) mantêm seu tipo;
/// - Colunas `Text` sem formato específico permanecem `Text`;
/// - Colunas `Text` com formato explícito (ex.: `DD/MM/AAAA`, `%`, `R$`, `0,00`, `Sim/Não`)
///   interpretam o dado de acordo com o formato aplicado.
fn resolve_effective_kind(kind: ScalarKind, effective_fmt: Option<&Format>) -> ScalarKind {
    if kind != ScalarKind::Text {
        return kind;
    }
    let Some(fmt) = effective_fmt else {
        return ScalarKind::Text;
    };
    if fmt.date_format.is_some() {
        return ScalarKind::Date;
    }
    if fmt
        .number_format
        .as_ref()
        .is_some_and(|nf| !matches!(nf, NumberFormat::General))
    {
        return ScalarKind::Number;
    }
    if fmt.bool_format.is_some() {
        return ScalarKind::Boolean;
    }
    if let Some(canon) = &fmt.custom_format {
        return detect_custom_format_kind(canon);
    }
    ScalarKind::Text
}

fn detect_custom_format_kind(canonical: &str) -> ScalarKind {
    let first_section = canonical.split(';').next().unwrap_or(canonical);
    let mut in_quotes = false;
    let mut in_brackets = false;
    let mut has_date_token = false;
    let mut has_num_token = false;

    for ch in first_section.chars() {
        if ch == '"' {
            in_quotes = !in_quotes;
            continue;
        }
        if in_quotes {
            continue;
        }
        if ch == '[' {
            in_brackets = true;
            continue;
        }
        if ch == ']' {
            in_brackets = false;
            continue;
        }
        if in_brackets {
            continue;
        }
        match ch.to_ascii_lowercase() {
            'd' | 'm' | 'y' | 'h' | 's' => has_date_token = true,
            '0' | '#' | '%' => has_num_token = true,
            _ => {}
        }
    }

    if has_date_token && !has_num_token {
        ScalarKind::Date
    } else if has_num_token {
        ScalarKind::Number
    } else {
        ScalarKind::Text
    }
}

fn parse_special_input(raw: &str, spec: SpecialFormat) -> Value {
    if raw.is_empty() {
        return Value::Null;
    }
    let trimmed = raw.trim();
    match spec {
        SpecialFormat::Cpf | SpecialFormat::Cnpj | SpecialFormat::Cep | SpecialFormat::PhoneBr => {
            let digits: String = trimmed.chars().filter(|c| c.is_ascii_digit()).collect();
            if digits.is_empty() {
                Value::Text(raw.to_string())
            } else {
                Value::Text(digits)
            }
        }
        SpecialFormat::Url => Value::Text(trimmed.to_string()),
    }
}

fn parse_boolean_input(raw: &str) -> Value {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Value::Null;
    }
    match trimmed.to_lowercase().as_str() {
        "sim" | "s" | "true" | "t" | "yes" | "y" | "1" | "verdadeiro" | "v" | "sí" | "si"
        | "oui" => Value::Boolean(true),
        "não" | "nao" | "n" | "false" | "f" | "no" | "0" | "falso" | "non" => {
            Value::Boolean(false)
        }
        _ => Value::Invalid {
            raw: raw.to_string(),
            target: ScalarKind::Boolean,
        },
    }
}

/// Formata um valor para edição inline (`F2`/duplo clique) e barra de endereço:
/// preserva precisão total, usa o separador decimal da localidade ativa e exibe percentuais
/// como `"25%"` (evitando dupla divisão por 100 ao reconfirmar).
#[must_use]
pub fn format_value_for_edit(
    value: &Value,
    resolved: &ResolvedFormat,
    locale: NumberLocale,
) -> String {
    match value {
        Value::Null => String::new(),
        Value::Text(s) => s.clone(),
        Value::Invalid { raw, .. } => raw.clone(),
        Value::Number(d) => format_number_for_edit(*d, resolved, locale),
        Value::Date(d) => match resolved.date_format {
            DateFormat::Iso => d.format_iso(),
            _ => d.format_pt_br(),
        },
        Value::Time(secs) => match resolved.date_format {
            DateFormat::TimeHms => format_time_hms(*secs),
            _ => format_time_hm(*secs),
        },
        Value::DateTime { date, seconds } => match resolved.date_format {
            DateFormat::Iso => format!("{} {}", date.format_iso(), format_time_hms(*seconds)),
            _ => format!("{} {}", date.format_pt_br(), format_time_hm(*seconds)),
        },
        Value::Duration(secs) => format_duration_hms(*secs),
        Value::Boolean(b) => format_boolean_for_edit(*b, resolved.bool_format, locale),
    }
}

fn format_number_for_edit(d: Decimal, resolved: &ResolvedFormat, locale: NumberLocale) -> String {
    if matches!(resolved.number_format, NumberFormat::Percent { .. }) {
        let scaled = d.checked_mul(Decimal::from_i64(100)).unwrap_or(d);
        let body = format_decimal_no_thousands(scaled, None, locale);
        return format!("{body}%");
    }
    format_decimal_no_thousands(d, None, locale)
}

fn format_boolean_for_edit(b: bool, bf: Option<BoolFormat>, locale: NumberLocale) -> String {
    let f = &locale.locale.strings().format;
    match bf.unwrap_or(BoolFormat::YesNo) {
        BoolFormat::TrueFalse => {
            if b {
                f.true_label.clone()
            } else {
                f.false_label.clone()
            }
        }
        BoolFormat::YesNo | BoolFormat::Checkbox => {
            if b {
                locale.bool_true().to_string()
            } else {
                locale.bool_false().to_string()
            }
        }
    }
}

/// Mantém compatibilidade com `parse_user_input_with_format` delegando para `parse_cell_input`.
#[must_use]
pub fn parse_with_format_compat(
    raw: &str,
    kind: ScalarKind,
    column_fmt: Option<&Format>,
    default_year: i32,
) -> Value {
    parse_cell_input(raw, kind, column_fmt, NumberLocale::PT_BR, default_year).value
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{format_value_with_locale, resolve_format};
    use nestor_core::NaiveDate;

    #[test]
    fn abbreviated_dates_and_named_months_format_like_excel() {
        let date_col = Format {
            date_format: Some(DateFormat::PtBr),
            ..Format::default()
        };
        let resolved = resolve_format(None, Some(&date_col), ScalarKind::Date);

        // 25/8 -> 25/08/2026 (inclusive em coluna Text formatada como DD/MM/AAAA)
        for kind in [ScalarKind::Date, ScalarKind::Text] {
            for input in [
                "25/8",
                "25-8",
                "25.8",
                "25/08/26",
                "25-08-2026",
                "2026-08-25",
                "25/ago",
                "25-ago-26",
                "25 de agosto de 2026",
            ] {
                let parsed =
                    parse_cell_input(input, kind, Some(&date_col), NumberLocale::PT_BR, 2026);
                assert_eq!(
                    parsed.value,
                    Value::Date(NaiveDate::from_ymd(2026, 8, 25).unwrap()),
                    "falhou para entrada '{input}' com kind={kind:?}"
                );
                assert_eq!(
                    format_value_with_locale(&parsed.value, &resolved, NumberLocale::PT_BR),
                    "25/08/2026"
                );
            }
        }

        // MM/AAAA e AAAA
        let my_col = Format {
            date_format: Some(DateFormat::MonthYear),
            ..Format::default()
        };
        let p_my = parse_cell_input(
            "8/2026",
            ScalarKind::Date,
            Some(&my_col),
            NumberLocale::PT_BR,
            2026,
        );
        assert_eq!(
            p_my.value,
            Value::Date(NaiveDate::from_ymd(2026, 8, 1).unwrap())
        );
        let p_my2 = parse_cell_input(
            "ago/26",
            ScalarKind::Date,
            Some(&my_col),
            NumberLocale::PT_BR,
            2026,
        );
        assert_eq!(
            p_my2.value,
            Value::Date(NaiveDate::from_ymd(2026, 8, 1).unwrap())
        );

        let yr_col = Format {
            date_format: Some(DateFormat::YearOnly),
            ..Format::default()
        };
        let p_yr = parse_cell_input(
            "2026",
            ScalarKind::Date,
            Some(&yr_col),
            NumberLocale::PT_BR,
            2026,
        );
        assert_eq!(
            p_yr.value,
            Value::Date(NaiveDate::from_ymd(2026, 1, 1).unwrap())
        );
    }

    #[test]
    fn percent_decimals_currency_scientific_fraction_and_edit_roundtrip() {
        // Percentual: digitar 25 -> 0.25 -> exibe "25,00%"; F2 abre "25%" -> Enter mantém 0.25!
        let pct_col = Format {
            number_format: Some(NumberFormat::Percent { decimals: 2 }),
            ..Format::default()
        };
        let pct_res = resolve_format(None, Some(&pct_col), ScalarKind::Number);
        let p1 = parse_cell_input(
            "25",
            ScalarKind::Number,
            Some(&pct_col),
            NumberLocale::PT_BR,
            2026,
        );
        assert_eq!(
            p1.value,
            Value::Number(Decimal::parse_canonical("0.25").unwrap())
        );
        assert_eq!(p1.suggested_format, None);
        assert_eq!(
            format_value_with_locale(&p1.value, &pct_res, NumberLocale::PT_BR),
            "25,00%"
        );

        let edit_str = format_value_for_edit(&p1.value, &pct_res, NumberLocale::PT_BR);
        assert_eq!(edit_str, "25%");
        let p1_recommit = parse_cell_input(
            &edit_str,
            ScalarKind::Number,
            Some(&pct_col),
            NumberLocale::PT_BR,
            2026,
        );
        assert_eq!(p1_recommit.value, p1.value);

        // Decimais (A2): 12,346 armazena exato 12.346, exibe "12,35", F2 abre "12,346"
        let dec_col = Format {
            number_format: Some(NumberFormat::Decimal(2)),
            ..Format::default()
        };
        let dec_res = resolve_format(None, Some(&dec_col), ScalarKind::Number);
        let p2 = parse_cell_input(
            "12,346",
            ScalarKind::Number,
            Some(&dec_col),
            NumberLocale::PT_BR,
            2026,
        );
        assert_eq!(
            p2.value,
            Value::Number(Decimal::parse_canonical("12.346").unwrap())
        );
        assert_eq!(
            format_value_with_locale(&p2.value, &dec_res, NumberLocale::PT_BR),
            "12,35"
        );
        assert_eq!(
            format_value_for_edit(&p2.value, &dec_res, NumberLocale::PT_BR),
            "12,346"
        );

        // Auto-formato em Geral (A3): 25% e R$ 150 e (R$ 150,00)
        let p_pct_auto =
            parse_cell_input("25,5%", ScalarKind::Number, None, NumberLocale::PT_BR, 2026);
        assert_eq!(
            p_pct_auto.value,
            Value::Number(Decimal::parse_canonical("0.255").unwrap())
        );
        assert_eq!(
            p_pct_auto.suggested_format.and_then(|f| f.number_format),
            Some(NumberFormat::Percent { decimals: 1 })
        );

        let p_cur_auto = parse_cell_input(
            "(R$ 150,00)",
            ScalarKind::Number,
            None,
            NumberLocale::PT_BR,
            2026,
        );
        assert_eq!(p_cur_auto.value, Value::Number(Decimal::from_i64(-150)));
        assert_eq!(
            p_cur_auto.suggested_format.and_then(|f| f.number_format),
            Some(NumberFormat::currency("R$", 2))
        );

        // Científico e fração
        let p_sci = parse_cell_input("1,5e3", ScalarKind::Number, None, NumberLocale::PT_BR, 2026);
        assert_eq!(p_sci.value, Value::Number(Decimal::from_i64(1500)));

        let frac_col = Format {
            number_format: Some(NumberFormat::Fraction),
            ..Format::default()
        };
        let p_frac = parse_cell_input(
            "2 1/4",
            ScalarKind::Number,
            Some(&frac_col),
            NumberLocale::PT_BR,
            2026,
        );
        assert_eq!(
            p_frac.value,
            Value::Number(Decimal::parse_canonical("2.25").unwrap())
        );
    }

    #[test]
    fn text_column_without_format_stays_text_and_inference_detects_types() {
        // A4: coluna Texto sem formato mantém "25/8" como texto puro
        let p_txt = parse_cell_input("25/8", ScalarKind::Text, None, NumberLocale::PT_BR, 2026);
        assert_eq!(p_txt.value, Value::Text("25/8".into()));

        // A1: inferência em coluna nova / sob demanda
        let (k_date, v_date, f_date) =
            infer_value_and_format("25/8", NumberLocale::PT_BR, 2026).unwrap();
        assert_eq!(k_date, ScalarKind::Date);
        assert_eq!(
            v_date,
            Value::Date(NaiveDate::from_ymd(2026, 8, 25).unwrap())
        );
        assert_eq!(f_date.and_then(|f| f.date_format), Some(DateFormat::PtBr));

        let (k_pct, v_pct, f_pct) =
            infer_value_and_format("15%", NumberLocale::PT_BR, 2026).unwrap();
        assert_eq!(k_pct, ScalarKind::Number);
        assert_eq!(
            v_pct,
            Value::Number(Decimal::parse_canonical("0.15").unwrap())
        );
        assert_eq!(
            f_pct.and_then(|f| f.number_format),
            Some(NumberFormat::Percent { decimals: 0 })
        );

        // Inferência de coluna existente sob demanda
        let vals = [
            Value::Text("25/8".into()),
            Value::Text("01/09/2026".into()),
            Value::Null,
        ];
        let refs: Vec<&Value> = vals.iter().collect();
        let plan = infer_column_from_values(&refs, NumberLocale::PT_BR, 2026).unwrap();
        assert_eq!(plan.kind, ScalarKind::Date);
        assert_eq!(plan.format.date_format, Some(DateFormat::PtBr));
        assert_eq!(plan.updates.len(), 2);
        assert_eq!(plan.invalid_count, 0);
    }

    #[test]
    fn flexible_time_and_duration_parsing() {
        let time_col = Format {
            date_format: Some(DateFormat::TimeHm),
            ..Format::default()
        };
        assert_eq!(
            parse_cell_input(
                "14h30",
                ScalarKind::Date,
                Some(&time_col),
                NumberLocale::PT_BR,
                2026
            )
            .value,
            Value::Time(14 * 3600 + 30 * 60)
        );
        assert_eq!(
            parse_cell_input(
                "2:30 pm",
                ScalarKind::Date,
                Some(&time_col),
                NumberLocale::PT_BR,
                2026
            )
            .value,
            Value::Time(14 * 3600 + 30 * 60)
        );
        let dur_col = Format {
            date_format: Some(DateFormat::DurationHms),
            ..Format::default()
        };
        assert_eq!(
            parse_cell_input(
                "32h15",
                ScalarKind::Date,
                Some(&dur_col),
                NumberLocale::PT_BR,
                2026
            )
            .value,
            Value::Duration(32 * 3600 + 15 * 60)
        );
    }
}
