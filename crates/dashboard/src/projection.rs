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

//! Projeção estrita de dados para dashboard em formato colunar compacto + `string_pool` + `gzip`.
//!
//! Princípios:
//! - **Zero duplicação de fórmulas:** avalia colunas calculadas e exceções (`CellOverride`) via
//!   `nestor_formulas::EvalCache`, entregando apenas valores escalares resolvidos.
//! - **Privacidade estrita:** somente os `FieldId` efetivamente referenciados nos widgets entram
//!   nos dados projetados e no `string_pool`. Blocos ancestrais-ponte (sem campos escolhidos)
//!   exportam apenas `parent_idx`.
//! - **Precisão decimal:** colunas numéricas usam escala fixa comum (`scale`) + mantissas exatas
//!   para somas/médias sem deriva de `f64` no `viewer.js`.

use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use flate2::Compression;
use nestor_core::{
    CellAddress, DashboardDef, DateFormat, Decimal, Document, FieldDef, FieldId, NumberFormat,
    RecordId, ScalarKind, SheetId, TypeId,
};
use nestor_format::{resolve_format, NumberLocale};
use nestor_formulas::{AllRecordsScope, EvalCache, EvalValue, VisibilityScope};
use nestor_i18n::Locale;
use nestor_view::{value_to_timeline_num, ViewCache};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::sync::{mpsc, Arc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

pub const SNAPSHOT_FORMAT_VERSION: u32 = 1;
const JS_MAX_SAFE_INT: i128 = 9_007_199_254_740_991;

/// Opções de projeção de uma aba para o dashboard.
#[derive(Clone, Debug)]
pub struct DashboardProjectionOptions {
    pub sheet_id: SheetId,
    pub sheet_name: String,
    pub doc_title: String,
    pub data_revision: u64,
    pub locale: Locale,
    pub number_locale: NumberLocale,
}

/// Mantissa exata de um número `Decimal` em JSON: número nativo quando cabe em JS `MAX_SAFE_INTEGER`
/// (compacto) ou string decimal quando excede 53 bits (sem perda ao converter via `BigInt`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum MantissaJson {
    Safe(i64),
    Big(String),
}

impl MantissaJson {
    #[must_use]
    pub fn from_i128(v: i128) -> Self {
        if (-JS_MAX_SAFE_INT..=JS_MAX_SAFE_INT).contains(&v) {
            Self::Safe(v as i64)
        } else {
            Self::Big(v.to_string())
        }
    }

    #[must_use]
    pub fn to_i128(&self) -> Option<i128> {
        match self {
            Self::Safe(v) => Some(i128::from(*v)),
            Self::Big(s) => s.parse::<i128>().ok(),
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectedColumnKind {
    Text,
    Number,
    Date,
    Boolean,
}

/// Metadados enxutos de formatação para o `viewer.js` formatar totais recalculados.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectedFormatHint {
    pub style: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decimals: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub currency_symbol: Option<String>,
    #[serde(default)]
    pub currency_suffix: bool,
    #[serde(default)]
    pub is_percent: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date_style: Option<String>,
}

impl ProjectedFormatHint {
    #[must_use]
    pub fn from_field(field: &FieldDef, sk: ScalarKind) -> Self {
        let resolved = resolve_format(None, Some(&field.format), sk);
        let (style, decimals, currency_symbol, currency_suffix, is_percent) =
            match &resolved.number_format {
                NumberFormat::General => ("general".to_string(), None, None, false, false),
                NumberFormat::Integer => ("integer".to_string(), Some(0), None, false, false),
                NumberFormat::Decimal(d) => ("decimal".to_string(), Some(*d), None, false, false),
                NumberFormat::Thousands { decimals, .. } => {
                    ("thousands".to_string(), Some(*decimals), None, false, false)
                }
                NumberFormat::Percent { decimals } => {
                    ("percent".to_string(), Some(*decimals), None, false, true)
                }
                NumberFormat::Scientific { decimals } => (
                    "scientific".to_string(),
                    Some(*decimals),
                    None,
                    false,
                    false,
                ),
                NumberFormat::Currency {
                    symbol,
                    decimals,
                    position,
                    ..
                } => (
                    "currency".to_string(),
                    Some(*decimals),
                    Some(symbol.clone()),
                    matches!(position, nestor_core::CurrencyPosition::Suffix),
                    false,
                ),
                NumberFormat::Accounting { symbol, decimals } => (
                    "accounting".to_string(),
                    Some(*decimals),
                    Some(symbol.clone()),
                    false,
                    false,
                ),
                NumberFormat::Fraction => ("fraction".to_string(), None, None, false, false),
                NumberFormat::Custom { .. } => ("custom".to_string(), None, None, false, false),
            };
        let date_style = if sk == ScalarKind::Date {
            Some(match resolved.date_format {
                DateFormat::Iso => "iso".to_string(),
                DateFormat::MonthYear => "month_year".to_string(),
                DateFormat::YearOnly => "year_only".to_string(),
                DateFormat::DateTimePtBr => "datetime".to_string(),
                _ => "dmy".to_string(),
            })
        } else {
            None
        };
        Self {
            style,
            decimals,
            currency_symbol,
            currency_suffix,
            is_percent,
            date_style,
        }
    }
}

/// Valores colunares compactos de uma coluna projetada.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "enc", rename_all = "snake_case")]
pub enum ProjectedColumnValues {
    /// Índices em `string_pool` (`-1` = nulo ou erro).
    Text { indices: Vec<i32> },
    /// Números em ponto fixo exato `mantissa / 10^scale` (`None` = nulo ou erro).
    Number {
        scale: u8,
        mantissas: Vec<Option<MantissaJson>>,
    },
    /// Coordenadas temporais em dias desde 1970-01-01 (compatível com `value_to_timeline_num`).
    Date { days: Vec<Option<f64>> },
    /// Booleanos (`Some(1)` = verdadeiro, `Some(0)` = falso, `None` = nulo).
    Boolean { flags: Vec<Option<u8>> },
}

/// Uma coluna projetada dentro de um bloco.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProjectedColumn {
    pub field_id: FieldId,
    pub name: String,
    pub kind: ProjectedColumnKind,
    pub format: ProjectedFormatHint,
    pub values: ProjectedColumnValues,
    /// Lista esparsa `(row_idx, texto_erro)` apenas para células com erro de fórmula ou valor inválido.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub errors: Vec<(u32, String)>,
}

/// Um bloco da hierarquia incluído na projeção.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProjectedBlock {
    pub type_id: TypeId,
    pub name: String,
    pub parent_block_idx: Option<usize>,
    /// `true` quando incluído apenas como ponte hierárquica (zero campos escalares exportados).
    pub is_bridge_only: bool,
    pub row_count: usize,
    /// Vazio no bloco raiz; nos blocos filhos, `parent_idx[i]` aponta para o índice da linha no pai.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parent_idx: Vec<i32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub columns: Vec<ProjectedColumn>,
}

/// Dados projetados de uma aba de origem dentro de um snapshot multi-abas (`SheetKind::Dashboard`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProjectedSheetData {
    pub sheet_id: SheetId,
    pub sheet_name: String,
    pub data_revision: u64,
    pub hidden_records_included: usize,
    pub blocks: Vec<ProjectedBlock>,
}

/// Snapshot projetado e pronto para serialização JSON/gzip e consumo pelo `viewer.js`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProjectedSnapshot {
    pub version: u32,
    pub sheet_id: SheetId,
    pub sheet_name: String,
    pub doc_title: String,
    pub data_revision: u64,
    pub locale: String,
    pub decimal_sep: char,
    pub thousands_sep: char,
    pub bool_true: String,
    pub bool_false: String,
    pub respect_sheet_filter: bool,
    /// Quantos registros dos blocos projetados estavam ocultos pelo filtro da grade mas foram
    /// incluídos porque `respect_sheet_filter == false` (usado no aviso de exportação — Ajuste 5).
    pub hidden_records_included: usize,
    pub string_pool: Vec<String>,
    pub blocks: Vec<ProjectedBlock>,
    /// Em abas `SheetKind::Dashboard`, contém os blocos projetados por aba de origem (somente
    /// as abas efetivamente usadas), compartilhando o `string_pool` deduplicado.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sheets: Vec<ProjectedSheetData>,
}

