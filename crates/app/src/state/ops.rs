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

use super::*;

impl EditorApp {
    pub fn insert_root_record(&mut self) {
        let new_id = RecordId::new();
        let sub = RecordSubtree::new_empty(new_id, self.document.schema.root_type);
        let idx = self.document.root_records.len();
        let lbl = self.t().messages.op_new_root.clone();
        self.apply_op(
            Operation::Data(DataOp::InsertRecord {
                record: sub,
                index: idx,
            }),
            &lbl,
        );
        let first_fid = self
            .document
            .schema
            .type_def(self.document.schema.root_type)
            .and_then(|td| td.scalar_fields().next().map(|f| f.id));
        if let Some(fid) = first_fid {
            self.set_active_cell(CellAddress::new(new_id, fid));
        }
    }

    pub fn insert_child_record(
        &mut self,
        parent_id: RecordId,
        collection_field: FieldId,
        child_type: TypeId,
    ) {
        let new_id = RecordId::new();
        let sub = RecordSubtree::new_empty(new_id, child_type);
        let idx = self
            .document
            .record(parent_id)
            .map(|r| r.children(collection_field).len())
            .unwrap_or(0);
        let lbl = self.t().messages.op_new_child.clone();
        self.apply_op(
            Operation::Data(DataOp::InsertChildRecord {
                parent_id,
                collection_field,
                record: sub,
                index: idx,
            }),
            &lbl,
        );
        let first_fid = self
            .document
            .schema
            .type_def(child_type)
            .and_then(|td| td.scalar_fields().next().map(|f| f.id));
        if let Some(fid) = first_fid {
            self.set_active_cell(CellAddress::new(new_id, fid));
        }
    }

    pub fn clear_selected_cells(&mut self) {
        let addrs = self.selected_cell_addresses();
        if addrs.is_empty() {
            return;
        }
        let mut ops = Vec::new();
        let mut any_cleared_override = false;
        for addr in addrs {
            let is_calc = self
                .document
                .schema
                .find_field(addr.field_id)
                .is_some_and(|(_, f)| f.is_calculated());
            if is_calc {
                if self.document.cell_overrides.contains_key(&addr) {
                    any_cleared_override = true;
                    ops.push(Operation::Data(DataOp::ClearCellOverride { address: addr }));
                }
            } else {
                ops.push(Operation::Data(DataOp::ClearCellValue { address: addr }));
            }
        }
        if ops.is_empty() {
            self.status_message = self.t().formulas.readonly_tooltip.clone();
            return;
        }
        if ops.len() == 1 {
            let lbl = if any_cleared_override {
                self.t().formulas.op_clear_override.clone()
            } else {
                self.t().messages.op_clear_cell.clone()
            };
            self.apply_op(ops.into_iter().next().unwrap(), &lbl);
        } else {
            let lbl = self.t().messages.op_clear_cells.clone();
            self.apply_op(Operation::Batch(ops), &lbl);
        }
    }

    #[must_use]
    pub fn is_cell_selected(&self, addr: CellAddress) -> bool {
        let Some(sel) = &self.view.selection else {
            return false;
        };
        match sel {
            Selection::Cell(a) => *a == addr,
            Selection::Columns(cols) => self
                .document
                .record(addr.record_id)
                .is_some_and(|r| cols.contains(&(r.type_id, addr.field_id))),
            Selection::AllVisible => self
                .document
                .root_ancestor(addr.record_id)
                .is_some_and(|r| self.view_cache.is_root_visible(r)),
            Selection::Records(rids) => {
                if rids.is_empty() {
                    return false;
                }
                let mut cur = Some(addr.record_id);
                let mut guard = 0usize;
                while let Some(rid) = cur {
                    if rids.contains(&rid) {
                        return true;
                    }
                    cur = self
                        .document
                        .record(rid)
                        .and_then(|r| r.parent.map(|(p, _)| p));
                    guard += 1;
                    if guard > 64 {
                        break;
                    }
                }
                false
            }
            Selection::VisualRange { anchor, focus } => {
                self.is_cell_in_range(addr, *anchor, *focus)
            }
            Selection::MultiRanges(ranges) => ranges
                .iter()
                .any(|r| self.is_cell_in_range(addr, r.anchor, r.focus)),
        }
    }

    pub(super) fn is_cell_in_range(
        &self,
        addr: CellAddress,
        anchor: CellAddress,
        focus: CellAddress,
    ) -> bool {
        if addr == focus {
            return true;
        }
        let Some(cb) = self
            .layout
            .cell_bounds(&self.document, &self.view, &self.view_cache, addr)
        else {
            return false;
        };
        let Some(ab) =
            self.layout
                .cell_bounds(&self.document, &self.view, &self.view_cache, anchor)
        else {
            return false;
        };
        let Some(fb) = self
            .layout
            .cell_bounds(&self.document, &self.view, &self.view_cache, focus)
        else {
            return false;
        };
        let rect = ab.range_rect(fb);
        CellBounds::rect_intersects(rect, cb.x, cb.width, cb.y_top, cb.height)
    }

    #[must_use]
    pub fn selected_cell_addresses(&self) -> Vec<CellAddress> {
        let Some(sel) = &self.view.selection else {
            return Vec::new();
        };
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        match sel {
            Selection::Cell(a) => {
                out.push(*a);
            }
            Selection::VisualRange { anchor, focus } => {
                self.collect_range_cells(*anchor, *focus, &mut seen, &mut out);
            }
            Selection::MultiRanges(ranges) => {
                for r in ranges {
                    self.collect_range_cells(r.anchor, r.focus, &mut seen, &mut out);
                }
            }
            Selection::AllVisible => {
                for &rid in &self.view_cache.visible_roots {
                    self.collect_record_subtree_cells(rid, &mut seen, &mut out);
                }
            }
            Selection::Records(rids) => {
                for &rid in rids {
                    self.collect_record_subtree_cells(rid, &mut seen, &mut out);
                }
            }
            Selection::Columns(cols) => {
                for (tid, _) in self.document.schema.preorder_types() {
                    let Some(td) = self.document.schema.type_def(tid) else {
                        continue;
                    };
                    let ordered_fields: Vec<FieldId> = td
                        .scalar_fields()
                        .filter(|f| cols.contains(&(tid, f.id)))
                        .map(|f| f.id)
                        .collect();
                    if ordered_fields.is_empty() {
                        continue;
                    }
                    for rid in self.visible_records_of_type(tid) {
                        for &fid in &ordered_fields {
                            let addr = CellAddress::new(rid, fid);
                            if seen.insert(addr) {
                                out.push(addr);
                            }
                        }
                    }
                }
            }
        }
        out
    }

    pub(super) fn collect_range_cells(
        &self,
        anchor: CellAddress,
        focus: CellAddress,
        seen: &mut HashSet<CellAddress>,
        out: &mut Vec<CellAddress>,
    ) {
        let a_b = self
            .layout
            .cell_bounds(&self.document, &self.view, &self.view_cache, anchor);
        let f_b = self
            .layout
            .cell_bounds(&self.document, &self.view, &self.view_cache, focus);
        if let (Some(a), Some(f)) = (a_b, f_b) {
            let rect = a.range_rect(f);
            let scroll_x = rect.0.max(0.0);
            let scroll_y = rect.2.max(0) as f64;
            let vp_w = (rect.1 - scroll_x + 64.0).max(1.0);
            let row_h = self.layout.default_row_height() as f32;
            let vp_h = ((rect.3 - rect.2.max(0)) as f32 + row_h * 2.0).max(row_h);
            let plan = self.layout.viewport(
                &self.document,
                &self.view,
                &self.view_cache,
                scroll_x,
                scroll_y,
                vp_w,
                vp_h,
            );
            for c in &plan.cells {
                if CellBounds::rect_intersects(rect, c.x, c.width, c.y_top, c.height)
                    && seen.insert(c.address)
                {
                    out.push(c.address);
                }
            }
        } else if seen.insert(focus) {
            out.push(focus);
        }
    }

