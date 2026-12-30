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

//! Captura da seleção atual para a área de transferência interna + TSV tipado.
//!
//! Regras respeitadas:
//! - Células e colunas excluem linhas filtradas/ocultas, grupos/blocos recolhidos,
//!   subtotais, cabeçalhos e linhas `+ Adicionar`;
//! - Célula de pai que ocupa várias linhas conta como um único valor (sem duplicar);
//! - Linhas (`Selection::Records` / `AllVisible`) incluem TODOS os descendentes mesmo
//!   ocultos ou recolhidos, com seus formatos e exceções;
//! - Colunas calculadas gravam valor avaliado em TSV e fórmula canônica no formato interno.

use super::model::{
    ClipboardOpKind, ClipboardPayload, CopiedCell, CopiedColumnBlock, CopiedSubtree,
    InternalClipboard,
};
use nestor_core::{
    CellAddress, CellOverride, Document, FieldId, Format, RecordId, RecordSubtree, ScalarKind,
    SheetId, TypeId,
};
use nestor_format::{resolve_format, NumberLocale};
use nestor_import_export::format_typed_value_for_tsv;
use nestor_layout::{CellBounds, LayoutEngine, LeafKind};
use nestor_view::{CellRange, Selection, ViewCache, ViewState};
use std::collections::{BTreeMap, HashMap, HashSet};

/// Constrói o `InternalClipboard` (e seu TSV tipado correspondente) para a seleção ativa.
#[must_use]
pub fn capture_selection(
    source_sheet_id: SheetId,
    doc: &Document,
    view: &ViewState,
    cache: &ViewCache,
    layout: &LayoutEngine,
    op: ClipboardOpKind,
    locale: NumberLocale,
) -> Option<InternalClipboard> {
    let sel = view.selection.as_ref()?;
    let (payload, tsv_text) = match sel {
        Selection::Cell(addr) => capture_single_cell(doc, cache, *addr, locale)?,
        Selection::VisualRange { anchor, focus } => capture_ranges(
            doc,
            view,
            cache,
            layout,
            &[CellRange::new(*anchor, *focus)],
            locale,
        )?,
        Selection::MultiRanges(ranges) => capture_ranges(doc, view, cache, layout, ranges, locale)?,
        Selection::Records(ids) => capture_records(doc, view, cache, ids, locale)?,
        Selection::AllVisible => capture_records(doc, view, cache, &cache.visible_roots, locale)?,
        Selection::Columns(cols) => capture_columns(doc, view, cache, cols, locale)?,
    };

    Some(InternalClipboard {
        source_sheet_id,
        op,
        tsv_text,
        payload,
        origin_selection: sel.clone(),
    })
}

fn snapshot_cell(doc: &Document, cache: &ViewCache, addr: CellAddress) -> CopiedCell {
    let field_def = doc.schema.find_field(addr.field_id).map(|(_, f)| f);
    let col_fmt = field_def.map(|f| &f.format);
    let cell_fmt = doc.cell_formats.get(&addr);
    let combined_fmt = match (cell_fmt, col_fmt) {
        (Some(cf), Some(col)) => {
            let m = cf.over(col);
            (!m.is_empty()).then_some(m)
        }
        (Some(cf), None) => (!cf.is_empty()).then_some(cf.clone()),
        (None, Some(col)) => (!col.is_empty()).then_some(col.clone()),
        (None, None) => None,
    };
    let formula = match doc.cell_overrides.get(&addr) {
        Some(CellOverride::Formula(f)) => Some(f.clone()),
        Some(CellOverride::Literal(_)) => None,
        None => field_def.and_then(|f| f.formula.clone()),
    };
    let value = cache.eval_cell_as_value(doc, addr);

    CopiedCell {
        source_addr: addr,
        value,
        formula,
        format: combined_fmt,
    }
}

fn copied_cell_to_tsv(cell: &CopiedCell, locale: NumberLocale) -> String {
    format_typed_value_for_tsv(&cell.value, cell.format.as_ref(), locale)
}

