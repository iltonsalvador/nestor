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

/// Acumulador aditivo leve para atualização incremental O(1) de totais gerais (`Count`, `Sum`, `Avg`).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct AdditiveAggAccum {
    pub count: i64,
    pub sum: Decimal,
    pub num_count: i64,
    pub overflowed: bool,
}

impl Default for AdditiveAggAccum {
    fn default() -> Self {
        Self {
            count: 0,
            sum: Decimal::ZERO,
            num_count: 0,
            overflowed: false,
        }
    }
}

impl AdditiveAggAccum {
    #[must_use]
    pub fn is_additive_kinds(kinds: &[AggKind]) -> bool {
        !kinds.is_empty()
            && kinds
                .iter()
                .all(|k| matches!(k, AggKind::Count | AggKind::Sum | AggKind::Avg))
    }

    pub fn add_assign(&mut self, other: Self) {
        if other.overflowed || self.overflowed {
            self.overflowed = true;
            return;
        }
        self.count += other.count;
        self.num_count += other.num_count;
        match self.sum.checked_add(other.sum) {
            Ok(next) => self.sum = next,
            Err(_) => self.overflowed = true,
        }
    }

    pub fn sub_assign(&mut self, other: Self) {
        if other.overflowed || self.overflowed {
            self.overflowed = true;
            return;
        }
        self.count -= other.count;
        self.num_count -= other.num_count;
        match self.sum.checked_sub(other.sum) {
            Ok(next) => self.sum = next,
            Err(_) => self.overflowed = true,
        }
    }

    #[must_use]
    pub fn to_results(&self, kinds: &[AggKind]) -> Vec<AggResult> {
        kinds
            .iter()
            .map(|&kind| {
                let value = match kind {
                    AggKind::Count => Value::Number(Decimal::from_i64(self.count)),
                    AggKind::Sum => Value::Number(self.sum),
                    AggKind::Avg => {
                        if self.num_count == 0 {
                            Value::Null
                        } else {
                            match self.sum.div_rounded(Decimal::from_i64(self.num_count), 12) {
                                Ok(avg) => Value::Number(avg),
                                Err(_) => Value::Null,
                            }
                        }
                    }
                    AggKind::Min | AggKind::Max | AggKind::Distinct => Value::Null,
                };
                AggResult { kind, value }
            })
            .collect()
    }
}

/// Acumulador em fluxo para calcular múltiplas métricas em passagem única e mesclar subtotais.
#[derive(Clone, Debug)]
pub struct AggStream {
    need_sum_or_avg: bool,
    need_min: bool,
    need_max: bool,
    need_distinct: bool,
    count: i64,
    sum: Decimal,
    num_count: i64,
    overflowed: bool,
    min: Option<Value>,
    max: Option<Value>,
    distinct: HashSet<Value>,
}

impl AggStream {
    #[must_use]
    pub fn from_flags(
        need_sum_or_avg: bool,
        need_min: bool,
        need_max: bool,
        need_distinct: bool,
    ) -> Self {
        Self {
            need_sum_or_avg,
            need_min,
            need_max,
            need_distinct,
            count: 0,
            sum: Decimal::ZERO,
            num_count: 0,
            overflowed: false,
            min: None,
            max: None,
            distinct: HashSet::new(),
        }
    }

    #[must_use]
    pub fn new(kinds: &[AggKind]) -> Self {
        let mut need_sum_or_avg = false;
        let mut need_min = false;
        let mut need_max = false;
        let mut need_distinct = false;
        for &k in kinds {
            match k {
                AggKind::Count => {}
                AggKind::Sum | AggKind::Avg => need_sum_or_avg = true,
                AggKind::Min => need_min = true,
                AggKind::Max => need_max = true,
                AggKind::Distinct => need_distinct = true,
            }
        }
        Self::from_flags(need_sum_or_avg, need_min, need_max, need_distinct)
    }

    #[must_use]
    pub const fn additive_accum(&self) -> AdditiveAggAccum {
        AdditiveAggAccum {
            count: self.count,
            sum: self.sum,
            num_count: self.num_count,
            overflowed: self.overflowed,
        }
    }

    pub fn push(&mut self, v: &Value) {
        if v.is_null() {
            return;
        }
        self.count += 1;
        if self.need_sum_or_avg {
            if let Some(d) = v.as_number() {
                if let Ok(next) = self.sum.checked_add(d) {
                    self.sum = next;
                    self.num_count += 1;
                } else {
                    self.overflowed = true;
                }
            }
        }
        if self.need_min {
            match &self.min {
                None => self.min = Some(v.clone()),
                Some(cur) if v.cmp_for_sort(cur).is_lt() => self.min = Some(v.clone()),
                _ => {}
            }
        }
        if self.need_max {
            match &self.max {
                None => self.max = Some(v.clone()),
                Some(cur) if v.cmp_for_sort(cur).is_gt() => self.max = Some(v.clone()),
                _ => {}
            }
        }
        if self.need_distinct && !self.distinct.contains(v) {
            self.distinct.insert(v.clone());
        }
    }

    pub fn merge(&mut self, other: &Self) {
        self.count += other.count;
        if self.need_sum_or_avg {
            if self.overflowed || other.overflowed {
                self.overflowed = true;
            } else if let Ok(next) = self.sum.checked_add(other.sum) {
                self.sum = next;
                self.num_count += other.num_count;
            } else {
                self.overflowed = true;
            }
        }
        if self.need_min {
            if let Some(ov) = &other.min {
                match &self.min {
                    None => self.min = Some(ov.clone()),
                    Some(cur) if ov.cmp_for_sort(cur).is_lt() => self.min = Some(ov.clone()),
                    _ => {}
                }
            }
        }
        if self.need_max {
            if let Some(ov) = &other.max {
                match &self.max {
                    None => self.max = Some(ov.clone()),
                    Some(cur) if ov.cmp_for_sort(cur).is_gt() => self.max = Some(ov.clone()),
                    _ => {}
                }
            }
        }
        if self.need_distinct {
            for v in &other.distinct {
                if !self.distinct.contains(v) {
                    self.distinct.insert(v.clone());
                }
            }
        }
    }

    #[must_use]
    pub fn finish(&self, kinds: &[AggKind]) -> Vec<AggResult> {
        kinds
            .iter()
            .map(|&kind| {
                let value = match kind {
                    AggKind::Count => Value::Number(Decimal::from_i64(self.count)),
                    AggKind::Sum => Value::Number(self.sum),
                    AggKind::Avg => {
                        if self.num_count == 0 {
                            Value::Null
                        } else {
                            match self.sum.div_rounded(Decimal::from_i64(self.num_count), 12) {
                                Ok(avg) => Value::Number(avg),
                                Err(_) => Value::Null,
                            }
                        }
                    }
                    AggKind::Min => self.min.clone().unwrap_or(Value::Null),
                    AggKind::Max => self.max.clone().unwrap_or(Value::Null),
                    AggKind::Distinct => {
                        Value::Number(Decimal::from_i64(self.distinct.len() as i64))
                    }
                };
                AggResult { kind, value }
            })
            .collect()
    }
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
