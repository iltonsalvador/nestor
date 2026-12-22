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

//! Motor de avaliação de formatação condicional (`0.4.0`).
//!
//! Resolve regras visuais sob demanda apenas para as células visíveis no `ViewportPlan`,
//! mantendo cache estatístico leve por `(FieldId, Option<parent_id>, respect_filter)` e
//! ASTs compilados de fórmulas condicionais invalidados incrementalmente.

use crate::ViewCache;
use nestor_core::{
    CellAddress, ColorRgba, ConditionalFormatId, ConditionalFormatRule, ConditionalRuleKind,
    DataBarFill, Decimal, Document, FieldId, Format, HighlightCondition, IconSetStyle,
    IconThreshold, NaiveDate, RecordId, RelativeDateKind, ThresholdValue, TypeId, UniqueScope,
    Value,
};
use nestor_formulas::{compile_canonical_expr, CompiledExpr, EvalValue, VisibilityScope};
use std::collections::HashMap;
use std::sync::Arc;

/// Barra de dados resolvida para pintura em uma célula.
#[derive(Clone, Debug, PartialEq)]
pub struct ConditionalDataBar {
    /// Posição relativa do eixo zero (`0.0` = esquerda, `1.0` = direita, `0..1` = valores mistos).
    pub zero_ratio: f32,
    /// Comprimento relativo a partir de `zero_ratio` (`> 0` à direita, `< 0` à esquerda).
    pub value_ratio: f32,
    pub fill: DataBarFill,
    pub color: ColorRgba,
    pub border_color: Option<ColorRgba>,
    pub show_value: bool,
}

/// Ícone vetorial resolvido para uma célula.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConditionalIcon {
    pub style: IconSetStyle,
    /// Nível de `0` (menor) até `style.level_count() - 1` (maior), já ajustado por `reverse_order`.
    pub level: usize,
    pub show_icon_only: bool,
}

/// Resultado visual agregado de todas as regras condicionais aplicáveis a uma célula.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ConditionalVisual {
    pub style_overlay: Format,
    pub color_scale_bg: Option<ColorRgba>,
    pub auto_foreground: Option<ColorRgba>,
    pub data_bar: Option<ConditionalDataBar>,
    pub icon: Option<ConditionalIcon>,
}

impl ConditionalVisual {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.style_overlay.is_empty()
            && self.color_scale_bg.is_none()
            && self.data_bar.is_none()
            && self.icon.is_none()
    }
}

/// Chave do cache estatístico: `(coluna, pai_se_within_parent, respeita_filtro)`.
type StatsKey = (FieldId, Option<RecordId>, bool);

#[derive(Clone, Debug, Default)]
struct ColumnDistStats {
    min: Option<f64>,
    max: Option<f64>,
    sum: f64,
    count_num: usize,
    sorted_nums: Option<Vec<f64>>,
    value_counts: Option<HashMap<String, usize>>,
}

impl ColumnDistStats {
    fn average(&self) -> Option<f64> {
        if self.count_num == 0 {
            None
        } else {
            Some(self.sum / (self.count_num as f64))
        }
    }

    fn percentile(&self, p_0_to_100: f64) -> Option<f64> {
        let nums = self.sorted_nums.as_deref()?;
        if nums.is_empty() {
            return None;
        }
        if nums.len() == 1 {
            return Some(nums[0]);
        }
        let p = p_0_to_100.clamp(0.0, 100.0) / 100.0;
        let idx = p * ((nums.len() - 1) as f64);
        let lo = idx.floor() as usize;
        let hi = idx.ceil() as usize;
        if lo == hi {
            Some(nums[lo])
        } else {
            let frac = idx - (lo as f64);
            Some(nums[lo] + (nums[hi] - nums[lo]) * frac)
        }
    }

    fn top_n_cutoff(&self, n: u32) -> Option<f64> {
        let nums = self.sorted_nums.as_deref()?;
        let n = (n as usize).max(1);
        if nums.is_empty() {
            return None;
        }
        if n >= nums.len() {
            return Some(nums[0]);
        }
        Some(nums[nums.len() - n])
    }

    fn bottom_n_cutoff(&self, n: u32) -> Option<f64> {
        let nums = self.sorted_nums.as_deref()?;
        let n = (n as usize).max(1);
        if nums.is_empty() {
            return None;
        }
        if n >= nums.len() {
            return Some(nums[nums.len() - 1]);
        }
        Some(nums[n - 1])
    }
}

/// Cache incremental de estatísticas e fórmulas compiladas de formatação condicional.
#[derive(Clone, Debug, Default)]
pub struct ConditionalCache {
    stats: HashMap<StatsKey, ColumnDistStats>,
    compiled_formulas: HashMap<(ConditionalFormatId, TypeId, String), Arc<CompiledExpr>>,
}

impl ConditionalCache {
    pub fn clear_all(&mut self) {
        self.stats.clear();
        self.compiled_formulas.clear();
    }

    pub fn clear_stats(&mut self) {
        self.stats.clear();
    }

    pub fn invalidate_fields(&mut self, fields: &[FieldId]) {
        if fields.is_empty() {
            return;
        }
        self.stats.retain(|(fid, _, _), _| !fields.contains(fid));
    }

    fn get_or_compile_formula(
        &mut self,
        rule_id: ConditionalFormatId,
        type_id: TypeId,
        canon: &str,
        doc: &Document,
    ) -> Arc<CompiledExpr> {
        let key = (rule_id, type_id, canon.to_string());
        if let Some(expr) = self.compiled_formulas.get(&key) {
            return Arc::clone(expr);
        }
        let expr = Arc::new(compile_canonical_expr(canon, type_id, &doc.schema));
        self.compiled_formulas.insert(key, Arc::clone(&expr));
        expr
    }
}