fn capture_single_cell(
    doc: &Document,
    cache: &ViewCache,
    addr: CellAddress,
    locale: NumberLocale,
) -> Option<(ClipboardPayload, String)> {
    doc.record(addr.record_id)?;
    let cell = snapshot_cell(doc, cache, addr);
    let tsv = copied_cell_to_tsv(&cell, locale);
    Some((ClipboardPayload::Cell(cell), tsv))
}

/// Captura intervalos visuais sem duplicar células de pai que ocupam múltiplas linhas filhas.
fn capture_ranges(
    doc: &Document,
    view: &ViewState,
    cache: &ViewCache,
    layout: &LayoutEngine,
    ranges: &[CellRange],
    locale: NumberLocale,
) -> Option<(ClipboardPayload, String)> {
    if ranges.is_empty() {
        return None;
    }

    let mut all_rows: Vec<Vec<Option<CopiedCell>>> = Vec::new();
    let mut source_addrs: Vec<CellAddress> = Vec::new();
    let mut tsv_lines: Vec<String> = Vec::new();

    for range in ranges {
        let Some(a_b) = layout.cell_bounds(doc, view, cache, range.anchor) else {
            continue;
        };
        let Some(f_b) = layout.cell_bounds(doc, view, cache, range.focus) else {
            continue;
        };
        let rect = a_b.range_rect(f_b);
        let vp_h = ((rect.3 - rect.2).max(24) as f32) + 48.0;
        let vp_w = ((rect.1 - rect.0).max(48.0)) + 48.0;
        let plan = layout.viewport(
            doc,
            view,
            cache,
            (rect.0 - 16.0).max(0.0),
            (rect.2.saturating_sub(16)) as f64,
            vp_w,
            vp_h,
        );

        let (rows, addrs, lines) = build_deduped_range_matrix(doc, cache, &plan, rect, locale);
        all_rows.extend(rows);
        source_addrs.extend(addrs);
        tsv_lines.extend(lines);
    }

    if all_rows.is_empty() {
        return None;
    }
    if all_rows.len() == 1 && all_rows[0].len() == 1 {
        if let Some(cell) = all_rows[0][0].clone() {
            let tsv = copied_cell_to_tsv(&cell, locale);
            return Some((ClipboardPayload::Cell(cell), tsv));
        }
    }
    Some((
        ClipboardPayload::Range {
            rows: all_rows,
            source_addrs,
        },
        tsv_lines.join("\n"),
    ))
}

fn build_deduped_range_matrix(
    doc: &Document,
    cache: &ViewCache,
    plan: &nestor_layout::ViewportPlan,
    rect: (f32, f32, i64, i64),
    locale: NumberLocale,
) -> (Vec<Vec<Option<CopiedCell>>>, Vec<CellAddress>, Vec<String>) {
    // Coleta todas as células visíveis que intersectam o retângulo de seleção.
    let mut matched: Vec<&nestor_layout::VisibleCell> = plan
        .cells
        .iter()
        .filter(|c| CellBounds::rect_intersects(rect, c.x, c.width, c.y_top, c.height))
        .collect();
    if matched.is_empty() {
        return (Vec::new(), Vec::new(), Vec::new());
    }

    // Colunas únicas ordenadas por X.
    let mut col_xs: Vec<(FieldId, f32)> = Vec::new();
    let mut seen_fids = HashSet::new();
    matched.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y_top.cmp(&b.y_top)));
    for c in &matched {
        if seen_fids.insert(c.address.field_id) {
            col_xs.push((c.address.field_id, c.x));
        }
    }
    col_xs.sort_by(|a, b| a.1.total_cmp(&b.1));
    let col_index: HashMap<FieldId, usize> = col_xs
        .iter()
        .enumerate()
        .map(|(i, &(fid, _))| (fid, i))
        .collect();

    // Linhas visuais únicas por `y_top` das células mais rasas/folhas dentro da seleção.
    let mut by_y: BTreeMap<i64, Vec<&nestor_layout::VisibleCell>> = BTreeMap::new();
    for c in matched {
        by_y.entry(c.y_top).or_default().push(c);
    }

    let ncols = col_xs.len();
    let mut rows = Vec::with_capacity(by_y.len());
    let mut source_addrs = Vec::new();
    let mut tsv_lines = Vec::with_capacity(by_y.len());
    let mut seen_addrs = HashSet::new();

    for (_, row_cells) in by_y {
        let mut row_vec: Vec<Option<CopiedCell>> = vec![None; ncols];
        let mut tsv_cols: Vec<String> = vec![String::new(); ncols];
        let mut any_in_row = false;

        for c in row_cells {
            let Some(&ci) = col_index.get(&c.address.field_id) else {
                continue;
            };
            // Deduplicação: cada célula de pai conta como um único valor.
            if !seen_addrs.insert(c.address) {
                continue;
            }
            let snap = snapshot_cell(doc, cache, c.address);
            tsv_cols[ci] = copied_cell_to_tsv(&snap, locale);
            source_addrs.push(c.address);
            row_vec[ci] = Some(snap);
            any_in_row = true;
        }
        if any_in_row {
            rows.push(row_vec);
            tsv_lines.push(tsv_cols.join("\t"));
        }
    }

    (rows, source_addrs, tsv_lines)
}