/// Lista de campos efetivamente projetados por aba (para transparência no modal de preflight, DEF-16).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectedSheetFields {
    pub sheet_name: String,
    pub fields: Vec<String>,
}

/// Snapshot serializado e comprimido em `gzip`.
#[derive(Clone, Debug)]
pub struct CompressedSnapshot {
    pub revision: u64,
    pub json_bytes: usize,
    pub gzip_bytes: Vec<u8>,
    pub total_rows: usize,
    pub hidden_records_included: usize,
    pub included_sheets: Vec<String>,
    pub sheet_fields: Vec<ProjectedSheetFields>,
}

#[derive(Default)]
struct StringPoolBuilder {
    map: HashMap<String, i32>,
    pool: Vec<String>,
}

impl StringPoolBuilder {
    fn intern(&mut self, s: &str) -> i32 {
        if let Some(&idx) = self.map.get(s) {
            return idx;
        }
        let idx = self.pool.len() as i32;
        self.pool.push(s.to_string());
        self.map.insert(s.to_string(), idx);
        idx
    }
}

const HIER_BATCH_SIZE: usize = 512;
const RAW_CELL_BATCH_SIZE: usize = 512;
const FORMULA_CELL_BATCH_SIZE: usize = 16;
const RESCALE_BATCH_SIZE: usize = 4096;

/// Resultado de um passo cooperativo do [`SlicedDashboardProjector`].
#[derive(Debug)]
pub enum ProjectionStepResult {
    /// Ainda restam fatias de trabalho; chamar `step` novamente no próximo quadro.
    InProgress,
    /// Extração concluída com snapshot consistente pronto para serialização/compressão em 2º plano.
    Finished(Box<ProjectedSnapshot>),
}

enum InProgressColumnValues {
    Text {
        indices: Vec<i32>,
    },
    NumberCollecting {
        raw_decimals: Vec<Option<Decimal>>,
        max_scale: u8,
    },
    NumberRescaling {
        raw_decimals: Vec<Option<Decimal>>,
        max_scale: u8,
        mantissas: Vec<Option<MantissaJson>>,
        rescale_cursor: usize,
    },
    Date {
        days: Vec<Option<f64>>,
    },
    Boolean {
        flags: Vec<Option<u8>>,
    },
}

struct InProgressColumn {
    field_id: FieldId,
    name: String,
    kind: ProjectedColumnKind,
    format: ProjectedFormatHint,
    is_calc: bool,
    row_cursor: usize,
    values: InProgressColumnValues,
    errors: Vec<(u32, String)>,
}

enum ProjectorPhase {
    CollectHierarchy {
        parent_bidx: usize,
        parent_row: usize,
    },
    CountVisible {
        parent_bidx: usize,
        parent_row: usize,
        vis_recs: Vec<Vec<RecordId>>,
    },
    ProjectColumns {
        bidx: usize,
        col_idx: usize,
        cur_col: Option<Box<InProgressColumn>>,
        completed_cols_in_block: Vec<ProjectedColumn>,
    },
    Done,
}

/// Extrator cooperativo fatiado que lê `&Document` diretamente na thread principal em pequenas
/// fatias de tempo (`budget`), sem jamais fazer `Arc::clone(&Document)` (eliminando o pico de
/// memória e o travamento do CoW `Arc::make_mut` em 100k+ raízes).
pub struct SlicedDashboardProjector {
    opts: DashboardProjectionOptions,
    respect_sheet_filter: bool,
    use_filter: bool,
    ordered_types: Vec<TypeId>,
    parent_block_idx_vec: Vec<Option<usize>>,
    included_children_of: Vec<Vec<(FieldId, usize)>>,
    chosen_fields_per_block: Vec<Vec<FieldId>>,
    block_records: Vec<Vec<RecordId>>,
    block_parent_idx: Vec<Vec<i32>>,
    hidden_records_included: usize,
    string_pool: StringPoolBuilder,
    completed_blocks: Vec<ProjectedBlock>,
    phase: ProjectorPhase,
}

impl SlicedDashboardProjector {
    /// Inicializa o extrator fatiado a partir de `&Document`, sem clonar registros nem campos.
    #[must_use]
    pub fn new(
        doc: &Document,
        dashboard: &DashboardDef,
        view_cache: Option<&ViewCache>,
        opts: DashboardProjectionOptions,
    ) -> Self {
        let ref_types = dashboard.referenced_types();
        let ref_fields = dashboard.referenced_fields();
        Self::new_with_refs(
            doc,
            dashboard.respect_sheet_filter,
            &ref_types,
            &ref_fields,
            view_cache,
            opts,
            StringPoolBuilder::default(),
        )
    }

    /// Inicializa o extrator fatiado restringindo blocos e campos exclusivamente aos bindings
    /// que apontam para `target_sheet` (usado em dashboards multi-abas `SheetKind::Dashboard`).
    #[must_use]
    fn new_with_refs(
        doc: &Document,
        respect_sheet_filter: bool,
        ref_types: &HashSet<TypeId>,
        ref_fields: &HashSet<FieldId>,
        view_cache: Option<&ViewCache>,
        opts: DashboardProjectionOptions,
        string_pool: StringPoolBuilder,
    ) -> Self {
        // 1. Determina blocos necessários: blocos referenciados + ancestrais mínimos até a raiz.
        let mut needed_types: HashSet<TypeId> = HashSet::new();
        for &tid in ref_types {
            if doc.schema.type_def(tid).is_none() {
                continue;
            }
            let mut cur = tid;
            let mut guard = 0usize;
            while needed_types.insert(cur) && cur != doc.schema.root_type {
                let Some((parent_tid, _)) = doc.schema.parent_of_type(cur) else {
                    break;
                };
                cur = parent_tid;
                guard += 1;
                if guard > doc.schema.types.len() {
                    break;
                }
            }
        }

        let ordered_types: Vec<TypeId> = doc
            .schema
            .preorder_types()
            .into_iter()
            .map(|(tid, _)| tid)
            .filter(|tid| needed_types.contains(tid))
            .collect();

        let mut type_to_block_idx: HashMap<TypeId, usize> =
            HashMap::with_capacity(ordered_types.len());
        for (idx, &tid) in ordered_types.iter().enumerate() {
            type_to_block_idx.insert(tid, idx);
        }

        let use_filter = respect_sheet_filter && view_cache.is_some();
        let mut parent_block_idx_vec: Vec<Option<usize>> = vec![None; ordered_types.len()];
        let mut included_children_of: Vec<Vec<(FieldId, usize)>> =
            vec![Vec::new(); ordered_types.len()];
        let mut chosen_fields_per_block: Vec<Vec<FieldId>> =
            Vec::with_capacity(ordered_types.len());

        for (bidx, &tid) in ordered_types.iter().enumerate() {
            if let Some((parent_tid, coll_fid)) = doc.schema.parent_of_type(tid) {
                if let Some(&p_bidx) = type_to_block_idx.get(&parent_tid) {
                    parent_block_idx_vec[bidx] = Some(p_bidx);
                    included_children_of[p_bidx].push((coll_fid, bidx));
                }
            }
            let fields = doc
                .schema
                .type_def(tid)
                .map(|td| {
                    td.scalar_fields()
                        .filter(|f| ref_fields.contains(&f.id))
                        .map(|f| f.id)
                        .collect()
                })
                .unwrap_or_default();
            chosen_fields_per_block.push(fields);
        }

        let mut block_records: Vec<Vec<RecordId>> = vec![Vec::new(); ordered_types.len()];
        let block_parent_idx: Vec<Vec<i32>> = vec![Vec::new(); ordered_types.len()];
        if let Some(&root_bidx) = type_to_block_idx.get(&doc.schema.root_type) {
            let roots: &[RecordId] = if use_filter {
                view_cache.unwrap().visible_roots(doc)
            } else {
                &doc.root_records
            };
            block_records[root_bidx].extend_from_slice(roots);
        }

        let phase = if ordered_types.is_empty() {
            ProjectorPhase::ProjectColumns {
                bidx: 0,
                col_idx: 0,
                cur_col: None,
                completed_cols_in_block: Vec::new(),
            }
        } else {
            ProjectorPhase::CollectHierarchy {
                parent_bidx: 0,
                parent_row: 0,
            }
        };

        Self {
            opts,
            respect_sheet_filter,
            use_filter,
            ordered_types,
            parent_block_idx_vec,
            included_children_of,
            chosen_fields_per_block,
            block_records,
            block_parent_idx,
            hidden_records_included: 0,
            string_pool,
            completed_blocks: Vec::new(),
            phase,
        }
    }