    pub(super) fn collect_record_subtree_cells(
        &self,
        record_id: RecordId,
        seen: &mut HashSet<CellAddress>,
        out: &mut Vec<CellAddress>,
    ) {
        let Some(rec) = self.document.record(record_id) else {
            return;
        };
        let Some(td) = self.document.schema.type_def(rec.type_id) else {
            return;
        };
        for f in td.scalar_fields() {
            let addr = CellAddress::new(record_id, f.id);
            if seen.insert(addr) {
                out.push(addr);
            }
        }
        for f in td.list_fields() {
            for &cid in self
                .view_cache
                .children_for(&self.document, record_id, f.id)
            {
                self.collect_record_subtree_cells(cid, seen, out);
            }
        }
    }

    pub fn apply_format_to_selection(&mut self, mutate: impl Fn(&mut Format)) {
        if let Some(Selection::Columns(cols)) = self.view.selection.clone() {
            let mut ops = Vec::new();
            let mut seen_fids = HashSet::new();
            for &(type_id, fid) in &cols {
                if !seen_fids.insert(fid) {
                    continue;
                }
                if let Some((tid, fdef)) = self.document.schema.find_field(fid) {
                    if tid == type_id {
                        let mut fmt = fdef.format.clone();
                        mutate(&mut fmt);
                        ops.push(Operation::Format(FormatOp::SetColumnFormat {
                            type_id: tid,
                            field_id: fid,
                            format: fmt,
                        }));
                    }
                }
            }
            let override_addrs: Vec<CellAddress> = self
                .document
                .cell_formats
                .keys()
                .filter(|addr| seen_fids.contains(&addr.field_id))
                .copied()
                .collect();
            for addr in override_addrs {
                if let Some(existing) = self.document.cell_formats.get(&addr) {
                    let mut updated = existing.clone();
                    mutate(&mut updated);
                    ops.push(Operation::Format(FormatOp::SetCellFormat {
                        address: addr,
                        format: updated,
                    }));
                }
            }
            if !ops.is_empty() {
                let lbl = self.t().messages.op_format_col.clone();
                self.apply_op(Operation::Batch(ops), &lbl);
            }
            return;
        }

        let addrs = self.selected_cell_addresses();
        if addrs.is_empty() {
            return;
        }
        let mut ops = Vec::with_capacity(addrs.len());
        for addr in addrs {
            let mut fmt = self
                .document
                .cell_formats
                .get(&addr)
                .cloned()
                .unwrap_or_default();
            mutate(&mut fmt);
            ops.push(Operation::Format(FormatOp::SetCellFormat {
                address: addr,
                format: fmt,
            }));
        }
        if ops.len() == 1 {
            let lbl = self.t().messages.op_format_cell.clone();
            self.apply_op(ops.remove(0), &lbl);
        } else {
            let lbl = self.t().messages.op_format_sel.clone();
            self.apply_op(Operation::Batch(ops), &lbl);
        }
    }

    pub fn apply_number_format_to_selection(&mut self, nf: NumberFormat) {
        self.apply_format_to_selection(|f| {
            f.number_format = Some(nf.clone());
            f.custom_format = None;
            f.force_text = None;
            f.special_format = None;
        });
    }

    pub fn apply_date_format_to_selection(&mut self, df: DateFormat) {
        self.last_date_format = df.clone();
        self.prefs.quick_date_format = Some(df.clone());
        self.save_prefs();
        self.apply_format_to_selection(|f| {
            f.date_format = Some(df.clone());
            f.custom_format = None;
            f.force_text = None;
        });
    }

    pub fn apply_bool_format_to_selection(&mut self, bf: BoolFormat) {
        self.apply_format_to_selection(|f| {
            f.bool_format = Some(bf);
            f.custom_format = None;
            f.force_text = None;
        });
    }

    pub fn apply_special_format_to_selection(&mut self, sf: SpecialFormat) {
        self.apply_format_to_selection(|f| {
            f.special_format = Some(sf);
            f.custom_format = None;
            f.force_text = None;
        });
    }

    pub fn apply_force_text_to_selection(&mut self) {
        self.apply_format_to_selection(|f| {
            f.force_text = Some(true);
            f.number_format = None;
            f.custom_format = None;
            f.special_format = None;
        });
    }

    pub fn apply_custom_format_to_selection(&mut self, canonical: String) {
        self.apply_format_to_selection(|f| {
            f.custom_format = Some(canonical.clone());
            f.force_text = None;
        });
    }

    /// Aumenta (`delta > 0`) ou diminui (`delta < 0`) casas decimais do formato ativo (R113).
    pub fn adjust_decimals(&mut self, delta: i8) {
        let active_nf = self
            .active_column_format_for_toolbar()
            .and_then(|f| f.number_format);
        let next = match active_nf {
            Some(NumberFormat::Currency {
                symbol,
                decimals,
                position,
                negative,
            }) => NumberFormat::Currency {
                symbol,
                decimals: (decimals as i8 + delta).clamp(0, 8) as u8,
                position,
                negative,
            },
            Some(NumberFormat::Accounting { symbol, decimals }) => NumberFormat::Accounting {
                symbol,
                decimals: (decimals as i8 + delta).clamp(0, 8) as u8,
            },
            Some(NumberFormat::Percent { decimals }) => NumberFormat::Percent {
                decimals: (decimals as i8 + delta).clamp(0, 8) as u8,
            },
            Some(NumberFormat::Thousands { decimals, negative }) => NumberFormat::Thousands {
                decimals: (decimals as i8 + delta).clamp(0, 8) as u8,
                negative,
            },
            Some(NumberFormat::Scientific { decimals }) => NumberFormat::Scientific {
                decimals: (decimals as i8 + delta).clamp(0, 8) as u8,
            },
            Some(NumberFormat::Decimal(d)) => {
                NumberFormat::Decimal((d as i8 + delta).clamp(0, 8) as u8)
            }
            Some(NumberFormat::Integer) => {
                if delta > 0 {
                    NumberFormat::Decimal(1)
                } else {
                    NumberFormat::Integer
                }
            }
            _ => NumberFormat::Decimal(if delta > 0 { 2 } else { 0 }),
        };
        self.apply_number_format_to_selection(next);
    }

    #[must_use]
    pub fn active_column_format_for_toolbar(&self) -> Option<Format> {
        if let Some(Selection::Columns(cols)) = &self.view.selection {
            if let Some(&(_, fid)) = cols.first() {
                return self
                    .document
                    .schema
                    .find_field(fid)
                    .map(|(_, f)| f.format.clone());
            }
        }
        if let Some(GridTarget::Cell(addr)) = self.active_target {
            let col = self
                .document
                .schema
                .find_field(addr.field_id)
                .map(|(_, f)| f.format.clone())
                .unwrap_or_default();
            if let Some(cell) = self.document.cell_formats.get(&addr) {
                return Some(cell.over(&col));
            }
            return Some(col);
        }
        None
    }