fn collect_subtree_metadata(
    doc: &Document,
    node: &RecordSubtree,
    formats: &mut HashMap<CellAddress, Format>,
    overrides: &mut HashMap<CellAddress, CellOverride>,
) {
    if let Some(td) = doc.schema.type_def(node.type_id) {
        for f in td.scalar_fields() {
            let addr = CellAddress::new(node.id, f.id);
            if let Some(fmt) = doc.cell_formats.get(&addr) {
                if !fmt.is_empty() {
                    formats.insert(addr, fmt.clone());
                }
            }
            if let Some(ov) = doc.cell_overrides.get(&addr) {
                overrides.insert(addr, ov.clone());
            }
        }
    }
    for children in node.children.values() {
        for child in children {
            collect_subtree_metadata(doc, child, formats, overrides);
        }
    }
}

/// Captura linhas com TODOS os seus descendentes (mesmo ocultos por filtro ou recolhidos).
fn capture_records(
    doc: &Document,
    view: &ViewState,
    cache: &ViewCache,
    ids: &[RecordId],
    locale: NumberLocale,
) -> Option<(ClipboardPayload, String)> {
    if ids.is_empty() {
        return None;
    }
    let first_type = doc.record(ids[0])?.type_id;
    let hidden_fields = view.hidden_fields_by_collapsed_groups(&doc.schema);

    let mut subtrees = Vec::with_capacity(ids.len());
    let mut source_ids = Vec::with_capacity(ids.len());
    let mut tsv_lines = Vec::with_capacity(ids.len());

    for &rid in ids {
        let Some(rec) = doc.record(rid) else {
            continue;
        };
        if rec.type_id != first_type {
            continue;
        }
        let Some(subtree) = doc.snapshot_subtree(rid) else {
            continue;
        };
        let mut cell_formats = HashMap::new();
        let mut cell_overrides = HashMap::new();
        collect_subtree_metadata(doc, &subtree, &mut cell_formats, &mut cell_overrides);

        subtrees.push(CopiedSubtree {
            subtree,
            cell_formats,
            cell_overrides,
        });
        source_ids.push(rid);

        if let Some(td) = doc.schema.type_def(rec.type_id) {
            let row_tsv: Vec<String> = td
                .scalar_fields()
                .filter(|f| !hidden_fields.contains(&f.id))
                .map(|f| {
                    let addr = CellAddress::new(rid, f.id);
                    let kind = f.scalar_kind().unwrap_or(ScalarKind::Text);
                    let resolved =
                        resolve_format(doc.cell_formats.get(&addr), Some(&f.format), kind);
                    let fmt = Format {
                        number_format: Some(resolved.number_format),
                        ..Format::default()
                    };
                    let val = cache.eval_cell_as_value(doc, addr);
                    format_typed_value_for_tsv(&val, Some(&fmt), locale)
                })
                .collect();
            tsv_lines.push(row_tsv.join("\t"));
        }
    }

    if subtrees.is_empty() {
        return None;
    }
    Some((
        ClipboardPayload::Records {
            source_type: first_type,
            subtrees,
            source_ids,
        },
        tsv_lines.join("\n"),
    ))
}