/// Avalia todas as regras condicionais ativas para uma célula, usando a data atual em UTC.
#[must_use]
pub fn evaluate_cell_conditional(
    doc: &Document,
    cache: &ViewCache,
    addr: CellAddress,
    is_en: bool,
) -> Option<ConditionalVisual> {
    let today = current_utc_date();
    evaluate_cell_conditional_at(doc, cache, addr, is_en, today)
}

/// Avalia todas as regras condicionais ativas para uma célula com data de referência injetável (para testes determinísticos).
#[must_use]
pub fn evaluate_cell_conditional_at(
    doc: &Document,
    cache: &ViewCache,
    addr: CellAddress,
    is_en: bool,
    today: NaiveDate,
) -> Option<ConditionalVisual> {
    if doc.schema.conditional_formats.is_empty() {
        return None;
    }

    let has_any = doc
        .schema
        .conditional_formats
        .iter()
        .any(|r| r.enabled && r.field_id == addr.field_id);
    if !has_any {
        return None;
    }

    let rec = doc.record(addr.record_id)?;
    let (field_type_id, field_def) = doc.schema.find_field(addr.field_id)?;
    let is_calc = field_def.is_calculated();
    let has_override = !doc.cell_overrides.is_empty() && doc.cell_overrides.contains_key(&addr);

    let eval_val = if is_calc || has_override {
        cache.eval_cache.eval_cell(doc, cache, addr, is_en)
    } else {
        EvalValue::from_core_value(doc.cell_value(addr))
    };

    let mut out = ConditionalVisual::default();
    let parent_id = rec.parent.map(|(pid, _)| pid);

    for rule in &doc.schema.conditional_formats {
        if !rule.enabled || rule.field_id != addr.field_id {
            continue;
        }
        let matched = match &rule.kind {
            ConditionalRuleKind::Highlight { condition, style } => {
                let m = matches_highlight_condition(
                    doc,
                    cache,
                    rule,
                    condition,
                    addr,
                    field_type_id,
                    parent_id,
                    &eval_val,
                    is_en,
                    today,
                );
                if m {
                    out.style_overlay = out.style_overlay.over(style);
                }
                m
            }
            ConditionalRuleKind::ColorScale { min, mid, max } => {
                if let Some(num) = eval_value_to_f64(&eval_val) {
                    let stats = get_or_compute_stats(doc, cache, rule, parent_id, is_en);
                    if let Some(bg) = evaluate_color_scale(num, &stats, min, mid.as_ref(), max) {
                        if out.color_scale_bg.is_none() {
                            out.color_scale_bg = Some(bg);
                            out.auto_foreground = Some(contrast_foreground(bg));
                        }
                        true
                    } else {
                        false
                    }
                } else {
                    false
                }
            }
            ConditionalRuleKind::DataBar {
                min,
                max,
                fill,
                color,
                negative_color,
                border_color,
                show_value,
            } => {
                let ignored = doc
                    .cell_formats
                    .get(&addr)
                    .and_then(|f| f.ignore_data_bar)
                    .unwrap_or(false);
                if ignored {
                    false
                } else if let Some(num) = eval_value_to_f64(&eval_val) {
                    let stats = get_or_compute_stats(doc, cache, rule, parent_id, is_en);
                    if let Some(bar) = evaluate_data_bar(
                        num,
                        &stats,
                        min,
                        max,
                        *fill,
                        *color,
                        *negative_color,
                        *border_color,
                        *show_value,
                    ) {
                        if out.data_bar.is_none() {
                            out.data_bar = Some(bar);
                        }
                        true
                    } else {
                        false
                    }
                } else {
                    false
                }
            }
            ConditionalRuleKind::IconSet {
                style,
                thresholds,
                reverse_order,
                show_icon_only,
            } => {
                if let Some(num) = eval_value_to_f64(&eval_val) {
                    let stats = get_or_compute_stats(doc, cache, rule, parent_id, is_en);
                    if let Some(level) =
                        evaluate_icon_set(num, &stats, *style, thresholds, *reverse_order)
                    {
                        if out.icon.is_none() {
                            out.icon = Some(ConditionalIcon {
                                style: *style,
                                level,
                                show_icon_only: *show_icon_only,
                            });
                        }
                        true
                    } else {
                        false
                    }
                } else {
                    false
                }
            }
        };

        if matched && rule.stop_if_true {
            break;
        }
    }

    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

#[allow(clippy::too_many_arguments)]
fn matches_highlight_condition(
    doc: &Document,
    cache: &ViewCache,
    rule: &ConditionalFormatRule,
    cond: &HighlightCondition,
    addr: CellAddress,
    type_id: TypeId,
    parent_id: Option<RecordId>,
    val: &EvalValue,
    is_en: bool,
    today: NaiveDate,
) -> bool {
    match cond {
        HighlightCondition::IsBlank => {
            matches!(val, EvalValue::Null)
                || matches!(val, EvalValue::Text(s) if s.trim().is_empty())
        }
        HighlightCondition::IsNotBlank => {
            !matches!(val, EvalValue::Null)
                && !matches!(val, EvalValue::Text(s) if s.trim().is_empty())
        }
        HighlightCondition::IsError => {
            matches!(val, EvalValue::Error(_))
                || matches!(doc.cell_value(addr), Value::Invalid { .. })
        }
        HighlightCondition::GreaterThan(raw) => compare_eval_with_raw(val, raw, today)
            .is_some_and(|ord| ord == std::cmp::Ordering::Greater),
        HighlightCondition::GreaterOrEqual(raw) => compare_eval_with_raw(val, raw, today)
            .is_some_and(|ord| ord != std::cmp::Ordering::Less),
        HighlightCondition::LessThan(raw) => compare_eval_with_raw(val, raw, today)
            .is_some_and(|ord| ord == std::cmp::Ordering::Less),
        HighlightCondition::LessOrEqual(raw) => compare_eval_with_raw(val, raw, today)
            .is_some_and(|ord| ord != std::cmp::Ordering::Greater),
        HighlightCondition::Equal(raw) => {
            if let Some(ord) = compare_eval_with_raw(val, raw, today) {
                ord == std::cmp::Ordering::Equal
            } else {
                eval_value_text_for_match(val).eq_ignore_ascii_case(raw.trim())
            }
        }
        HighlightCondition::NotEqual(raw) => {
            if matches!(val, EvalValue::Null | EvalValue::Error(_)) {
                return false;
            }
            if let Some(ord) = compare_eval_with_raw(val, raw, today) {
                ord != std::cmp::Ordering::Equal
            } else {
                !eval_value_text_for_match(val).eq_ignore_ascii_case(raw.trim())
            }
        }
        HighlightCondition::Between { min, max } => {
            let (lo, hi) = ordered_raw_pair(min, max, today);
            compare_eval_with_raw(val, lo, today).is_some_and(|ord| ord != std::cmp::Ordering::Less)
                && compare_eval_with_raw(val, hi, today)
                    .is_some_and(|ord| ord != std::cmp::Ordering::Greater)
        }
        HighlightCondition::NotBetween { min, max } => {
            if matches!(val, EvalValue::Null | EvalValue::Error(_)) {
                return false;
            }
            let (lo, hi) = ordered_raw_pair(min, max, today);
            compare_eval_with_raw(val, lo, today).is_some_and(|ord| ord == std::cmp::Ordering::Less)
                || compare_eval_with_raw(val, hi, today)
                    .is_some_and(|ord| ord == std::cmp::Ordering::Greater)
        }
        HighlightCondition::Contains(needle) => {
            let n = needle.to_lowercase();
            !n.is_empty()
                && !matches!(val, EvalValue::Null | EvalValue::Error(_))
                && eval_value_text_for_match(val).to_lowercase().contains(&n)
        }
        HighlightCondition::NotContains(needle) => {
            let n = needle.to_lowercase();
            !n.is_empty()
                && !matches!(val, EvalValue::Null | EvalValue::Error(_))
                && !eval_value_text_for_match(val).to_lowercase().contains(&n)
        }
        HighlightCondition::StartsWith(prefix) => {
            let p = prefix.to_lowercase();
            !p.is_empty()
                && !matches!(val, EvalValue::Null | EvalValue::Error(_))
                && eval_value_text_for_match(val)
                    .to_lowercase()
                    .starts_with(&p)
        }
        HighlightCondition::EndsWith(suffix) => {
            let s = suffix.to_lowercase();
            !s.is_empty()
                && !matches!(val, EvalValue::Null | EvalValue::Error(_))
                && eval_value_text_for_match(val).to_lowercase().ends_with(&s)
        }
        HighlightCondition::DateRelative(kind) => eval_value_date(val).is_some_and(|d| {
            let d_days = d.to_epoch_days();
            let t_days = today.to_epoch_days();
            match kind {
                RelativeDateKind::Today => d_days == t_days,
                RelativeDateKind::Yesterday => d_days == t_days - 1,
                RelativeDateKind::Tomorrow => d_days == t_days + 1,
                RelativeDateKind::Last7Days => d_days <= t_days && d_days >= t_days - 6,
                RelativeDateKind::ThisMonth => d.year == today.year && d.month == today.month,
                RelativeDateKind::LastMonth => {
                    let (ly, lm) = if today.month == 1 {
                        (today.year - 1, 12)
                    } else {
                        (today.year, today.month - 1)
                    };
                    d.year == ly && d.month == lm
                }
                RelativeDateKind::Overdue => d_days < t_days,
            }
        }),
        HighlightCondition::AboveAverage => {
            let Some(num) = eval_value_to_f64(val) else {
                return false;
            };
            let stats = get_or_compute_stats(doc, cache, rule, parent_id, is_en);
            stats.average().is_some_and(|avg| num > avg)
        }
        HighlightCondition::BelowAverage => {
            let Some(num) = eval_value_to_f64(val) else {
                return false;
            };
            let stats = get_or_compute_stats(doc, cache, rule, parent_id, is_en);
            stats.average().is_some_and(|avg| num < avg)
        }
        HighlightCondition::TopN(n) => {
            let Some(num) = eval_value_to_f64(val) else {
                return false;
            };
            let stats = get_or_compute_stats(doc, cache, rule, parent_id, is_en);
            stats.top_n_cutoff(*n).is_some_and(|cut| num >= cut)
        }
        HighlightCondition::BottomN(n) => {
            let Some(num) = eval_value_to_f64(val) else {
                return false;
            };
            let stats = get_or_compute_stats(doc, cache, rule, parent_id, is_en);
            stats.bottom_n_cutoff(*n).is_some_and(|cut| num <= cut)
        }
        HighlightCondition::TopPercent(pct) => {
            let Some(num) = eval_value_to_f64(val) else {
                return false;
            };
            let stats = get_or_compute_stats(doc, cache, rule, parent_id, is_en);
            let count = ((stats.count_num as f64) * (f64::from((*pct).clamp(1, 100)) / 100.0))
                .ceil()
                .max(1.0) as u32;
            stats.top_n_cutoff(count).is_some_and(|cut| num >= cut)
        }
        HighlightCondition::BottomPercent(pct) => {
            let Some(num) = eval_value_to_f64(val) else {
                return false;
            };
            let stats = get_or_compute_stats(doc, cache, rule, parent_id, is_en);
            let count = ((stats.count_num as f64) * (f64::from((*pct).clamp(1, 100)) / 100.0))
                .ceil()
                .max(1.0) as u32;
            stats.bottom_n_cutoff(count).is_some_and(|cut| num <= cut)
        }
        HighlightCondition::Duplicate => {
            let Some(key) = normalized_dup_key(val) else {
                return false;
            };
            let stats = get_or_compute_stats(doc, cache, rule, parent_id, is_en);
            stats
                .value_counts
                .as_ref()
                .and_then(|m| m.get(&key))
                .is_some_and(|&cnt| cnt > 1)
        }
        HighlightCondition::Unique => {
            let Some(key) = normalized_dup_key(val) else {
                return false;
            };
            let stats = get_or_compute_stats(doc, cache, rule, parent_id, is_en);
            stats
                .value_counts
                .as_ref()
                .and_then(|m| m.get(&key))
                .is_some_and(|&cnt| cnt == 1)
        }
        HighlightCondition::Formula(canon) => {
            if canon.trim().is_empty() {
                return false;
            }
            let expr = {
                let mut guard = cache
                    .conditional_cache
                    .write()
                    .unwrap_or_else(|e| e.into_inner());
                guard.get_or_compile_formula(rule.id, type_id, canon, doc)
            };
            let res = cache
                .eval_cache
                .eval_compiled_expr(doc, cache, addr.record_id, &expr, is_en);
            match res {
                EvalValue::Boolean(b) => b,
                EvalValue::Number(d) => !d.is_zero(),
                _ => false,
            }
        }
    }
}

fn ordered_raw_pair<'a>(a: &'a str, b: &'a str, today: NaiveDate) -> (&'a str, &'a str) {
    let year = today.year;
    if let (Ok(da), Ok(db)) = (Decimal::parse_user_input(a), Decimal::parse_user_input(b)) {
        if da > db {
            return (b, a);
        }
    } else if let (Ok(na), Ok(nb)) = (
        NaiveDate::parse_user_input(a, year),
        NaiveDate::parse_user_input(b, year),
    ) {
        if na > nb {
            return (b, a);
        }
    }
    (a, b)
}