    /// Executa uma fatia de extração limitada a `budget` (sempre garantindo progresso mínimo
    /// de pelo menos um lote por chamada).
    pub fn step(
        &mut self,
        doc: &Document,
        view_cache: Option<&ViewCache>,
        eval_cache: &EvalCache,
        budget: Duration,
    ) -> ProjectionStepResult {
        let started = Instant::now();
        let is_en = self.opts.locale == Locale::En;
        let has_any_overrides = !doc.cell_overrides.is_empty();

        loop {
            match &mut self.phase {
                ProjectorPhase::CollectHierarchy {
                    parent_bidx,
                    parent_row,
                } => {
                    while *parent_bidx < self.ordered_types.len() {
                        let p_bidx = *parent_bidx;
                        if self.included_children_of[p_bidx].is_empty() {
                            *parent_bidx += 1;
                            *parent_row = 0;
                            continue;
                        }
                        let total_parents = self.block_records[p_bidx].len();
                        let end_row = (*parent_row + HIER_BATCH_SIZE).min(total_parents);
                        let child_specs = &self.included_children_of[p_bidx];
                        for p_row_idx in *parent_row..end_row {
                            let parent_rid = self.block_records[p_bidx][p_row_idx];
                            let p_idx_i32 = p_row_idx as i32;
                            for &(coll_fid, child_bidx) in child_specs {
                                let children: &[RecordId] = if self.use_filter {
                                    view_cache
                                        .map(|vc| vc.visible_children(doc, parent_rid, coll_fid))
                                        .unwrap_or(&[])
                                } else {
                                    doc.record(parent_rid)
                                        .map(|r| r.children(coll_fid))
                                        .unwrap_or(&[])
                                };
                                self.block_records[child_bidx].extend_from_slice(children);
                                let parents_vec = &mut self.block_parent_idx[child_bidx];
                                parents_vec.resize(parents_vec.len() + children.len(), p_idx_i32);
                            }
                        }
                        *parent_row = end_row;
                        if *parent_row >= total_parents {
                            *parent_bidx += 1;
                            *parent_row = 0;
                        }
                        if started.elapsed() >= budget {
                            return ProjectionStepResult::InProgress;
                        }
                    }

                    // Concluiu coleta hierárquica; verifica se precisa contar ocultos pelo filtro.
                    if !self.respect_sheet_filter {
                        if let Some(vc) = view_cache {
                            let mut vis_recs: Vec<Vec<RecordId>> =
                                vec![Vec::new(); self.ordered_types.len()];
                            if let Some(root_bidx) = self
                                .ordered_types
                                .iter()
                                .position(|&t| t == doc.schema.root_type)
                            {
                                vis_recs[root_bidx].extend_from_slice(vc.visible_roots(doc));
                            }
                            self.phase = ProjectorPhase::CountVisible {
                                parent_bidx: 0,
                                parent_row: 0,
                                vis_recs,
                            };
                            if started.elapsed() >= budget {
                                return ProjectionStepResult::InProgress;
                            }
                            continue;
                        }
                    }

                    self.phase = ProjectorPhase::ProjectColumns {
                        bidx: 0,
                        col_idx: 0,
                        cur_col: None,
                        completed_cols_in_block: Vec::new(),
                    };
                    if started.elapsed() >= budget {
                        return ProjectionStepResult::InProgress;
                    }
                }
                ProjectorPhase::CountVisible {
                    parent_bidx,
                    parent_row,
                    vis_recs,
                } => {
                    let Some(vc) = view_cache else {
                        self.hidden_records_included = 0;
                        self.phase = ProjectorPhase::ProjectColumns {
                            bidx: 0,
                            col_idx: 0,
                            cur_col: None,
                            completed_cols_in_block: Vec::new(),
                        };
                        continue;
                    };
                    while *parent_bidx < self.ordered_types.len() {
                        let p_bidx = *parent_bidx;
                        if self.included_children_of[p_bidx].is_empty() {
                            *parent_bidx += 1;
                            *parent_row = 0;
                            continue;
                        }
                        let total_parents = vis_recs[p_bidx].len();
                        let end_row = (*parent_row + HIER_BATCH_SIZE).min(total_parents);
                        let child_specs = &self.included_children_of[p_bidx];
                        for p_row_idx in *parent_row..end_row {
                            let parent_rid = vis_recs[p_bidx][p_row_idx];
                            for &(coll_fid, child_bidx) in child_specs {
                                let vis_children = vc.visible_children(doc, parent_rid, coll_fid);
                                vis_recs[child_bidx].extend_from_slice(vis_children);
                            }
                        }
                        *parent_row = end_row;
                        if *parent_row >= total_parents {
                            *parent_bidx += 1;
                            *parent_row = 0;
                        }
                        if started.elapsed() >= budget {
                            return ProjectionStepResult::InProgress;
                        }
                    }
                    let total_included: usize = self.block_records.iter().map(Vec::len).sum();
                    let visible_count: usize = vis_recs.iter().map(Vec::len).sum();
                    self.hidden_records_included = total_included.saturating_sub(visible_count);
                    self.phase = ProjectorPhase::ProjectColumns {
                        bidx: 0,
                        col_idx: 0,
                        cur_col: None,
                        completed_cols_in_block: Vec::new(),
                    };
                    if started.elapsed() >= budget {
                        return ProjectionStepResult::InProgress;
                    }
                }
                ProjectorPhase::ProjectColumns {
                    bidx,
                    col_idx,
                    cur_col,
                    completed_cols_in_block,
                } => {
                    while *bidx < self.ordered_types.len() {
                        let cur_bidx = *bidx;
                        let tid = self.ordered_types[cur_bidx];
                        let recs = &self.block_records[cur_bidx];
                        let chosen = &self.chosen_fields_per_block[cur_bidx];

                        if *col_idx >= chosen.len() {
                            let block_name = doc
                                .schema
                                .type_def(tid)
                                .map(|td| td.name.clone())
                                .unwrap_or_default();
                            let is_bridge_only = chosen.is_empty();
                            self.completed_blocks.push(ProjectedBlock {
                                type_id: tid,
                                name: block_name,
                                parent_block_idx: self.parent_block_idx_vec[cur_bidx],
                                is_bridge_only,
                                row_count: recs.len(),
                                parent_idx: std::mem::take(&mut self.block_parent_idx[cur_bidx]),
                                columns: std::mem::take(completed_cols_in_block),
                            });
                            *bidx += 1;
                            *col_idx = 0;
                            continue;
                        }

                        if cur_col.is_none() {
                            let fid = chosen[*col_idx];
                            let Some(field) = doc.schema.type_def(tid).and_then(|td| td.field(fid))
                            else {
                                *col_idx += 1;
                                continue;
                            };
                            let sk = field.scalar_kind().unwrap_or(ScalarKind::Text);
                            let format = ProjectedFormatHint::from_field(field, sk);
                            let (kind, values) = match sk {
                                ScalarKind::Text => (
                                    ProjectedColumnKind::Text,
                                    InProgressColumnValues::Text {
                                        indices: Vec::with_capacity(recs.len()),
                                    },
                                ),
                                ScalarKind::Number => (
                                    ProjectedColumnKind::Number,
                                    InProgressColumnValues::NumberCollecting {
                                        raw_decimals: Vec::with_capacity(recs.len()),
                                        max_scale: 0,
                                    },
                                ),
                                ScalarKind::Date => (
                                    ProjectedColumnKind::Date,
                                    InProgressColumnValues::Date {
                                        days: Vec::with_capacity(recs.len()),
                                    },
                                ),
                                ScalarKind::Boolean => (
                                    ProjectedColumnKind::Boolean,
                                    InProgressColumnValues::Boolean {
                                        flags: Vec::with_capacity(recs.len()),
                                    },
                                ),
                            };
                            *cur_col = Some(Box::new(InProgressColumn {
                                field_id: field.id,
                                name: field.name.clone(),
                                kind,
                                format,
                                is_calc: field.is_calculated(),
                                row_cursor: 0,
                                values,
                                errors: Vec::new(),
                            }));
                        }

                        let col_state = cur_col.as_deref_mut().unwrap();
                        let fid = col_state.field_id;
                        let is_calc = col_state.is_calc;
                        let batch_size = if is_calc || has_any_overrides {
                            FORMULA_CELL_BATCH_SIZE
                        } else {
                            RAW_CELL_BATCH_SIZE
                        };

                        let eval_at = |rid: RecordId| -> EvalValue {
                            let addr = CellAddress::new(rid, fid);
                            let need_eval = is_calc
                                || (has_any_overrides && doc.cell_overrides.contains_key(&addr));
                            if need_eval {
                                if let Some(vc) = view_cache {
                                    eval_cache.eval_cell(doc, vc, addr, is_en)
                                } else {
                                    eval_cache.eval_cell(doc, &AllRecordsScope, addr, is_en)
                                }
                            } else {
                                EvalValue::from_core_value(doc.cell_value(addr))
                            }
                        };

                        let finished_col = match &mut col_state.values {
                            InProgressColumnValues::Text { indices } => {
                                let end = (col_state.row_cursor + batch_size).min(recs.len());
                                for (offset, &rid) in
                                    recs[col_state.row_cursor..end].iter().enumerate()
                                {
                                    let row_idx = col_state.row_cursor + offset;
                                    match eval_at(rid) {
                                        EvalValue::Null => indices.push(-1),
                                        EvalValue::Text(s) => {
                                            indices.push(self.string_pool.intern(&s))
                                        }
                                        EvalValue::Error(e) => {
                                            col_state
                                                .errors
                                                .push((row_idx as u32, e.code(is_en).to_string()));
                                            indices.push(-1);
                                        }
                                        other => {
                                            let s = eval_value_to_plain_text(&other, is_en);
                                            if s.is_empty() {
                                                indices.push(-1);
                                            } else {
                                                indices.push(self.string_pool.intern(&s));
                                            }
                                        }
                                    }
                                }
                                col_state.row_cursor = end;
                                end >= recs.len()
                            }
                            InProgressColumnValues::NumberCollecting {
                                raw_decimals,
                                max_scale,
                            } => {
                                let end = (col_state.row_cursor + batch_size).min(recs.len());
                                for (offset, &rid) in
                                    recs[col_state.row_cursor..end].iter().enumerate()
                                {
                                    let row_idx = col_state.row_cursor + offset;
                                    match eval_at(rid) {
                                        EvalValue::Null => raw_decimals.push(None),
                                        EvalValue::Number(d) => {
                                            *max_scale = (*max_scale).max(d.scale());
                                            raw_decimals.push(Some(d));
                                        }
                                        EvalValue::Error(e) => {
                                            col_state
                                                .errors
                                                .push((row_idx as u32, e.code(is_en).to_string()));
                                            raw_decimals.push(None);
                                        }
                                        EvalValue::Text(s) => {
                                            if let Ok(d) = Decimal::parse_user_input(&s) {
                                                *max_scale = (*max_scale).max(d.scale());
                                                raw_decimals.push(Some(d));
                                            } else {
                                                if !s.trim().is_empty() {
                                                    col_state.errors.push((row_idx as u32, s));
                                                }
                                                raw_decimals.push(None);
                                            }
                                        }
                                        _ => raw_decimals.push(None),
                                    }
                                }
                                col_state.row_cursor = end;
                                if end >= recs.len() {
                                    let collected = std::mem::take(raw_decimals);
                                    let sc = *max_scale;
                                    let cap = collected.len();
                                    col_state.values = InProgressColumnValues::NumberRescaling {
                                        raw_decimals: collected,
                                        max_scale: sc,
                                        mantissas: Vec::with_capacity(cap),
                                        rescale_cursor: 0,
                                    };
                                }
                                false
                            }
                            InProgressColumnValues::NumberRescaling {
                                raw_decimals,
                                max_scale,
                                mantissas,
                                rescale_cursor,
                            } => {
                                let end =
                                    (*rescale_cursor + RESCALE_BATCH_SIZE).min(raw_decimals.len());
                                for opt_d in &raw_decimals[*rescale_cursor..end] {
                                    match opt_d {
                                        None => mantissas.push(None),
                                        Some(d) => {
                                            if let Some(scaled) =
                                                rescale_decimal_mantissa(*d, *max_scale)
                                            {
                                                mantissas
                                                    .push(Some(MantissaJson::from_i128(scaled)));
                                            } else {
                                                mantissas.push(None);
                                            }
                                        }
                                    }
                                }
                                *rescale_cursor = end;
                                end >= raw_decimals.len()
                            }
                            InProgressColumnValues::Date { days } => {
                                let end = (col_state.row_cursor + batch_size).min(recs.len());
                                for (offset, &rid) in
                                    recs[col_state.row_cursor..end].iter().enumerate()
                                {
                                    let row_idx = col_state.row_cursor + offset;
                                    let val = eval_at(rid);
                                    match &val {
                                        EvalValue::Null => days.push(None),
                                        EvalValue::Error(e) => {
                                            col_state
                                                .errors
                                                .push((row_idx as u32, e.code(is_en).to_string()));
                                            days.push(None);
                                        }
                                        _ => days.push(value_to_timeline_num(&val)),
                                    }
                                }
                                col_state.row_cursor = end;
                                end >= recs.len()
                            }
                            InProgressColumnValues::Boolean { flags } => {
                                let end = (col_state.row_cursor + batch_size).min(recs.len());
                                for (offset, &rid) in
                                    recs[col_state.row_cursor..end].iter().enumerate()
                                {
                                    let row_idx = col_state.row_cursor + offset;
                                    match eval_at(rid) {
                                        EvalValue::Null => flags.push(None),
                                        EvalValue::Boolean(b) => flags.push(Some(u8::from(b))),
                                        EvalValue::Error(e) => {
                                            col_state
                                                .errors
                                                .push((row_idx as u32, e.code(is_en).to_string()));
                                            flags.push(None);
                                        }
                                        _ => flags.push(None),
                                    }
                                }
                                col_state.row_cursor = end;
                                end >= recs.len()
                            }
                        };

                        if finished_col {
                            let done = cur_col.take().unwrap();
                            let values = match done.values {
                                InProgressColumnValues::Text { indices } => {
                                    ProjectedColumnValues::Text { indices }
                                }
                                InProgressColumnValues::NumberRescaling {
                                    max_scale,
                                    mantissas,
                                    ..
                                } => ProjectedColumnValues::Number {
                                    scale: max_scale,
                                    mantissas,
                                },
                                InProgressColumnValues::Date { days } => {
                                    ProjectedColumnValues::Date { days }
                                }
                                InProgressColumnValues::Boolean { flags } => {
                                    ProjectedColumnValues::Boolean { flags }
                                }
                                InProgressColumnValues::NumberCollecting { .. } => unreachable!(),
                            };
                            completed_cols_in_block.push(ProjectedColumn {
                                field_id: done.field_id,
                                name: done.name,
                                kind: done.kind,
                                format: done.format,
                                values,
                                errors: done.errors,
                            });
                            *col_idx += 1;
                        }

                        if started.elapsed() >= budget {
                            return ProjectionStepResult::InProgress;
                        }
                    }

                    let snap = ProjectedSnapshot {
                        version: SNAPSHOT_FORMAT_VERSION,
                        sheet_id: self.opts.sheet_id,
                        sheet_name: self.opts.sheet_name.clone(),
                        doc_title: self.opts.doc_title.clone(),
                        data_revision: self.opts.data_revision,
                        locale: self.opts.locale.code().to_string(),
                        decimal_sep: self.opts.number_locale.decimal_sep,
                        thousands_sep: self.opts.number_locale.thousands_sep,
                        bool_true: self.opts.number_locale.bool_true().to_string(),
                        bool_false: self.opts.number_locale.bool_false().to_string(),
                        respect_sheet_filter: self.respect_sheet_filter,
                        hidden_records_included: self.hidden_records_included,
                        string_pool: std::mem::take(&mut self.string_pool.pool),
                        blocks: std::mem::take(&mut self.completed_blocks),
                        sheets: Vec::new(),
                    };
                    self.phase = ProjectorPhase::Done;
                    return ProjectionStepResult::Finished(Box::new(snap));
                }
                ProjectorPhase::Done => {
                    return ProjectionStepResult::InProgress;
                }
            }
        }
    }
}

