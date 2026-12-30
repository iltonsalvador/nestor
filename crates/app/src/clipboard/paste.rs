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

//! Orquestrador puro de colagem para células, intervalos, linhas e colunas.
//!
//! Executa pré-validação de tipos antes de qualquer mutação, suporta *Colar especial*,
//! delega o planejamento especializado para `paste_ranges`, `paste_records` e
//! `paste_columns` e encerra anexando limpezas adiadas do `Recortar` em uma única
//! `Operation::Batch`.

use super::model::{
    ClipboardOpKind, ClipboardPayload, CopiedCell, CopiedColumnBlock, PasteError, PastePlanOutput,
    PasteSource, PasteSpecialMode, PasteSummary, PasteTypeIssue,
};
use super::paste_columns::plan_paste_columns;
use super::paste_ranges::{
    plan_paste_from_anchor, plan_paste_multi_ranges, plan_paste_visual_range,
};
use super::paste_records::plan_paste_records_target;
use super::validate::{parse_and_validate_str, validate_copied_cell_for_target};
use nestor_core::{
    CellAddress, CellOverride, DataOp, Document, Format, FormatOp, NaiveDate, Operation,
    ScalarKind, SheetId, TypeId, Value,
};
use nestor_format::NumberLocale;
use nestor_formulas::{compile_canonical_expr, CompiledExpr};
use nestor_layout::LayoutEngine;
use nestor_view::{Selection, ViewCache, ViewState};
use std::collections::HashSet;

#[derive(Clone, Debug)]
pub(super) enum SourceEntry {
    Internal(Box<CopiedCell>),
    Raw(String),
}

pub(super) struct SourceGrid {
    pub rows: Vec<Vec<Option<SourceEntry>>>,
    pub is_internal: bool,
    pub cut_addrs: Vec<CellAddress>,
    pub single_source_type: Option<TypeId>,
}

impl SourceGrid {
    pub(super) fn nrows(&self) -> usize {
        self.rows.len()
    }

    pub(super) fn ncols(&self) -> usize {
        self.rows.iter().map(Vec::len).max().unwrap_or(0)
    }

    pub(super) fn is_single(&self) -> bool {
        self.nrows() == 1 && self.ncols() == 1 && self.rows[0].first().is_some_and(Option::is_some)
    }

    pub(super) fn single_entry(&self) -> Option<&SourceEntry> {
        self.rows.first()?.first()?.as_ref()
    }

    pub(super) fn entry_at(&self, r: usize, c: usize) -> Option<&SourceEntry> {
        self.rows.get(r)?.get(c)?.as_ref()
    }
}

/// Parâmetros imutáveis para planejamento de colagem (mesma aba ou entre abas — `T25`).
pub struct PasteContext<'a> {
    pub target_sheet_id: SheetId,
    pub doc: &'a Document,
    /// Documento da aba de origem quando a cópia/recorte veio de outra aba.
    pub source_doc: Option<(SheetId, &'a Document)>,
    pub view: &'a ViewState,
    pub cache: &'a ViewCache,
    pub layout: &'a LayoutEngine,
    pub locale: NumberLocale,
    pub default_year: i32,
}

#[derive(Default)]
pub(super) struct PasteAccumulator {
    pub ops: Vec<Operation>,
    pub written_addrs: HashSet<CellAddress>,
    pub issues: Vec<PasteTypeIssue>,
    pub summary: PasteSummary,
}

/// Planeja uma operação de colagem completa sem mutar o `Document`.
#[must_use]
pub fn plan_paste(
    ctx: &PasteContext<'_>,
    source: &PasteSource,
    target_selection: &Selection,
    mode: PasteSpecialMode,
    skip_invalid: bool,
) -> PastePlanOutput {
    if let Err(err) = check_special_mode_prereq(source, mode) {
        return PastePlanOutput::Error(err);
    }

    if matches!(
        target_selection,
        Selection::Records(_) | Selection::AllVisible
    ) {
        return plan_paste_records_target(ctx, source, target_selection, mode, skip_invalid);
    }

    let Some(grid) = source_to_grid(source) else {
        return PastePlanOutput::Error(PasteError::EmptyClipboard);
    };
    if grid.nrows() == 0 || grid.ncols() == 0 {
        return PastePlanOutput::Error(PasteError::EmptyClipboard);
    }

    let mut acc = PasteAccumulator::default();
    let res = match target_selection {
        Selection::Cell(addr) => plan_paste_from_anchor(ctx, &grid, *addr, mode, &mut acc),
        Selection::VisualRange { anchor, focus } => {
            plan_paste_visual_range(ctx, &grid, *anchor, *focus, mode, &mut acc)
        }
        Selection::MultiRanges(ranges) => {
            plan_paste_multi_ranges(ctx, &grid, ranges, mode, &mut acc)
        }
        Selection::Columns(cols) => plan_paste_columns(ctx, &grid, cols, mode, &mut acc),
        Selection::Records(_) | Selection::AllVisible => unreachable!(),
    };

    if let Err(err) = res {
        return PastePlanOutput::Error(err);
    }
    finalize_accumulator(ctx, &grid.cut_addrs, mode, skip_invalid, acc)
}