fn compare_eval_with_raw(
    val: &EvalValue,
    raw: &str,
    today: NaiveDate,
) -> Option<std::cmp::Ordering> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    match val {
        EvalValue::Number(d) => {
            let rhs = Decimal::parse_canonical(trimmed)
                .or_else(|_| Decimal::parse_user_input(trimmed))
                .ok()?;
            Some(d.cmp(&rhs))
        }
        EvalValue::Date(d) => {
            let rhs = NaiveDate::parse_iso(trimmed)
                .or_else(|_| NaiveDate::parse_user_input(trimmed, today.year))
                .ok()?;
            Some(d.cmp(&rhs))
        }
        EvalValue::DateTime { date, .. } => {
            let rhs = NaiveDate::parse_iso(trimmed)
                .or_else(|_| NaiveDate::parse_user_input(trimmed, today.year))
                .ok()?;
            Some(date.cmp(&rhs))
        }
        EvalValue::Time(secs) => {
            let rhs = nestor_core::parse_time_seconds(trimmed)?;
            Some(secs.cmp(&rhs))
        }
        EvalValue::Duration(secs) => {
            let rhs = nestor_core::parse_duration_seconds(trimmed)?;
            Some(secs.cmp(&rhs))
        }
        EvalValue::Boolean(b) => {
            let low = trimmed.to_lowercase();
            let rhs = match low.as_str() {
                "true" | "verdadeiro" | "sim" | "yes" | "1" => true,
                "false" | "falso" | "não" | "nao" | "no" | "0" => false,
                _ => return None,
            };
            Some(b.cmp(&rhs))
        }
        EvalValue::Text(s) => Some(s.to_lowercase().cmp(&trimmed.to_lowercase())),
        EvalValue::Null | EvalValue::Error(_) | EvalValue::List(_) => None,
    }
}