    pub fn clear_selection_formats(&mut self) {
        if let Some(Selection::Columns(cols)) = self.view.selection.clone() {
            let mut ops = Vec::new();
            let mut seen_fids = HashSet::new();
            for &(type_id, fid) in &cols {
                if !seen_fids.insert(fid) {
                    continue;
                }
                ops.push(Operation::Format(FormatOp::SetColumnFormat {
                    type_id,
                    field_id: fid,
                    format: Format::default(),
                }));
            }
            let override_addrs: Vec<CellAddress> = self
                .document
                .cell_formats
                .keys()
                .filter(|addr| seen_fids.contains(&addr.field_id))
                .copied()
                .collect();
            for addr in override_addrs {
                ops.push(Operation::Format(FormatOp::ClearCellFormat {
                    address: addr,
                }));
            }
            if !ops.is_empty() {
                let lbl = self.t().messages.op_clear_col_fmt.clone();
                self.apply_op(Operation::Batch(ops), &lbl);
            }
            return;
        }

        let addrs = self.selected_cell_addresses();
        if addrs.is_empty() {
            return;
        }
        let ops: Vec<Operation> = addrs
            .into_iter()
            .map(|address| Operation::Format(FormatOp::ClearCellFormat { address }))
            .collect();
        let lbl = self.t().messages.op_clear_fmt.clone();
        self.apply_op(Operation::Batch(ops), &lbl);
    }

    pub fn copy_selection(&mut self) {
        let plan = self.layout.viewport(
            &self.document,
            &self.view,
            &self.view_cache,
            0.0,
            0.0,
            self.layout.total_width() + 200.0,
            (self.layout.total_height() as f32).max(2000.0),
        );
        let snap: Vec<(CellAddress, f32, i64)> = plan
            .cells
            .iter()
            .map(|c| (c.address, c.x, c.y_top))
            .collect();
        let tsv = selection_to_tsv_with_locale(
            &self.document,
            &self.view,
            &self.view_cache,
            &snap,
            self.number_locale(),
        );
        if tsv.is_empty() {
            return;
        }
        let copied_msg = self.t().messages.copied_tsv.clone();
        let err_tpl = self.t().messages.copy_error.clone();
        if let Some(cb) = &mut self.clipboard {
            if let Err(e) = cb.set_text(tsv) {
                self.error_banner = Some(fmt1(&err_tpl, e));
            } else {
                self.status_message = copied_msg;
            }
        }
    }

    pub fn paste_from_clipboard(&mut self) {
        let Some(selection) = self.view.selection.clone() else {
            return;
        };
        let err_tpl = self.t().messages.clipboard_read_error.clone();
        let text = match &mut self.clipboard {
            Some(cb) => match cb.get_text() {
                Ok(t) => t,
                Err(e) => {
                    self.error_banner = Some(fmt1(&err_tpl, e));
                    return;
                }
            },
            None => return,
        };
        let matrix = parse_tsv_matrix(&text);
        if matrix.is_empty() {
            return;
        }
        let year = NaiveDate::current_system_year();

        // Caso 1x1 para múltipla seleção (intervalo, linhas ou colunas): preenche todas as células selecionadas.
        if matrix.len() == 1 && matrix[0].len() == 1 {
            let addrs = self.selected_cell_addresses();
            if addrs.len() > 1 {
                let raw = &matrix[0][0];
                let ops: Vec<Operation> = addrs
                    .into_iter()
                    .map(|addr| {
                        let sk = self
                            .document
                            .schema
                            .find_field(addr.field_id)
                            .and_then(|(_, f)| f.scalar_kind())
                            .unwrap_or(ScalarKind::Text);
                        let val = parse_user_input(raw, sk, year);
                        Operation::Data(DataOp::SetCellValue {
                            address: addr,
                            value: val,
                        })
                    })
                    .collect();
                let lbl = self.t().messages.op_paste_sel.clone();
                self.apply_op(Operation::Batch(ops), &lbl);
                return;
            }
        }

        match selection {
            Selection::Columns(cols) => {
                if cols.is_empty() {
                    return;
                }
                let m_rows = matrix.len();
                let m_cols = matrix.iter().map(Vec::len).max().unwrap_or(0);
                // Agrupa colunas na ordem do schema (suporta único bloco ou múltiplos blocos).
                type ColumnBlockGroup = (Vec<(FieldId, ScalarKind, bool)>, Vec<RecordId>);
                let mut groups: Vec<ColumnBlockGroup> = Vec::new();
                let mut total_cols = 0usize;
                for (tid, _) in self.document.schema.preorder_types() {
                    let Some(td) = self.document.schema.type_def(tid) else {
                        continue;
                    };
                    let ordered: Vec<(FieldId, ScalarKind, bool)> = td
                        .scalar_fields()
                        .filter(|f| cols.contains(&(tid, f.id)))
                        .map(|f| {
                            (
                                f.id,
                                f.scalar_kind().unwrap_or(ScalarKind::Text),
                                f.is_calculated(),
                            )
                        })
                        .collect();
                    if ordered.is_empty() {
                        continue;
                    }
                    total_cols += ordered.len();
                    let vis_recs = self.visible_records_of_type(tid);
                    groups.push((ordered, vis_recs));
                }
                if groups.is_empty() {
                    return;
                }
                if groups.len() > 1 && m_cols != total_cols {
                    self.error_banner = Some(fmt2(
                        &self.t().messages.paste_incompatible_shape,
                        format!("{m_rows}×{m_cols}"),
                        fmt1(&self.t().messages.cols_short_count, total_cols),
                    ));
                    return;
                }
                let mut ops = Vec::new();
                let mut skipped_calc = false;
                if m_rows == 1 {
                    for (ordered, vis_recs) in &groups {
                        let col_offset = 0usize;
                        let _ = col_offset;
                        for &rid in vis_recs {
                            let mut c_cursor = 0usize;
                            for (g_ord, _) in &groups {
                                if std::ptr::eq(g_ord, ordered) {
                                    for (idx, &(fid, sk, is_calc)) in ordered.iter().enumerate() {
                                        if let Some(raw) = matrix[0].get(c_cursor + idx) {
                                            if is_calc {
                                                skipped_calc = true;
                                                continue;
                                            }
                                            ops.push(Operation::Data(DataOp::SetCellValue {
                                                address: CellAddress::new(rid, fid),
                                                value: parse_user_input(raw, sk, year),
                                            }));
                                        }
                                    }
                                    break;
                                }
                                c_cursor += g_ord.len();
                            }
                        }
                    }
                } else {
                    let max_recs = groups.iter().map(|(_, r)| r.len()).max().unwrap_or(0);
                    for (r_off, row_vals) in matrix.iter().take(max_recs).enumerate() {
                        let mut c_cursor = 0usize;
                        for (ordered, vis_recs) in &groups {
                            if let Some(&rid) = vis_recs.get(r_off) {
                                for (idx, &(fid, sk, is_calc)) in ordered.iter().enumerate() {
                                    if let Some(raw) = row_vals.get(c_cursor + idx) {
                                        if is_calc {
                                            skipped_calc = true;
                                            continue;
                                        }
                                        ops.push(Operation::Data(DataOp::SetCellValue {
                                            address: CellAddress::new(rid, fid),
                                            value: parse_user_input(raw, sk, year),
                                        }));
                                    }
                                }
                            }
                            c_cursor += ordered.len();
                        }
                    }
                }
                if !ops.is_empty() {
                    let lbl = self.t().messages.op_paste_col.clone();
                    self.apply_op(Operation::Batch(ops), &lbl);
                }
                if skipped_calc {
                    self.status_message = self.t().formulas.paste_skipped_readonly.clone();
                }
            }
            Selection::AllVisible => {
                let rids = self.view_cache.visible_roots.clone();
                self.paste_into_records(&rids, matrix, year);
            }
            Selection::Records(rids) => {
                self.paste_into_records(&rids, matrix, year);
            }
            Selection::Cell(addr) => {
                self.paste_from_start_cell(addr, matrix);
            }
            Selection::VisualRange { anchor, focus } => {
                let start_cell = self.top_left_cell_in_range(anchor, focus).unwrap_or(focus);
                self.paste_from_start_cell(start_cell, matrix);
            }
            Selection::MultiRanges(ranges) => {
                self.paste_into_multi_ranges(&ranges, matrix, year);
            }
        }
    }

