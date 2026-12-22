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

//! Cálculos puros e cache de escala para gráficos de irmãos (Gantt / linha do tempo) (`0.4.0`).
//!
//! A escala horizontal (`[min_start, max_end]`) considera **todas as linhas irmãs do mesmo pai**
//! independentemente do filtro ativo, mantendo a escala estável ao filtrar.

use crate::ViewCache;
use nestor_core::{
    parse_datetime_value, parse_duration_seconds, parse_time_seconds, BlockChartDef, CellAddress,
    ChartId, ChartKind, Decimal, Document, FieldId, GanttChartConfig, GanttScaleScope, NaiveDate,
    NumberFormat, RecordId, TypeId,
};
use nestor_formulas::EvalValue;
use std::collections::HashMap;

/// Escala horizontal compartilhada por um grupo de linhas irmãs (mesmo pai, mesmo bloco).
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct GanttScale {
    pub min_val: f64,
    pub max_val: f64,
}

impl GanttScale {
    #[must_use]
    pub fn span(self) -> f64 {
        (self.max_val - self.min_val).max(0.0)
    }
}

/// Estado geométrico normalizado (`0.0..=1.0`) de uma barra de Gantt.
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum GanttBarState {
    /// Barra válida na escala comum: `progress_ratio` em `0.0..=1.0`, `is_zero` quando realizado == 0%.
    Normal {
        start_ratio: f32,
        end_ratio: f32,
        progress_ratio: f32,
        is_zero: bool,
    },
    /// Fim anterior ao Início: sinalizado discretamente na interface.
    InvalidOrder { start_ratio: f32, end_ratio: f32 },
    /// Início ou Fim ausente / não numérico: nada desenhado.
    Missing,
}

/// Dados já preparados para o desenhador de uma linha de Gantt (sem acesso ao banco na pintura).
#[derive(Clone, Debug, PartialEq)]
pub struct PreparedGanttBar {
    pub state: GanttBarState,
    pub task_label: String,
    pub start_text: String,
    pub end_text: String,
    pub progress_pct: Option<f32>,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
enum GanttScaleKey {
    WithinParent(ChartId, Option<RecordId>),
    WholeBlock(ChartId),
}

/// Cache de escalas de Gantt por gráfico e escopo (pai ou bloco inteiro).
#[derive(Clone, Debug, Default)]
pub struct GanttScaleCache {
    scales: HashMap<GanttScaleKey, Option<GanttScale>>,
}

impl GanttScaleCache {
    pub fn clear(&mut self) {
        self.scales.clear();
    }
}

/// Converte um `EvalValue` temporal, numérico ou textual interpretável em coordenada de Gantt.
#[must_use]
pub fn value_to_timeline_num(val: &EvalValue) -> Option<f64> {
    match val {
        EvalValue::Date(d) => Some(d.to_epoch_days() as f64),
        EvalValue::DateTime { date, seconds } => {
            Some((date.to_epoch_days() as f64) + (f64::from(*seconds) / 86_400.0))
        }
        EvalValue::Number(d) => {
            let v = d.to_f64();
            v.is_finite().then_some(v)
        }
        EvalValue::Time(s) => Some(f64::from(*s) / 86_400.0),
        EvalValue::Duration(s) => Some((*s as f64) / 86_400.0),
        EvalValue::Text(s) => parse_text_timeline_num(s),
        _ => None,
    }
}

fn parse_text_timeline_num(raw: &str) -> Option<f64> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    let year = NaiveDate::current_system_year();
    if let Some((date, secs)) = parse_datetime_value(s, year) {
        return Some((date.to_epoch_days() as f64) + (f64::from(secs) / 86_400.0));
    }
    if let Ok(d) = NaiveDate::parse_user_input(s, year) {
        return Some(d.to_epoch_days() as f64);
    }
    if let Some(secs) = parse_time_seconds(s) {
        return Some(f64::from(secs) / 86_400.0);
    }
    if let Some(dur) = parse_duration_seconds(s) {
        return Some((dur as f64) / 86_400.0);
    }
    Decimal::parse_user_input(s)
        .ok()
        .map(Decimal::to_f64)
        .filter(|v| v.is_finite())
}