fn eval_value_text_for_match(val: &EvalValue) -> String {
    match val {
        EvalValue::Text(s) => s.clone(),
        EvalValue::Number(d) => d.to_string_canonical(),
        EvalValue::Date(d) => d.format_iso(),
        EvalValue::Time(s) => nestor_core::format_time_hms(*s),
        EvalValue::DateTime { date, seconds } => {
            format!(
                "{} {}",
                date.format_iso(),
                nestor_core::format_time_hms(*seconds)
            )
        }
        EvalValue::Duration(s) => nestor_core::format_duration_hms(*s),
        EvalValue::Boolean(b) => if *b { "true" } else { "false" }.to_string(),
        EvalValue::Null | EvalValue::Error(_) | EvalValue::List(_) => String::new(),
    }
}

fn eval_value_date(val: &EvalValue) -> Option<NaiveDate> {
    match val {
        EvalValue::Date(d) | EvalValue::DateTime { date: d, .. } => Some(*d),
        _ => None,
    }
}

fn eval_value_to_f64(val: &EvalValue) -> Option<f64> {
    match val {
        EvalValue::Number(d) => Some(d.to_f64()),
        EvalValue::Date(d) => Some(d.to_epoch_days() as f64),
        EvalValue::Time(s) => Some(f64::from(*s)),
        EvalValue::DateTime { date, seconds } => {
            Some((date.to_epoch_days() as f64) * 86_400.0 + f64::from(*seconds))
        }
        EvalValue::Duration(s) => Some(*s as f64),
        _ => None,
    }
}

fn normalized_dup_key(val: &EvalValue) -> Option<String> {
    match val {
        EvalValue::Null | EvalValue::Error(_) | EvalValue::List(_) => None,
        EvalValue::Text(s) => {
            let t = s.trim();
            if t.is_empty() {
                None
            } else {
                Some(t.to_lowercase())
            }
        }
        other => Some(eval_value_text_for_match(other)),
    }
}