/// Descritor leve de uma aba de origem agendada no [`MultiSheetSlicedProjector`].
#[derive(Clone, Debug)]
pub struct MultiSheetPlanEntry {
    pub sheet_id: SheetId,
    pub sheet_name: String,
    pub data_revision: u64,
}

/// Extrator cooperativo fatiado para dashboards multi-abas (`SheetKind::Dashboard`).
///
/// Extrai **somente** as abas efetivamente referenciadas por componentes e **somente** os campos
/// escolhidos em cada aba, respeitando o mesmo orçamento de 5 ms por fatia na thread de UI e
/// compartilhando um único `string_pool` deduplicado, sem jamais clonar `Arc<Document>`.
pub struct MultiSheetSlicedProjector {
    owner_opts: DashboardProjectionOptions,
    respect_sheet_filter: bool,
    plan: Vec<MultiSheetPlanEntry>,
    cursor: usize,
    active_sub: Option<SlicedDashboardProjector>,
    string_pool: StringPoolBuilder,
    completed_sheets: Vec<ProjectedSheetData>,
    total_hidden_records: usize,
    finished: bool,
}

impl MultiSheetSlicedProjector {
    #[must_use]
    pub fn new(
        owner_opts: DashboardProjectionOptions,
        respect_sheet_filter: bool,
        plan: Vec<MultiSheetPlanEntry>,
    ) -> Self {
        Self {
            owner_opts,
            respect_sheet_filter,
            plan,
            cursor: 0,
            active_sub: None,
            string_pool: StringPoolBuilder::default(),
            completed_sheets: Vec::new(),
            total_hidden_records: 0,
            finished: false,
        }
    }

