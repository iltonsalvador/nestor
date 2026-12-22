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

//! Inferência de tipo e formato para colunas novas e interpretação sob demanda.

use super::dates::{
    parse_flexible_date, parse_flexible_datetime, parse_flexible_duration, parse_flexible_time,
};
use super::numbers::{count_decimal_digits, extract_currency_symbol, parse_flexible_decimal};
use super::{parse_cell_input, InferredColumnPlan};
use crate::NumberLocale;
use nestor_core::{
    BoolFormat, DateFormat, Decimal, Format, NaiveDate, NegativeStyle, NumberFormat, ScalarKind,
    Value,
};

/// digitação em uma coluna recém-inserida ou como passo base da interpretação sob demanda).
#[must_use]
pub fn infer_value_and_format(
    raw: &str,
    locale: NumberLocale,
    default_year: i32,
) -> Option<(ScalarKind, Value, Option<Format>)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    // 1) Moeda explícita (`R$ 150`, `US$ 20`, `€ 50`, `£ 10`, `$ 99`)
    let (curr_sym, without_curr) = extract_currency_symbol(trimmed);
    if let Some(sym) = curr_sym {
        if let Some(d) = parse_flexible_decimal(without_curr, locale) {
            return Some((
                ScalarKind::Number,
                Value::Number(d),
                Some(Format {
                    number_format: Some(NumberFormat::currency(sym, 2)),
                    ..Format::default()
                }),
            ));
        }
    }

    // 2) Percentual explícito (`25%`, `12,5%`)
    if let Some(body) = trimmed.strip_suffix('%') {
        if let Some(d) = parse_flexible_decimal(body.trim(), locale) {
            let frac = d.div_rounded(Decimal::from_i64(100), 10).unwrap_or(d);
            let dp = count_decimal_digits(body.trim(), locale).min(4);
            return Some((
                ScalarKind::Number,
                Value::Number(frac),
                Some(Format {
                    number_format: Some(NumberFormat::Percent { decimals: dp }),
                    ..Format::default()
                }),
            ));
        }
    }

    // 3) Data / Hora / Duração explícitas (com separador temporal claro)
    if let Some(inferred_temporal) = infer_temporal_value(trimmed, locale, default_year) {
        return Some(inferred_temporal);
    }

    // 4) Booleano por palavra explícita (evita transformar "0"/"1"/"s"/"n" em booleano)
    if let Some((b, bf)) = infer_explicit_boolean(trimmed) {
        return Some((
            ScalarKind::Boolean,
            Value::Boolean(b),
            Some(Format {
                bool_format: Some(bf),
                ..Format::default()
            }),
        ));
    }

    // 5) Número simples ou com separador de milhar
    if let Some(d) = parse_flexible_decimal(trimmed, locale) {
        let nf = infer_number_format_from_raw(trimmed, locale);
        return Some((
            ScalarKind::Number,
            Value::Number(d),
            nf.map(|n| Format {
                number_format: Some(n),
                ..Format::default()
            }),
        ));
    }

    None
}

fn infer_temporal_value(
    trimmed: &str,
    locale: NumberLocale,
    default_year: i32,
) -> Option<(ScalarKind, Value, Option<Format>)> {
    if let Some((date, seconds)) = parse_flexible_datetime(trimmed, locale, default_year) {
        return Some((
            ScalarKind::Date,
            Value::DateTime { date, seconds },
            Some(Format {
                date_format: Some(DateFormat::DateTimePtBr),
                ..Format::default()
            }),
        ));
    }
    if trimmed.contains(['/', '-', ' ']) || trimmed.matches('.').count() == 2 {
        if let Some(d) = parse_flexible_date(trimmed, locale, default_year) {
            let df = if NaiveDate::parse_iso(trimmed).is_ok() {
                DateFormat::Iso
            } else {
                DateFormat::PtBr
            };
            return Some((
                ScalarKind::Date,
                Value::Date(d),
                Some(Format {
                    date_format: Some(df),
                    ..Format::default()
                }),
            ));
        }
    }
    if trimmed.contains(':') || trimmed.contains(['h', 'H']) {
        if let Some(secs) = parse_flexible_time(trimmed) {
            let df = if trimmed.matches(':').count() == 2 {
                DateFormat::TimeHms
            } else {
                DateFormat::TimeHm
            };
            return Some((
                ScalarKind::Date,
                Value::Time(secs),
                Some(Format {
                    date_format: Some(df),
                    ..Format::default()
                }),
            ));
        }
        if let Some(dur) = parse_flexible_duration(trimmed) {
            return Some((
                ScalarKind::Date,
                Value::Duration(dur),
                Some(Format {
                    date_format: Some(DateFormat::DurationHms),
                    ..Format::default()
                }),
            ));
        }
    }
    None
}