fn collect_visible_records_of_type_uncollapsed(
    doc: &Document,
    view: &ViewState,
    cache: &ViewCache,
    record_id: RecordId,
    target_type: TypeId,
    out: &mut Vec<RecordId>,
) {
    let Some(rec) = doc.record(record_id) else {
        return;
    };
    if rec.type_id == target_type {
        out.push(record_id);
        return;
    }
    let Some(td) = doc.schema.type_def(rec.type_id) else {
        return;
    };
    for f in td.list_fields() {
        if view.collapsed_blocks.contains(&f.id) {
            continue;
        }
        for &cid in cache.children_for(doc, record_id, f.id) {
            collect_visible_records_of_type_uncollapsed(doc, view, cache, cid, target_type, out);
        }
    }
}

/// Lista registros visíveis de um tipo na ordem exibida, excluindo blocos recolhidos e filtrados.
#[must_use]
pub fn visible_records_in_display_order(
    doc: &Document,
    view: &ViewState,
    cache: &ViewCache,
    target_type: TypeId,
) -> Vec<RecordId> {
    if target_type == doc.schema.root_type {
        return cache.visible_roots.clone();
    }
    let mut out = Vec::new();
    for &root_id in &cache.visible_roots {
        collect_visible_records_of_type_uncollapsed(
            doc,
            view,
            cache,
            root_id,
            target_type,
            &mut out,
        );
    }
    out
}

/// Captura colunas selecionadas respeitando ordem exibida e ignorando ocultos/recolhidos.
fn capture_columns(
    doc: &Document,
    view: &ViewState,
    cache: &ViewCache,
    cols: &[(TypeId, FieldId)],
    locale: NumberLocale,
) -> Option<(ClipboardPayload, String)> {
    if cols.is_empty() {
        return None;
    }
    let hidden = view.hidden_fields_by_collapsed_groups(&doc.schema);
    let mut blocks = Vec::new();

    for (tid, _) in doc.schema.preorder_types() {
        let Some(td) = doc.schema.type_def(tid) else {
            continue;
        };
        let fields: Vec<FieldId> = td
            .scalar_fields()
            .filter(|f| cols.contains(&(tid, f.id)) && !hidden.contains(&f.id))
            .map(|f| f.id)
            .collect();
        if fields.is_empty() {
            continue;
        }
        let rids = visible_records_in_display_order(doc, view, cache, tid);
        let mut rows = Vec::with_capacity(rids.len());
        let mut source_addrs = Vec::with_capacity(rids.len() * fields.len());
        for &rid in &rids {
            let mut row = Vec::with_capacity(fields.len());
            for &fid in &fields {
                let addr = CellAddress::new(rid, fid);
                source_addrs.push(addr);
                row.push(snapshot_cell(doc, cache, addr));
            }
            rows.push(row);
        }
        blocks.push(CopiedColumnBlock {
            source_type: tid,
            fields,
            rows,
            source_addrs,
        });
    }

    if blocks.is_empty() {
        return None;
    }

    let tsv = format_column_blocks_tsv(&blocks, locale);
    Some((ClipboardPayload::Columns { blocks }, tsv))
}

fn format_column_blocks_tsv(blocks: &[CopiedColumnBlock], locale: NumberLocale) -> String {
    let max_rows = blocks.iter().map(|b| b.rows.len()).max().unwrap_or(0);
    let mut tsv_lines = Vec::with_capacity(max_rows);
    for r in 0..max_rows {
        let mut line_cells = Vec::new();
        for b in blocks {
            if let Some(row) = b.rows.get(r) {
                line_cells.extend(row.iter().map(|cell| copied_cell_to_tsv(cell, locale)));
            } else {
                line_cells.extend(std::iter::repeat_n(String::new(), b.fields.len()));
            }
        }
        tsv_lines.push(line_cells.join("\t"));
    }
    tsv_lines.join("\n")
}

/// Retorna as colunas folha escalares visíveis ordenadas por X no layout atual.
#[must_use]
pub fn visible_scalar_leaves(layout: &LayoutEngine) -> Vec<(TypeId, FieldId, f32)> {
    layout
        .columns
        .leaves
        .iter()
        .filter_map(|c| match c.kind {
            LeafKind::Scalar { field_id, .. } => Some((c.owner_type, field_id, c.x)),
            _ => None,
        })
        .collect()
}