/// Converte um valor de Realizado em fração `0.0..=1.0` (clamp seguro).
///
/// Quando a coluna usa `NumberFormat::Percent`, o valor armazenado já está em `0.0..=1.0`
/// (ex.: `0.40` = `40%`); nos demais formatos numéricos, interpreta `0..=100` (ex.: `40` = `40%`).
#[must_use]
pub fn progress_value_to_ratio(val: &EvalValue, is_percent_format: bool) -> Option<f32> {
    match val {
        EvalValue::Number(d) => {
            let n = d.to_f64();
            if !n.is_finite() {
                return None;
            }
            let ratio = if is_percent_format { n } else { n / 100.0 };
            Some(ratio.clamp(0.0, 1.0) as f32)
        }
        EvalValue::Text(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return None;
            }
            let has_pct = trimmed.ends_with('%');
            let clean = trimmed.trim_end_matches('%').trim().replace(',', ".");
            let n = clean.parse::<f64>().ok()?;
            if !n.is_finite() {
                return None;
            }
            let ratio = if has_pct || !is_percent_format {
                n / 100.0
            } else {
                n
            };
            Some(ratio.clamp(0.0, 1.0) as f32)
        }
        _ => None,
    }
}

/// Calcula a escala comum `[min_start, max_end]` a partir dos pares `(início, fim)` das irmãs.
///
/// Ignora pares incompletos e considera tanto `start` quanto `end` para que barras invertidas
/// também caibam dentro da faixa ao exibir o indicador discreto.
#[must_use]
pub fn compute_gantt_scale(pairs: &[(Option<f64>, Option<f64>)]) -> Option<GanttScale> {
    let mut min_v = f64::INFINITY;
    let mut max_v = f64::NEG_INFINITY;
    let mut found = false;
    for &(start_opt, end_opt) in pairs {
        if let (Some(s), Some(e)) = (start_opt, end_opt) {
            if s.is_finite() && e.is_finite() {
                min_v = min_v.min(s).min(e);
                max_v = max_v.max(s).max(e);
                found = true;
            }
        }
    }
    if found {
        Some(GanttScale {
            min_val: min_v,
            max_val: max_v,
        })
    } else {
        None
    }
}

