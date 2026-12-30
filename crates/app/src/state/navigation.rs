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
    pub fn insert_sibling_record(&mut self, reference_id: RecordId, after: bool) {
        let Some(rec) = self.document.record(reference_id) else {
            return;
        };
        let tid = rec.type_id;
        let is_sorted = self.view.sorts.contains_key(&tid);
        let Some((parent, phys_idx)) = self.document.record_position_in_parent(reference_id) else {
            return;
        };

        let new_id = RecordId::new();
        let sub = RecordSubtree::new_empty(new_id, tid);
        let t = self.t();
        match parent {
            None => {
                let idx = if is_sorted {
                    self.document.root_records.len()
                } else if after {
                    phys_idx + 1
                } else {
                    phys_idx
                };
                let lbl = if is_sorted {
                    t.messages.op_insert_root_sorted.clone()
                } else if after {
                    t.messages.op_insert_root_after.clone()
                } else {
                    t.messages.op_insert_root_before.clone()
                };
                self.apply_op(
                    Operation::Data(DataOp::InsertRecord {
                        record: sub,
                        index: idx,
                    }),
                    &lbl,
                );
            }
            Some((pid, fid)) => {
                let len = self
                    .document
                    .record(pid)
                    .map(|p| p.children(fid).len())
                    .unwrap_or(0);
                let idx = if is_sorted {
                    len
                } else if after {
                    phys_idx + 1
                } else {
                    phys_idx
                };
                let lbl = if is_sorted {
                    t.messages.op_insert_child_sorted.clone()
                } else if after {
                    t.messages.op_insert_child_after.clone()
                } else {
                    t.messages.op_insert_child_before.clone()
                };
                self.apply_op(
                    Operation::Data(DataOp::InsertChildRecord {
                        parent_id: pid,
                        collection_field: fid,
                        record: sub,
                        index: idx,
                    }),
                    &lbl,
                );
            }
        }

        if let Some(first_fid) = self
            .document
            .schema
            .type_def(tid)
            .and_then(|td| td.scalar_fields().next().map(|f| f.id))
        {
            self.set_active_cell(CellAddress::new(new_id, first_fid));
        }
    }

    pub fn select_record(&mut self, record_id: RecordId, extend_shift: bool, toggle_ctrl: bool) {
        let Some(rec) = self.document.record(record_id) else {
            return;
        };
        let parent = rec.parent;
        let tid = rec.type_id;

        if toggle_ctrl {
            let mut list = match &self.view.selection {
                Some(Selection::Records(existing)) => existing.clone(),
                _ => Vec::new(),
            };
            if let Some(pos) = list.iter().position(|id| *id == record_id) {
                list.remove(pos);
            } else {
                list.push(record_id);
            }
            self.view.selection = if list.is_empty() {
                None
            } else {
                Some(Selection::Records(list))
            };
        } else if extend_shift {
            let siblings: Vec<RecordId> = match parent {
                Some((pid, fid)) => self
                    .view_cache
                    .children_for(&self.document, pid, fid)
                    .to_vec(),
                None => self.view_cache.visible_roots.clone(),
            };
            let anchor_rid = self
                .drag_select_record_anchor
                .filter(|(p, t, _)| *p == parent && *t == tid)
                .map(|(_, _, a)| a)
                .or_else(|| match &self.view.selection {
                    Some(Selection::Records(existing)) => {
                        existing.first().copied().filter(|id| siblings.contains(id))
                    }
                    _ => None,
                });
            if let (Some(a_id), Some(p1), Some(p2)) = (
                anchor_rid,
                anchor_rid.and_then(|a| siblings.iter().position(|id| *id == a)),
                siblings.iter().position(|id| *id == record_id),
            ) {
                let _ = a_id;
                let lo = p1.min(p2);
                let hi = p1.max(p2);
                self.view.selection = Some(Selection::Records(siblings[lo..=hi].to_vec()));
            } else {
                self.view.selection = Some(Selection::Records(vec![record_id]));
            }
        } else {
            self.view.selection = Some(Selection::Records(vec![record_id]));
        }

        if let Some(first_fid) = self
            .document
            .schema
            .type_def(tid)
            .and_then(|td| td.scalar_fields().next().map(|f| f.id))
        {
            let addr = CellAddress::new(record_id, first_fid);
            self.active_target = Some(GridTarget::Cell(addr));
            self.sync_address_bar_from_cell(addr);
        } else {
            self.active_target = None;
            self.address_bar_buffer.clear();
        }
        self.update_quick_summary();
    }

    #[must_use]
    pub fn visible_records_of_type(&self, type_id: TypeId) -> Vec<RecordId> {
        let mut rids = Vec::new();
        if type_id == self.document.schema.root_type {
            rids = self.view_cache.visible_roots.clone();
        } else {
            for &root_id in &self.view_cache.visible_roots {
                self.collect_visible_records_of_type(root_id, type_id, &mut rids);
            }
        }
        rids
    }

    pub fn select_column(
        &mut self,
        type_id: TypeId,
        field_id: FieldId,
        extend_shift: bool,
        toggle_ctrl: bool,
    ) {
        let Some(td) = self.document.schema.type_def(type_id) else {
            return;
        };
        if td.field(field_id).is_none_or(|f| !f.is_scalar()) {
            return;
        }

        if toggle_ctrl {
            let mut list = match &self.view.selection {
                Some(Selection::Columns(existing)) => existing.clone(),
                _ => Vec::new(),
            };
            let key = (type_id, field_id);
            if let Some(pos) = list.iter().position(|item| *item == key) {
                list.remove(pos);
            } else {
                list.push(key);
            }
            self.view.selection = if list.is_empty() {
                None
            } else {
                Some(Selection::Columns(list))
            };
        } else if extend_shift {
            let ordered_cols: Vec<(TypeId, FieldId)> = self
                .layout
                .columns
                .leaves
                .iter()
                .filter_map(|c| match c.kind {
                    LeafKind::Scalar { field_id, .. } => Some((c.owner_type, field_id)),
                    _ => None,
                })
                .collect();
            let anchor_key = match &self.view.selection {
                Some(Selection::Columns(existing)) => existing.first().copied(),
                _ => match self.active_target {
                    Some(GridTarget::Cell(addr)) => self
                        .document
                        .schema
                        .find_field(addr.field_id)
                        .map(|(tid, f)| (tid, f.id)),
                    _ => None,
                },
            };
            let target_key = (type_id, field_id);
            if let (Some(p1), Some(p2)) = (
                anchor_key.and_then(|a| ordered_cols.iter().position(|item| *item == a)),
                ordered_cols.iter().position(|item| *item == target_key),
            ) {
                let lo = p1.min(p2);
                let hi = p1.max(p2);
                self.view.selection = Some(Selection::Columns(ordered_cols[lo..=hi].to_vec()));
            } else {
                self.view.selection = Some(Selection::Columns(vec![target_key]));
            }
        } else {
            self.view.selection = Some(Selection::Columns(vec![(type_id, field_id)]));
        }

        let vis_recs = self.visible_records_of_type(type_id);
        if let Some(&first_rid) = vis_recs.first() {
            let addr = CellAddress::new(first_rid, field_id);
            self.active_target = Some(GridTarget::Cell(addr));
            self.sync_address_bar_from_cell(addr);
        } else {
            self.active_target = None;
            self.address_bar_buffer.clear();
        }
        self.update_quick_summary();
    }

    pub fn select_all_smart(&mut self) {
        let active_tid = match &self.view.selection {
            Some(Selection::Columns(cols)) if !cols.is_empty() => Some(cols[0].0),
            Some(Selection::AllVisible) => Some(self.document.schema.root_type),
            Some(Selection::Records(rids)) if !rids.is_empty() => {
                self.document.record(rids[0]).map(|r| r.type_id)
            }
            _ => match self.active_target {
                Some(GridTarget::Cell(addr)) => self
                    .document
                    .record(addr.record_id)
                    .map(|r| r.type_id)
                    .or_else(|| {
                        self.document
                            .schema
                            .find_field(addr.field_id)
                            .map(|(tid, _)| tid)
                    }),
                _ => Some(self.document.schema.root_type),
            },
        };
        let Some(tid) = active_tid else {
            return;
        };
        let block_cols: Vec<(TypeId, FieldId)> = self
            .document
            .schema
            .type_def(tid)
            .map(|td| td.scalar_fields().map(|f| (tid, f.id)).collect())
            .unwrap_or_default();

        let already_block_selected = match &self.view.selection {
            Some(Selection::Columns(cols)) => {
                !block_cols.is_empty() && block_cols.iter().all(|c| cols.contains(c))
            }
            _ => false,
        };

        if already_block_selected || block_cols.is_empty() {
            if !self.view_cache.visible_roots.is_empty() {
                self.view.selection = Some(Selection::AllVisible);
                self.update_quick_summary();
            }
        } else {
            self.view.selection = Some(Selection::Columns(block_cols));
            self.update_quick_summary();
        }
    }

    pub fn insert_column_right_or_row_below(&mut self) {
        if let Some(Selection::Columns(cols)) = &self.view.selection {
            if let Some(&(tid, fid)) = cols.last() {
                if let Some(td) = self.document.schema.type_def(tid) {
                    let insert_idx = td
                        .fields
                        .iter()
                        .position(|f| f.id == fid)
                        .map(|p| p + 1)
                        .unwrap_or(td.fields.len());
                    self.start_insert_column_inline(tid, insert_idx);
                    return;
                }
            }
        }
        if let Some(rid) = self.active_record_id() {
            self.insert_sibling_record(rid, true);
        }
    }

    pub fn delete_selected_columns_or_rows(&mut self) {
        if let Some(Selection::Columns(cols)) = self.view.selection.clone() {
            let mut unique = Vec::new();
            for (tid, fid) in cols {
                if !unique.contains(&(tid, fid)) && self.document.schema.find_field(fid).is_some() {
                    unique.push((tid, fid));
                }
            }
            if !unique.is_empty() {
                self.delete_columns_with_toast(unique);
                return;
            }
        }
        self.delete_record_or_selected(self.active_record_id());
    }

    pub fn select_all_visible_in_block(&mut self, type_id: TypeId) {
        let first_rid = if type_id == self.document.schema.root_type {
            let Some(&first) = self.view_cache.visible_roots.first() else {
                return;
            };
            self.view.selection = Some(Selection::AllVisible);
            first
        } else {
            let rids = self.visible_records_of_type(type_id);
            let Some(&first) = rids.first() else {
                return;
            };
            self.view.selection = Some(Selection::Records(rids));
            first
        };
        if let Some(first_fid) = self
            .document
            .schema
            .type_def(type_id)
            .and_then(|td| td.scalar_fields().next().map(|f| f.id))
        {
            let addr = CellAddress::new(first_rid, first_fid);
            self.active_target = Some(GridTarget::Cell(addr));
            self.sync_address_bar_from_cell(addr);
        }
        self.update_quick_summary();
    }

    pub(super) fn collect_visible_records_of_type(
        &self,
        record_id: RecordId,
        target_type: TypeId,
        out: &mut Vec<RecordId>,
    ) {
        let Some(rec) = self.document.record(record_id) else {
            return;
        };
        if rec.type_id == target_type {
            out.push(record_id);
            return;
        }
        let Some(td) = self.document.schema.type_def(rec.type_id) else {
            return;
        };
        for f in td.list_fields() {
            for &cid in self
                .view_cache
                .children_for(&self.document, record_id, f.id)
            {
                self.collect_visible_records_of_type(cid, target_type, out);
            }
        }
    }

    pub fn set_row_height(&mut self, record_id: RecordId, height: i64) {
        let clamped = height.clamp(MIN_ROW_HEIGHT, MAX_ROW_HEIGHT);
        if clamped == self.layout.default_row_height() {
            self.view.row_heights.remove(&record_id);
        } else {
            self.view.row_heights.insert(record_id, clamped);
        }
        self.layout.metrics.update_record_ancestors(
            &self.document,
            &self.view,
            &self.view_cache,
            record_id,
        );
    }

    pub fn auto_fit_row_height(&mut self, record_id: RecordId) {
        let Some(rec) = self.document.record(record_id) else {
            return;
        };
        let Some(td) = self.document.schema.type_def(rec.type_id) else {
            return;
        };
        let mut max_lines = 1usize;
        for f in td.scalar_fields() {
            let Some(sk) = f.scalar_kind() else {
                continue;
            };
            let addr = CellAddress::new(record_id, f.id);
            let resolved =
                resolve_format(self.document.cell_formats.get(&addr), Some(&f.format), sk);
            let val = self.view_cache.eval_cell_as_value(&self.document, addr);
            let txt = format_value_with_locale(&val, &resolved, self.number_locale());
            if txt.is_empty() {
                continue;
            }
            let col_w = self
                .layout
                .columns
                .leaves
                .iter()
                .find_map(|c| match c.kind {
                    LeafKind::Scalar { field_id, .. } if field_id == f.id => Some(c.width),
                    _ => None,
                })
                .unwrap_or(130.0);
            let usable_w = (col_w - 12.0).max(24.0);
            let chars_per_line = ((usable_w / 7.2).floor() as usize).max(1);
            let mut lines = 0usize;
            for part in txt.split('\n') {
                if resolved.wrap {
                    let count = part.chars().count().max(1);
                    lines += count.div_ceil(chars_per_line);
                } else {
                    lines += 1;
                }
            }
            max_lines = max_lines.max(lines.max(1));
        }
        let default_h = self.layout.default_row_height();
        let line_step = ((self.fonts.body.ceil() as i64) + 4).max(16);
        let target_h = ((max_lines as i64) * line_step + 6).clamp(default_h, MAX_ROW_HEIGHT);
        self.set_row_height(record_id, target_h);
        self.status_message = fmt1(&self.t().messages.row_height_adjusted, target_h);
    }

    pub fn hide_record(&mut self, record_id: RecordId) {
        self.view.hidden_records.insert(record_id);
        self.rebuild_view_and_layout();
        if self.active_record_id() == Some(record_id) {
            self.select_first_cell();
        }
        self.status_message = self.t().messages.row_hidden.clone();
    }

    pub fn unhide_all_records(&mut self) {
        self.view.unhide_all_records();
        self.rebuild_view_and_layout();
        self.status_message = self.t().messages.rows_unhidden.clone();
    }

    pub fn delete_record_or_selected(&mut self, fallback_record_id: Option<RecordId>) {
        let targets: Vec<RecordId> = match &self.view.selection {
            Some(Selection::AllVisible) if !self.view_cache.visible_roots.is_empty() => {
                self.view_cache.visible_roots.clone()
            }
            Some(Selection::Records(rids)) if !rids.is_empty() => rids.clone(),
            _ => fallback_record_id.into_iter().collect(),
        };
        if targets.is_empty() {
            return;
        }
        if targets.len() == 1 {
            let lbl = self.t().messages.op_delete_record.clone();
            self.apply_op(
                Operation::Data(DataOp::DeleteRecord {
                    record_id: targets[0],
                }),
                &lbl,
            );
        } else {
            let lbl = self.t().messages.op_delete_records.clone();
            let ops = targets
                .into_iter()
                .map(|record_id| Operation::Data(DataOp::DeleteRecord { record_id }))
                .collect();
            self.apply_op(Operation::Batch(ops), &lbl);
        }
    }

    #[must_use]
    pub fn active_record_id(&self) -> Option<RecordId> {
        if let Some(GridTarget::Cell(addr)) = self.active_target {
            return Some(addr.record_id);
        }
        match &self.view.selection {
            Some(Selection::AllVisible) => self.view_cache.visible_roots.first().copied(),
            Some(Selection::Records(rids)) => rids.first().copied(),
            _ => None,
        }
    }

    #[must_use]
    pub fn find_ancestor_record_of_type(&self, target_tid: TypeId) -> Option<RecordId> {
        let mut cur = self.active_record_id();
        let mut guard = 0usize;
        while let Some(rid) = cur {
            if let Some(rec) = self.document.record(rid) {
                if rec.type_id == target_tid {
                    return Some(rid);
                }
                cur = rec.parent.map(|(p, _)| p);
            } else {
                break;
            }
            guard += 1;
            if guard > 64 {
                break;
            }
        }
        None
    }

    #[must_use]
    pub fn is_record_in_active_ancestry(&self, target_id: RecordId) -> bool {
        if matches!(self.view.selection, Some(Selection::AllVisible)) {
            return true;
        }
        if let Some(Selection::Records(rids)) = &self.view.selection {
            if rids.contains(&target_id) {
                return true;
            }
        }
        let mut cur = self.active_record_id();
        let mut guard = 0;
        while let Some(rid) = cur {
            if rid == target_id {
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

    #[must_use]
    pub fn related_highlight(&self, selected_cells: &HashSet<CellAddress>) -> RelatedHighlight {
        match &self.view.selection {
            None | Some(Selection::Columns(_)) => RelatedHighlight::default(),
            Some(Selection::AllVisible) => {
                if self.view_cache.visible_roots.is_empty() {
                    RelatedHighlight::default()
                } else {
                    RelatedHighlight::all()
                }
            }
            Some(Selection::Cell(addr)) => {
                RelatedHighlight::from_seeds(&self.document, std::iter::once(addr.record_id))
            }
            Some(Selection::Records(rids)) => {
                if !rids.is_empty()
                    && rids.len() == self.view_cache.visible_roots.len()
                    && rids.as_slice() == self.view_cache.visible_roots.as_slice()
                {
                    RelatedHighlight::all()
                } else if rids.len() > 256 {
                    RelatedHighlight::from_seeds(
                        &self.document,
                        selected_cells.iter().map(|a| a.record_id),
                    )
                } else {
                    RelatedHighlight::from_seeds(&self.document, rids.iter().copied())
                }
            }
            Some(Selection::VisualRange { .. } | Selection::MultiRanges(_)) => {
                RelatedHighlight::from_seeds(
                    &self.document,
                    selected_cells.iter().map(|a| a.record_id),
                )
            }
        }
    }

    #[must_use]
    pub fn window_title_display(&self) -> String {
        let doc_name = self
            .current_path
            .as_ref()
            .and_then(|p| p.file_name().and_then(|n| n.to_str()))
            .map(ToString::to_string)
            .unwrap_or_else(|| format!("{}.eda", self.document.title));
        let dirty = if self.has_unsaved_changes() { "*" } else { "" };
        format!("{doc_name}{dirty} — {}", self.t().app.display_title)
    }

    /// R44: cria nova coluna de texto na posição informada e entra em edição inline no cabeçalho.
    pub fn start_insert_column_inline(&mut self, type_id: TypeId, insert_index: usize) {
        let t = self.t();
        let prefix = t.grid.default_col_prefix.clone();
        let mut n = 1usize;
        let name = loop {
            let cand = format!("{prefix} {n}");
            if !self
                .document
                .schema
                .has_duplicate_field_name(type_id, &cand, None)
            {
                break cand;
            }
            n += 1;
        };
        let field = FieldDef::scalar(&name, ScalarKind::Text);
        let fid = field.id;
        let op_lbl = t.messages.op_add_col.clone();
        self.apply_op(
            Operation::Schema(SchemaOp::AddField {
                type_id,
                field,
                index: insert_index,
            }),
            &op_lbl,
        );
        self.pending_auto_infer_columns.insert(fid);
        self.focused_header = Some(FocusedHeaderTarget::Column(type_id, fid));
        self.view.selection = Some(Selection::Columns(vec![(type_id, fid)]));
        self.header_rename = Some(HeaderRenameSession {
            kind: InlineHeaderKind::Column {
                type_id,
                field_id: fid,
                is_new: true,
                insert_index,
            },
            buffer: name,
            error_msg: None,
            request_focus: true,
            select_all: true,
        });
    }

    /// R45: inicia renomeação inline do cabeçalho de coluna.
    pub fn start_rename_column_inline(&mut self, type_id: TypeId, field_id: FieldId) {
        let Some((_, f)) = self.document.schema.find_field(field_id) else {
            return;
        };
        let name = f.name.clone();
        let insert_index = self
            .document
            .schema
            .type_def(type_id)
            .and_then(|td| td.fields.iter().position(|x| x.id == field_id))
            .unwrap_or(0);
        self.focused_header = Some(FocusedHeaderTarget::Column(type_id, field_id));
        self.header_rename = Some(HeaderRenameSession {
            kind: InlineHeaderKind::Column {
                type_id,
                field_id,
                is_new: false,
                insert_index,
            },
            buffer: name,
            error_msg: None,
            request_focus: true,
            select_all: true,
        });
    }

    /// R46: cria coleção filha no fim do bloco pai e abre título + 1ª coluna para edição inline.
    pub fn start_insert_collection_inline(&mut self, parent_type_id: TypeId) {
        let t = self.t();
        let base_coll = t.grid.default_collection_name.clone();
        let first_col_name = t.context_menu.default_first_col_name.clone();
        let mut idx_n = 1usize;
        let existing_names: Vec<String> = self
            .document
            .schema
            .type_def(parent_type_id)
            .map(|td| td.fields.iter().map(|f| f.name.to_lowercase()).collect())
            .unwrap_or_default();
        let coll_name = loop {
            let cand = if idx_n == 1 {
                base_coll.clone()
            } else {
                format!("{base_coll} {idx_n}")
            };
            if !existing_names.contains(&cand.to_lowercase()) {
                break cand;
            }
            idx_n += 1;
        };
        let first_col = FieldDef::scalar(&first_col_name, ScalarKind::Text);
        let first_col_id = first_col.id;
        let new_type = TypeDef::new(&coll_name, vec![first_col]);
        let new_tid = new_type.id;
        let coll_field = FieldDef::list(&coll_name, new_tid);
        let field_index = self
            .document
            .schema
            .type_def(parent_type_id)
            .map(|td| td.fields.len())
            .unwrap_or(0);
        let op_lbl = t.messages.op_add_collection.clone();
        self.apply_op(
            Operation::Schema(SchemaOp::AddRecordType {
                parent_type_id,
                collection_field: coll_field,
                new_type,
                field_index,
            }),
            &op_lbl,
        );
        self.focused_header = Some(FocusedHeaderTarget::Block(new_tid));
        self.header_rename = Some(HeaderRenameSession {
            kind: InlineHeaderKind::Block {
                type_id: new_tid,
                is_new: true,
                first_col_id: Some(first_col_id),
            },
            buffer: coll_name,
            error_msg: None,
            request_focus: true,
            select_all: true,
        });
    }

    /// R47: inicia edição inline do nome (último trecho) de um bloco.
    pub fn start_rename_block_inline(&mut self, type_id: TypeId) {
        let Some(td) = self.document.schema.type_def(type_id) else {
            return;
        };
        let name = td.name.clone();
        self.focused_header = Some(FocusedHeaderTarget::Block(type_id));
        self.header_rename = Some(HeaderRenameSession {
            kind: InlineHeaderKind::Block {
                type_id,
                is_new: false,
                first_col_id: None,
            },
            buffer: name,
            error_msg: None,
            request_focus: true,
            select_all: true,
        });
    }

    /// Confirma edição inline de coluna ou bloco (`open_next` cria coluna seguinte ou edita 1ª coluna da nova coleção).
    pub fn commit_inline_header_edit(&mut self, open_next: bool) -> bool {
        let Some(mut hr) = self.header_rename.take() else {
            return true;
        };
        let t = self.t();
        let trimmed = hr.buffer.trim().to_string();
        match hr.kind {
            InlineHeaderKind::Column {
                type_id,
                field_id,
                is_new,
                insert_index,
            } => {
                if trimmed.is_empty() {
                    hr.error_msg = Some(t.grid.inline_col_empty_err.clone());
                    hr.request_focus = true;
                    self.header_rename = Some(hr);
                    return false;
                }
                if self
                    .document
                    .schema
                    .has_duplicate_field_name(type_id, &trimmed, Some(field_id))
                {
                    hr.error_msg = Some(t.grid.inline_col_dup_err.clone());
                    hr.request_focus = true;
                    self.header_rename = Some(hr);
                    return false;
                }
                let current_name = self
                    .document
                    .schema
                    .find_field(field_id)
                    .map(|(_, f)| f.name.clone())
                    .unwrap_or_default();
                if trimmed != current_name {
                    let lbl = t.messages.op_rename_col.clone();
                    self.apply_op(
                        Operation::Schema(SchemaOp::RenameField {
                            type_id,
                            field_id,
                            new_name: trimmed,
                        }),
                        &lbl,
                    );
                }
                if open_next && is_new {
                    let next_idx = self
                        .document
                        .schema
                        .type_def(type_id)
                        .and_then(|td| td.fields.iter().position(|f| f.id == field_id))
                        .map(|p| p + 1)
                        .unwrap_or(insert_index + 1);
                    self.start_insert_column_inline(type_id, next_idx);
                }
                true
            }
            InlineHeaderKind::Block {
                type_id,
                is_new,
                first_col_id,
            } => {
                let is_root_synced = type_id == self.document.schema.root_type
                    && self.active_sheet_kind().syncs_name_with_root_block();
                if is_root_synced {
                    match self.validate_tab_rename_msg(self.active_sheet_id, &hr.buffer) {
                        Ok(validated) => {
                            let current_name = self
                                .document
                                .schema
                                .type_def(type_id)
                                .map(|td| td.name.clone())
                                .unwrap_or_default();
                            if validated != current_name || validated != self.active_sheet_name() {
                                let lbl = t.messages.op_rename_block.clone();
                                if !self.apply_workbook_meta_op(
                                    nestor_core::WorkbookMetaOp::RenameSheet {
                                        sheet_id: self.active_sheet_id,
                                        new_name: validated,
                                    },
                                    &lbl,
                                ) {
                                    hr.request_focus = true;
                                    self.header_rename = Some(hr);
                                    return false;
                                }
                            }
                        }
                        Err(msg) => {
                            hr.error_msg = Some(msg);
                            hr.request_focus = true;
                            self.header_rename = Some(hr);
                            return false;
                        }
                    }
                } else {
                    if trimmed.is_empty() {
                        hr.error_msg = Some(t.grid.inline_block_empty_err.clone());
                        hr.request_focus = true;
                        self.header_rename = Some(hr);
                        return false;
                    }
                    let current_name = self
                        .document
                        .schema
                        .type_def(type_id)
                        .map(|td| td.name.clone())
                        .unwrap_or_default();
                    if trimmed != current_name {
                        let lbl = t.messages.op_rename_block.clone();
                        self.apply_op(
                            Operation::Schema(SchemaOp::RenameRecordType {
                                type_id,
                                new_name: trimmed,
                            }),
                            &lbl,
                        );
                    }
                }
                if (open_next || is_new) && is_new {
                    if let Some(col_id) = first_col_id {
                        self.start_rename_column_inline(type_id, col_id);
                    }
                }
                true
            }
        }
    }

    pub fn cancel_inline_header_edit(&mut self) {
        let Some(hr) = self.header_rename.take() else {
            return;
        };
        let was_new = match hr.kind {
            InlineHeaderKind::Column { is_new, .. } | InlineHeaderKind::Block { is_new, .. } => {
                is_new
            }
        };
        if was_new {
            self.undo();
        }
    }

    /// R48: remove coluna(s) sem modal; exibe toast com ação Desfazer quando houver valores.
    pub fn delete_columns_with_toast(&mut self, cols: Vec<(TypeId, FieldId)>) {
        if cols.is_empty() {
            return;
        }
        let t = self.t();
        let affected: usize = cols
            .iter()
            .map(|&(tid, fid)| self.document.count_non_null_in_field(tid, fid))
            .sum();
        let first_name = self
            .document
            .schema
            .find_field(cols[0].1)
            .map(|(_, f)| f.name.clone())
            .unwrap_or_default();
        let count = cols.len();
        if count == 1 {
            let lbl = t.messages.op_remove_col.clone();
            self.apply_op(
                Operation::Schema(SchemaOp::RemoveField {
                    type_id: cols[0].0,
                    field_id: cols[0].1,
                }),
                &lbl,
            );
        } else {
            let lbl = t.messages.op_remove_cols.clone();
            let ops = cols
                .into_iter()
                .map(|(type_id, field_id)| {
                    Operation::Schema(SchemaOp::RemoveField { type_id, field_id })
                })
                .collect();
            self.apply_op(Operation::Batch(ops), &lbl);
        }
        if affected > 0 {
            let msg = if count == 1 {
                fmt2(&t.grid.toast_deleted_col, first_name, affected)
            } else {
                fmt2(&t.grid.toast_deleted_cols, count, affected)
            };
            self.undo_toast = Some(UndoToast {
                message: msg,
                created_at: std::time::Instant::now(),
            });
        }
        if self.has_broken_formula_refs() {
            self.status_message = self.t().formulas.warn_broken_refs.clone();
        }
        self.focused_header = None;
    }

    /// R48: remove bloco/coleção sem modal; exibe toast com ação Desfazer quando houver registros.
    pub fn delete_block_with_toast(&mut self, type_id: TypeId) {
        if type_id == self.document.schema.root_type {
            return;
        }
        let t = self.t();
        let block_name = self
            .document
            .schema
            .type_def(type_id)
            .map(|td| td.name.clone())
            .unwrap_or_default();
        let subtree_types = self.document.schema.subtree_types(type_id);
        let rec_count = self
            .document
            .iter_records()
            .filter(|r| subtree_types.contains(&r.type_id))
            .count();
        let lbl = t.messages.op_remove_collection.clone();
        self.apply_op(
            Operation::Schema(SchemaOp::RemoveRecordType { type_id }),
            &lbl,
        );
        if rec_count > 0 {
            self.undo_toast = Some(UndoToast {
                message: fmt2(&t.grid.toast_deleted_block, block_name, rec_count),
                created_at: std::time::Instant::now(),
            });
        }
        if self.has_broken_formula_refs() {
            self.status_message = self.t().formulas.warn_broken_refs.clone();
        }
        self.focused_header = None;
    }

    #[must_use]
    pub fn formula_locale(&self) -> FormulaLocale {
        FormulaLocale::from_i18n(self.locale)
    }

    #[must_use]
    pub fn is_cell_overridden(&self, addr: CellAddress) -> bool {
        self.document.cell_overrides.contains_key(&addr)
    }

    #[must_use]
    pub(super) fn has_broken_formula_refs(&self) -> bool {
        for (tid, td) in &self.document.schema.types {
            for f in &td.fields {
                if let Some(canon) = &f.formula {
                    if self
                        .display_formula_canonical(canon, *tid, &self.document.schema)
                        .contains("#REF!")
                    {
                        return true;
                    }
                }
            }
        }
        for (addr, ov) in &self.document.cell_overrides {
            if let CellOverride::Formula(canon) = ov {
                if let Some(rec) = self.document.record(addr.record_id) {
                    if self
                        .display_formula_canonical(canon, rec.type_id, &self.document.schema)
                        .contains("#REF!")
                    {
                        return true;
                    }
                }
            }
        }
        false
    }

    pub fn start_formula_edit(&mut self, target: FormulaTarget, initial_buffer: Option<String>) {
        self.edit_session = None;
        self.edit_literal_override = false;
        self.pending_formula_removal = None;

        let (field_id, default_whole_col, display_formula) = match target {
            FormulaTarget::Column { type_id, field_id } => {
                let existing = self
                    .document
                    .schema
                    .find_field(field_id)
                    .and_then(|(_, f)| f.formula.as_ref())
                    .map(|canon| {
                        self.display_formula_canonical(canon, type_id, &self.document.schema)
                    })
                    .unwrap_or_else(|| "=".to_string());
                (field_id, true, existing)
            }
            FormulaTarget::Cell { address, type_id } => {
                let is_col_calc = self
                    .document
                    .schema
                    .find_field(address.field_id)
                    .is_some_and(|(_, f)| f.is_calculated());
                let default_whole = if self.document.cell_overrides.contains_key(&address) {
                    false
                } else if is_col_calc {
                    true
                } else {
                    !self.document.column_has_any_data(address.field_id)
                };
                let existing = match self.document.cell_overrides.get(&address) {
                    Some(CellOverride::Formula(canon)) => {
                        self.display_formula_canonical(canon, type_id, &self.document.schema)
                    }
                    Some(CellOverride::Literal(v)) => format!("={}", v.to_raw_string()),
                    None => self
                        .document
                        .schema
                        .find_field(address.field_id)
                        .and_then(|(_, f)| f.formula.as_ref())
                        .map(|canon| {
                            self.display_formula_canonical(canon, type_id, &self.document.schema)
                        })
                        .unwrap_or_else(|| "=".to_string()),
                };
                (address.field_id, default_whole, existing)
            }
        };

        let buffer = initial_buffer.unwrap_or(display_formula);
        let cursor_byte = buffer.len();
        let show_keep_overrides_option = self
            .document
            .schema
            .find_field(field_id)
            .is_some_and(|(_, f)| !f.is_calculated())
            && self.document.column_has_any_data(field_id);
        let missing_children_count = self
            .document
            .count_parents_without_child(target.context_type());

        self.formula_edit = Some(FormulaEditSession {
            origin_sheet_id: self.active_sheet_id,
            target,
            buffer,
            cursor_byte,
            apply_whole_column: default_whole_col,
            keep_existing_as_overrides: true,
            show_keep_overrides_option,
            create_missing_children: false,
            missing_children_count,
            error: None,
            request_focus: true,
            set_cursor_to: Some(cursor_byte),
            selected_completion: 0,
            completion_dismissed: false,
            active_refs: Vec::new(),
        });
        self.revalidate_formula_edit();
    }

    pub fn revalidate_formula_edit(&mut self) {
        let loc = self.formula_locale();
        let Some(mut session) = self.formula_edit.take() else {
            return;
        };
        let origin_sid = session.origin_sheet_id;
        let ctx_type = session.target.context_type();
        let field_id = match session.target {
            FormulaTarget::Column { field_id, .. } => Some(field_id),
            FormulaTarget::Cell { address, .. } => {
                session.apply_whole_column.then_some(address.field_id)
            }
        };
        let wb_ctx = self.workbook_formula_context();
        let origin_schema = wb_ctx
            .sheet_by_id(origin_sid)
            .map(|s| s.schema)
            .unwrap_or(&self.document.schema);
        session.active_refs =
            extract_formula_references(&session.buffer, ctx_type, origin_schema, loc);
        let wb_dag = WorkbookDependencyGraph::from_context(&wb_ctx);
        session.error = compile_user_formula_in_workbook(
            &session.buffer,
            origin_sid,
            ctx_type,
            field_id,
            &wb_ctx,
            &wb_dag,
            loc,
        )
        .err();
        self.formula_edit = Some(session);
    }

    pub fn commit_formula_edit(&mut self) -> bool {
        self.revalidate_formula_edit();
        let Some(mut session) = self.formula_edit.take() else {
            return true;
        };
        let origin_sid = session.origin_sheet_id;
        let trimmed = session.buffer.trim();
        if trimmed.is_empty() || trimmed == "=" {
            if self.active_sheet_id != origin_sid {
                self.switch_to_sheet_unchecked(origin_sid);
            }
            if let FormulaTarget::Cell { address, .. } = session.target {
                self.sync_address_bar_from_cell(address);
            }
            return true;
        }
        if session.error.is_some() {
            session.request_focus = true;
            self.formula_edit = Some(session);
            return false;
        }

        // Retorna à aba de origem antes de aplicar a fórmula (`T43`)
        if self.active_sheet_id != origin_sid {
            self.switch_to_sheet_unchecked(origin_sid);
        }

        let loc = self.formula_locale();
        let ctx_type = session.target.context_type();
        let (type_id, field_id) = match session.target {
            FormulaTarget::Column { type_id, field_id } => (type_id, field_id),
            FormulaTarget::Cell { address, type_id } => (type_id, address.field_id),
        };
        let target_field = session.apply_whole_column.then_some(field_id);
        let compiled = {
            let wb_ctx = self.workbook_formula_context();
            let wb_dag = WorkbookDependencyGraph::from_context(&wb_ctx);
            compile_user_formula_in_workbook(
                &session.buffer,
                origin_sid,
                ctx_type,
                target_field,
                &wb_ctx,
                &wb_dag,
                loc,
            )
        };
        let compiled = match compiled {
            Ok(c) => c,
            Err(err) => {
                session.error = Some(err);
                session.request_focus = true;
                self.formula_edit = Some(session);
                return false;
            }
        };

        if session.apply_whole_column {
            let preserve = session.show_keep_overrides_option && session.keep_existing_as_overrides;
            let (current_kind, current_fmt_is_default) = self
                .document
                .schema
                .find_field(field_id)
                .map(|(_, f)| (f.scalar_kind(), f.format == Format::default()))
                .unwrap_or((None, false));
            let (inferred_kind, inferred_fmt) =
                infer_formula_kind_and_format(&compiled.expr, ctx_type, &self.document.schema);
            let mut ops = Vec::new();
            ops.push(Operation::Schema(SchemaOp::SetFieldFormula {
                type_id,
                field_id,
                formula: Some(compiled.canonical),
                preserve_existing_as_overrides: preserve,
                frozen_values: Vec::new(),
            }));
            if current_kind != Some(inferred_kind) {
                ops.push(Operation::Schema(SchemaOp::ChangeFieldKind {
                    type_id,
                    field_id,
                    new_kind: FieldKind::Scalar(inferred_kind),
                    default_year: NaiveDate::current_system_year(),
                }));
            }
            if current_fmt_is_default {
                if let Some(fmt) = inferred_fmt {
                    ops.push(Operation::Format(FormatOp::SetColumnFormat {
                        type_id,
                        field_id,
                        format: fmt,
                    }));
                }
            }
            if session.create_missing_children {
                for (parent_id, collection_field) in
                    self.document.collect_parents_without_child(type_id)
                {
                    let new_id = RecordId::new();
                    ops.push(Operation::Data(DataOp::InsertChildRecord {
                        parent_id,
                        collection_field,
                        record: RecordSubtree::new_empty(new_id, type_id),
                        index: 0,
                    }));
                }
            }
            let lbl = self.t().formulas.op_set_formula.clone();
            if ops.len() == 1 {
                self.apply_op(ops.into_iter().next().unwrap(), &lbl);
            } else {
                self.apply_op(Operation::Batch(ops), &lbl);
            }
        } else if let FormulaTarget::Cell { address, .. } = session.target {
            let lbl = self.t().formulas.op_set_override.clone();
            self.apply_op(
                Operation::Data(DataOp::SetCellOverride {
                    address,
                    override_val: CellOverride::Formula(compiled.canonical),
                }),
                &lbl,
            );
        }

        self.sync_workbook_cross_sheet_deps();
        self.sync_active_sheet_cross_sheets(true);

        if let Some(GridTarget::Cell(addr)) = self.active_target {
            self.sync_address_bar_from_cell(addr);
        }
        true
    }

    pub fn cancel_formula_edit(&mut self) {
        if let Some(session) = self.formula_edit.take() {
            if self.active_sheet_id != session.origin_sheet_id {
                self.switch_to_sheet_unchecked(session.origin_sheet_id);
            }
        }
        if let Some(GridTarget::Cell(addr)) = self.active_target {
            self.sync_address_bar_from_cell(addr);
        }
    }

    /// Cria um registro filho vazio em cada pai direto existente que ainda não possui filho
    /// de `child_type` (operação única e isolada no histórico de Desfazer).
    pub fn create_missing_children_for_type(&mut self, child_type: TypeId) -> usize {
        let parents = self.document.collect_parents_without_child(child_type);
        let count = parents.len();
        if count == 0 {
            return 0;
        }
        let mut ops = Vec::with_capacity(count);
        for (parent_id, collection_field) in parents {
            let new_id = RecordId::new();
            ops.push(Operation::Data(DataOp::InsertChildRecord {
                parent_id,
                collection_field,
                record: RecordSubtree::new_empty(new_id, child_type),
                index: 0,
            }));
        }
        let lbl = self.t().formulas.op_create_missing_children.clone();
        if ops.len() == 1 {
            self.apply_op(ops.into_iter().next().unwrap(), &lbl);
        } else {
            self.apply_op(Operation::Batch(ops), &lbl);
        }
        count
    }

    pub fn insert_formula_header_reference(
        &mut self,
        clicked_type: TypeId,
        clicked_field: FieldId,
    ) {
        let loc = self.formula_locale();
        let Some(mut session) = self.formula_edit.take() else {
            return;
        };
        let comp = completion_context(
            &session.buffer,
            session.cursor_byte,
            session.target.context_type(),
            &self.document.schema,
            loc,
        );
        let inside_scope_wrapper = comp.active_func.is_some_and(|(m, arg_idx)| {
            arg_idx == 0 && matches!(m.id, FuncId::All | FuncId::SameParent)
        });
        let ref_str_opt = if self.active_sheet_id != session.origin_sheet_id {
            // Clique em coluna de outra aba durante edição de fórmula (`T43`)
            let sheet_name = self.active_sheet_name().to_string();
            if inside_scope_wrapper {
                self.document
                    .schema
                    .type_def(clicked_type)
                    .and_then(|td| td.field(clicked_field))
                    .filter(|f| f.is_scalar())
                    .map(|f| {
                        let sh = if sheet_name.chars().enumerate().all(|(i, c)| {
                            if i == 0 {
                                c.is_alphabetic() || c == '_'
                            } else {
                                c.is_alphanumeric() || c == '_'
                            }
                        }) && !sheet_name.is_empty()
                        {
                            sheet_name.clone()
                        } else {
                            format!("'{}'", sheet_name.replace('\'', "''"))
                        };
                        let blk = minimal_unique_block_display(clicked_type, &self.document.schema);
                        format!("{sh}!{blk}[{}]", f.name)
                    })
            } else {
                format_cross_sheet_click_reference(
                    &sheet_name,
                    clicked_type,
                    clicked_field,
                    &self.document.schema,
                    loc,
                )
            }
        } else if inside_scope_wrapper {
            self.document
                .schema
                .type_def(clicked_type)
                .and_then(|td| td.field(clicked_field))
                .filter(|f| f.is_scalar())
                .map(|f| {
                    if clicked_type == session.target.context_type() {
                        format!("[{}]", f.name)
                    } else {
                        let blk = minimal_unique_block_display(clicked_type, &self.document.schema);
                        format!("{blk}[{}]", f.name)
                    }
                })
        } else {
            format_click_reference(
                session.target.context_type(),
                clicked_type,
                clicked_field,
                &self.document.schema,
                loc,
            )
        };
        let Some(ref_str) = ref_str_opt else {
            self.formula_edit = Some(session);
            return;
        };

        let cpos = clamp_byte_to_char_boundary(&session.buffer, session.cursor_byte);
        let mut updated = String::with_capacity(session.buffer.len() + ref_str.len());
        updated.push_str(&session.buffer[..cpos]);
        updated.push_str(&ref_str);
        updated.push_str(&session.buffer[cpos..]);
        let next_pos = cpos + ref_str.len();

        session.buffer = updated;
        session.cursor_byte = next_pos;
        session.set_cursor_to = Some(next_pos);
        session.request_focus = true;
        session.completion_dismissed = false;
        self.formula_edit = Some(session);
        self.revalidate_formula_edit();
    }

    pub fn insert_function_into_formula(&mut self, meta: &'static FuncMeta) {
        let call_prefix = format!("{}(", meta.name_for_locale(self.locale));
        if let Some(mut session) = self.formula_edit.take() {
            let cpos = clamp_byte_to_char_boundary(&session.buffer, session.cursor_byte);
            let mut updated = String::with_capacity(session.buffer.len() + call_prefix.len());
            updated.push_str(&session.buffer[..cpos]);
            updated.push_str(&call_prefix);
            updated.push_str(&session.buffer[cpos..]);
            let next_pos = cpos + call_prefix.len();
            session.buffer = updated;
            session.cursor_byte = next_pos;
            session.set_cursor_to = Some(next_pos);
            session.request_focus = true;
            session.completion_dismissed = false;
            self.formula_edit = Some(session);
            self.revalidate_formula_edit();
            return;
        }
        if let Some(FocusedHeaderTarget::Column(type_id, field_id)) = self.focused_header {
            self.start_formula_edit(
                FormulaTarget::Column { type_id, field_id },
                Some(format!("={call_prefix}")),
            );
            return;
        }
        if let Some(GridTarget::Cell(addr)) = self.active_target {
            if let Some(rec) = self.document.record(addr.record_id) {
                self.start_formula_edit(
                    FormulaTarget::Cell {
                        address: addr,
                        type_id: rec.type_id,
                    },
                    Some(format!("={call_prefix}")),
                );
            }
        }
    }

    pub fn request_remove_column_formula(&mut self, type_id: TypeId, field_id: FieldId) {
        let field_name = self
            .document
            .schema
            .find_field(field_id)
            .map(|(_, f)| f.name.clone())
            .unwrap_or_default();
        self.pending_formula_removal = Some(PendingFormulaRemoval {
            type_id,
            field_id,
            field_name,
        });
    }

    pub fn remove_column_formula(
        &mut self,
        type_id: TypeId,
        field_id: FieldId,
        freeze_values: bool,
    ) {
        let is_en = !self.locale.uses_decimal_comma();
        let frozen_values = if freeze_values {
            self.document
                .iter_records()
                .filter(|r| r.type_id == type_id)
                .map(|r| {
                    let addr = CellAddress::new(r.id, field_id);
                    let v = self
                        .view_cache
                        .eval_cell_locale(&self.document, addr, is_en)
                        .to_core_value_for_locale(self.locale);
                    (r.id, v)
                })
                .filter(|(_, v)| !v.is_null())
                .collect()
        } else {
            Vec::new()
        };

        let mut ops = Vec::new();
        let override_addrs: Vec<CellAddress> = self
            .document
            .cell_overrides
            .keys()
            .filter(|a| a.field_id == field_id)
            .copied()
            .collect();
        for addr in override_addrs {
            ops.push(Operation::Data(DataOp::ClearCellOverride { address: addr }));
        }
        ops.push(Operation::Schema(SchemaOp::SetFieldFormula {
            type_id,
            field_id,
            formula: None,
            preserve_existing_as_overrides: false,
            frozen_values,
        }));
        let lbl = self.t().formulas.op_remove_formula.clone();
        if ops.len() == 1 {
            self.apply_op(ops.into_iter().next().unwrap(), &lbl);
        } else {
            self.apply_op(Operation::Batch(ops), &lbl);
        }
        self.pending_formula_removal = None;
    }

    pub fn duplicate_column(&mut self, type_id: TypeId, field_id: FieldId) {
        let Some((src_field, insert_idx)) = self.document.schema.type_def(type_id).and_then(|td| {
            td.fields
                .iter()
                .position(|f| f.id == field_id)
                .map(|idx| (td.fields[idx].clone(), idx + 1))
        }) else {
            return;
        };
        let copy_word = &self.t().formulas.copy_suffix;
        let mut new_name = format!("{} ({})", src_field.name, copy_word);
        let mut suffix_n = 2usize;
        while self
            .document
            .schema
            .has_duplicate_field_name(type_id, &new_name, None)
        {
            new_name = format!("{} ({} {})", src_field.name, copy_word, suffix_n);
            suffix_n += 1;
        }

        let new_field_id = FieldId::new();
        let new_formula = src_field.formula.as_ref().map(|canon| {
            remap_formula_field_id(
                canon,
                type_id,
                field_id,
                new_field_id,
                &self.document.schema,
            )
        });
        let new_field = FieldDef {
            id: new_field_id,
            name: new_name,
            kind: src_field.kind.clone(),
            width: src_field.width,
            format: src_field.format.clone(),
            list_options: src_field.list_options.clone(),
            formula: new_formula,
            unique_policy: nestor_core::UniquePolicy::None,
            unique_scope: nestor_core::UniqueScope::Block,
        };
        let lbl = self.t().formulas.op_duplicate_col.clone();
        self.apply_op(
            Operation::Schema(SchemaOp::DuplicateField {
                type_id,
                source_field_id: field_id,
                new_field,
                index: insert_idx,
            }),
            &lbl,
        );
        self.focused_header = Some(FocusedHeaderTarget::Column(type_id, new_field_id));
        self.view.selection = Some(Selection::Columns(vec![(type_id, new_field_id)]));
    }

    pub fn formula_error_cells(&mut self) -> &[CellAddress] {
        if self.formula_errors_dirty {
            self.cached_formula_errors = self
                .view_cache
                .collect_formula_error_cells(&self.document, 5_000);
            self.formula_errors_dirty = false;
        }
        &self.cached_formula_errors
    }

    pub fn jump_to_next_formula_error(&mut self) {
        let errs = self.formula_error_cells().to_vec();
        if errs.is_empty() {
            return;
        }
        let idx = self.last_error_jump_idx % errs.len();
        self.last_error_jump_idx = self.last_error_jump_idx.wrapping_add(1);
        let addr = errs[idx];
        self.active_target = Some(GridTarget::Cell(addr));
        self.view.selection = Some(Selection::Cell(addr));
        self.sync_address_bar_from_cell(addr);
        self.update_quick_summary();
        if let Some(cell) =
            self.layout
                .cell_bounds(&self.document, &self.view, &self.view_cache, addr)
        {
            self.ensure_visible(cell.x, cell.y_top);
        }
    }

    /// R63: agrupa colunas contíguas selecionadas dentro do mesmo bloco.
    pub fn group_selected_columns(&mut self) {
        let t = self.t();
        let Some(Selection::Columns(cols)) = &self.view.selection else {
            self.error_banner = Some(t.messages.group_invalid_sel.clone());
            return;
        };
        if cols.len() < 2 {
            self.error_banner = Some(t.messages.group_invalid_sel.clone());
            return;
        }
        let tid = cols[0].0;
        if !cols.iter().all(|(t_id, _)| *t_id == tid) {
            self.error_banner = Some(t.messages.group_invalid_sel.clone());
            return;
        }
        let Some(td) = self.document.schema.type_def(tid) else {
            return;
        };
        let hidden = self
            .view
            .hidden_fields_by_collapsed_groups(&self.document.schema);
        let visible_scalars: Vec<FieldId> = td
            .scalar_fields()
            .filter(|f| !hidden.contains(&f.id))
            .map(|f| f.id)
            .collect();
        let mut indices: Vec<usize> = cols
            .iter()
            .filter_map(|(_, fid)| visible_scalars.iter().position(|id| id == fid))
            .collect();
        indices.sort_unstable();
        indices.dedup();
        if indices.len() < 2 || indices.windows(2).any(|w| w[1] != w[0] + 1) {
            self.error_banner = Some(t.messages.group_invalid_sel.clone());
            return;
        }
        let grouped_fields: Vec<FieldId> =
            indices.into_iter().map(|i| visible_scalars[i]).collect();

        // Inclui campos intermediários que já estejam em subgrupos recolhidos dentro do intervalo.
        let mut full_fields: Vec<FieldId> = Vec::new();
        let all_scalars: Vec<FieldId> = td.scalar_fields().map(|f| f.id).collect();
        let first_pos = all_scalars
            .iter()
            .position(|f| Some(f) == grouped_fields.first())
            .unwrap_or(0);
        let last_pos = all_scalars
            .iter()
            .position(|f| Some(f) == grouped_fields.last())
            .unwrap_or(first_pos);
        for fid in &all_scalars[first_pos..=last_pos] {
            full_fields.push(*fid);
        }

        let mut next_groups = self.document.schema.column_groups.clone();
        if next_groups
            .iter()
            .any(|g| g.type_id == tid && g.fields == full_fields)
        {
            return;
        }
        next_groups.push(ColumnGroup {
            id: ColumnGroupId::new(),
            type_id: tid,
            fields: full_fields,
            summary_on_left: false,
        });
        let lbl = t.messages.op_group_cols.clone();
        self.apply_op(
            Operation::Schema(SchemaOp::SetColumnGroups {
                groups: next_groups,
            }),
            &lbl,
        );
        self.error_banner = None;
    }

    /// R63: desagrupa o grupo mais interno contendo as colunas selecionadas.
    pub fn ungroup_selected_columns(&mut self) {
        let t = self.t();
        let target_fids: Vec<(TypeId, FieldId)> = match &self.view.selection {
            Some(Selection::Columns(cols)) => cols.clone(),
            _ => match self.active_target {
                Some(GridTarget::Cell(addr)) => {
                    match self.document.schema.find_field(addr.field_id) {
                        Some((tid, _)) => vec![(tid, addr.field_id)],
                        None => Vec::new(),
                    }
                }
                _ => Vec::new(),
            },
        };
        if target_fids.is_empty() {
            return;
        }
        let mut next_groups = self.document.schema.column_groups.clone();
        let mut removed_any = false;
        for (tid, fid) in target_fids {
            if let Some(pos) = next_groups
                .iter()
                .enumerate()
                .filter(|(_, g)| g.type_id == tid && g.fields.contains(&fid))
                .min_by_key(|(_, g)| g.fields.len())
                .map(|(i, _)| i)
            {
                let gid = next_groups[pos].id;
                self.view.collapsed_column_groups.remove(&gid);
                next_groups.remove(pos);
                removed_any = true;
            }
        }
        if removed_any {
            let lbl = t.messages.op_ungroup_cols.clone();
            self.apply_op(
                Operation::Schema(SchemaOp::SetColumnGroups {
                    groups: next_groups,
                }),
                &lbl,
            );
        }
    }

    pub fn ungroup_all_in_block(&mut self, type_id: TypeId) {
        let mut next_groups = self.document.schema.column_groups.clone();
        let before = next_groups.len();
        for g in &next_groups {
            if g.type_id == type_id {
                self.view.collapsed_column_groups.remove(&g.id);
            }
        }
        next_groups.retain(|g| g.type_id != type_id);
        if next_groups.len() != before {
            let lbl = self.t().messages.op_ungroup_cols.clone();
            self.apply_op(
                Operation::Schema(SchemaOp::SetColumnGroups {
                    groups: next_groups,
                }),
                &lbl,
            );
        }
    }

    pub fn toggle_group_summary_side(&mut self, group_id: ColumnGroupId) {
        let mut next_groups = self.document.schema.column_groups.clone();
        if let Some(g) = next_groups.iter_mut().find(|g| g.id == group_id) {
            g.summary_on_left = !g.summary_on_left;
            let lbl = self.t().messages.op_group_cols.clone();
            self.apply_op(
                Operation::Schema(SchemaOp::SetColumnGroups {
                    groups: next_groups,
                }),
                &lbl,
            );
        }
    }

    /// R57–R61: move um bloco filho entre seus irmãos no mesmo pai (`delta = -1` esq., `+1` dir.).
    pub fn move_block_sibling(&mut self, type_id: TypeId, delta: isize) {
        let Some((parent_tid, coll_fid)) = self.document.schema.parent_of_type(type_id) else {
            return;
        };
        let Some(parent_td) = self.document.schema.type_def(parent_tid) else {
            return;
        };
        let list_positions: Vec<(usize, FieldId)> = parent_td
            .fields
            .iter()
            .enumerate()
            .filter(|(_, f)| !f.is_scalar())
            .map(|(i, f)| (i, f.id))
            .collect();
        let Some(l_idx) = list_positions.iter().position(|(_, id)| *id == coll_fid) else {
            return;
        };
        let target_l_idx =
            (l_idx as isize + delta).clamp(0, (list_positions.len() - 1) as isize) as usize;
        if target_l_idx == l_idx {
            return;
        }
        self.swap_list_fields_order(
            parent_tid,
            list_positions[l_idx].0,
            list_positions[target_l_idx].0,
        );
    }

    /// Reordena bloco irmão arrastado até antes/depois do bloco alvo do mesmo pai.
    pub fn reorder_block_sibling_to(
        &mut self,
        parent_tid: TypeId,
        moved_coll_fid: FieldId,
        target_coll_fid: FieldId,
        insert_after: bool,
    ) {
        if moved_coll_fid == target_coll_fid {
            return;
        }
        let Some(parent_td) = self.document.schema.type_def(parent_tid) else {
            return;
        };
        let mut order: Vec<FieldId> = parent_td.fields.iter().map(|f| f.id).collect();
        let Some(from_pos) = order.iter().position(|id| *id == moved_coll_fid) else {
            return;
        };
        order.remove(from_pos);
        let Some(target_pos) = order.iter().position(|id| *id == target_coll_fid) else {
            return;
        };
        let ins_pos = if insert_after {
            target_pos + 1
        } else {
            target_pos
        };
        order.insert(ins_pos.min(order.len()), moved_coll_fid);
        let lbl = self.t().messages.op_move_block.clone();
        self.apply_op(
            Operation::Schema(SchemaOp::ReorderFields {
                type_id: parent_tid,
                new_order: order,
            }),
            &lbl,
        );
    }

    pub(super) fn swap_list_fields_order(
        &mut self,
        parent_tid: TypeId,
        pos_a: usize,
        pos_b: usize,
    ) {
        let Some(parent_td) = self.document.schema.type_def(parent_tid) else {
            return;
        };
        let mut order: Vec<FieldId> = parent_td.fields.iter().map(|f| f.id).collect();
        if pos_a < order.len() && pos_b < order.len() {
            order.swap(pos_a, pos_b);
            let lbl = self.t().messages.op_move_block.clone();
            self.apply_op(
                Operation::Schema(SchemaOp::ReorderFields {
                    type_id: parent_tid,
                    new_order: order,
                }),
                &lbl,
            );
        }
    }

    pub fn collapse_other_blocks(&mut self, keep_type_id: TypeId) {
        self.view
            .collapse_other_blocks(&self.document.schema, keep_type_id);
        self.view_dirty = true;
        self.doc_revision = self.doc_revision.wrapping_add(1);
        self.rebuild_view_and_layout();
    }

    pub fn open_column_config_popover(
        &mut self,
        type_id: TypeId,
        field_id: FieldId,
        anchor_pos: egui::Pos2,
    ) {
        self.close_all_popovers();
        self.col_config_popover = Some(ColumnConfigPopoverState {
            type_id,
            field_id,
            anchor_pos,
            new_option_text: String::new(),
            just_opened: true,
        });
    }

    pub fn open_custom_format_popover(&mut self, anchor_pos: egui::Pos2) {
        self.close_all_popovers();
        let loc = self.number_locale();
        let existing_canon = self
            .active_column_format_for_toolbar()
            .and_then(
                |f| match (f.custom_format, f.number_format, f.date_format) {
                    (Some(c), _, _) => Some(c),
                    (_, Some(NumberFormat::Custom { canonical }), _) => Some(canonical),
                    (_, _, Some(DateFormat::Custom { canonical })) => Some(canonical),
                    _ => None,
                },
            )
            .unwrap_or_else(|| "#,##0.00".to_string());
        let code_buffer = nestor_format::canonical_to_localized(&existing_canon, loc);
        self.custom_format_popover = Some(CustomFormatPopoverState {
            code_buffer,
            save_name_buffer: String::new(),
            error_msg: None,
            anchor_pos,
            just_opened: true,
        });
    }

    pub fn save_custom_format(&mut self, name: String, canonical: String) {
        let def = CustomFormatDef {
            id: CustomFormatId::new(),
            name,
            canonical,
        };
        let lbl = self.t().messages.op_custom_format.clone();
        self.apply_workbook_meta_op(WorkbookMetaOp::AddCustomFormat(def), &lbl);
    }

    pub fn set_field_list_options(
        &mut self,
        type_id: TypeId,
        field_id: FieldId,
        options: Vec<ListOption>,
    ) {
        let lbl = self.t().messages.op_list_options.clone();
        self.apply_op(
            Operation::Schema(SchemaOp::SetFieldListOptions {
                type_id,
                field_id,
                options,
            }),
            &lbl,
        );
    }

    pub fn set_field_uniqueness(
        &mut self,
        type_id: TypeId,
        field_id: FieldId,
        unique_policy: nestor_core::UniquePolicy,
        unique_scope: nestor_core::UniqueScope,
    ) {
        let lbl = self.t().messages.op_field_uniqueness.clone();
        self.apply_op(
            Operation::Schema(SchemaOp::SetFieldUniqueness {
                type_id,
                field_id,
                unique_policy,
                unique_scope,
            }),
            &lbl,
        );
    }
}