fn get_or_compute_stats(
    doc: &Document,
    cache: &ViewCache,
    rule: &ConditionalFormatRule,
    parent_id: Option<RecordId>,
    is_en: bool,
) -> ColumnDistStats {
    let scope_parent = match rule.scope {
        UniqueScope::Block => None,
        UniqueScope::WithinParent => parent_id,
    };
    let key: StatsKey = (rule.field_id, scope_parent, rule.respect_filter);

    let need_sorted = doc
        .schema
        .conditional_formats
        .iter()
        .any(|r| r.enabled && r.field_id == rule.field_id && r.needs_sorted_numbers());
    let need_freqs = doc
        .schema
        .conditional_formats
        .iter()
        .any(|r| r.enabled && r.field_id == rule.field_id && r.needs_value_frequencies());

    {
        let guard = cache
            .conditional_cache
            .read()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(existing) = guard.stats.get(&key) {
            let has_sorted = !need_sorted || existing.sorted_nums.is_some();
            let has_freqs = !need_freqs || existing.value_counts.is_some();
            if has_sorted && has_freqs {
                return existing.clone();
            }
        }
    }

    let computed = compute_stats(
        doc,
        cache,
        rule.field_id,
        scope_parent,
        rule.respect_filter,
        need_sorted,
        need_freqs,
        is_en,
    );

    let mut guard = cache
        .conditional_cache
        .write()
        .unwrap_or_else(|e| e.into_inner());
    guard.stats.insert(key, computed.clone());
    computed
}

#[allow(clippy::too_many_arguments)]
fn compute_stats(
    doc: &Document,
    cache: &ViewCache,
    field_id: FieldId,
    scope_parent: Option<RecordId>,
    respect_filter: bool,
    need_sorted: bool,
    need_freqs: bool,
    is_en: bool,
) -> ColumnDistStats {
    let Some((target_tid, field_def)) = doc.schema.find_field(field_id) else {
        return ColumnDistStats::default();
    };
    let is_calc = field_def.is_calculated();
    let no_overrides = doc.cell_overrides.is_empty();

    let mut record_ids = Vec::new();
    if let Some(pid) = scope_parent {
        if let Some((_, list_fid)) = doc.schema.parent_of_type(target_tid) {
            let children = if respect_filter {
                cache.children_for(doc, pid, list_fid)
            } else {
                doc.record(pid).map_or(&[][..], |r| r.children(list_fid))
            };
            record_ids.extend_from_slice(children);
        }
    } else if respect_filter {
        collect_visible_records_of_type(doc, cache, target_tid, &mut record_ids);
    } else {
        for rec in doc.iter_records() {
            if rec.type_id == target_tid {
                record_ids.push(rec.id);
            }
        }
    }

    let mut min: Option<f64> = None;
    let mut max: Option<f64> = None;
    let mut sum = 0.0_f64;
    let mut count_num = 0usize;
    let mut nums = if need_sorted {
        Some(Vec::with_capacity(record_ids.len()))
    } else {
        None
    };
    let mut counts: Option<HashMap<String, usize>> = if need_freqs {
        Some(HashMap::new())
    } else {
        None
    };

    for rid in record_ids {
        let addr = CellAddress::new(rid, field_id);
        let eval_val = if is_calc || (!no_overrides && doc.cell_overrides.contains_key(&addr)) {
            cache.eval_cache.eval_cell(doc, cache, addr, is_en)
        } else {
            EvalValue::from_core_value(doc.cell_value(addr))
        };

        if let Some(v) = eval_value_to_f64(&eval_val) {
            if v.is_finite() {
                min = Some(min.map_or(v, |m| m.min(v)));
                max = Some(max.map_or(v, |m| m.max(v)));
                sum += v;
                count_num += 1;
                if let Some(ref mut vec) = nums {
                    vec.push(v);
                }
            }
        }
        if let Some(ref mut map) = counts {
            if let Some(k) = normalized_dup_key(&eval_val) {
                *map.entry(k).or_insert(0) += 1;
            }
        }
    }

    if let Some(ref mut vec) = nums {
        vec.sort_by(|a, b| a.total_cmp(b));
    }

    ColumnDistStats {
        min,
        max,
        sum,
        count_num,
        sorted_nums: nums,
        value_counts: counts,
    }
}

fn collect_visible_records_of_type(
    doc: &Document,
    cache: &ViewCache,
    target_tid: TypeId,
    out: &mut Vec<RecordId>,
) {
    if target_tid == doc.schema.root_type {
        out.extend_from_slice(cache.visible_roots(doc));
        return;
    }
    // Caminho de campos List da raiz até `target_tid`.
    let mut path = Vec::new();
    let mut cur = target_tid;
    let mut guard = 0usize;
    while cur != doc.schema.root_type {
        let Some((parent_tid, list_fid)) = doc.schema.parent_of_type(cur) else {
            return;
        };
        path.push(list_fid);
        cur = parent_tid;
        guard += 1;
        if guard > doc.schema.types.len() + 1 {
            return;
        }
    }
    path.reverse();

    let mut frontier: Vec<RecordId> = cache.visible_roots(doc).to_vec();
    let mut next = Vec::new();
    for list_fid in path {
        next.clear();
        for &pid in &frontier {
            next.extend_from_slice(cache.children_for(doc, pid, list_fid));
        }
        std::mem::swap(&mut frontier, &mut next);
    }
    out.extend(frontier);
}

fn resolve_threshold(th: &ThresholdValue, stats: &ColumnDistStats) -> Option<f64> {
    match th {
        ThresholdValue::AutoMin => stats.min,
        ThresholdValue::AutoMax => stats.max,
        ThresholdValue::Number(d) => Some(d.to_f64()),
        ThresholdValue::Percent(p) => {
            let lo = stats.min?;
            let hi = stats.max?;
            let pct = p.to_f64().clamp(0.0, 100.0) / 100.0;
            Some(lo + (hi - lo) * pct)
        }
        ThresholdValue::Percentile(p) => stats.percentile(p.to_f64()),
    }
}