fn check_special_mode_prereq(
    source: &PasteSource,
    mode: PasteSpecialMode,
) -> Result<(), PasteError> {
    if matches!(source, PasteSource::ExternalTsv(_)) {
        match mode {
            PasteSpecialMode::FormatOnly => return Err(PasteError::FormatOnlyRequiresInternal),
            PasteSpecialMode::FormulasOnly => return Err(PasteError::FormulasOnlyRequiresInternal),
            PasteSpecialMode::All | PasteSpecialMode::ValuesOnly => {}
        }
    }
    Ok(())
}

pub(super) fn source_to_grid(source: &PasteSource) -> Option<SourceGrid> {
    match source {
        PasteSource::ExternalTsv(matrix) => external_tsv_to_grid(matrix),
        PasteSource::Internal(cb) => internal_clipboard_to_grid(cb),
    }
}

fn external_tsv_to_grid(matrix: &[Vec<String>]) -> Option<SourceGrid> {
    if matrix.is_empty() {
        return None;
    }
    let rows = matrix
        .iter()
        .map(|r| {
            r.iter()
                .map(|s| Some(SourceEntry::Raw(s.clone())))
                .collect()
        })
        .collect();
    Some(SourceGrid {
        rows,
        is_internal: false,
        cut_addrs: Vec::new(),
        single_source_type: None,
    })
}

fn internal_clipboard_to_grid(cb: &super::model::InternalClipboard) -> Option<SourceGrid> {
    let is_cut = cb.op == ClipboardOpKind::Cut;
    match &cb.payload {
        ClipboardPayload::Cell(cell) => Some(SourceGrid {
            rows: vec![vec![Some(SourceEntry::Internal(Box::new(cell.clone())))]],
            is_internal: true,
            cut_addrs: is_cut.then_some(cell.source_addr).into_iter().collect(),
            single_source_type: None,
        }),
        ClipboardPayload::Range { rows, source_addrs } => Some(SourceGrid {
            rows: rows
                .iter()
                .map(|r| {
                    r.iter()
                        .map(|c| c.clone().map(|cc| SourceEntry::Internal(Box::new(cc))))
                        .collect()
                })
                .collect(),
            is_internal: true,
            cut_addrs: if is_cut {
                source_addrs.clone()
            } else {
                Vec::new()
            },
            single_source_type: None,
        }),
        ClipboardPayload::Columns { blocks } => Some(columns_payload_to_grid(blocks, is_cut)),
        ClipboardPayload::Records { .. } => {
            let rows = nestor_import_export::parse_tsv_matrix(&cb.tsv_text)
                .into_iter()
                .map(|r| r.into_iter().map(|s| Some(SourceEntry::Raw(s))).collect())
                .collect();
            Some(SourceGrid {
                rows,
                is_internal: true,
                cut_addrs: Vec::new(),
                single_source_type: None,
            })
        }
    }
}

fn columns_payload_to_grid(blocks: &[CopiedColumnBlock], is_cut: bool) -> SourceGrid {
    let max_rows = blocks.iter().map(|b| b.rows.len()).max().unwrap_or(0);
    let mut rows = Vec::with_capacity(max_rows);
    for r in 0..max_rows {
        let mut line = Vec::new();
        for b in blocks {
            if let Some(brow) = b.rows.get(r) {
                line.extend(
                    brow.iter()
                        .map(|c| Some(SourceEntry::Internal(Box::new(c.clone())))),
                );
            } else {
                line.extend(std::iter::repeat_n(None, b.fields.len()));
            }
        }
        rows.push(line);
    }
    let cut_addrs = if is_cut {
        blocks
            .iter()
            .flat_map(|b| b.source_addrs.iter().copied())
            .collect()
    } else {
        Vec::new()
    };
    let single_source_type = (blocks.len() == 1).then(|| blocks[0].source_type);
    SourceGrid {
        rows,
        is_internal: true,
        cut_addrs,
        single_source_type,
    }
}