fn infer_explicit_boolean(trimmed: &str) -> Option<(bool, BoolFormat)> {
    match trimmed.to_lowercase().as_str() {
        "sim" | "yes" | "sí" | "si" | "oui" => Some((true, BoolFormat::YesNo)),
        "não" | "nao" | "no" | "non" => Some((false, BoolFormat::YesNo)),
        "verdadeiro" | "true" => Some((true, BoolFormat::TrueFalse)),
        "falso" | "false" => Some((false, BoolFormat::TrueFalse)),
        _ => None,
    }
}

fn infer_number_format_from_raw(trimmed: &str, locale: NumberLocale) -> Option<NumberFormat> {
    let has_both = trimmed.contains('.') && trimmed.contains(',');
    let multi_thousands = trimmed.matches(locale.thousands_sep).count() > 1;
    if has_both || multi_thousands {
        let dp = count_decimal_digits(trimmed, locale).min(4);
        return Some(NumberFormat::Thousands {
            decimals: dp,
            negative: NegativeStyle::Minus,
        });
    }
    None
}

#[derive(Default)]
struct ColumnInferenceVotes {
    non_empty: usize,
    number_votes: usize,
    date_votes: usize,
    bool_votes: usize,
    number_fmt: Option<NumberFormat>,
    date_fmt: Option<DateFormat>,
    bool_fmt: Option<BoolFormat>,
}

/// Analisa os valores existentes de uma coluna e sugere tipo, formato e conversões de células
/// (acionado pelo botão sob demanda *"Interpretar tipo e formato"*).
#[must_use]
pub fn infer_column_from_values(
    values: &[&Value],
    locale: NumberLocale,
    default_year: i32,
) -> Option<InferredColumnPlan> {
    let mut votes = ColumnInferenceVotes::default();
    for &val in values {
        vote_for_value(val, locale, default_year, &mut votes);
    }
    if votes.non_empty == 0 {
        return None;
    }

    let (kind, fmt) = pick_winning_column_type(&votes);
    let mut updates = Vec::new();
    let mut invalid_count = 0usize;

    for (idx, &val) in values.iter().enumerate() {
        if val.is_null() {
            continue;
        }
        let converted = convert_existing_for_inferred(val, kind, &fmt, locale, default_year);
        if converted.is_invalid() {
            invalid_count += 1;
        }
        if &converted != val {
            updates.push((idx, converted));
        }
    }

    Some(InferredColumnPlan {
        kind,
        format: fmt,
        updates,
        invalid_count,
    })
}

fn vote_for_value(
    val: &Value,
    locale: NumberLocale,
    default_year: i32,
    votes: &mut ColumnInferenceVotes,
) {
    match val {
        Value::Null => {}
        Value::Number(_) => {
            votes.non_empty += 1;
            votes.number_votes += 1;
        }
        Value::Date(_) => {
            votes.non_empty += 1;
            votes.date_votes += 1;
            votes.date_fmt.get_or_insert(DateFormat::PtBr);
        }
        Value::Time(_) => {
            votes.non_empty += 1;
            votes.date_votes += 1;
            votes.date_fmt.get_or_insert(DateFormat::TimeHm);
        }
        Value::DateTime { .. } => {
            votes.non_empty += 1;
            votes.date_votes += 1;
            votes.date_fmt = Some(DateFormat::DateTimePtBr);
        }
        Value::Duration(_) => {
            votes.non_empty += 1;
            votes.date_votes += 1;
            votes.date_fmt.get_or_insert(DateFormat::DurationHms);
        }
        Value::Boolean(_) => {
            votes.non_empty += 1;
            votes.bool_votes += 1;
            votes.bool_fmt.get_or_insert(BoolFormat::YesNo);
        }
        Value::Text(s) | Value::Invalid { raw: s, .. } => {
            if s.trim().is_empty() {
                return;
            }
            votes.non_empty += 1;
            if let Some((k, _, fmt_opt)) = infer_value_and_format(s, locale, default_year) {
                record_inferred_vote(k, fmt_opt, votes);
            }
        }
    }
}