fn evaluate_color_scale(
    num: f64,
    stats: &ColumnDistStats,
    min_stop: &nestor_core::ColorScaleStop,
    mid_stop: Option<&nestor_core::ColorScaleStop>,
    max_stop: &nestor_core::ColorScaleStop,
) -> Option<ColorRgba> {
    let lo = resolve_threshold(&min_stop.value, stats)?;
    let hi = resolve_threshold(&max_stop.value, stats)?;
    if !lo.is_finite() || !hi.is_finite() {
        return None;
    }
    if (hi - lo).abs() < f64::EPSILON {
        return Some(mid_stop.map_or(min_stop.color, |m| m.color));
    }

    if let Some(mid) = mid_stop {
        let mv = resolve_threshold(&mid.value, stats).unwrap_or((lo + hi) * 0.5);
        if num <= mv {
            let denom = (mv - lo).max(f64::EPSILON);
            let t = ((num - lo) / denom).clamp(0.0, 1.0) as f32;
            Some(interpolate_color(min_stop.color, mid.color, t))
        } else {
            let denom = (hi - mv).max(f64::EPSILON);
            let t = ((num - mv) / denom).clamp(0.0, 1.0) as f32;
            Some(interpolate_color(mid.color, max_stop.color, t))
        }
    } else {
        let t = ((num - lo) / (hi - lo)).clamp(0.0, 1.0) as f32;
        Some(interpolate_color(min_stop.color, max_stop.color, t))
    }
}

/// Calcula a fração proporcional (`0.0..=1.0`) de `value` dentro da faixa `[min, max]`.
///
/// Regras de borda: `< min` -> `0.0`, `> max` -> `1.0`, `min >= max` ou não finito -> `0.0`.
#[must_use]
pub fn compute_fill_ratio(value: f64, min: f64, max: f64) -> f32 {
    if !value.is_finite() || !min.is_finite() || !max.is_finite() {
        return 0.0;
    }
    let span = max - min;
    if span <= f64::EPSILON {
        return 0.0;
    }
    ((value.clamp(min, max) - min) / span).clamp(0.0, 1.0) as f32
}

#[allow(clippy::too_many_arguments)]
fn evaluate_data_bar(
    num: f64,
    stats: &ColumnDistStats,
    min_th: &ThresholdValue,
    max_th: &ThresholdValue,
    fill: DataBarFill,
    color: ColorRgba,
    negative_color: Option<ColorRgba>,
    border_color: Option<ColorRgba>,
    show_value: bool,
) -> Option<ConditionalDataBar> {
    let lo_raw = resolve_threshold(min_th, stats)?;
    let hi_raw = resolve_threshold(max_th, stats)?;
    if !lo_raw.is_finite() || !hi_raw.is_finite() {
        return None;
    }
    // Faixa explícita não-negativa (ex.: 0..200 ou 100..200): calcula fração direta `[lo_raw..hi_raw]`.
    let explicit_non_neg_range = !matches!(min_th, ThresholdValue::AutoMin) && lo_raw >= 0.0;
    if explicit_non_neg_range {
        let ratio = compute_fill_ratio(num, lo_raw, hi_raw);
        return Some(ConditionalDataBar {
            zero_ratio: 0.0,
            value_ratio: ratio,
            fill,
            color,
            border_color,
            show_value,
        });
    }

    // Para barras automáticas estilo Excel, incluímos o eixo 0 quando há valores negativos/positivos.
    let lo = lo_raw.min(0.0);
    let hi = hi_raw.max(0.0);
    let span = hi - lo;
    if span.abs() < f64::EPSILON {
        return Some(ConditionalDataBar {
            zero_ratio: 0.0,
            value_ratio: 0.0,
            fill,
            color,
            border_color,
            show_value,
        });
    }

    let zero_ratio = ((0.0 - lo) / span).clamp(0.0, 1.0) as f32;
    let clamped = num.clamp(lo, hi);
    let value_ratio = (clamped / span) as f32;
    let bar_color = if clamped < 0.0 {
        negative_color.unwrap_or(ColorRgba::new(220, 68, 68, 255))
    } else {
        color
    };

    Some(ConditionalDataBar {
        zero_ratio,
        value_ratio,
        fill,
        color: bar_color,
        border_color,
        show_value,
    })
}

fn evaluate_icon_set(
    num: f64,
    stats: &ColumnDistStats,
    style: IconSetStyle,
    thresholds: &[IconThreshold],
    reverse_order: bool,
) -> Option<usize> {
    let levels = style.level_count();
    let needed = levels.saturating_sub(1);
    let mut level = 0usize;
    for (idx, th) in thresholds.iter().take(needed).enumerate() {
        let cut = resolve_threshold(&th.value, stats)?;
        let passes = if th.inclusive { num >= cut } else { num > cut };
        if passes {
            level = idx + 1;
        }
    }
    if reverse_order {
        level = (levels - 1).saturating_sub(level);
    }
    Some(level)
}