    pub(super) fn paste_into_multi_ranges(
        &mut self,
        ranges: &[CellRange],
        matrix: Vec<Vec<String>>,
        year: i32,
    ) {
        if ranges.is_empty() {
            return;
        }
        if ranges.len() == 1 {
            let r = ranges[0];
            let start = self
                .top_left_cell_in_range(r.anchor, r.focus)
                .unwrap_or(r.focus);
            self.paste_from_start_cell(start, matrix);
            return;
        }
        let m_rows = matrix.len();
        let m_cols = matrix.iter().map(Vec::len).max().unwrap_or(0);
        let plan = self.layout.viewport(
            &self.document,
            &self.view,
            &self.view_cache,
            0.0,
            0.0,
            self.layout.total_width() + 200.0,
            (self.layout.total_height() as f32).max(2000.0),
        );

        let mut grids: Vec<Vec<Vec<CellAddress>>> = Vec::with_capacity(ranges.len());
        for r in ranges {
            let a_c = plan.cells.iter().find(|c| c.address == r.anchor);
            let f_c = plan.cells.iter().find(|c| c.address == r.focus);
            let mut rows_map: std::collections::BTreeMap<i64, Vec<(f32, CellAddress)>> =
                std::collections::BTreeMap::new();
            if let (Some(a), Some(f)) = (a_c, f_c) {
                let rect = (
                    a.x.min(f.x),
                    (a.x + a.width).max(f.x + f.width),
                    a.y_top.min(f.y_top),
                    (a.y_top + a.height).max(f.y_top + f.height),
                );
                for c in &plan.cells {
                    if CellBounds::rect_intersects(rect, c.x, c.width, c.y_top, c.height) {
                        rows_map.entry(c.y_top).or_default().push((c.x, c.address));
                    }
                }
            }
            let grid: Vec<Vec<CellAddress>> = rows_map
                .into_values()
                .map(|mut row| {
                    row.sort_by(|x, y| x.0.total_cmp(&y.0));
                    row.into_iter().map(|(_, addr)| addr).collect()
                })
                .collect();
            grids.push(grid);
        }

        let all_match_shape = grids
            .iter()
            .all(|g| g.len() == m_rows && g.iter().all(|row| row.len() == m_cols));
        let stacked_rows: usize = grids.iter().map(Vec::len).sum();
        let all_match_cols = grids
            .iter()
            .all(|g| g.iter().all(|row| row.len() == m_cols));

        let mut ops = Vec::new();
        let mut skipped_calc = false;
        if all_match_shape {
            for g in &grids {
                for (r_idx, row_addrs) in g.iter().enumerate() {
                    for (c_idx, &addr) in row_addrs.iter().enumerate() {
                        if let Some(raw) = matrix[r_idx].get(c_idx) {
                            let field_info = self.document.schema.find_field(addr.field_id);
                            if field_info.is_some_and(|(_, f)| f.is_calculated()) {
                                skipped_calc = true;
                                continue;
                            }
                            let sk = field_info
                                .and_then(|(_, f)| f.scalar_kind())
                                .unwrap_or(ScalarKind::Text);
                            ops.push(Operation::Data(DataOp::SetCellValue {
                                address: addr,
                                value: parse_user_input(raw, sk, year),
                            }));
                        }
                    }
                }
            }
        } else if stacked_rows == m_rows && all_match_cols {
            let mut m_r = 0usize;
            for g in &grids {
                for row_addrs in g {
                    for (c_idx, &addr) in row_addrs.iter().enumerate() {
                        if let Some(raw) = matrix[m_r].get(c_idx) {
                            let field_info = self.document.schema.find_field(addr.field_id);
                            if field_info.is_some_and(|(_, f)| f.is_calculated()) {
                                skipped_calc = true;
                                continue;
                            }
                            let sk = field_info
                                .and_then(|(_, f)| f.scalar_kind())
                                .unwrap_or(ScalarKind::Text);
                            ops.push(Operation::Data(DataOp::SetCellValue {
                                address: addr,
                                value: parse_user_input(raw, sk, year),
                            }));
                        }
                    }
                    m_r += 1;
                }
            }
        } else {
            self.error_banner = Some(fmt2(
                &self.t().messages.paste_incompatible_shape,
                format!("{m_rows}×{m_cols}"),
                format!("{}×", ranges.len()),
            ));
            return;
        }

        if !ops.is_empty() {
            let lbl = self.t().messages.op_paste_sel.clone();
            self.apply_op(Operation::Batch(ops), &lbl);
        }
        if skipped_calc {
            self.status_message = self.t().formulas.paste_skipped_readonly.clone();
        }
    }

    pub(super) fn paste_from_start_cell(
        &mut self,
        start_cell: CellAddress,
        matrix: Vec<Vec<String>>,
    ) {
        if let Some(plan) =
            build_paste_batch(&self.document, &self.view_cache, start_cell, &matrix, false)
        {
            if plan.extra_rows_needed > 0 {
                self.dialog = Some(ActiveDialog::PasteConfirmExtra {
                    start_cell,
                    matrix,
                    extra_rows: plan.extra_rows_needed,
                });
            } else if !plan.operations.is_empty() {
                let lbl = self.t().messages.op_paste_tsv.clone();
                self.apply_op(Operation::Batch(plan.operations), &lbl);
            }
        }
    }

    pub(super) fn top_left_cell_in_range(
        &self,
        anchor: CellAddress,
        focus: CellAddress,
    ) -> Option<CellAddress> {
        let plan = self.layout.viewport(
            &self.document,
            &self.view,
            &self.view_cache,
            0.0,
            0.0,
            self.layout.total_width() + 200.0,
            (self.layout.total_height() as f32).max(2000.0),
        );
        let a = plan.cells.iter().find(|c| c.address == anchor)?;
        let f = plan.cells.iter().find(|c| c.address == focus)?;
        let rect = (
            a.x.min(f.x),
            (a.x + a.width).max(f.x + f.width),
            a.y_top.min(f.y_top),
            (a.y_top + a.height).max(f.y_top + f.height),
        );
        plan.cells
            .iter()
            .filter(|c| CellBounds::rect_intersects(rect, c.x, c.width, c.y_top, c.height))
            .min_by(|c1, c2| c1.y_top.cmp(&c2.y_top).then(c1.x.total_cmp(&c2.x)))
            .map(|c| c.address)
    }