fn record_inferred_vote(
    kind: ScalarKind,
    fmt_opt: Option<Format>,
    votes: &mut ColumnInferenceVotes,
) {
    match kind {
        ScalarKind::Number => {
            votes.number_votes += 1;
            if let Some(nf) = fmt_opt.and_then(|f| f.number_format) {
                // Prioriza formatos mais específicos (Moeda/Percentual > Milhar > Geral).
                let is_more_specific = matches!(
                    nf,
                    NumberFormat::Currency { .. } | NumberFormat::Percent { .. }
                ) || votes.number_fmt.is_none();
                if is_more_specific {
                    votes.number_fmt = Some(nf);
                }
            }
        }
        ScalarKind::Date => {
            votes.date_votes += 1;
            if let Some(df) = fmt_opt.and_then(|f| f.date_format) {
                if votes.date_fmt.is_none() || matches!(df, DateFormat::DateTimePtBr) {
                    votes.date_fmt = Some(df);
                }
            }
        }
        ScalarKind::Boolean => {
            votes.bool_votes += 1;
            if let Some(bf) = fmt_opt.and_then(|f| f.bool_format) {
                votes.bool_fmt.get_or_insert(bf);
            }
        }
        ScalarKind::Text => {}
    }
}

fn pick_winning_column_type(votes: &ColumnInferenceVotes) -> (ScalarKind, Format) {
    let threshold = votes.non_empty.div_ceil(2);
    if votes.date_votes >= threshold
        && votes.date_votes >= votes.number_votes
        && votes.date_votes >= votes.bool_votes
    {
        return (
            ScalarKind::Date,
            Format {
                date_format: Some(votes.date_fmt.clone().unwrap_or(DateFormat::PtBr)),
                ..Format::default()
            },
        );
    }
    if votes.number_votes >= threshold && votes.number_votes >= votes.bool_votes {
        return (
            ScalarKind::Number,
            Format {
                number_format: votes.number_fmt.clone(),
                ..Format::default()
            },
        );
    }
    if votes.bool_votes >= threshold {
        return (
            ScalarKind::Boolean,
            Format {
                bool_format: Some(votes.bool_fmt.unwrap_or(BoolFormat::YesNo)),
                ..Format::default()
            },
        );
    }
    (ScalarKind::Text, Format::default())
}

fn convert_existing_for_inferred(
    val: &Value,
    target_kind: ScalarKind,
    target_fmt: &Format,
    locale: NumberLocale,
    default_year: i32,
) -> Value {
    match val {
        Value::Text(s) | Value::Invalid { raw: s, .. } => {
            parse_cell_input(s, target_kind, Some(target_fmt), locale, default_year).value
        }
        other => other.convert_to(target_kind, default_year),
    }
}

/// Constrói um `Format` de coluna mesclado preservando estilo visual (fonte, cores, alinhamento)
/// ao aplicar formato inferido.
#[must_use]
pub fn merge_inferred_format_into_column(existing: &Format, inferred: &Format) -> Format {
    let mut out = existing.clone();
    if let Some(nf) = &inferred.number_format {
        out.number_format = Some(nf.clone());
        out.force_text = None;
    }
    if let Some(df) = &inferred.date_format {
        out.date_format = Some(df.clone());
        out.force_text = None;
    }
    if let Some(bf) = inferred.bool_format {
        out.bool_format = Some(bf);
        out.force_text = None;
    }
    out
}