pub(super) fn finalize_accumulator(
    ctx: &PasteContext<'_>,
    cut_addrs: &[CellAddress],
    mode: PasteSpecialMode,
    skip_invalid: bool,
    mut acc: PasteAccumulator,
) -> PastePlanOutput {
    if !acc.issues.is_empty() && !skip_invalid {
        return PastePlanOutput::ValidationConflict {
            issues: acc.issues,
            valid_count: acc.summary.changed_cells,
        };
    }
    acc.summary.skipped_invalid = acc.issues.len();

    let mut source_cut_clear_ops = None;
    if !cut_addrs.is_empty() && (!acc.ops.is_empty() || acc.summary.created_records > 0) {
        if let Some((src_sid, src_doc)) = ctx.source_doc {
            if src_sid != ctx.target_sheet_id {
                let mut src_ops = Vec::new();
                let mut seen = HashSet::new();
                for &addr in cut_addrs {
                    if !seen.insert(addr) {
                        continue;
                    }
                    let is_calc = src_doc
                        .schema
                        .find_field(addr.field_id)
                        .is_some_and(|(_, f)| f.is_calculated());
                    if is_calc && mode != PasteSpecialMode::FormatOnly {
                        continue;
                    }
                    push_single_cut_clear_ops(src_doc, addr, mode, &mut src_ops);
                }
                if !src_ops.is_empty() {
                    acc.summary.cut_cleared = true;
                    source_cut_clear_ops = Some((src_sid, src_ops));
                }
            } else {
                append_deferred_cut_cell_clears(ctx.doc, cut_addrs, mode, &mut acc);
            }
        } else {
            append_deferred_cut_cell_clears(ctx.doc, cut_addrs, mode, &mut acc);
        }
    }

    if acc.ops.is_empty() && acc.summary.skipped_calc == 0 && acc.summary.skipped_invalid == 0 {
        return PastePlanOutput::Error(PasteError::NoEditableTarget);
    }
    PastePlanOutput::Ready {
        operations: acc.ops,
        source_cut_clear_ops,
        summary: acc.summary,
    }
}

fn append_deferred_cut_cell_clears(
    doc: &Document,
    cut_addrs: &[CellAddress],
    mode: PasteSpecialMode,
    acc: &mut PasteAccumulator,
) {
    let mut cleared_any = false;
    let mut seen = HashSet::new();
    for &addr in cut_addrs {
        if acc.written_addrs.contains(&addr) || !seen.insert(addr) {
            continue;
        }
        let is_calc = doc
            .schema
            .find_field(addr.field_id)
            .is_some_and(|(_, f)| f.is_calculated());
        if is_calc && mode != PasteSpecialMode::FormatOnly {
            continue;
        }
        push_single_cut_clear_ops(doc, addr, mode, &mut acc.ops);
        cleared_any = true;
    }
    acc.summary.cut_cleared = cleared_any;
}

fn push_single_cut_clear_ops(
    doc: &Document,
    addr: CellAddress,
    mode: PasteSpecialMode,
    ops: &mut Vec<Operation>,
) {
    match mode {
        PasteSpecialMode::FormatOnly => {
            ops.push(Operation::Format(FormatOp::ClearCellFormat {
                address: addr,
            }));
        }
        PasteSpecialMode::All => {
            ops.push(Operation::Data(DataOp::SetCellValue {
                address: addr,
                value: Value::Null,
            }));
            if doc.cell_formats.contains_key(&addr) {
                ops.push(Operation::Format(FormatOp::ClearCellFormat {
                    address: addr,
                }));
            }
            if doc.cell_overrides.contains_key(&addr) {
                ops.push(Operation::Data(DataOp::ClearCellOverride { address: addr }));
            }
        }
        PasteSpecialMode::ValuesOnly => {
            ops.push(Operation::Data(DataOp::SetCellValue {
                address: addr,
                value: Value::Null,
            }));
        }
        PasteSpecialMode::FormulasOnly => {
            if doc.cell_overrides.contains_key(&addr) {
                ops.push(Operation::Data(DataOp::ClearCellOverride { address: addr }));
            }
        }
    }
}

pub(super) fn can_compile_formula(ctx: &PasteContext<'_>, canon: &str, target_tid: TypeId) -> bool {
    !matches!(
        compile_canonical_expr(canon, target_tid, &ctx.doc.schema),
        CompiledExpr::Error(_)
    )
}

pub(super) fn validate_source_entry(
    ctx: &PasteContext<'_>,
    entry: &SourceEntry,
    target_kind: ScalarKind,
    target_fmt: Option<&Format>,
) -> Result<Value, String> {
    match entry {
        SourceEntry::Raw(raw) => {
            parse_and_validate_str(raw, target_kind, target_fmt, ctx.default_year)
        }
        SourceEntry::Internal(c) => validate_copied_cell_for_target(
            c,
            target_kind,
            target_fmt,
            ctx.default_year,
            ctx.locale,
        ),
    }
}