    pub fn update_quick_summary(&mut self) {
        self.cancel_background_quick_summary();
        let Some(sel) = &self.view.selection else {
            self.quick_summary = None;
            return;
        };
        if matches!(sel, Selection::Cell(_)) {
            self.quick_summary = None;
            return;
        }

        const ASYNC_QUICK_SUMMARY_MIN_ROOTS: usize = 500;
        let needs_async = match sel {
            Selection::AllVisible | Selection::Columns(_) => {
                self.view_cache.visible_roots.len() > ASYNC_QUICK_SUMMARY_MIN_ROOTS
            }
            Selection::Records(rids) => rids.len() > ASYNC_QUICK_SUMMARY_MIN_ROOTS,
            Selection::Cell(_) | Selection::VisualRange { .. } | Selection::MultiRanges(_) => false,
        };

        let locale = self.locale;
        let num_locale = self.number_locale();

        if needs_async {
            self.quick_summary_generation = self.quick_summary_generation.wrapping_add(1);
            let generation = self.quick_summary_generation;
            let doc_revision = self.doc_revision;
            let doc_snap = std::sync::Arc::clone(&self.document);
            let sel_snap = sel.clone();
            let snapshot = QuickSummarySnapshot {
                visible_roots: self.view_cache.visible_roots.clone(),
                visible_children: self.view_cache.visible_children_clone(),
            };
            let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let cancel_bg = std::sync::Arc::clone(&cancel);
            self.quick_summary = None;

            let (tx, rx) = std::sync::mpsc::channel();
            let join = std::thread::spawn(move || {
                let mut eval = QuickSummaryEval::Owned(None);
                let computed = compute_quick_summary(
                    &doc_snap,
                    &snapshot,
                    &mut eval,
                    &sel_snap,
                    &snapshot.visible_roots,
                    None,
                    locale,
                    num_locale,
                    Some(&cancel_bg),
                );
                let _ = tx.send(computed.map(|quick_summary| BackgroundQuickSummaryResult {
                    generation,
                    doc_revision,
                    quick_summary,
                }));
            });

            self.background_quick_summary = Some(BackgroundQuickSummaryHandle { cancel, rx, join });
            return;
        }

        let range_addrs = if matches!(
            sel,
            Selection::VisualRange { .. } | Selection::MultiRanges(_)
        ) {
            Some(self.selected_cell_addresses())
        } else {
            None
        };
        let mut eval = QuickSummaryEval::Borrowed(&self.view_cache);
        if let Some(summary) = compute_quick_summary(
            &self.document,
            &self.view_cache,
            &mut eval,
            sel,
            &self.view_cache.visible_roots,
            range_addrs.as_deref(),
            locale,
            num_locale,
            None,
        ) {
            self.quick_summary = summary;
        }
    }

    pub fn open_filter_popover(&mut self, field_id: FieldId, pos: egui::Pos2) {
        self.agg_popover = None;
        self.context_menu = None;
        self.ribbon_popover = None;
        let (distinct_items, empty_count) =
            self.view_cache
                .distinct_values_for_column(&self.document, &self.view, field_id);
        let existing = self
            .view
            .filters
            .get(&field_id)
            .cloned()
            .unwrap_or_default();
        let (selected_distinct, all_selected, include_empty) =
            if let Some(allowed) = &existing.allowed_distinct {
                (allowed.clone(), false, existing.include_empty_in_distinct)
            } else {
                let all: HashSet<String> = distinct_items.iter().map(|(s, _)| s.clone()).collect();
                (all, true, true)
            };
        let (cond_op_idx, cond_operand) = if let Some(c) = &existing.condition {
            let idx = nestor_view::FilterOp::all()
                .iter()
                .position(|op| *op == c.op)
                .unwrap_or(0);
            (idx + 1, c.operand.clone())
        } else {
            (0, String::new())
        };
        self.filter_popover = Some(FilterPopoverState {
            field_id,
            anchor_pos: pos,
            search_text: String::new(),
            distinct_items,
            empty_count,
            selected_distinct,
            include_empty,
            all_selected,
            show_empty_parents: existing.show_empty_parents,
            cond_op_idx,
            cond_operand,
            cond_expanded: false,
            just_opened: true,
        });
    }

    pub fn open_ribbon_popover(&mut self, kind: RibbonPopoverKind, anchor_pos: egui::Pos2) {
        if self.ribbon_popover.as_ref().is_some_and(|p| p.kind == kind) {
            self.ribbon_popover = None;
            return;
        }
        self.filter_popover = None;
        self.agg_popover = None;
        self.context_menu = None;
        self.ribbon_popover = Some(RibbonPopoverState {
            kind,
            anchor_pos,
            just_opened: true,
            custom_hex: String::new(),
            show_custom: false,
            active_submenu: None,
        });
    }

    pub fn open_about(&mut self) {
        self.filter_popover = None;
        self.agg_popover = None;
        self.context_menu = None;
        self.ribbon_popover = None;
        self.col_config_popover = None;
        self.custom_format_popover = None;
        self.show_about = true;
        self.about_just_opened = true;
        self.about_subview = AboutSubView::Main;
    }

    pub fn toggle_about(&mut self) {
        if self.show_about {
            self.show_about = false;
            self.about_subview = AboutSubView::Main;
        } else {
            self.open_about();
        }
    }

    #[must_use]
    pub fn has_open_overlay(&self) -> bool {
        self.filter_popover.is_some()
            || self.agg_popover.is_some()
            || self.context_menu.is_some()
            || self.ribbon_popover.is_some()
            || self.col_config_popover.is_some()
            || self.custom_format_popover.is_some()
            || self.cell_list_dropdown.is_some()
            || self.fx_browser.is_some()
            || self.formula_help.is_some()
            || self.dialog.is_some()
            || self.show_about
            || self.excel_import.is_some()
            || self.excel_export.is_some()
            || self.show_import_history
    }

    pub fn close_all_popovers(&mut self) {
        self.filter_popover = None;
        self.agg_popover = None;
        self.context_menu = None;
        self.ribbon_popover = None;
        self.col_config_popover = None;
        self.custom_format_popover = None;
        self.cell_list_dropdown = None;
        self.fx_browser = None;
        self.formula_help = None;
    }

    pub fn start_json_import(&mut self) {
        if let Some(path) = self
            .new_file_dialog()
            .add_filter("JSON", &["json"])
            .pick_file()
        {
            self.session_state.record_dialog_path(&path);
            self.save_session_state();
            self.open_json_import_path(path);
        }
    }

    pub fn open_json_import_path(&mut self, path: PathBuf) {
        let root_name = self.t().schema_defaults.root_type_name.clone();
        match std::fs::read(&path) {
            Ok(bytes) => {
                match inspect_json_with_locale(&bytes, MAX_IMPORT_BYTES, &root_name, self.locale) {
                    Ok(preview) => {
                        self.dialog = Some(ActiveDialog::JsonImportPreview {
                            path,
                            bytes,
                            preview,
                            skip_scalar_arrays: false,
                        });
                    }
                    Err(e) => self.error_banner = Some(self.format_ie_error(&e)),
                }
            }
            Err(e) => self.error_banner = Some(e.to_string()),
        }
    }

    pub fn confirm_json_import(&mut self, path: PathBuf, bytes: Vec<u8>, skip_scalar_arrays: bool) {
        let t = self.t();
        let title = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(&t.schema_defaults.imported_title)
            .to_string();
        match import_json(
            &bytes,
            MAX_IMPORT_BYTES,
            &JsonImportOptions {
                title,
                root_type_name: t.schema_defaults.root_type_name.clone(),
                skip_scalar_arrays,
                locale: Some(self.locale),
            },
        ) {
            Ok((doc, report)) => {
                self.release_current_lock();
                self.document = std::sync::Arc::new(doc);
                self.history.clear();
                self.view = ViewState::new();
                self.current_path = None;
                self.sync_warning = None;
                self.rebuild_view_and_layout();
                self.select_first_cell();
                self.status_message = fmt2(
                    &self.t().messages.json_imported,
                    report.imported_records,
                    report.warnings.len(),
                );
                self.error_banner = None;
            }
            Err(e) => self.error_banner = Some(self.format_ie_error(&e)),
        }
    }