    /// Retorna o `SheetId` da próxima aba cujo `&Document` precisa ser fornecido em [`Self::step_current_sheet`].
    #[must_use]
    pub fn current_sheet_id(&self) -> Option<SheetId> {
        self.plan.get(self.cursor).map(|e| e.sheet_id)
    }

    /// Finaliza imediatamente quando o dashboard não referencia nenhuma aba de origem.
    #[must_use]
    pub fn finish_empty(mut self) -> ProjectedSnapshot {
        self.finished = true;
        ProjectedSnapshot {
            version: SNAPSHOT_FORMAT_VERSION,
            sheet_id: self.owner_opts.sheet_id,
            sheet_name: self.owner_opts.sheet_name,
            doc_title: self.owner_opts.doc_title,
            data_revision: self.owner_opts.data_revision,
            locale: self.owner_opts.locale.code().to_string(),
            decimal_sep: self.owner_opts.number_locale.decimal_sep,
            thousands_sep: self.owner_opts.number_locale.thousands_sep,
            bool_true: self.owner_opts.number_locale.bool_true().to_string(),
            bool_false: self.owner_opts.number_locale.bool_false().to_string(),
            respect_sheet_filter: self.respect_sheet_filter,
            hidden_records_included: 0,
            string_pool: Vec::new(),
            blocks: Vec::new(),
            sheets: Vec::new(),
        }
    }

    /// Executa uma fatia cooperativa na aba atualmente apontada por [`Self::current_sheet_id`].
    pub fn step_current_sheet(
        &mut self,
        dashboard: &DashboardDef,
        doc: &Document,
        view_cache: Option<&ViewCache>,
        eval_cache: &EvalCache,
        budget: Duration,
    ) -> ProjectionStepResult {
        if self.finished {
            return ProjectionStepResult::InProgress;
        }
        let Some(entry) = self.plan.get(self.cursor).cloned() else {
            self.finished = true;
            return ProjectionStepResult::Finished(Box::new(self.build_final_snapshot()));
        };

        if self.active_sub.is_none() {
            let ref_types =
                dashboard.referenced_types_for_sheet(entry.sheet_id, self.owner_opts.sheet_id);
            let ref_fields =
                dashboard.referenced_fields_for_sheet(entry.sheet_id, self.owner_opts.sheet_id);
            let sub_opts = DashboardProjectionOptions {
                sheet_id: entry.sheet_id,
                sheet_name: entry.sheet_name.clone(),
                doc_title: self.owner_opts.doc_title.clone(),
                data_revision: entry.data_revision,
                locale: self.owner_opts.locale,
                number_locale: self.owner_opts.number_locale,
            };
            let pool = std::mem::take(&mut self.string_pool);
            self.active_sub = Some(SlicedDashboardProjector::new_with_refs(
                doc,
                self.respect_sheet_filter,
                &ref_types,
                &ref_fields,
                view_cache,
                sub_opts,
                pool,
            ));
        }

        let sub = self.active_sub.as_mut().unwrap();
        match sub.step(doc, view_cache, eval_cache, budget) {
            ProjectionStepResult::InProgress => ProjectionStepResult::InProgress,
            ProjectionStepResult::Finished(sub_snap) => {
                // Restaura o string_pool compartilhado (com todas as strings já internadas).
                let finished_sub = self.active_sub.take().unwrap();
                let mut rebuilt_pool = finished_sub.string_pool;
                rebuilt_pool.pool = sub_snap.string_pool;
                self.string_pool = rebuilt_pool;

                self.total_hidden_records = self
                    .total_hidden_records
                    .saturating_add(sub_snap.hidden_records_included);
                self.completed_sheets.push(ProjectedSheetData {
                    sheet_id: entry.sheet_id,
                    sheet_name: entry.sheet_name,
                    data_revision: entry.data_revision,
                    hidden_records_included: sub_snap.hidden_records_included,
                    blocks: sub_snap.blocks,
                });
                self.cursor += 1;
                if self.cursor >= self.plan.len() {
                    self.finished = true;
                    ProjectionStepResult::Finished(Box::new(self.build_final_snapshot()))
                } else {
                    ProjectionStepResult::InProgress
                }
            }
        }
    }

    fn build_final_snapshot(&mut self) -> ProjectedSnapshot {
        ProjectedSnapshot {
            version: SNAPSHOT_FORMAT_VERSION,
            sheet_id: self.owner_opts.sheet_id,
            sheet_name: self.owner_opts.sheet_name.clone(),
            doc_title: self.owner_opts.doc_title.clone(),
            data_revision: self.owner_opts.data_revision,
            locale: self.owner_opts.locale.code().to_string(),
            decimal_sep: self.owner_opts.number_locale.decimal_sep,
            thousands_sep: self.owner_opts.number_locale.thousands_sep,
            bool_true: self.owner_opts.number_locale.bool_true().to_string(),
            bool_false: self.owner_opts.number_locale.bool_false().to_string(),
            respect_sheet_filter: self.respect_sheet_filter,
            hidden_records_included: self.total_hidden_records,
            string_pool: std::mem::take(&mut self.string_pool.pool),
            blocks: Vec::new(),
            sheets: std::mem::take(&mut self.completed_sheets),
        }
    }
}

/// Entrada síncrona de uma aba de origem para [`project_multi_sheet_dashboard_data`].
pub struct MultiSheetSourceInput<'a> {
    pub sheet_id: SheetId,
    pub sheet_name: String,
    pub data_revision: u64,
    pub doc: &'a Document,
    pub view_cache: Option<&'a ViewCache>,
    pub eval_cache: &'a EvalCache,
}

