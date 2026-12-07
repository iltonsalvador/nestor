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

//! Agregações folha (`Σ`): contagem, soma, média, mínimo, máximo e distintos.
//!
//! Ignora células `Null` em todas as métricas (e valores não numéricos em soma/média)
//! para manter consistência com planilhas (`docs/04-grade-layout-e-desempenho.md`).

use nestor_core::{Decimal, Value};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AggKind {
    Count,
    Sum,
    Avg,
    Min,
    Max,
    Distinct,
}

impl AggKind {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Count => "Contagem",
            Self::Sum => "Soma",
            Self::Avg => "Média",
            Self::Min => "Mínimo",
            Self::Max => "Máximo",
            Self::Distinct => "Distintos",
        }
    }

    #[must_use]
    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Count => "Cont.",
            Self::Sum => "Σ",
            Self::Avg => "Méd.",
            Self::Min => "Mín.",
            Self::Max => "Máx.",
            Self::Distinct => "Dist.",
        }
    }

    #[must_use]
    pub const fn all() -> &'static [Self] {
        &[
            Self::Count,
            Self::Sum,
            Self::Avg,
            Self::Min,
            Self::Max,
            Self::Distinct,
        ]
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AggResult {
    pub kind: AggKind,
    pub value: Value,
}

/// Calcula agregações diretamente sobre uma sequência de valores folha no escopo.
#[must_use]
pub fn compute_aggregations<'a, I>(kinds: &[AggKind], values: I) -> Vec<AggResult>
where
    I: Iterator<Item = &'a Value> + Clone,
{
    kinds
        .iter()
        .map(|&kind| AggResult {
            kind,
            value: compute_single(kind, values.clone()),
        })
        .collect()
}

fn compute_single<'a, I>(kind: AggKind, values: I) -> Value
where
    I: Iterator<Item = &'a Value>,
{
    match kind {
        AggKind::Count => {
            let count = values.filter(|v| !v.is_null()).count() as i64;
            Value::Number(Decimal::from_i64(count))
        }
        AggKind::Sum => {
            let mut sum = Decimal::ZERO;
            for v in values {
                if let Some(d) = v.as_number() {
                    if let Ok(next) = sum.checked_add(d) {
                        sum = next;
                    }
                }
            }
            Value::Number(sum)
        }
        AggKind::Avg => {
            let mut sum = Decimal::ZERO;
            let mut count: i64 = 0;
            for v in values {
                if let Some(d) = v.as_number() {
                    if let Ok(next) = sum.checked_add(d) {
                        sum = next;
                        count += 1;
                    }
                }
            }
            if count == 0 {
                Value::Null
            } else {
                match sum.div_rounded(Decimal::from_i64(count), 12) {
                    Ok(avg) => Value::Number(avg),
                    Err(_) => Value::Null,
                }
            }
        }
        AggKind::Min => {
            let mut best: Option<&Value> = None;
            for v in values {
                if v.is_null() {
                    continue;
                }
                best = Some(match best {
                    None => v,
                    Some(cur) => {
                        if v.cmp_for_sort(cur).is_lt() {
                            v
                        } else {
                            cur
                        }
                    }
                });
            }
            best.cloned().unwrap_or(Value::Null)
        }
        AggKind::Max => {
            let mut best: Option<&Value> = None;
            for v in values {
                if v.is_null() {
                    continue;
                }
                best = Some(match best {
                    None => v,
                    Some(cur) => {
                        if v.cmp_for_sort(cur).is_gt() {
                            v
                        } else {
                            cur
                        }
                    }
                });
            }
            best.cloned().unwrap_or(Value::Null)
        }
        AggKind::Distinct => {
            let mut set = HashSet::new();
            for v in values {
                if !v.is_null() {
                    set.insert(v);
                }
            }
            Value::Number(Decimal::from_i64(set.len() as i64))
        }
    }
}