    pub fn export_json_dialog(&mut self, only_visible: bool) {
        if let Some(mut path) = self
            .new_file_dialog()
            .set_file_name(format!("{}.json", self.document.title))
            .add_filter("JSON", &["json"])
            .save_file()
        {
            if path.extension().is_none() {
                path.set_extension("json");
            }
            self.session_state.record_dialog_path(&path);
            self.save_session_state();
            let cache_ref = if only_visible {
                Some(&self.view_cache)
            } else {
                None
            };
            match export_json(&self.document, cache_ref) {
                Ok(text) => {
                    if let Err(e) = std::fs::write(&path, text) {
                        self.error_banner = Some(e.to_string());
                    } else {
                        self.status_message =
                            fmt1(&self.t().messages.json_exported, path.display());
                    }
                }
                Err(e) => self.error_banner = Some(self.format_ie_error(&e)),
            }
        }
    }

    pub fn start_csv_import(&mut self) {
        if let Some(path) = self
            .new_file_dialog()
            .add_filter("CSV / TSV", &["csv", "tsv", "txt"])
            .pick_file()
        {
            self.session_state.record_dialog_path(&path);
            self.save_session_state();
            self.open_csv_import_path(path);
        }
    }

    pub fn open_csv_import_path(&mut self, path: PathBuf) {
        match std::fs::read(&path) {
            Ok(bytes) => {
                let (decoded, _) = decode_text_bytes_auto(&bytes);
                let forced_sep = path
                    .extension()
                    .and_then(|s| s.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("tsv"))
                    .then_some('\t');
                match inspect_csv(decoded.as_bytes(), MAX_IMPORT_BYTES, forced_sep) {
                    Ok(preview) => {
                        let delimiter = preview.delimiter;
                        self.dialog = Some(ActiveDialog::CsvImportPreview {
                            path,
                            bytes,
                            preview,
                            delimiter,
                        });
                    }
                    Err(e) => self.error_banner = Some(self.format_ie_error(&e)),
                }
            }
            Err(e) => self.error_banner = Some(e.to_string()),
        }
    }

    pub fn confirm_csv_import(&mut self, path: PathBuf, bytes: Vec<u8>, delimiter: char) {
        let t = self.t();
        let title = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("csv")
            .to_string();
        let decimal_comma = self.locale.uses_decimal_comma() || delimiter == ';';
        match import_delimited_with_options(
            &bytes,
            &title,
            &t.schema_defaults.root_type_name,
            Some(delimiter),
            decimal_comma,
            &t.schema_defaults.fallback_column_prefix,
        ) {
            Ok(rep) => {
                let count = rep.rows_imported;
                self.release_current_lock();
                self.document = std::sync::Arc::new(rep.document);
                self.history.clear();
                self.view = ViewState::new();
                self.current_path = None;
                self.sync_warning = None;
                self.rebuild_view_and_layout();
                self.select_first_cell();
                self.status_message = fmt1(&self.t().messages.csv_imported, count);
                self.error_banner = None;
            }
            Err(e) => self.error_banner = Some(self.format_ie_error(&e)),
        }
    }

    pub fn confirm_csv_export(&mut self, target_type: TypeId, delimiter: char, only_visible: bool) {
        let cache_ref = if only_visible {
            Some(&self.view_cache)
        } else {
            None
        };
        match export_csv_block(&self.document, cache_ref, target_type, delimiter) {
            Ok(res) => {
                if let Some(mut path) = self
                    .new_file_dialog()
                    .set_file_name(format!("{}.csv", self.document.title))
                    .add_filter("CSV", &["csv"])
                    .save_file()
                {
                    if path.extension().is_none() {
                        path.set_extension("csv");
                    }
                    self.session_state.record_dialog_path(&path);
                    self.save_session_state();
                    if let Err(e) = std::fs::write(&path, res.csv_text) {
                        self.error_banner = Some(e.to_string());
                    } else {
                        let t = self.t();
                        let omitted_info = if res.omitted_relations.is_empty() {
                            String::new()
                        } else {
                            fmt1(&t.messages.csv_omitted, res.omitted_relations.join(", "))
                        };
                        self.status_message =
                            fmt2(&t.messages.csv_exported, res.rows_exported, omitted_info);
                    }
                }
            }
            Err(e) => self.error_banner = Some(self.format_ie_error(&e)),
        }
    }

    pub fn toggle_column_agg(&mut self, field_id: FieldId, agg: AggKind) {
        let list = self.view.aggregations.entry(field_id).or_default();
        if let Some(pos) = list.iter().position(|a| *a == agg) {
            list.remove(pos);
            if list.is_empty() {
                self.view.aggregations.remove(&field_id);
            }
        } else {
            list.push(agg);
        }
        self.rebuild_view_and_layout_responsive(None);
    }

    /// Formata cor RGBA do núcleo para `Color32`.
    #[must_use]
    pub fn to_color32(c: ColorRgba) -> egui::Color32 {
        egui::Color32::from_rgba_unmultiplied(c.0[0], c.0[1], c.0[2], c.0[3])
    }

    /// Obtém formatação efetiva atual da seleção (célula, intervalo, registro ou coluna).
    #[must_use]
    pub fn active_resolved_format(&self) -> Option<nestor_format::ResolvedFormat> {
        match &self.view.selection {
            Some(Selection::Cell(addr)) | Some(Selection::VisualRange { focus: addr, .. }) => {
                let (_, fdef) = self.document.schema.find_field(addr.field_id)?;
                let sk = fdef.scalar_kind()?;
                Some(resolve_format(
                    self.document.cell_formats.get(addr),
                    Some(&fdef.format),
                    sk,
                ))
            }
            Some(Selection::MultiRanges(ranges)) => {
                let addr = ranges.last()?.focus;
                let (_, fdef) = self.document.schema.find_field(addr.field_id)?;
                let sk = fdef.scalar_kind()?;
                Some(resolve_format(
                    self.document.cell_formats.get(&addr),
                    Some(&fdef.format),
                    sk,
                ))
            }
            Some(Selection::AllVisible) => self
                .view_cache
                .visible_roots
                .first()
                .copied()
                .and_then(|rid| self.first_scalar_resolved_format(rid)),
            Some(Selection::Records(rids)) => rids
                .first()
                .copied()
                .and_then(|rid| self.first_scalar_resolved_format(rid)),
            Some(Selection::Columns(cols)) => {
                let (_, fid) = *cols.first()?;
                let (_, fdef) = self.document.schema.find_field(fid)?;
                let sk = fdef.scalar_kind()?;
                Some(resolve_format(None, Some(&fdef.format), sk))
            }
            None => None,
        }
    }

    #[must_use]
    pub fn active_scalar_kind(&self) -> Option<ScalarKind> {
        let fid = match &self.view.selection {
            Some(Selection::Columns(cols)) => cols.first().map(|&(_, f)| f),
            _ => match self.active_target {
                Some(GridTarget::Cell(addr)) => Some(addr.field_id),
                _ => None,
            },
        }?;
        self.document
            .schema
            .find_field(fid)
            .and_then(|(_, f)| f.scalar_kind())
    }