/// Projeta de forma síncrona um dashboard multi-abas (`SheetKind::Dashboard`) extraindo apenas
/// as abas efetivamente referenciadas por `dashboard` e apenas os campos escolhidos.
#[must_use]
pub fn project_multi_sheet_dashboard_data(
    dashboard: &DashboardDef,
    sources: &[MultiSheetSourceInput<'_>],
    owner_opts: &DashboardProjectionOptions,
) -> ProjectedSnapshot {
    let used_set: HashSet<SheetId> = dashboard.explicit_referenced_sheets().into_iter().collect();
    let active_sources: Vec<&MultiSheetSourceInput<'_>> = sources
        .iter()
        .filter(|s| used_set.contains(&s.sheet_id))
        .collect();
    let plan: Vec<MultiSheetPlanEntry> = active_sources
        .iter()
        .map(|s| MultiSheetPlanEntry {
            sheet_id: s.sheet_id,
            sheet_name: s.sheet_name.clone(),
            data_revision: s.data_revision,
        })
        .collect();
    let mut projector =
        MultiSheetSlicedProjector::new(owner_opts.clone(), dashboard.respect_sheet_filter, plan);
    if active_sources.is_empty() {
        return projector.finish_empty();
    }
    loop {
        let Some(cur_sid) = projector.current_sheet_id() else {
            return projector.finish_empty();
        };
        let src = active_sources
            .iter()
            .find(|s| s.sheet_id == cur_sid)
            .expect("source present in plan");
        match projector.step_current_sheet(
            dashboard,
            src.doc,
            src.view_cache,
            src.eval_cache,
            Duration::MAX,
        ) {
            ProjectionStepResult::Finished(snap) => return *snap,
            ProjectionStepResult::InProgress => {}
        }
    }
}

/// Projeta os dados de `doc` segundo `dashboard`, avaliando fórmulas via `EvalCache` fornecido
/// (suportando fórmulas entre abas quando `eval_cache` possui `CrossSheetSnapshot`) sem incluir
/// nenhum campo não escolhido.
#[must_use]
pub fn project_dashboard_data_with_eval_cache(
    doc: &Document,
    dashboard: &DashboardDef,
    view_cache: Option<&ViewCache>,
    eval_cache: &EvalCache,
    opts: &DashboardProjectionOptions,
) -> ProjectedSnapshot {
    let mut projector = SlicedDashboardProjector::new(doc, dashboard, view_cache, opts.clone());
    loop {
        match projector.step(doc, view_cache, eval_cache, Duration::MAX) {
            ProjectionStepResult::Finished(snap) => return *snap,
            ProjectionStepResult::InProgress => {}
        }
    }
}

/// Projeta os dados de `doc` segundo `dashboard`, avaliando fórmulas via `EvalCache` sem
/// incluir nenhum campo não escolhido.
#[must_use]
pub fn project_dashboard_data(
    doc: &Document,
    dashboard: &DashboardDef,
    view_cache: Option<&ViewCache>,
    opts: &DashboardProjectionOptions,
) -> ProjectedSnapshot {
    let owned_eval_cache = if view_cache.is_none() {
        Some(EvalCache::default())
    } else {
        None
    };
    let eval_cache: &EvalCache = match view_cache {
        Some(vc) => &vc.eval_cache,
        None => owned_eval_cache.as_ref().unwrap(),
    };
    project_dashboard_data_with_eval_cache(doc, dashboard, view_cache, eval_cache, opts)
}

/// Resultado de um trabalho de compressão concluído em thread dedicada.
#[derive(Clone, Debug)]
pub struct CompressedJobOutput {
    pub generation: u64,
    pub snapshot: ProjectedSnapshot,
    pub compressed: CompressedSnapshot,
}

struct CompressionJob {
    generation: u64,
    snapshot: ProjectedSnapshot,
    fast: bool,
}

/// Worker dedicado que serializa e comprime `ProjectedSnapshot` em `gzip` fora da thread de UI.
///
/// Nunca segura `Arc<Document>`: recebe apenas os vetores colunares já extraídos e chama
/// `on_ready()` uma única vez ao concluir (zero quadros ociosos quando parado).
pub struct SnapshotCompressor {
    job_tx: Option<mpsc::Sender<CompressionJob>>,
    out_rx: mpsc::Receiver<CompressedJobOutput>,
    join: Option<JoinHandle<()>>,
}

impl SnapshotCompressor {
    pub fn spawn(on_ready: Arc<dyn Fn() + Send + Sync>) -> Self {
        let (job_tx, job_rx) = mpsc::channel::<CompressionJob>();
        let (out_tx, out_rx) = mpsc::channel::<CompressedJobOutput>();
        let join = thread::Builder::new()
            .name("nestor-dash-gzip".to_string())
            .spawn(move || {
                while let Ok(mut job) = job_rx.recv() {
                    // Coalesce: se chegaram snapshots mais novos enquanto comprimia, pula obsoletos.
                    while let Ok(newer) = job_rx.try_recv() {
                        job = newer;
                    }
                    if let Ok(compressed) = encode_snapshot_gzip(&job.snapshot, job.fast) {
                        if out_tx
                            .send(CompressedJobOutput {
                                generation: job.generation,
                                snapshot: job.snapshot,
                                compressed,
                            })
                            .is_ok()
                        {
                            (on_ready)();
                        }
                    }
                }
            })
            .ok();
        Self {
            job_tx: Some(job_tx),
            out_rx,
            join,
        }
    }

    /// Enfileira um snapshot já extraído para serialização JSON + `gzip` em 2º plano.
    pub fn submit(&self, generation: u64, snapshot: ProjectedSnapshot, fast: bool) {
        if let Some(tx) = &self.job_tx {
            let _ = tx.send(CompressionJob {
                generation,
                snapshot,
                fast,
            });
        }
    }

    /// Drena resultados concluídos sem bloquear.
    pub fn drain_ready(&self) -> Vec<CompressedJobOutput> {
        let mut out = Vec::new();
        while let Ok(item) = self.out_rx.try_recv() {
            out.push(item);
        }
        out
    }
}

impl Drop for SnapshotCompressor {
    fn drop(&mut self) {
        self.job_tx.take();
        if let Some(h) = self.join.take() {
            let _ = h.join();
        }
    }
}

fn rescale_decimal_mantissa(d: Decimal, target_scale: u8) -> Option<i128> {
    let diff = target_scale.checked_sub(d.scale())?;
    let mut m = d.mantissa();
    for _ in 0..diff {
        m = m.checked_mul(10)?;
    }
    Some(m)
}

fn eval_value_to_plain_text(val: &EvalValue, is_en: bool) -> String {
    match val {
        EvalValue::Null | EvalValue::List(_) => String::new(),
        EvalValue::Text(s) => s.clone(),
        EvalValue::Number(d) => d.to_string_canonical(),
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
            let ds = if is_en {
                date.format_iso()
            } else {
                date.format_pt_br()
            };
            format!("{ds} {h:02}:{m:02}")
        }
        EvalValue::Time(s) => format!("{:02}:{:02}", s / 3600, (s % 3600) / 60),
        EvalValue::Duration(s) => format!("{:02}:{:02}", s / 3600, (s.abs() % 3600) / 60),
        EvalValue::Boolean(b) => if *b { "true" } else { "false" }.to_string(),
        EvalValue::Error(e) => e.code(is_en).to_string(),
    }
}

/// Serializa e comprime o snapshot em `gzip` (rápido para modo editor ou padrão para exportação).
pub fn encode_snapshot_gzip(
    snapshot: &ProjectedSnapshot,
    fast: bool,
) -> Result<CompressedSnapshot, std::io::Error> {
    let json = serde_json::to_vec(snapshot)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let level = if fast {
        Compression::fast()
    } else {
        Compression::default()
    };
    let mut enc = GzEncoder::new(Vec::with_capacity(json.len() / 4), level);
    enc.write_all(&json)?;
    let gzip_bytes = enc.finish()?;
    let total_rows: usize = snapshot.blocks.iter().map(|b| b.row_count).sum::<usize>()
        + snapshot
            .sheets
            .iter()
            .flat_map(|s| s.blocks.iter())
            .map(|b| b.row_count)
            .sum::<usize>();
    let included_sheets = if !snapshot.sheets.is_empty() {
        snapshot
            .sheets
            .iter()
            .map(|s| s.sheet_name.clone())
            .collect()
    } else if !snapshot.blocks.is_empty() || !snapshot.sheet_name.is_empty() {
        vec![snapshot.sheet_name.clone()]
    } else {
        Vec::new()
    };
    let collect_block_fields = |blocks: &[ProjectedBlock]| -> Vec<String> {
        let mut out = Vec::new();
        for blk in blocks {
            for col in &blk.columns {
                out.push(format!("{}.{}", blk.name, col.name));
            }
        }
        out
    };
    let sheet_fields = if !snapshot.sheets.is_empty() {
        snapshot
            .sheets
            .iter()
            .map(|s| ProjectedSheetFields {
                sheet_name: s.sheet_name.clone(),
                fields: collect_block_fields(&s.blocks),
            })
            .collect()
    } else if !snapshot.blocks.is_empty() || !snapshot.sheet_name.is_empty() {
        vec![ProjectedSheetFields {
            sheet_name: snapshot.sheet_name.clone(),
            fields: collect_block_fields(&snapshot.blocks),
        }]
    } else {
        Vec::new()
    };
    Ok(CompressedSnapshot {
        revision: snapshot.data_revision,
        json_bytes: json.len(),
        gzip_bytes,
        total_rows,
        hidden_records_included: snapshot.hidden_records_included,
        included_sheets,
        sheet_fields,
    })
}

