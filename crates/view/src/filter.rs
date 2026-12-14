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

//! Filtros básicos estilo Excel por coluna e coleção.
//!
//! Avaliados de baixo para cima em `ViewCache`: quando o operando numérico/data não
//! converte para `ScalarKind`, faz fallback textual para não quebrar filtros digitados
//! parcialmente (`docs/04-grade-layout-e-desempenho.md`).

use nestor_core::{parse_raw_for_kind, NaiveDate, ScalarKind, Value};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FilterOp {
    Eq,
    Ne,
    Gt,
    Ge,
    Lt,
    Le,
    Contains,
    IsEmpty,
    NotEmpty,
}

impl FilterOp {
    #[must_use]
    pub const fn needs_operand(self) -> bool {
        !matches!(self, Self::IsEmpty | Self::NotEmpty)
    }

    #[must_use]
    pub const fn all() -> &'static [Self] {
        &[
            Self::Eq,
            Self::Ne,
            Self::Gt,
            Self::Ge,
            Self::Lt,
            Self::Le,
            Self::Contains,
            Self::IsEmpty,
            Self::NotEmpty,
        ]
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FilterCondition {
    pub op: FilterOp,
    pub operand: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ColumnFilter {
    pub condition: Option<FilterCondition>,
    /// Quando `Some`, restringe às chaves canônicas selecionadas na lista de valores distintos.
    pub allowed_distinct: Option<HashSet<String>>,
    /// Inclui valores nulos/vazios quando `allowed_distinct` está ativo.
    pub include_empty_in_distinct: bool,
    /// Define se pais sem filhos correspondentes permanecem visíveis.
    pub show_empty_parents: bool,
}

impl ColumnFilter {
    #[must_use]
    pub fn is_noop(&self) -> bool {
        self.condition.is_none() && self.allowed_distinct.is_none()
    }

    #[must_use]
    pub fn matches_value(&self, val: &Value, kind: ScalarKind) -> bool {
        if let Some(cond) = &self.condition {
            if !eval_condition(val, kind, cond) {
                return false;
            }
        }
        if let Some(allowed) = &self.allowed_distinct {
            if val.is_null() {
                return self.include_empty_in_distinct;
            }
            let key = distinct_key(val);
            if !allowed.contains(&key) {
                return false;
            }
        }
        true
    }
}

/// Filtro de coluna pré-compilado uma única vez por passagem de `ViewCache` (`[D03]`),
/// evitando `parse_raw_for_kind`, `current_system_year()` e `.to_lowercase()` por registro.
#[derive(Clone, Debug)]
pub struct CompiledColumnFilter<'a> {
    condition: Option<(FilterOp, String, Value)>,
    allowed_distinct: Option<&'a HashSet<String>>,
    include_empty_in_distinct: bool,
    pub show_empty_parents: bool,
}

impl<'a> CompiledColumnFilter<'a> {
    #[must_use]
    pub fn compile(cf: &'a ColumnFilter, kind: ScalarKind, default_year: i32) -> Self {
        let condition = cf.condition.as_ref().map(|cond| {
            let rhs_lower = cond.operand.trim().to_lowercase();
            let parsed_rhs = if cond.op.needs_operand() && cond.op != FilterOp::Contains {
                parse_raw_for_kind(&cond.operand, kind, default_year)
            } else {
                Value::Null
            };
            (cond.op, rhs_lower, parsed_rhs)
        });
        Self {
            condition,
            allowed_distinct: cf.allowed_distinct.as_ref(),
            include_empty_in_distinct: cf.include_empty_in_distinct,
            show_empty_parents: cf.show_empty_parents,
        }
    }