    /// Garante referência sem aviso de unused caso algum helper seja usado apenas em contexto específico.
    pub fn set_active_alignment(&mut self, alignment: Alignment) {
        self.apply_format_to_selection(|f| f.alignment = Some(alignment));
    }

    fn paste_into_records(&mut self, rids: &[RecordId], matrix: Vec<Vec<String>>, year: i32) {
        if rids.is_empty() {
            return;
        }
        if matrix.len() == 1 && rids.len() > 1 {
            let mut ops = Vec::new();
            let mut skipped_calc = false;
            for &rid in rids {
                if let Some(rec) = self.document.record(rid) {
                    if let Some(td) = self.document.schema.type_def(rec.type_id) {
                        for (c_off, f) in td.scalar_fields().enumerate() {
                            if let Some(raw) = matrix[0].get(c_off) {
                                if f.is_calculated() {
                                    skipped_calc = true;
                                    continue;
                                }
                                let sk = f.scalar_kind().unwrap_or(ScalarKind::Text);
                                ops.push(Operation::Data(DataOp::SetCellValue {
                                    address: CellAddress::new(rid, f.id),
                                    value: parse_user_input(raw, sk, year),
                                }));
                            }
                        }
                    }
                }
            }
            if !ops.is_empty() {
                let lbl = self.t().messages.op_paste_rows.clone();
                self.apply_op(Operation::Batch(ops), &lbl);
            }
            if skipped_calc {
                self.status_message = self.t().formulas.paste_skipped_readonly.clone();
            }
            return;
        }
        let Some(start_cell) = self.document.record(rids[0]).and_then(|rec| {
            self.document
                .schema
                .type_def(rec.type_id)
                .and_then(|td| td.scalar_fields().next())
                .map(|f| CellAddress::new(rids[0], f.id))
        }) else {
            return;
        };
        self.paste_from_start_cell(start_cell, matrix);
    }

    fn first_scalar_resolved_format(&self, rid: RecordId) -> Option<nestor_format::ResolvedFormat> {
        let rec = self.document.record(rid)?;
        let fdef = self
            .document
            .schema
            .type_def(rec.type_id)?
            .scalar_fields()
            .next()?;
        let sk = fdef.scalar_kind()?;
        let addr = CellAddress::new(rid, fdef.id);
        Some(resolve_format(
            self.document.cell_formats.get(&addr),
            Some(&fdef.format),
            sk,
        ))
    }
}

struct QuickSummarySnapshot {
    visible_roots: Vec<RecordId>,
    visible_children: nestor_view::ViewHashMap<(RecordId, FieldId), Vec<RecordId>>,
}

impl nestor_formulas::VisibilityScope for QuickSummarySnapshot {
    fn visible_roots<'a>(&'a self, _doc: &'a Document) -> &'a [RecordId] {
        &self.visible_roots
    }

    fn visible_children<'a>(
        &'a self,
        doc: &'a Document,
        parent_id: RecordId,
        collection_field: FieldId,
    ) -> &'a [RecordId] {
        self.visible_children
            .get(&(parent_id, collection_field))
            .map(Vec::as_slice)
            .unwrap_or_else(|| {
                doc.record(parent_id)
                    .map(|r| r.children(collection_field))
                    .unwrap_or(&[])
            })
    }
}

enum QuickSummaryEval<'a> {
    Borrowed(&'a ViewCache),
    Owned(Option<Box<nestor_formulas::EvalCache>>),
}

impl QuickSummaryEval<'_> {
    fn eval_cell_locale(
        &mut self,
        doc: &Document,
        scope: &dyn nestor_formulas::VisibilityScope,
        addr: CellAddress,
        is_en: bool,
    ) -> nestor_formulas::EvalValue {
        match self {
            Self::Borrowed(vc) => vc.eval_cell_locale(doc, addr, is_en),
            Self::Owned(opt) => opt
                .get_or_insert_with(|| Box::new(nestor_formulas::EvalCache::new(doc)))
                .eval_cell(doc, scope, addr, is_en),
        }
    }
}

fn collect_visible_records_of_type_scope(
    doc: &Document,
    scope: &dyn nestor_formulas::VisibilityScope,
    record_id: RecordId,
    target_type: TypeId,
    out: &mut Vec<RecordId>,
    cancel: Option<&std::sync::atomic::AtomicBool>,
) -> bool {
    if (out.len() & 127) == 0
        && cancel.is_some_and(|c| c.load(std::sync::atomic::Ordering::Relaxed))
    {
        return false;
    }
    let Some(rec) = doc.record(record_id) else {
        return true;
    };
    if rec.type_id == target_type {
        out.push(record_id);
        return true;
    }
    let Some(td) = doc.schema.type_def(rec.type_id) else {
        return true;
    };
    for lf in td.list_fields() {
        for &cid in scope.visible_children(doc, record_id, lf.id) {
            if !collect_visible_records_of_type_scope(doc, scope, cid, target_type, out, cancel) {
                return false;
            }
        }
    }
    true
}