/// Aplica uma entrada de origem em um `CellAddress` existente (respeitando `PasteSpecialMode` e validação).
pub(super) fn apply_entry_to_cell(
    ctx: &PasteContext<'_>,
    entry: &SourceEntry,
    addr: CellAddress,
    mode: PasteSpecialMode,
    is_internal_source: bool,
    acc: &mut PasteAccumulator,
) {
    let Some((target_tid, field_def)) = ctx.doc.schema.find_field(addr.field_id) else {
        return;
    };
    if !acc.written_addrs.insert(addr) {
        return;
    }

    if mode == PasteSpecialMode::FormatOnly {
        apply_format_only(entry, addr, acc);
        return;
    }

    if field_def.is_calculated() {
        acc.summary.skipped_calc += 1;
        return;
    }

    if mode == PasteSpecialMode::FormulasOnly {
        apply_formula_only(ctx, entry, addr, target_tid, acc);
        return;
    }

    let target_kind = field_def.scalar_kind().unwrap_or(ScalarKind::Text);
    match validate_source_entry(ctx, entry, target_kind, Some(&field_def.format)) {
        Ok(val) => {
            write_validated_cell(
                ctx,
                ValidatedCellWrite {
                    entry,
                    addr,
                    target_tid,
                    val,
                    mode,
                    is_internal_source,
                },
                acc,
            );
        }
        Err(raw_value) => {
            acc.written_addrs.remove(&addr);
            acc.issues.push(PasteTypeIssue {
                address: addr,
                column_name: field_def.name.clone(),
                raw_value,
                expected_kind: target_kind,
            });
        }
    }
}

fn apply_format_only(entry: &SourceEntry, addr: CellAddress, acc: &mut PasteAccumulator) {
    if let SourceEntry::Internal(c) = entry {
        if let Some(fmt) = &c.format {
            acc.ops.push(Operation::Format(FormatOp::SetCellFormat {
                address: addr,
                format: fmt.clone(),
            }));
            acc.summary.changed_cells += 1;
        }
    }
}

fn apply_formula_only(
    ctx: &PasteContext<'_>,
    entry: &SourceEntry,
    addr: CellAddress,
    target_tid: TypeId,
    acc: &mut PasteAccumulator,
) {
    let SourceEntry::Internal(c) = entry else {
        return;
    };
    let Some(canon) = c
        .formula
        .as_ref()
        .filter(|f| can_compile_formula(ctx, f, target_tid))
    else {
        return;
    };
    acc.ops.push(Operation::Data(DataOp::SetCellOverride {
        address: addr,
        override_val: CellOverride::Formula(canon.clone()),
    }));
    acc.summary.changed_cells += 1;
}

struct ValidatedCellWrite<'a> {
    entry: &'a SourceEntry,
    addr: CellAddress,
    target_tid: TypeId,
    val: Value,
    mode: PasteSpecialMode,
    is_internal_source: bool,
}

fn write_validated_cell(
    ctx: &PasteContext<'_>,
    spec: ValidatedCellWrite<'_>,
    acc: &mut PasteAccumulator,
) {
    let applied_formula = if spec.mode == PasteSpecialMode::All {
        match spec.entry {
            SourceEntry::Internal(c) => c
                .formula
                .as_ref()
                .filter(|canon| can_compile_formula(ctx, canon, spec.target_tid)),
            SourceEntry::Raw(_) => None,
        }
    } else {
        None
    };

    if let Some(canon) = applied_formula {
        acc.ops.push(Operation::Data(DataOp::SetCellOverride {
            address: spec.addr,
            override_val: CellOverride::Formula(canon.clone()),
        }));
    } else {
        if ctx.doc.cell_overrides.contains_key(&spec.addr) {
            acc.ops.push(Operation::Data(DataOp::ClearCellOverride {
                address: spec.addr,
            }));
        }
        acc.ops.push(Operation::Data(DataOp::SetCellValue {
            address: spec.addr,
            value: spec.val,
        }));
    }

    if spec.mode == PasteSpecialMode::All && spec.is_internal_source {
        if let SourceEntry::Internal(c) = spec.entry {
            if let Some(fmt) = &c.format {
                acc.ops.push(Operation::Format(FormatOp::SetCellFormat {
                    address: spec.addr,
                    format: fmt.clone(),
                }));
            }
        }
    }
    acc.summary.changed_cells += 1;
}

/// Helper conveniente para o ano padrão de datas ao colar.
#[must_use]
pub fn current_paste_year() -> i32 {
    NaiveDate::current_system_year()
}