/// Descomprime bytes `gzip` e devolve `(json_utf8, ProjectedSnapshot)` para validação/testes.
pub fn decode_snapshot_gzip(
    gzip_bytes: &[u8],
) -> Result<(String, ProjectedSnapshot), std::io::Error> {
    let mut dec = GzDecoder::new(gzip_bytes);
    let mut raw = String::new();
    dec.read_to_string(&mut raw)?;
    let snap: ProjectedSnapshot = serde_json::from_str(&raw)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    Ok((raw, snap))
}

#[cfg(test)]
mod tests {
    use super::*;
    use nestor_core::{
        synthetic::build_demo_document, DashboardAggKind, DashboardWidget, FieldDef, GridRect,
        Operation, SchemaOp, UndoHistory, Value, WidgetId,
    };
    use nestor_view::aggregate::AggStream;
    use nestor_view::{AggKind, ColumnFilter, ViewState};

    fn default_opts() -> DashboardProjectionOptions {
        DashboardProjectionOptions {
            sheet_id: SheetId::new(),
            sheet_name: "Pedidos".to_string(),
            doc_title: "pedidos-2026".to_string(),
            data_revision: 1,
            locale: Locale::PtBr,
            number_locale: NumberLocale::PT_BR,
        }
    }

    #[test]
    fn privacy_projection_gzip_decompressed_and_string_pool_contain_zero_unchosen_fields() {
        let (mut doc, ids) = build_demo_document();
        let mut hist = UndoHistory::new();

        // Adiciona campos sensíveis em Pedido e em Itens que NÃO serão escolhidos no dashboard.
        let secret_cpf = FieldDef::scalar("CPF_SECRETO_CLIENTE", ScalarKind::Text);
        let secret_cpf_id = secret_cpf.id;
        let secret_notes = FieldDef::scalar("OBSERVACAO_CONFIDENCIAL", ScalarKind::Text);
        let secret_notes_id = secret_notes.id;

        hist.apply(
            &mut doc,
            Operation::Schema(SchemaOp::AddField {
                type_id: ids.root_type,
                field: secret_cpf,
                index: 1,
            }),
            "Add CPF",
        )
        .unwrap();
        hist.apply(
            &mut doc,
            Operation::Schema(SchemaOp::AddField {
                type_id: ids.item_type,
                field: secret_notes,
                index: 1,
            }),
            "Add Obs",
        )
        .unwrap();

        for (i, &rid) in doc.root_records.clone().iter().enumerate() {
            doc.record_mut(rid)
                .unwrap()
                .set_scalar(secret_cpf_id, Value::Text(format!("999.888.777-0{i}")));
            let items = doc.record(rid).unwrap().children(ids.ped_itens).to_vec();
            for (j, item_id) in items.into_iter().enumerate() {
                doc.record_mut(item_id).unwrap().set_scalar(
                    secret_notes_id,
                    Value::Text(format!("SEGREDO_INTERNO_{i}_{j}")),
                );
            }
        }

        // Dashboard escolhe APENAS Lotes[Qtd] (nível 3) -> Pedido e Itens entram só como pontes!
        let dash = DashboardDef {
            widgets: vec![DashboardWidget::kpi(
                WidgetId::from_u128(1),
                Some("Qtd Lotes".into()),
                GridRect::new(0, 0, 4, 2),
                ids.lote_type,
                Some(ids.lote_qtd),
                DashboardAggKind::Sum,
            )],
            ..DashboardDef::new_empty()
        };

        let snap = project_dashboard_data(&doc, &dash, None, &default_opts());
        let compressed = encode_snapshot_gzip(&snap, false).unwrap();

        // Descomprime o gzip e inspeciona o texto completo E o string_pool!
        let (decompressed_json, parsed) = decode_snapshot_gzip(&compressed.gzip_bytes).unwrap();

        // Blocos ancestrais Pedido e Itens entram APENAS como ponte (0 colunas).
        assert_eq!(parsed.blocks.len(), 3);
        assert!(parsed.blocks[0].is_bridge_only);
        assert!(parsed.blocks[0].columns.is_empty());
        assert!(parsed.blocks[1].is_bridge_only);
        assert!(parsed.blocks[1].columns.is_empty());
        assert!(!parsed.blocks[2].is_bridge_only);
        assert_eq!(parsed.blocks[2].columns.len(), 1);
        assert_eq!(parsed.blocks[2].columns[0].field_id, ids.lote_qtd);

        // Nenhuma string de campo sensível (nem nomes de campos não escolhidos como Cliente/Produto) no JSON descomprimido nem no string_pool!
        for forbidden in [
            "CPF_SECRETO_CLIENTE",
            "999.888.777",
            "OBSERVACAO_CONFIDENCIAL",
            "SEGREDO_INTERNO",
            "Teclado Mecânico",
            "Pagamentos",
            "Anexos",
        ] {
            assert!(
                !decompressed_json.contains(forbidden),
                "vazamento no JSON descomprimido: '{forbidden}'"
            );
            assert!(
                !parsed.string_pool.iter().any(|s| s.contains(forbidden)),
                "vazamento no string_pool: '{forbidden}'"
            );
        }
        assert!(parsed.string_pool.is_empty());
    }

    #[test]
    fn projection_evaluates_formulas_and_tracks_hidden_filtered_records() {
        let (mut doc, ids) = build_demo_document();
        let mut hist = UndoHistory::new();

        // Coluna calculada em Itens: Subtotal = Qtde * Unitário (fórmula canônica por UUID).
        let mut f_sub = FieldDef::scalar("Subtotal", ScalarKind::Number);
        f_sub.formula = Some(format!("=@F({})*@F({})", ids.item_qtde.0, ids.item_unit.0));
        let sub_id = f_sub.id;
        hist.apply(
            &mut doc,
            Operation::Schema(SchemaOp::AddField {
                type_id: ids.item_type,
                field: f_sub,
                index: 3,
            }),
            "Add Subtotal",
        )
        .unwrap();

        // Aplica filtro na visão da grade ocultando parte dos pedidos.
        let mut view = ViewState::new();
        let first_client = doc
            .record(doc.root_records[0])
            .unwrap()
            .get_scalar(ids.ped_cliente)
            .clone();
        let Value::Text(client_name) = first_client else {
            panic!("esperado texto");
        };
        let cf = ColumnFilter {
            condition: Some(nestor_view::FilterCondition {
                op: nestor_view::FilterOp::Eq,
                operand: client_name,
            }),
            ..ColumnFilter::default()
        };
        view.filters.insert(ids.ped_cliente, cf);
        let vc = ViewCache::build(&doc, &view);

        let dash_all = DashboardDef {
            respect_sheet_filter: false,
            widgets: vec![DashboardWidget::nested_table(
                WidgetId::from_u128(10),
                None,
                GridRect::new(0, 0, 12, 6),
                ids.root_type,
                vec![
                    (ids.root_type, vec![ids.ped_cliente], true),
                    (ids.item_type, vec![ids.item_prod, sub_id], true),
                ],
                true,
            )],
            ..DashboardDef::new_empty()
        };

        // 1) Com respect_sheet_filter = false, inclui todos os registros e contabiliza ocultos!
        let snap_all = project_dashboard_data(&doc, &dash_all, Some(&vc), &default_opts());
        assert_eq!(snap_all.blocks[0].row_count, doc.root_records.len());
        assert!(
            snap_all.hidden_records_included > 0,
            "deve acusar registros ocultos pelo filtro da grade incluídos na projeção"
        );

        // Confirma que a soma da coluna calculada projetada bate 100% com AggStream!
        let mut agg_ref = AggStream::new(&[AggKind::Sum, AggKind::Count]);
        for &rid in &doc.root_records {
            for &iid in doc.record(rid).unwrap().children(ids.ped_itens) {
                let ev = vc.eval_cache.eval_cell(
                    &doc,
                    &AllRecordsScope,
                    CellAddress::new(iid, sub_id),
                    false,
                );
                agg_ref.push(&ev.to_core_value());
            }
        }
        let ref_res = agg_ref.finish(&[AggKind::Sum, AggKind::Count]);
        let Value::Number(expected_sum) = ref_res[0].value else {
            panic!("esperado soma decimal");
        };

        let sub_col = &snap_all.blocks[1].columns[1];
        let ProjectedColumnValues::Number { scale, mantissas } = &sub_col.values else {
            panic!("esperado coluna numérica");
        };
        let proj_sum_mantissa: i128 = mantissas
            .iter()
            .filter_map(|m| m.as_ref().and_then(MantissaJson::to_i128))
            .sum();
        let proj_sum = Decimal::from_parts(proj_sum_mantissa, *scale).unwrap();
        assert_eq!(proj_sum, expected_sum);

        // 2) Com respect_sheet_filter = true, projeta apenas registros visíveis e hidden_records_included == 0.
        let mut dash_filtered = dash_all;
        dash_filtered.respect_sheet_filter = true;
        let snap_filt = project_dashboard_data(&doc, &dash_filtered, Some(&vc), &default_opts());
        assert_eq!(snap_filt.blocks[0].row_count, vc.visible_roots(&doc).len());
        assert_eq!(snap_filt.hidden_records_included, 0);
    }