/// Interpolação linear suave entre duas cores RGBA.
#[must_use]
pub fn interpolate_color(a: ColorRgba, b: ColorRgba, t: f32) -> ColorRgba {
    let t = t.clamp(0.0, 1.0);
    let lerp = |u: u8, v: u8| -> u8 {
        (f32::from(u) + (f32::from(v) - f32::from(u)) * t)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    ColorRgba::new(
        lerp(a.0[0], b.0[0]),
        lerp(a.0[1], b.0[1]),
        lerp(a.0[2], b.0[2]),
        lerp(a.0[3], b.0[3]),
    )
}

/// Escolhe cor de texto de alto contraste (preto ou branco) sobre um fundo dado (WCAG).
#[must_use]
pub fn contrast_foreground(bg: ColorRgba) -> ColorRgba {
    let lin = |c: u8| -> f32 {
        let s = f32::from(c) / 255.0;
        if s <= 0.03928 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    };
    let lum = 0.2126 * lin(bg.0[0]) + 0.7152 * lin(bg.0[1]) + 0.0722 * lin(bg.0[2]);
    if lum > 0.42 {
        ColorRgba::new(24, 24, 27, 255)
    } else {
        ColorRgba::new(255, 255, 255, 255)
    }
}

fn current_utc_date() -> NaiveDate {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let days = secs.div_euclid(86_400);
    NaiveDate::from_epoch_days(days).unwrap_or_else(|_| NaiveDate::from_ymd(2026, 1, 1).unwrap())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ViewState;
    use nestor_core::synthetic::build_demo_document;
    use nestor_core::{ColorScaleStop, DataOp, FormatOp, Operation, UndoHistory};
    use nestor_formulas::{compile_user_formula, DependencyGraph, FormulaLocale};

    #[test]
    fn conditional_highlight_color_scale_data_bar_icons_and_within_parent_scope() {
        let (mut doc, ids) = build_demo_document();
        let mut hist = UndoHistory::new();
        let view = ViewState::new();

        // Itens: vamos colocar valores conhecidos nos filhos do Pedido 0 e Pedido 1
        let root0 = doc.root_records[0];
        let root1 = doc.root_records[1];
        let items0 = doc.record(root0).unwrap().children(ids.ped_itens).to_vec();
        let items1 = doc.record(root1).unwrap().children(ids.ped_itens).to_vec();
        assert!(items0.len() >= 2);
        assert!(!items1.is_empty());

        // Pedido 0: Unitário = 10 e 100
        hist.apply(
            &mut doc,
            Operation::Data(DataOp::SetCellValue {
                address: CellAddress::new(items0[0], ids.item_unit),
                value: Value::Number(Decimal::from_i64(10)),
            }),
            "set 10",
        )
        .unwrap();
        hist.apply(
            &mut doc,
            Operation::Data(DataOp::SetCellValue {
                address: CellAddress::new(items0[1], ids.item_unit),
                value: Value::Number(Decimal::from_i64(100)),
            }),
            "set 100",
        )
        .unwrap();
        // Pedido 1: Unitário = 1000
        hist.apply(
            &mut doc,
            Operation::Data(DataOp::SetCellValue {
                address: CellAddress::new(items1[0], ids.item_unit),
                value: Value::Number(Decimal::from_i64(1000)),
            }),
            "set 1000",
        )
        .unwrap();

        // Regra 1: Escala de cores WithinParent no Unitário
        let mut cs_rule = ConditionalFormatRule::new(
            ids.item_unit,
            ConditionalRuleKind::ColorScale {
                min: ColorScaleStop {
                    value: ThresholdValue::AutoMin,
                    color: ColorRgba::new(248, 105, 107, 255),
                },
                mid: Some(ColorScaleStop {
                    value: ThresholdValue::Percent(Decimal::from_i64(50)),
                    color: ColorRgba::new(255, 235, 132, 255),
                }),
                max: ColorScaleStop {
                    value: ThresholdValue::AutoMax,
                    color: ColorRgba::new(99, 190, 123, 255),
                },
            },
        );
        cs_rule.scope = UniqueScope::WithinParent;

        // Regra 2: Semáforos 3 níveis no Unitário (WithinParent)
        let mut icon_rule = ConditionalFormatRule::new(
            ids.item_unit,
            ConditionalRuleKind::IconSet {
                style: IconSetStyle::TrafficLights3,
                thresholds: IconSetStyle::TrafficLights3.default_thresholds(),
                reverse_order: false,
                show_icon_only: false,
            },
        );
        icon_rule.scope = UniqueScope::WithinParent;

        // Regra 3: Barra de dados no Unitário (WithinParent)
        let mut bar_rule = ConditionalFormatRule::new(
            ids.item_unit,
            ConditionalRuleKind::DataBar {
                min: ThresholdValue::AutoMin,
                max: ThresholdValue::AutoMax,
                fill: DataBarFill::Gradient,
                color: ColorRgba::new(99, 142, 198, 255),
                negative_color: None,
                border_color: None,
                show_value: true,
            },
        );
        bar_rule.scope = UniqueScope::WithinParent;

        hist.apply(
            &mut doc,
            Operation::Format(FormatOp::SetConditionalFormats {
                rules: vec![cs_rule, icon_rule, bar_rule],
            }),
            "cf",
        )
        .unwrap();

        let cache = ViewCache::build(&doc, &view);
        let today = NaiveDate::from_ymd(2026, 12, 20).unwrap();

        // Em Pedido 0, 100 é o MÁXIMO dentro do pai (mesmo havendo 1000 no Pedido 1!)
        let v_max = evaluate_cell_conditional_at(
            &doc,
            &cache,
            CellAddress::new(items0[1], ids.item_unit),
            false,
            today,
        )
        .unwrap();
        assert_eq!(
            v_max.color_scale_bg,
            Some(ColorRgba::new(99, 190, 123, 255))
        );
        assert_eq!(v_max.icon.as_ref().map(|i| i.level), Some(2));
        assert!(v_max.data_bar.as_ref().unwrap().value_ratio > 0.99);

        let v_min = evaluate_cell_conditional_at(
            &doc,
            &cache,
            CellAddress::new(items0[0], ids.item_unit),
            false,
            today,
        )
        .unwrap();
        assert_eq!(
            v_min.color_scale_bg,
            Some(ColorRgba::new(248, 105, 107, 255))
        );
        assert_eq!(v_min.icon.as_ref().map(|i| i.level), Some(0));
    }

    #[test]
    fn conditional_custom_formula_and_stop_if_true() {
        let (mut doc, ids) = build_demo_document();
        let mut hist = UndoHistory::new();
        let view = ViewState::new();

        let root0 = doc.root_records[0];
        let item0 = doc.record(root0).unwrap().children(ids.ped_itens)[0];
        hist.apply(
            &mut doc,
            Operation::Data(DataOp::SetCellValue {
                address: CellAddress::new(item0, ids.item_qtde),
                value: Value::Number(Decimal::from_i64(10)),
            }),
            "q=10",
        )
        .unwrap();
        hist.apply(
            &mut doc,
            Operation::Data(DataOp::SetCellValue {
                address: CellAddress::new(item0, ids.item_unit),
                value: Value::Number(Decimal::from_i64(50)),
            }),
            "u=50",
        )
        .unwrap();

        let dag = DependencyGraph::from_schema(&doc.schema);
        let comp = compile_user_formula(
            "=[Qtde] * [Unitário] >= 500",
            ids.item_type,
            None,
            &doc.schema,
            &dag,
            FormulaLocale::PtBr,
        )
        .unwrap();

        let mut r1 = ConditionalFormatRule::new(
            ids.item_unit,
            ConditionalRuleKind::Highlight {
                condition: HighlightCondition::Formula(comp.canonical),
                style: Format {
                    bold: Some(true),
                    foreground: Some(ColorRgba::new(156, 0, 6, 255)),
                    ..Format::default()
                },
            },
        );
        r1.stop_if_true = true;

        let r2 = ConditionalFormatRule::new(
            ids.item_unit,
            ConditionalRuleKind::Highlight {
                condition: HighlightCondition::GreaterThan("0".into()),
                style: Format {
                    italic: Some(true),
                    foreground: Some(ColorRgba::new(0, 97, 0, 255)),
                    ..Format::default()
                },
            },
        );

        hist.apply(
            &mut doc,
            Operation::Format(FormatOp::SetConditionalFormats {
                rules: vec![r1, r2],
            }),
            "cf formula",
        )
        .unwrap();

        let cache = ViewCache::build(&doc, &view);
        let today = NaiveDate::from_ymd(2026, 12, 20).unwrap();
        let vis = evaluate_cell_conditional_at(
            &doc,
            &cache,
            CellAddress::new(item0, ids.item_unit),
            false,
            today,
        )
        .unwrap();
        assert_eq!(vis.style_overlay.bold, Some(true));
        assert_eq!(
            vis.style_overlay.foreground,
            Some(ColorRgba::new(156, 0, 6, 255))
        );
        // r2 deve ter sido interrompida por stop_if_true
        assert_eq!(vis.style_overlay.italic, None);
    }

    #[test]
    fn fill_sparkline_ratio_edge_cases_and_per_cell_ignore() {
        // 60 na faixa 0..200 => 30%
        assert!((compute_fill_ratio(60.0, 0.0, 200.0) - 0.30).abs() < 1e-5);
        // 150 na faixa 100..200 => 50%
        assert!((compute_fill_ratio(150.0, 100.0, 200.0) - 0.50).abs() < 1e-5);
        // Limites e bordas
        assert_eq!(compute_fill_ratio(-10.0, 0.0, 200.0), 0.0);
        assert_eq!(compute_fill_ratio(500.0, 0.0, 200.0), 1.0);
        assert_eq!(compute_fill_ratio(50.0, 100.0, 100.0), 0.0);
        assert_eq!(compute_fill_ratio(f64::NAN, 0.0, 100.0), 0.0);

        let (mut doc, ids) = build_demo_document();
        let mut hist = UndoHistory::new();
        let view = ViewState::new();
        let root0 = doc.root_records[0];
        let items0 = doc.record(root0).unwrap().children(ids.ped_itens).to_vec();
        assert!(items0.len() >= 2);

        hist.apply(
            &mut doc,
            Operation::Data(DataOp::SetCellValue {
                address: CellAddress::new(items0[0], ids.item_unit),
                value: Value::Number(Decimal::from_i64(60)),
            }),
            "set 60",
        )
        .unwrap();
        hist.apply(
            &mut doc,
            Operation::Data(DataOp::SetCellValue {
                address: CellAddress::new(items0[1], ids.item_unit),
                value: Value::Null,
            }),
            "set empty",
        )
        .unwrap();

        let bar_rule = ConditionalFormatRule::new(
            ids.item_unit,
            ConditionalRuleKind::DataBar {
                min: ThresholdValue::Number(Decimal::from_i64(0)),
                max: ThresholdValue::Number(Decimal::from_i64(200)),
                fill: DataBarFill::Solid,
                color: ColorRgba::new(59, 130, 246, 255),
                negative_color: None,
                border_color: None,
                show_value: true,
            },
        );
        hist.apply(
            &mut doc,
            Operation::Format(FormatOp::SetConditionalFormats {
                rules: vec![bar_rule],
            }),
            "bar",
        )
        .unwrap();

        let cache = ViewCache::build(&doc, &view);
        let today = NaiveDate::from_ymd(2026, 12, 20).unwrap();

        let vis_60 = evaluate_cell_conditional_at(
            &doc,
            &cache,
            CellAddress::new(items0[0], ids.item_unit),
            false,
            today,
        )
        .unwrap();
        assert!((vis_60.data_bar.as_ref().unwrap().value_ratio - 0.30).abs() < 1e-4);

        // Célula vazia => sem barra de preenchimento e sem erro
        let vis_empty = evaluate_cell_conditional_at(
            &doc,
            &cache,
            CellAddress::new(items0[1], ids.item_unit),
            false,
            today,
        );
        assert!(vis_empty.is_none());

        // Exceção por célula: ignorar barra de dados
        hist.apply(
            &mut doc,
            Operation::Format(FormatOp::SetCellFormat {
                address: CellAddress::new(items0[0], ids.item_unit),
                format: Format {
                    ignore_data_bar: Some(true),
                    ..Format::default()
                },
            }),
            "ignore bar",
        )
        .unwrap();
        let vis_ignored = evaluate_cell_conditional_at(
            &doc,
            &cache,
            CellAddress::new(items0[0], ids.item_unit),
            false,
            today,
        );
        assert!(vis_ignored.is_none());

        // Undo restaura a barra
        hist.undo(&mut doc).unwrap();
        let vis_restored = evaluate_cell_conditional_at(
            &doc,
            &cache,
            CellAddress::new(items0[0], ids.item_unit),
            false,
            today,
        )
        .unwrap();
        assert!((vis_restored.data_bar.as_ref().unwrap().value_ratio - 0.30).abs() < 1e-4);
    }
}