    #[must_use]
    pub fn matches_value(&self, val: &Value) -> bool {
        if let Some((op, rhs_lower, parsed_rhs)) = &self.condition {
            if !eval_condition_parts(val, *op, rhs_lower, parsed_rhs) {
                return false;
            }
        }
        if let Some(allowed) = self.allowed_distinct {
            if val.is_null() {
                return self.include_empty_in_distinct;
            }
            if let Value::Text(s) = val {
                if !allowed.contains(s.as_str()) {
                    return false;
                }
            } else {
                let key = distinct_key(val);
                if !allowed.contains(&key) {
                    return false;
                }
            }
        }
        true
    }
}

#[must_use]
pub fn distinct_key(val: &Value) -> String {
    val.to_raw_string()
}

fn eval_condition(val: &Value, kind: ScalarKind, cond: &FilterCondition) -> bool {
    match cond.op {
        FilterOp::IsEmpty => val.is_null(),
        FilterOp::NotEmpty => !val.is_null(),
        FilterOp::Contains => {
            if val.is_null() {
                return false;
            }
            val.to_raw_string()
                .to_lowercase()
                .contains(&cond.operand.trim().to_lowercase())
        }
        op => {
            let rhs_lower = cond.operand.trim().to_lowercase();
            let default_year = NaiveDate::current_system_year();
            let parsed_rhs = parse_raw_for_kind(&cond.operand, kind, default_year);
            eval_condition_parts(val, op, &rhs_lower, &parsed_rhs)
        }
    }
}

fn eval_condition_parts(val: &Value, op: FilterOp, rhs_lower: &str, parsed_rhs: &Value) -> bool {
    match op {
        FilterOp::IsEmpty => val.is_null(),
        FilterOp::NotEmpty => !val.is_null(),
        FilterOp::Contains => {
            if val.is_null() {
                return false;
            }
            val.to_raw_string().to_lowercase().contains(rhs_lower)
        }
        op => {
            if val.is_null() {
                return op == FilterOp::Ne;
            }
            if parsed_rhs.is_invalid() {
                let lhs_s = val.to_raw_string().to_lowercase();
                return match op {
                    FilterOp::Eq => lhs_s == rhs_lower,
                    FilterOp::Ne => lhs_s != rhs_lower,
                    FilterOp::Gt => lhs_s.as_str() > rhs_lower,
                    FilterOp::Ge => lhs_s.as_str() >= rhs_lower,
                    FilterOp::Lt => lhs_s.as_str() < rhs_lower,
                    FilterOp::Le => lhs_s.as_str() <= rhs_lower,
                    _ => false,
                };
            }
            match (val, parsed_rhs) {
                (Value::Number(a), Value::Number(b)) => compare_ord(a.cmp(b), op),
                (Value::Date(a), Value::Date(b)) => compare_ord(a.cmp(b), op),
                (Value::Time(a), Value::Time(b)) => compare_ord(a.cmp(b), op),
                (
                    Value::DateTime {
                        date: da,
                        seconds: sa,
                    },
                    Value::DateTime {
                        date: db,
                        seconds: sb,
                    },
                ) => compare_ord(da.cmp(db).then_with(|| sa.cmp(sb)), op),
                (Value::Duration(a), Value::Duration(b)) => compare_ord(a.cmp(b), op),
                (Value::Boolean(a), Value::Boolean(b)) => compare_ord(a.cmp(b), op),
                (Value::Text(a), Value::Text(b)) => {
                    compare_ord(a.to_lowercase().cmp(&b.to_lowercase()), op)
                }
                _ => compare_ord(
                    val.to_raw_string()
                        .to_lowercase()
                        .cmp(&parsed_rhs.to_raw_string().to_lowercase()),
                    op,
                ),
            }
        }
    }
}

fn compare_ord(ord: std::cmp::Ordering, op: FilterOp) -> bool {
    use std::cmp::Ordering;
    match op {
        FilterOp::Eq => ord == Ordering::Equal,
        FilterOp::Ne => ord != Ordering::Equal,
        FilterOp::Gt => ord == Ordering::Greater,
        FilterOp::Ge => ord != Ordering::Less,
        FilterOp::Lt => ord == Ordering::Less,
        FilterOp::Le => ord != Ordering::Greater,
        _ => false,
    }
}