    #[test]
    fn sliced_projection_matches_full_and_evaluates_cross_sheet_formulas() {
        use nestor_formulas::{
            compile_user_formula_in_workbook, ExternalSheetData, FormulaLocale, SheetSchemaRef,
            WorkbookDependencyGraph, WorkbookFormulaContext,
        };
        use std::sync::atomic::{AtomicUsize, Ordering};

        // Aba A (origem): tabela de preços por produto.
        let mut doc_prices = Document::new_empty_with_root("Precos", "Tabela");
        let p_tid = doc_prices.schema.root_type;
        let f_prod = FieldDef::scalar("Produto", ScalarKind::Text);
        let f_prod_id = f_prod.id;
        let f_preco = FieldDef::scalar("Preco", ScalarKind::Number);
        let f_preco_id = f_preco.id;
        let mut hist_a = UndoHistory::new();
        hist_a
            .apply(
                &mut doc_prices,
                Operation::Schema(SchemaOp::AddField {
                    type_id: p_tid,
                    field: f_prod,
                    index: 0,
                }),
                "prod",
            )
            .unwrap();
        hist_a
            .apply(
                &mut doc_prices,
                Operation::Schema(SchemaOp::AddField {
                    type_id: p_tid,
                    field: f_preco,
                    index: 1,
                }),
                "preco",
            )
            .unwrap();

        // Aba B (alvo): demo document + coluna calculada local + coluna com fórmula entre abas (BUSCAR).
        let (mut doc, ids) = build_demo_document();
        let mut first_products = Vec::new();
        for &rid in &doc.root_records {
            for &iid in doc.record(rid).unwrap().children(ids.ped_itens) {
                if let Value::Text(s) = doc.record(iid).unwrap().get_scalar(ids.item_prod) {
                    if !first_products.contains(s) {
                        first_products.push(s.clone());
                    }
                }
            }
        }
        for (i, prod_name) in first_products.iter().enumerate() {
            let rec_id = RecordId::new();
            let mut rec = nestor_core::Record::new(rec_id, p_tid, None);
            rec.set_scalar(f_prod_id, Value::Text(prod_name.clone()));
            rec.set_scalar(
                f_preco_id,
                Value::Number(Decimal::from_i64(((i + 1) * 100) as i64)),
            );
            assert!(doc_prices.insert_loaded_record(rec, i));
            doc_prices.root_records.push(rec_id);
        }

        let sid_prices = SheetId::new();
        let sid_orders = SheetId::new();
        let wb_ctx = WorkbookFormulaContext {
            active_sheet_id: Some(sid_orders),
            sheets: vec![
                SheetSchemaRef {
                    id: sid_prices,
                    name: "Precos",
                    schema: &doc_prices.schema,
                },
                SheetSchemaRef {
                    id: sid_orders,
                    name: "Pedidos",
                    schema: &doc.schema,
                },
            ],
        };
        let wb_dag = WorkbookDependencyGraph::from_context(&wb_ctx);

        let compiled = compile_user_formula_in_workbook(
            "=BUSCAR([Produto]; TUDO(Precos!Tabela[Produto]); TUDO(Precos!Tabela[Preco]))",
            sid_orders,
            ids.item_type,
            None,
            &wb_ctx,
            &wb_dag,
            FormulaLocale::PtBr,
        )
        .expect("fórmula entre abas válida");

        let mut f_cross = FieldDef::scalar("PrecoTabela", ScalarKind::Number);
        f_cross.formula = Some(compiled.canonical);
        let f_cross_id = f_cross.id;
        let mut hist_b = UndoHistory::new();
        hist_b
            .apply(
                &mut doc,
                Operation::Schema(SchemaOp::AddField {
                    type_id: ids.item_type,
                    field: f_cross,
                    index: 3,
                }),
                "Add PrecoTabela",
            )
            .unwrap();

        let eval_cache = EvalCache::new(&doc);
        let mut ext_map = HashMap::new();
        ext_map.insert(
            sid_prices,
            ExternalSheetData {
                doc: Arc::new(doc_prices),
                data_revision: 1,
            },
        );
        eval_cache.set_cross_sheets(Arc::new(ext_map));

        let dash = DashboardDef {
            widgets: vec![DashboardWidget::kpi(
                WidgetId::from_u128(77),
                Some("Preço Tabela".into()),
                GridRect::new(0, 0, 6, 3),
                ids.item_type,
                Some(f_cross_id),
                DashboardAggKind::Sum,
            )],
            ..DashboardDef::new_empty()
        };
        let opts = default_opts();
        let full = project_dashboard_data_with_eval_cache(&doc, &dash, None, &eval_cache, &opts);

        // Executa fatiado com orçamento mínimo (1 ns) para forçar múltiplas fatias!
        let mut projector = SlicedDashboardProjector::new(&doc, &dash, None, opts);
        let mut slices = 0usize;
        let sliced = loop {
            slices += 1;
            match projector.step(&doc, None, &eval_cache, Duration::from_nanos(1)) {
                ProjectionStepResult::InProgress => {}
                ProjectionStepResult::Finished(snap) => break *snap,
            }
        };
        assert!(
            slices >= 2,
            "orçamento de 1ns deve executar em múltiplas fatias"
        );
        assert_eq!(sliced, full);

        // Garante que a fórmula entre abas realmente avaliou valores > 0 (não nulos/erros).
        let ProjectedColumnValues::Number { mantissas, .. } = &sliced.blocks[1].columns[0].values
        else {
            panic!("esperado coluna numérica");
        };
        let non_null = mantissas.iter().filter(|m| m.is_some()).count();
        assert!(
            non_null > 0,
            "fórmula entre abas deve produzir valores numéricos"
        );
        assert!(sliced.blocks[1].columns[0].errors.is_empty());

        // Valida worker de compressão em 2º plano com notificação única e sem clonar Document.
        let wake_count = Arc::new(AtomicUsize::new(0));
        let wake_clone = Arc::clone(&wake_count);
        let compressor = SnapshotCompressor::spawn(Arc::new(move || {
            wake_clone.fetch_add(1, Ordering::SeqCst);
        }));
        compressor.submit(42, sliced, true);
        let deadline = Instant::now() + Duration::from_secs(3);
        let ready = loop {
            let items = compressor.drain_ready();
            if !items.is_empty() {
                break items;
            }
            assert!(
                Instant::now() < deadline,
                "timeout aguardando SnapshotCompressor"
            );
            thread::sleep(Duration::from_millis(5));
        };
        assert_eq!(ready.len(), 1);
        assert_eq!(ready[0].generation, 42);
        assert!(!ready[0].compressed.gzip_bytes.is_empty());
        assert_eq!(wake_count.load(Ordering::SeqCst), 1);
    }
}