#[allow(clippy::too_many_arguments)]
fn compute_quick_summary(
    doc: &Document,
    scope: &dyn nestor_formulas::VisibilityScope,
    eval: &mut QuickSummaryEval<'_>,
    sel: &Selection,
    visible_roots: &[RecordId],
    range_addrs: Option<&[CellAddress]>,
    locale: Locale,
    num_locale: NumberLocale,
    cancel: Option<&std::sync::atomic::AtomicBool>,
) -> Option<Option<String>> {
    struct QuickSummaryAcc {
        total_cells: usize,
        count: usize,
        sum: nestor_core::Decimal,
        num_count: usize,
        common_currency: Option<Option<NumberFormat>>,
        locale: Locale,
        is_en: bool,
        no_overrides: bool,
        no_cell_formats: bool,
    }

    impl QuickSummaryAcc {
        fn push_currency(&mut self, nf: Option<NumberFormat>) {
            match &self.common_currency {
                None => self.common_currency = Some(nf),
                Some(prev) if prev == &nf => {}
                Some(_) => self.common_currency = Some(None),
            }
        }

        fn push_cell_slow(
            &mut self,
            doc: &Document,
            scope: &dyn nestor_formulas::VisibilityScope,
            eval: &mut QuickSummaryEval<'_>,
            addr: CellAddress,
            col_fmt: Option<&nestor_core::Format>,
        ) {
            self.total_cells += 1;
            let ev = eval.eval_cell_locale(doc, scope, addr, self.is_en);
            let is_err = ev.as_error().is_some();
            let v = ev.to_core_value_for_locale(self.locale);
            if v.is_null() {
                return;
            }
            self.count += 1;
            if is_err {
                return;
            }
            if let Some(d) = v.as_number() {
                if let Ok(next) = self.sum.checked_add(d) {
                    self.sum = next;
                    self.num_count += 1;
                    let resolved =
                        resolve_format(doc.cell_formats.get(&addr), col_fmt, ScalarKind::Number);
                    let nf = match resolved.number_format {
                        nf @ NumberFormat::Currency { .. } => Some(nf),
                        _ => None,
                    };
                    self.push_currency(nf);
                }
            }
        }

        fn push_scalar_fast(
            &mut self,
            doc: &Document,
            scope: &dyn nestor_formulas::VisibilityScope,
            eval: &mut QuickSummaryEval<'_>,
            rec: &nestor_core::Record,
            fid: FieldId,
            is_calc: bool,
            col_currency: &Option<NumberFormat>,
            col_fmt: &nestor_core::Format,
        ) {
            let addr = CellAddress::new(rec.id, fid);
            if !is_calc && self.no_overrides {
                self.total_cells += 1;
                match rec.get_scalar(fid) {
                    Value::Null => {}
                    Value::Invalid { .. } => {
                        self.count += 1;
                    }
                    Value::Number(d) => {
                        self.count += 1;
                        if let Ok(next) = self.sum.checked_add(*d) {
                            self.sum = next;
                            self.num_count += 1;
                            if self.no_cell_formats || !doc.cell_formats.contains_key(&addr) {
                                self.push_currency(col_currency.clone());
                            } else {
                                let resolved = resolve_format(
                                    doc.cell_formats.get(&addr),
                                    Some(col_fmt),
                                    ScalarKind::Number,
                                );
                                let nf = match resolved.number_format {
                                    nf @ NumberFormat::Currency { .. } => Some(nf),
                                    _ => None,
                                };
                                self.push_currency(nf);
                            }
                        }
                    }
                    _ => {
                        self.count += 1;
                    }
                }
            } else {
                self.push_cell_slow(doc, scope, eval, addr, Some(col_fmt));
            }
        }
    }

    let is_en = !locale.uses_decimal_comma();
    let mut acc = QuickSummaryAcc {
        total_cells: 0,
        count: 0,
        sum: nestor_core::Decimal::ZERO,
        num_count: 0,
        common_currency: None,
        locale,
        is_en,
        no_overrides: doc.cell_overrides.is_empty(),
        no_cell_formats: doc.cell_formats.is_empty(),
    };

    let traverse_records = |acc: &mut QuickSummaryAcc,
                            eval: &mut QuickSummaryEval<'_>,
                            rids: &[RecordId],
                            all_disjoint_roots: bool|
     -> bool {
        struct ColSummaryMeta<'a> {
            fid: FieldId,
            is_calc: bool,
            col_currency: Option<NumberFormat>,
            col_fmt: &'a nestor_core::Format,
        }
        struct TypeMeta<'a> {
            scalars: Vec<ColSummaryMeta<'a>>,
            lists: Vec<FieldId>,
        }
        let mut type_meta: HashMap<TypeId, TypeMeta<'_>> =
            HashMap::with_capacity(doc.schema.types.len());
        for (&tid, td) in &doc.schema.types {
            let mut scalars = Vec::new();
            for f in td.scalar_fields() {
                let is_calc = f.is_calculated();
                let resolved = resolve_format(None, Some(&f.format), ScalarKind::Number);
                let col_currency = match resolved.number_format {
                    nf @ NumberFormat::Currency { .. } => Some(nf),
                    _ => None,
                };
                scalars.push(ColSummaryMeta {
                    fid: f.id,
                    is_calc,
                    col_currency,
                    col_fmt: &f.format,
                });
            }
            let lists = td.list_fields().map(|f| f.id).collect();
            type_meta.insert(tid, TypeMeta { scalars, lists });
        }

        let mut seen_records: Option<HashSet<RecordId>> = if all_disjoint_roots {
            None
        } else {
            Some(HashSet::new())
        };
        let mut stack: Vec<RecordId> = Vec::with_capacity(rids.len());
        for &rid in rids.iter().rev() {
            stack.push(rid);
        }
        let mut steps = 0usize;
        while let Some(rid) = stack.pop() {
            if (steps & 127) == 0
                && cancel.is_some_and(|c| c.load(std::sync::atomic::Ordering::Relaxed))
            {
                return false;
            }
            steps += 1;
            if let Some(seen) = seen_records.as_mut() {
                if !seen.insert(rid) {
                    continue;
                }
            }
            let Some(rec) = doc.record(rid) else {
                continue;
            };
            let Some(meta) = type_meta.get(&rec.type_id) else {
                continue;
            };
            for col in &meta.scalars {
                acc.push_scalar_fast(
                    doc,
                    scope,
                    eval,
                    rec,
                    col.fid,
                    col.is_calc,
                    &col.col_currency,
                    col.col_fmt,
                );
            }
            for &lf_id in &meta.lists {
                for &cid in scope.visible_children(doc, rid, lf_id) {
                    stack.push(cid);
                }
            }
        }
        true
    };

    match sel {
        Selection::Cell(_) => return Some(None),
        Selection::AllVisible => {
            if visible_roots.is_empty() {
                return Some(None);
            }
            if !traverse_records(&mut acc, eval, visible_roots, true) {
                return None;
            }
        }
        Selection::Records(rids) => {
            if rids.is_empty() {
                return Some(None);
            }
            let all_disjoint_roots = rids.len() <= 1
                || (rids.len() == visible_roots.len() && rids.as_slice() == visible_roots);
            if !traverse_records(&mut acc, eval, rids, all_disjoint_roots) {
                return None;
            }
        }
        Selection::Columns(cols) => {
            for (tid, _) in doc.schema.preorder_types() {
                let Some(td) = doc.schema.type_def(tid) else {
                    continue;
                };
                let ordered_fields: Vec<(
                    FieldId,
                    bool,
                    Option<NumberFormat>,
                    &nestor_core::Format,
                )> = td
                    .scalar_fields()
                    .filter(|f| cols.contains(&(tid, f.id)))
                    .map(|f| {
                        let resolved = resolve_format(None, Some(&f.format), ScalarKind::Number);
                        let col_curr = match resolved.number_format {
                            nf @ NumberFormat::Currency { .. } => Some(nf),
                            _ => None,
                        };
                        (f.id, f.is_calculated(), col_curr, &f.format)
                    })
                    .collect();
                if ordered_fields.is_empty() {
                    continue;
                }
                let mut rids = Vec::new();
                for &root_id in visible_roots {
                    if !collect_visible_records_of_type_scope(
                        doc, scope, root_id, tid, &mut rids, cancel,
                    ) {
                        return None;
                    }
                }
                for (steps, rid) in rids.into_iter().enumerate() {
                    if (steps & 127) == 0
                        && cancel.is_some_and(|c| c.load(std::sync::atomic::Ordering::Relaxed))
                    {
                        return None;
                    }
                    let Some(rec) = doc.record(rid) else {
                        continue;
                    };
                    for &(fid, is_calc, ref col_curr, col_fmt) in &ordered_fields {
                        acc.push_scalar_fast(
                            doc, scope, eval, rec, fid, is_calc, col_curr, col_fmt,
                        );
                    }
                }
            }
        }
        Selection::VisualRange { .. } | Selection::MultiRanges(_) => {
            for &addr in range_addrs.unwrap_or(&[]) {
                let col_fmt = doc.schema.find_field(addr.field_id).map(|(_, f)| &f.format);
                acc.push_cell_slow(doc, scope, eval, addr, col_fmt);
            }
        }
    }

    if acc.total_cells <= 1 {
        return Some(None);
    }
    let t = locale.strings();
    if acc.num_count > 0 {
        let mut fmt = resolve_format(None, None, ScalarKind::Number);
        if let Some(Some(nf)) = acc.common_currency {
            fmt.number_format = nf;
        }
        let sum_str = format_value_with_locale(&Value::Number(acc.sum), &fmt, num_locale);
        Some(Some(fmt2(
            &t.status_bar.quick_count_sum,
            acc.count,
            sum_str,
        )))
    } else {
        Some(Some(fmt1(&t.status_bar.quick_count, acc.count)))
    }
}