/// Calcula a geometria normalizada (`0.0..=1.0`) de uma linha na escala comum do bloco.
#[must_use]
pub fn compute_gantt_bar(
    start: Option<f64>,
    end: Option<f64>,
    progress_ratio: f32,
    scale: GanttScale,
) -> GanttBarState {
    let (Some(s), Some(e)) = (start, end) else {
        return GanttBarState::Missing;
    };
    if !s.is_finite() || !e.is_finite() {
        return GanttBarState::Missing;
    }
    let span = scale.span();
    let map_x = |v: f64| -> f32 {
        if span <= f64::EPSILON {
            0.0
        } else {
            ((v - scale.min_val) / span).clamp(0.0, 1.0) as f32
        }
    };
    if e < s {
        return GanttBarState::InvalidOrder {
            start_ratio: map_x(e),
            end_ratio: map_x(s),
        };
    }
    let progress = if progress_ratio.is_finite() {
        progress_ratio.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let (start_ratio, end_ratio) = if span <= f64::EPSILON {
        // Única irmã com datas iguais ou todas as irmãs na mesma data: largura mínima garantida no pintor.
        (0.0, 0.0)
    } else {
        (map_x(s), map_x(e))
    };
    GanttBarState::Normal {
        start_ratio,
        end_ratio,
        progress_ratio: progress,
        is_zero: progress <= 1e-4,
    }
}

fn eval_field_fast(
    doc: &Document,
    cache: &ViewCache,
    record_id: RecordId,
    field_id: FieldId,
    is_en: bool,
) -> EvalValue {
    let addr = CellAddress::new(record_id, field_id);
    let is_calc = doc
        .schema
        .find_field(field_id)
        .is_some_and(|(_, f)| f.is_calculated());
    let has_override = !doc.cell_overrides.is_empty() && doc.cell_overrides.contains_key(&addr);
    if is_calc || has_override {
        cache.eval_cache.eval_cell(doc, cache, addr, is_en)
    } else {
        EvalValue::from_core_value(doc.cell_value(addr))
    }
}

fn eval_value_short_display(val: &EvalValue, is_en: bool) -> String {
    match val {
        EvalValue::Null => String::new(),
        EvalValue::Text(s) => s.clone(),
        EvalValue::Number(d) => d.to_string(),
        EvalValue::Date(d) => {
            if is_en {
                d.format_iso()
            } else {
                d.format_pt_br()
            }
        }
        EvalValue::DateTime { date, seconds } => {
            let h = seconds / 3600;
            let m = (seconds % 3600) / 60;
            let d_str = if is_en {
                date.format_iso()
            } else {
                date.format_pt_br()
            };
            format!("{d_str} {h:02}:{m:02}")
        }
        EvalValue::Time(s) => format!("{:02}:{:02}", s / 3600, (s % 3600) / 60),
        EvalValue::Duration(s) => format!("{:02}:{:02}", s / 3600, (s.abs() % 3600) / 60),
        EvalValue::Boolean(b) => {
            if *b {
                "true".to_owned()
            } else {
                "false".to_owned()
            }
        }
        EvalValue::Error(e) => e.code(is_en).to_owned(),
        EvalValue::List(_) => String::new(),
    }
}

fn collect_scale_records(
    doc: &Document,
    block_type: TypeId,
    scope: GanttScaleScope,
    parent: Option<(RecordId, FieldId)>,
) -> Vec<RecordId> {
    match scope {
        GanttScaleScope::WithinParent => match parent {
            None => doc.root_records.clone(),
            Some((pid, coll_fid)) => doc
                .record(pid)
                .map(|r| r.children(coll_fid).to_vec())
                .unwrap_or_default(),
        },
        GanttScaleScope::WholeBlock => doc
            .iter_records()
            .filter(|r| r.type_id == block_type)
            .map(|r| r.id)
            .collect(),
    }
}

fn get_or_compute_gantt_scale(
    doc: &Document,
    cache: &ViewCache,
    chart: &BlockChartDef,
    cfg: &GanttChartConfig,
    parent: Option<(RecordId, FieldId)>,
    is_en: bool,
) -> Option<GanttScale> {
    let key = match cfg.scale_scope {
        GanttScaleScope::WithinParent => {
            GanttScaleKey::WithinParent(chart.id, parent.map(|(pid, _)| pid))
        }
        GanttScaleScope::WholeBlock => GanttScaleKey::WholeBlock(chart.id),
    };
    if let Ok(guard) = cache.gantt_cache.read() {
        if let Some(&cached) = guard.scales.get(&key) {
            return cached;
        }
    }

    // Todas as irmãs do mesmo pai (ou todas as linhas do bloco no modo `WholeBlock`),
    // independentemente do filtro ativo, para escala estável.
    let records = collect_scale_records(doc, chart.type_id, cfg.scale_scope, parent);
    let mut pairs = Vec::with_capacity(records.len());
    for rid in records {
        let sv = eval_field_fast(doc, cache, rid, cfg.start_field, is_en);
        let ev = eval_field_fast(doc, cache, rid, cfg.end_field, is_en);
        pairs.push((value_to_timeline_num(&sv), value_to_timeline_num(&ev)));
    }
    let scale = compute_gantt_scale(&pairs);

    if let Ok(mut guard) = cache.gantt_cache.write() {
        guard.scales.insert(key, scale);
    }
    scale
}

fn is_cell_percent_formatted(doc: &Document, addr: CellAddress) -> bool {
    if let Some(cf) = doc.cell_formats.get(&addr) {
        if let Some(nf) = &cf.number_format {
            return matches!(nf, NumberFormat::Percent { .. });
        }
    }
    doc.schema
        .find_field(addr.field_id)
        .is_some_and(|(_, f)| matches!(f.format.number_format, Some(NumberFormat::Percent { .. })))
}

/// Prepara os dados visuais de uma linha do gráfico de Gantt usando escala em cache.
#[must_use]
pub fn evaluate_gantt_row(
    doc: &Document,
    cache: &ViewCache,
    chart: &BlockChartDef,
    record_id: RecordId,
    parent: Option<(RecordId, FieldId)>,
    is_en: bool,
) -> PreparedGanttBar {
    let ChartKind::Gantt(cfg) = &chart.kind;
    let task_label = cfg
        .task_field
        .map(|fid| {
            let v = eval_field_fast(doc, cache, record_id, fid, is_en);
            eval_value_short_display(&v, is_en)
        })
        .unwrap_or_default();

    let start_ev = eval_field_fast(doc, cache, record_id, cfg.start_field, is_en);
    let end_ev = eval_field_fast(doc, cache, record_id, cfg.end_field, is_en);
    let start_text = eval_value_short_display(&start_ev, is_en);
    let end_text = eval_value_short_display(&end_ev, is_en);

    let progress_ratio_opt = cfg.progress_field.and_then(|pfid| {
        let addr = CellAddress::new(record_id, pfid);
        let is_pct = is_cell_percent_formatted(doc, addr);
        let pv = eval_field_fast(doc, cache, record_id, pfid, is_en);
        progress_value_to_ratio(&pv, is_pct)
    });
    let progress_ratio = progress_ratio_opt.unwrap_or(0.0);
    let progress_pct = cfg.progress_field.map(|_| progress_ratio * 100.0);

    let Some(scale) = get_or_compute_gantt_scale(doc, cache, chart, cfg, parent, is_en) else {
        return PreparedGanttBar {
            state: GanttBarState::Missing,
            task_label,
            start_text,
            end_text,
            progress_pct,
        };
    };

    let state = compute_gantt_bar(
        value_to_timeline_num(&start_ev),
        value_to_timeline_num(&end_ev),
        progress_ratio,
        scale,
    );
    PreparedGanttBar {
        state,
        task_label,
        start_text,
        end_text,
        progress_pct,
    }
}

fn pick_start_end_fields(
    scalars: &[&nestor_core::FieldDef],
    date_fields: &[FieldId],
    num_fields: &[FieldId],
) -> (FieldId, FieldId) {
    if date_fields.len() >= 2 {
        (date_fields[0], date_fields[1])
    } else if date_fields.len() == 1 {
        (date_fields[0], date_fields[0])
    } else if num_fields.len() >= 2 {
        (num_fields[0], num_fields[1])
    } else if scalars.len() >= 2 {
        (scalars[0].id, scalars[1].id)
    } else {
        (scalars[0].id, scalars[0].id)
    }
}

fn is_progress_candidate(f: &nestor_core::FieldDef, start: FieldId, end: FieldId) -> bool {
    if f.id == start || f.id == end {
        return false;
    }
    if f.scalar_kind() != Some(nestor_core::ScalarKind::Number) {
        return false;
    }
    if matches!(f.format.number_format, Some(NumberFormat::Percent { .. })) {
        return true;
    }
    let low = f.name.to_ascii_lowercase();
    low.contains("real") || low.contains("prog") || low.contains('%')
}

fn pick_progress_field(
    scalars: &[&nestor_core::FieldDef],
    num_fields: &[FieldId],
    start: FieldId,
    end: FieldId,
) -> Option<FieldId> {
    scalars
        .iter()
        .find(|f| is_progress_candidate(f, start, end))
        .map(|f| f.id)
        .or_else(|| {
            num_fields
                .iter()
                .copied()
                .find(|&id| id != start && id != end)
        })
}

/// Heurística simples para auto-sugerir colunas (`Tarefa`, `Início`, `Fim`, `Realizado`)
/// ao criar um novo gráfico de Gantt em um bloco.
#[must_use]
pub fn suggest_gantt_fields(
    doc: &Document,
    type_id: nestor_core::TypeId,
) -> Option<GanttChartConfig> {
    let td = doc.schema.type_def(type_id)?;
    let scalars: Vec<_> = td.scalar_fields().collect();
    if scalars.is_empty() {
        return None;
    }

    let date_fields: Vec<FieldId> = scalars
        .iter()
        .filter(|f| f.scalar_kind() == Some(nestor_core::ScalarKind::Date))
        .map(|f| f.id)
        .collect();
    let num_fields: Vec<FieldId> = scalars
        .iter()
        .filter(|f| f.scalar_kind() == Some(nestor_core::ScalarKind::Number))
        .map(|f| f.id)
        .collect();
    let text_field = scalars
        .iter()
        .find(|f| f.scalar_kind() == Some(nestor_core::ScalarKind::Text))
        .map(|f| f.id);

    let (start_field, end_field) = pick_start_end_fields(&scalars, &date_fields, &num_fields);
    let progress_field = pick_progress_field(&scalars, &num_fields, start_field, end_field);

    Some(GanttChartConfig {
        task_field: text_field,
        start_field,
        end_field,
        progress_field,
        scale_scope: GanttScaleScope::WithinParent,
        done_color: None,
        remaining_color: None,
        zero_color: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ColumnFilter, ViewState};
    use nestor_core::{
        DataOp, Decimal, FieldDef, Format, FormatOp, NaiveDate, Operation, RecordSubtree,
        ScalarKind, Schema, TypeDef, UndoHistory, Value,
    };
    use std::collections::HashMap;

    #[test]
    fn gantt_scale_and_bar_pure_edge_cases() {
        let scale = compute_gantt_scale(&[
            (Some(10.0), Some(20.0)),
            (Some(15.0), Some(30.0)),
            (None, Some(25.0)),
        ])
        .unwrap();
        assert_eq!(scale.min_val, 10.0);
        assert_eq!(scale.max_val, 30.0);

        // Barra normal com 60% realizado
        let b1 = compute_gantt_bar(Some(10.0), Some(20.0), 0.6, scale);
        assert_eq!(
            b1,
            GanttBarState::Normal {
                start_ratio: 0.0,
                end_ratio: 0.5,
                progress_ratio: 0.6,
                is_zero: false,
            }
        );

        // 0% realizado -> cinza (is_zero = true)
        let b_zero = compute_gantt_bar(Some(15.0), Some(30.0), 0.0, scale);
        assert_eq!(
            b_zero,
            GanttBarState::Normal {
                start_ratio: 0.25,
                end_ratio: 1.0,
                progress_ratio: 0.0,
                is_zero: true,
            }
        );

        // Clamping > 100% e < 0%
        let b_over = compute_gantt_bar(Some(10.0), Some(30.0), 1.8, scale);
        assert_eq!(
            b_over,
            GanttBarState::Normal {
                start_ratio: 0.0,
                end_ratio: 1.0,
                progress_ratio: 1.0,
                is_zero: false,
            }
        );

        // Fim antes do início -> InvalidOrder
        assert!(matches!(
            compute_gantt_bar(Some(25.0), Some(15.0), 0.5, scale),
            GanttBarState::InvalidOrder { .. }
        ));

        // Ausente -> Missing
        assert_eq!(
            compute_gantt_bar(None, Some(20.0), 0.5, scale),
            GanttBarState::Missing
        );

        // Datas iguais (única irmã)
        let single_scale = compute_gantt_scale(&[(Some(100.0), Some(100.0))]).unwrap();
        assert_eq!(
            compute_gantt_bar(Some(100.0), Some(100.0), 0.5, single_scale),
            GanttBarState::Normal {
                start_ratio: 0.0,
                end_ratio: 0.0,
                progress_ratio: 0.5,
                is_zero: false,
            }
        );
    }

    #[test]
    fn progress_conversion_handles_percent_and_plain_numbers() {
        let p40 = EvalValue::Number(Decimal::parse_canonical("0.4").unwrap());
        assert!((progress_value_to_ratio(&p40, true).unwrap() - 0.4).abs() < 1e-5);
        let n40 = EvalValue::Number(Decimal::from_i64(40));
        assert!((progress_value_to_ratio(&n40, false).unwrap() - 0.4).abs() < 1e-5);
        let over = EvalValue::Number(Decimal::from_i64(150));
        assert_eq!(progress_value_to_ratio(&over, false), Some(1.0));
        let neg = EvalValue::Number(Decimal::from_i64(-10));
        assert_eq!(progress_value_to_ratio(&neg, false), Some(0.0));
    }

    #[test]
    fn gantt_scale_uses_all_siblings_even_when_filter_hides_some() {
        let f_proj = FieldDef::scalar("Projeto", ScalarKind::Text);
        let f_task = FieldDef::scalar("Tarefa", ScalarKind::Text);
        let f_start = FieldDef::scalar("Início", ScalarKind::Date);
        let f_end = FieldDef::scalar("Fim", ScalarKind::Date);
        let mut f_prog = FieldDef::scalar("Realizado", ScalarKind::Number);
        f_prog.format = Format {
            number_format: Some(NumberFormat::Percent { decimals: 0 }),
            ..Format::default()
        };

        let task_td = TypeDef::new(
            "Tarefas",
            vec![
                f_task.clone(),
                f_start.clone(),
                f_end.clone(),
                f_prog.clone(),
            ],
        );
        let task_tid = task_td.id;
        let f_list = FieldDef::list("Tarefas", task_tid);
        let proj_td = TypeDef::new("Projetos", vec![f_proj.clone(), f_list.clone()]);
        let proj_tid = proj_td.id;

        let mut types = HashMap::new();
        types.insert(proj_tid, proj_td);
        types.insert(task_tid, task_td);
        let schema = Schema::from_types(proj_tid, types);
        let mut doc = Document::from_parts("Cronograma", schema);
        let mut hist = UndoHistory::new();

        let p0 = RecordId::new();
        hist.apply(
            &mut doc,
            Operation::Data(DataOp::InsertRecord {
                record: RecordSubtree::new_empty(p0, proj_tid),
                index: 0,
            }),
            "p0",
        )
        .unwrap();

        let t1 = RecordId::new();
        let t2 = RecordId::new();
        for (idx, (rid, name, d1, d2, pct)) in [
            (
                t1,
                "Design",
                NaiveDate::from_ymd(2026, 1, 1).unwrap(),
                NaiveDate::from_ymd(2026, 1, 11).unwrap(),
                "0.5",
            ),
            (
                t2,
                "Entrega",
                NaiveDate::from_ymd(2026, 1, 11).unwrap(),
                NaiveDate::from_ymd(2026, 1, 21).unwrap(),
                "0",
            ),
        ]
        .into_iter()
        .enumerate()
        {
            hist.apply(
                &mut doc,
                Operation::Data(DataOp::InsertChildRecord {
                    parent_id: p0,
                    collection_field: f_list.id,
                    record: RecordSubtree::new_empty(rid, task_tid),
                    index: idx,
                }),
                "task",
            )
            .unwrap();
            for (fid, val) in [
                (f_task.id, Value::Text(name.into())),
                (f_start.id, Value::Date(d1)),
                (f_end.id, Value::Date(d2)),
                (
                    f_prog.id,
                    Value::Number(Decimal::parse_canonical(pct).unwrap()),
                ),
            ] {
                hist.apply(
                    &mut doc,
                    Operation::Data(DataOp::SetCellValue {
                        address: CellAddress::new(rid, fid),
                        value: val,
                    }),
                    "val",
                )
                .unwrap();
            }
        }

        let chart = BlockChartDef::new_gantt(
            task_tid,
            "Gantt",
            GanttChartConfig {
                task_field: Some(f_task.id),
                start_field: f_start.id,
                end_field: f_end.id,
                progress_field: Some(f_prog.id),
                scale_scope: GanttScaleScope::WithinParent,
                done_color: None,
                remaining_color: None,
                zero_color: None,
            },
        );
        hist.apply(
            &mut doc,
            Operation::Format(FormatOp::SetCharts {
                charts: vec![chart.clone()],
            }),
            "gantt",
        )
        .unwrap();

        // Aplica filtro escondendo t2 ("Entrega") — a escala ainda deve ir de Jan 1 a Jan 21!
        let mut view = ViewState::new();
        let cf = ColumnFilter {
            allowed_distinct: Some(["Design".to_owned()].into_iter().collect()),
            ..Default::default()
        };
        view.filters.insert(f_task.id, cf);
        let cache = ViewCache::build(&doc, &view);

        assert_eq!(cache.children_for(&doc, p0, f_list.id), &[t1]);
        let bar = evaluate_gantt_row(&doc, &cache, &chart, t1, Some((p0, f_list.id)), false);
        assert_eq!(bar.task_label, "Design");
        assert_eq!(
            bar.state,
            GanttBarState::Normal {
                start_ratio: 0.0,
                end_ratio: 0.5, // Metade do intervalo total 1..21 mesmo com t2 filtrado!
                progress_ratio: 0.5,
                is_zero: false,
            }
        );
    }
}
