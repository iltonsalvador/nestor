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

pub(super) fn draw_inline_cell_editor(
    ui: &mut egui::Ui,
    app: &mut EditorApp,
    plan: &nestor_layout::ViewportPlan,
    body_rect: egui::Rect,
    pal: &Palette,
) {
    let Some(mut session) = app.edit_session.take() else {
        return;
    };
    let Some(cell) = plan.cells.iter().find(|c| c.address == session.address) else {
        app.edit_session = Some(session);
        return;
    };

    let sx = body_rect.left() + cell.x - app.scroll_x;
    let sy = body_rect.top() + (cell.sticky_text_y as f64 - app.scroll_y) as f32;
    let editor_rect = egui::Rect::from_min_size(
        egui::pos2(sx + 1.0, sy + 1.0),
        egui::vec2(
            (cell.width - 2.0).max(40.0),
            (app.layout.default_row_height() as f32 - 2.0).max(20.0),
        ),
    );

    let mut action_commit_move: Option<MoveDirection> = None;
    let mut action_cancel = false;
    let mut toggle_mode = false;
    let mut committed_in_lost_focus = false;

    // Editor inline em `Area` Foreground com ID fixo para preservar foco e cursor entre
    // frames no modo imediato do egui enquanto o corpo da grade usa apenas `Painter`.
    egui::Area::new(egui::Id::new("inline_cell_editor"))
        .order(egui::Order::Foreground)
        .fixed_pos(editor_rect.min)
        .show(ui.ctx(), |ui| {
            ui.set_max_size(editor_rect.size());
            let resp = ui.add(
                egui::TextEdit::singleline(&mut session.buffer)
                    .id(egui::Id::new("inline_cell_text_edit"))
                    .desired_width(editor_rect.width()),
            );

            if session.request_initial_focus {
                resp.request_focus();
                session.request_initial_focus = false;
                let char_len = session.buffer.chars().count();
                if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), resp.id) {
                    state
                        .cursor
                        .set_char_range(Some(egui::text::CCursorRange::one(
                            egui::text::CCursor::new(char_len),
                        )));
                    state.store(ui.ctx(), resp.id);
                }
            }

            if let Some(err) = &session.error_message {
                egui::show_tooltip_at(
                    ui.ctx(),
                    ui.layer_id(),
                    egui::Id::new("cell_error_tip"),
                    egui::pos2(editor_rect.left(), editor_rect.bottom() + 2.0),
                    |ui| {
                        ui.label(egui::RichText::new(err).color(pal.invalid_fg));
                    },
                );
            }

            ui.ctx().input(|i| {
                if i.key_pressed(egui::Key::Escape) {
                    action_cancel = true;
                } else if i.key_pressed(egui::Key::F2) {
                    toggle_mode = true;
                } else if i.key_pressed(egui::Key::Enter) {
                    action_commit_move = Some(if i.modifiers.shift {
                        MoveDirection::Up
                    } else {
                        MoveDirection::Down
                    });
                } else if i.key_pressed(egui::Key::Tab) {
                    action_commit_move = Some(if i.modifiers.shift {
                        MoveDirection::BackTab
                    } else {
                        MoveDirection::Tab
                    });
                } else if session.mode == EditMode::Typing {
                    if i.key_pressed(egui::Key::ArrowUp) {
                        action_commit_move = Some(MoveDirection::Up);
                    } else if i.key_pressed(egui::Key::ArrowDown) {
                        action_commit_move = Some(MoveDirection::Down);
                    } else if i.key_pressed(egui::Key::ArrowLeft) {
                        action_commit_move = Some(MoveDirection::Left);
                    } else if i.key_pressed(egui::Key::ArrowRight) {
                        action_commit_move = Some(MoveDirection::Right);
                    }
                } else if i.key_pressed(egui::Key::ArrowUp) {
                    action_commit_move = Some(MoveDirection::Up);
                } else if i.key_pressed(egui::Key::ArrowDown) {
                    action_commit_move = Some(MoveDirection::Down);
                }
            });

            if resp.lost_focus()
                && !action_cancel
                && action_commit_move.is_none()
                && ui.ctx().input(|i| i.pointer.any_click())
            {
                committed_in_lost_focus = true;
            }
        });

    if committed_in_lost_focus {
        app.edit_session = Some(session);
        let _ = app.commit_cell_edit();
        return;
    }

    if action_cancel {
        app.edit_session = Some(session);
        app.cancel_cell_edit();
        return;
    }

    if toggle_mode {
        session.mode = match session.mode {
            EditMode::Typing => EditMode::Editing,
            EditMode::Editing => EditMode::Typing,
        };
        app.edit_session = Some(session);
        return;
    }

    if let Some(dir) = action_commit_move {
        app.edit_session = Some(session);
        if app.commit_cell_edit() {
            app.navigate(dir, false);
        }
        return;
    }

    app.edit_session = Some(session);
}

pub(super) fn handle_margin_pointer(
    ui: &mut egui::Ui,
    app: &mut EditorApp,
    grid_resp: &egui::Response,
    plan: &nestor_layout::ViewportPlan,
    margin_rect: egui::Rect,
    body_rect: egui::Rect,
    grid_layer_id: egui::LayerId,
) {
    let hover_pos = ui.input(|i| i.pointer.hover_pos());
    if let Some(pos) = hover_pos {
        if margin_rect.contains(pos) {
            for band in &plan.bands {
                let y_edge = body_rect.top()
                    + ((band.y_top + band.body_height) as f64 - app.scroll_y) as f32;
                if (pos.y - y_edge).abs() <= 3.5 {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
                    break;
                }
            }
        }
    }

    let Some(pos) = ui.input(|i| i.pointer.interact_pos()) else {
        return;
    };
    if !margin_rect.contains(pos) || !pointer_hits_grid_layer(ui.ctx(), grid_layer_id, pos) {
        return;
    }

    let local_y = f64::from(pos.y - body_rect.top()) + app.scroll_y;
    let edge_band = plan.bands.iter().find(|b| {
        let y_edge = body_rect.top() + ((b.y_top + b.body_height) as f64 - app.scroll_y) as f32;
        (pos.y - y_edge).abs() <= 3.5
    });
    let body_band = plan.bands.iter().find(|b| {
        let ly = local_y.floor() as i64;
        ly >= b.y_top && ly < b.y_top + b.height
    });

    if grid_resp.secondary_clicked() {
        if let Some(band) = body_band {
            app.context_menu = Some(ContextMenuState::open(
                ContextTarget::RecordBar {
                    record_id: band.root_id,
                    type_id: app.document.schema.root_type,
                },
                pos,
            ));
        }
        return;
    }

    if grid_resp.double_clicked() {
        if let Some(band) = edge_band {
            app.auto_fit_row_height(band.root_id);
        }
        return;
    }

    if ui.input(|i| i.pointer.primary_pressed()) {
        if let Some(fid) = ui.ctx().memory(|m| m.focused()) {
            ui.ctx().memory_mut(|m| m.surrender_focus(fid));
        }
        if app.edit_session.is_some() {
            let _ = app.commit_cell_edit();
        }
        if let Some(band) = edge_band {
            app.resizing_row = Some(RowResizeState {
                record_id: band.root_id,
                start_mouse_y: pos.y,
                start_height: band.body_height,
                current_height: band.body_height,
                guide_x_start: margin_rect.left(),
                guide_x_end: body_rect.right(),
                is_root: true,
            });
            return;
        }
        if let Some(band) = body_band {
            let shift = ui.input(|i| i.modifiers.shift);
            let ctrl = ui.input(|i| i.modifiers.command || i.modifiers.ctrl);
            app.select_record(band.root_id, shift, ctrl);
            app.drag_select_record_anchor =
                Some((None, app.document.schema.root_type, band.root_id));
        }
    } else if grid_resp.dragged_by(egui::PointerButton::Primary) {
        if let Some((None, root_tid, _)) = app.drag_select_record_anchor {
            if root_tid == app.document.schema.root_type {
                if let Some(band) = body_band {
                    app.select_record(band.root_id, true, false);
                }
            }
        }
    }
}

pub(super) fn handle_body_pointer(
    ui: &mut egui::Ui,
    app: &mut EditorApp,
    grid_resp: &egui::Response,
    plan: &nestor_layout::ViewportPlan,
    body_rect: egui::Rect,
    grid_layer_id: egui::LayerId,
) {
    if let Some(hpos) = ui.input(|i| i.pointer.hover_pos()) {
        if body_rect.contains(hpos) {
            let lx = hpos.x - body_rect.left() + app.scroll_x;
            let ly = f64::from(hpos.y - body_rect.top()) + app.scroll_y;
            if let Some((_, true)) = hit_test_record_bar(plan, lx, ly) {
                ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
            }
        }
    }

    let Some(pos) = ui.input(|i| i.pointer.interact_pos()) else {
        if ui.input(|i| i.pointer.primary_released()) {
            app.drag_select_anchor = None;
            app.drag_select_record_anchor = None;
        }
        return;
    };
    if !body_rect.contains(pos) || !pointer_hits_grid_layer(ui.ctx(), grid_layer_id, pos) {
        if ui.input(|i| i.pointer.primary_released()) {
            app.drag_select_anchor = None;
            app.drag_select_record_anchor = None;
        }
        return;
    }

    let local_x = pos.x - body_rect.left() + app.scroll_x;
    let local_y = f64::from(pos.y - body_rect.top()) + app.scroll_y;

    if grid_resp.secondary_clicked() {
        for col in visible_leaves_slice(app, plan) {
            if let LeafKind::CollapsedBlock {
                collection_field,
                child_type,
                ..
            } = col.kind
            {
                let (label_w, _) = collapsed_block_lane_widths(col.width);
                if local_x >= col.x && local_x < col.x + label_w {
                    app.context_menu = Some(ContextMenuState::open(
                        ContextTarget::HeaderBlock {
                            type_id: child_type,
                            collection_field: Some(collection_field),
                        },
                        pos,
                    ));
                    return;
                }
            }
        }
        if let Some((bar, _)) = hit_test_record_bar(plan, local_x, local_y) {
            app.context_menu = Some(ContextMenuState::open(
                ContextTarget::RecordBar {
                    record_id: bar.record_id,
                    type_id: bar.type_id,
                },
                pos,
            ));
            return;
        }
        if let Some(GridTarget::Cell(addr)) = hit_test(plan, local_x, local_y) {
            if !app.is_cell_selected(addr) {
                app.set_active_cell(addr);
            }
            app.context_menu = Some(ContextMenuState::open(
                ContextTarget::Cell { address: addr },
                pos,
            ));
        }
        return;
    }

    if grid_resp.double_clicked() {
        if let Some((bar, true)) = hit_test_record_bar(plan, local_x, local_y) {
            app.auto_fit_row_height(bar.record_id);
            return;
        }
        if let Some(GridTarget::Cell(addr)) = hit_test(plan, local_x, local_y) {
            app.set_active_cell(addr);
            let is_calc = app
                .document
                .schema
                .find_field(addr.field_id)
                .is_some_and(|(_, f)| f.is_calculated());
            let has_literal_ov = matches!(
                app.document.cell_overrides.get(&addr),
                Some(CellOverride::Literal(_))
            );
            let has_formula_ov = matches!(
                app.document.cell_overrides.get(&addr),
                Some(CellOverride::Formula(_))
            );
            if has_formula_ov || (is_calc && !has_literal_ov) {
                if let Some(rec) = app.document.record(addr.record_id) {
                    app.start_formula_edit(
                        FormulaTarget::Cell {
                            address: addr,
                            type_id: rec.type_id,
                        },
                        None,
                    );
                }
            } else {
                app.edit_literal_override = is_calc && has_literal_ov;
                app.start_cell_edit(addr, EditMode::Editing, None);
            }
        }
        return;
    }

    if ui.input(|i| i.pointer.primary_pressed()) {
        if let Some(fid) = ui.ctx().memory(|m| m.focused()) {
            ui.ctx().memory_mut(|m| m.surrender_focus(fid));
        }
        if app.edit_session.is_some() {
            let _ = app.commit_cell_edit();
        }
        let mut clicked_collapsed_label: Option<FieldId> = None;
        for col in visible_leaves_slice(app, plan) {
            if let LeafKind::CollapsedBlock {
                collection_field, ..
            } = col.kind
            {
                let (label_w, _) = collapsed_block_lane_widths(col.width);
                if local_x >= col.x && local_x < col.x + label_w {
                    clicked_collapsed_label = Some(collection_field);
                    break;
                }
            }
        }
        if let Some(cfid) = clicked_collapsed_label {
            app.view.collapsed_blocks.remove(&cfid);
            app.rebuild_view_and_layout();
            return;
        }
        if let Some((bar, is_edge)) = hit_test_record_bar(plan, local_x, local_y) {
            if is_edge {
                let block_w = app
                    .layout
                    .columns
                    .block_by_type
                    .get(&bar.type_id)
                    .map(|&idx| app.layout.columns.blocks[idx].width)
                    .unwrap_or(200.0);
                let gx_start = body_rect.left() + bar.x - app.scroll_x;
                app.resizing_row = Some(RowResizeState {
                    record_id: bar.record_id,
                    start_mouse_y: pos.y,
                    start_height: bar.height,
                    current_height: bar.height,
                    guide_x_start: gx_start,
                    guide_x_end: gx_start + block_w,
                    is_root: false,
                });
                return;
            }
            let shift = ui.input(|i| i.modifiers.shift);
            let ctrl = ui.input(|i| i.modifiers.command || i.modifiers.ctrl);
            app.select_record(bar.record_id, shift, ctrl);
            app.drag_select_record_anchor = Some((bar.parent, bar.type_id, bar.record_id));
            return;
        }
        if let Some(target) = hit_test(plan, local_x, local_y) {
            match target {
                GridTarget::Cell(addr) => {
                    let shift = ui.input(|i| i.modifiers.shift);
                    let ctrl = ui.input(|i| i.modifiers.command || i.modifiers.ctrl);
                    if ctrl && shift {
                        let mut ranges = app
                            .view
                            .selection
                            .as_ref()
                            .map(Selection::all_ranges)
                            .unwrap_or_default();
                        let anchor = ranges.last().map(|r| r.anchor).unwrap_or(addr);
                        if let Some(last) = ranges.last_mut() {
                            last.focus = addr;
                        } else {
                            ranges.push(CellRange::new(anchor, addr));
                        }
                        app.active_target = Some(GridTarget::Cell(addr));
                        app.view.selection = Some(Selection::MultiRanges(ranges));
                        app.drag_select_anchor = Some(anchor);
                        app.sync_address_bar_from_cell(addr);
                        app.update_quick_summary();
                    } else if ctrl {
                        let mut ranges = app
                            .view
                            .selection
                            .as_ref()
                            .map(Selection::all_ranges)
                            .unwrap_or_default();
                        ranges.push(CellRange::new(addr, addr));
                        app.active_target = Some(GridTarget::Cell(addr));
                        app.view.selection = Some(Selection::MultiRanges(ranges));
                        app.drag_select_anchor = Some(addr);
                        app.sync_address_bar_from_cell(addr);
                        app.update_quick_summary();
                    } else if shift {
                        let mut ranges = app
                            .view
                            .selection
                            .as_ref()
                            .map(Selection::all_ranges)
                            .unwrap_or_default();
                        if ranges.len() > 1 {
                            if let Some(last) = ranges.last_mut() {
                                last.focus = addr;
                            }
                            app.active_target = Some(GridTarget::Cell(addr));
                            app.view.selection = Some(Selection::MultiRanges(ranges));
                            app.sync_address_bar_from_cell(addr);
                            app.update_quick_summary();
                        } else if let Some(first) = ranges.first() {
                            app.active_target = Some(GridTarget::Cell(addr));
                            app.view.selection = Some(Selection::VisualRange {
                                anchor: first.anchor,
                                focus: addr,
                            });
                            app.sync_address_bar_from_cell(addr);
                            app.update_quick_summary();
                        } else {
                            app.set_active_cell(addr);
                        }
                    } else {
                        let was_active = app.active_target == Some(GridTarget::Cell(addr));
                        app.set_active_cell(addr);
                        app.drag_select_anchor = Some(addr);
                        app.anchor_memory.anchor_y = None;
                        app.anchor_memory.anchor_x = None;

                        // R103/R105/R106: alternar checkbox ao clicar, abrir dropdown de lista ou abrir link
                        if let Some((_, fdef)) = app.document.schema.find_field(addr.field_id) {
                            let is_calc = fdef.is_calculated();
                            if fdef.format.bool_format == Some(nestor_core::BoolFormat::Checkbox) {
                                if is_calc {
                                    app.status_message = app.t().formulas.readonly_tooltip.clone();
                                } else {
                                    let next = !matches!(
                                        app.document.cell_value(addr),
                                        Value::Boolean(true)
                                    );
                                    let lbl = app.t().messages.op_toggle_bool.clone();
                                    app.apply_op(
                                        Operation::Data(DataOp::SetCellValue {
                                            address: addr,
                                            value: Value::Boolean(next),
                                        }),
                                        &lbl,
                                    );
                                }
                            } else if !is_calc && !fdef.list_options.is_empty() {
                                if let Some(cell_info) =
                                    plan.cells.iter().find(|c| c.address == addr)
                                {
                                    let cx = body_rect.left() + cell_info.x - app.scroll_x;
                                    let cy = body_rect.top()
                                        + (cell_info.y_top as f64 - app.scroll_y) as f32;
                                    let rect = egui::Rect::from_min_size(
                                        egui::pos2(cx, cy),
                                        egui::vec2(cell_info.width, cell_info.height as f32),
                                    );
                                    app.cell_list_dropdown = Some((addr, rect));
                                }
                            } else if was_active {
                                let eval_v = app.view_cache.eval_cell_as_value(&app.document, addr);
                                if let Value::Text(s) = eval_v {
                                    if nestor_format::is_safe_hyperlink_url(&s) {
                                        ui.ctx().open_url(egui::OpenUrl::new_tab(s.trim()));
                                    }
                                }
                            }
                        }
                    }
                    app.focused_header = None;
                }
                GridTarget::AddChildSlot {
                    parent_id,
                    collection_field,
                    child_type,
                } => {
                    app.insert_child_record(parent_id, collection_field, child_type);
                }
                GridTarget::CollapsedBadge {
                    collection_field, ..
                } => {
                    app.view.collapsed_blocks.remove(&collection_field);
                    app.rebuild_view_and_layout();
                }
            }
        }
    } else if grid_resp.dragged_by(egui::PointerButton::Primary) {
        if let Some((anc_parent, anc_tid, _)) = app.drag_select_record_anchor {
            if let Some((bar, _)) = hit_test_record_bar(plan, local_x, local_y) {
                if bar.parent == anc_parent && bar.type_id == anc_tid {
                    app.select_record(bar.record_id, true, false);
                }
            }
        } else if let Some(anchor) = app.drag_select_anchor {
            if let Some(GridTarget::Cell(focus)) = hit_test(plan, local_x, local_y) {
                app.active_target = Some(GridTarget::Cell(focus));
                if let Some(Selection::MultiRanges(mut ranges)) = app.view.selection.clone() {
                    if let Some(last) = ranges.last_mut() {
                        last.focus = focus;
                    }
                    app.view.selection = Some(Selection::MultiRanges(ranges));
                } else {
                    app.view.selection = Some(Selection::VisualRange { anchor, focus });
                }
                app.update_quick_summary();
            }
        }
    } else if ui.input(|i| i.pointer.primary_released()) {
        app.drag_select_anchor = None;
        app.drag_select_record_anchor = None;
    }
}

pub(super) fn handle_grid_scroll_and_keys(
    ui: &mut egui::Ui,
    app: &mut EditorApp,
    total_rect: egui::Rect,
    max_x: f32,
    max_y: f64,
) {
    // Scroll com roda do mouse quando o ponteiro está sobre a grade (Ctrl+Roda reservado para zoom).
    if let Some(pos) = ui.input(|i| i.pointer.hover_pos()) {
        let cmd_held = ui.input(|i| i.modifiers.command || i.modifiers.ctrl);
        if !cmd_held && total_rect.contains(pos) && !app.has_open_overlay() {
            let delta = ui.input(|i| i.smooth_scroll_delta);
            if delta != egui::Vec2::ZERO {
                app.scroll_x = (app.scroll_x - delta.x).clamp(0.0, max_x);
                app.scroll_y = (app.scroll_y - f64::from(delta.y)).clamp(0.0, max_y);
            }
        }
    }

    // Não interceptar teclas quando algum diálogo/popover/barra de endereço está com foco.
    if app.edit_session.is_some()
        || app.formula_edit.is_some()
        || app.header_rename.is_some()
        || app.has_open_overlay()
        || ui.ctx().memory(|m| m.focused().is_some())
    {
        return;
    }

    // Eventos de teclado e texto (incluindo acentos / teclas mortas / IME)
    let events = ui.input(|i| i.events.clone());
    let modifiers = ui.input(|i| i.modifiers);

    if modifiers.shift
        && !modifiers.ctrl
        && !modifiers.alt
        && ui.input(|i| i.key_pressed(egui::Key::Space))
    {
        if let Some(rid) = app.active_record_id() {
            app.select_record(rid, false, false);
        }
        return;
    }

    for ev in &events {
        match ev {
            // No egui-winit/eframe, Ctrl+C / Ctrl+X / Ctrl+V são traduzidos para
            // Event::Copy / Event::Cut / Event::Paste(String) sem emitir Event::Key.
            egui::Event::Copy => {
                app.copy_selection();
                return;
            }
            egui::Event::Cut => {
                app.cut_selection();
                return;
            }
            egui::Event::Paste(text) => {
                let mode = if modifiers.shift {
                    crate::clipboard::PasteSpecialMode::ValuesOnly
                } else {
                    crate::clipboard::PasteSpecialMode::All
                };
                app.paste_special_with_os_text(mode, Some(text.clone()));
                return;
            }
            egui::Event::Text(txt) if !modifiers.ctrl && !modifiers.alt && !modifiers.command => {
                if txt == " " {
                    if modifiers.shift {
                        continue;
                    }
                    if let Some(GridTarget::Cell(addr)) = app.active_target {
                        let field_opt = app.document.schema.find_field(addr.field_id);
                        let is_bool = field_opt.and_then(|(_, f)| f.scalar_kind())
                            == Some(ScalarKind::Boolean);
                        let is_calc = field_opt.is_some_and(|(_, f)| f.is_calculated());
                        if is_bool {
                            if is_calc {
                                app.status_message = app.t().formulas.readonly_tooltip.clone();
                            } else {
                                let next =
                                    !matches!(app.document.cell_value(addr), Value::Boolean(true));
                                let lbl = app.t().messages.op_toggle_bool.clone();
                                app.apply_op(
                                    Operation::Data(DataOp::SetCellValue {
                                        address: addr,
                                        value: Value::Boolean(next),
                                    }),
                                    &lbl,
                                );
                            }
                            return;
                        }
                    }
                }
                if !txt.chars().all(|c| c.is_control()) {
                    if let Some(GridTarget::Cell(addr)) = app.active_target {
                        if txt.starts_with('=') {
                            if let Some(rec) = app.document.record(addr.record_id) {
                                app.start_formula_edit(
                                    FormulaTarget::Cell {
                                        address: addr,
                                        type_id: rec.type_id,
                                    },
                                    Some(txt.clone()),
                                );
                            }
                            return;
                        }
                        let is_calc = app
                            .document
                            .schema
                            .find_field(addr.field_id)
                            .is_some_and(|(_, f)| f.is_calculated());
                        let has_literal_ov = matches!(
                            app.document.cell_overrides.get(&addr),
                            Some(CellOverride::Literal(_))
                        );
                        if is_calc && !has_literal_ov {
                            app.status_message = app.t().formulas.readonly_tooltip.clone();
                            return;
                        }
                        app.edit_literal_override = is_calc && has_literal_ov;
                        app.start_cell_edit(addr, EditMode::Typing, Some(txt.clone()));
                        return;
                    }
                }
            }
            egui::Event::Ime(egui::ImeEvent::Commit(txt)) => {
                if !txt.is_empty() {
                    if let Some(GridTarget::Cell(addr)) = app.active_target {
                        let is_calc = app
                            .document
                            .schema
                            .find_field(addr.field_id)
                            .is_some_and(|(_, f)| f.is_calculated());
                        let has_literal_ov = matches!(
                            app.document.cell_overrides.get(&addr),
                            Some(CellOverride::Literal(_))
                        );
                        if is_calc && !has_literal_ov {
                            app.status_message = app.t().formulas.readonly_tooltip.clone();
                            return;
                        }
                        app.edit_literal_override = is_calc && has_literal_ov;
                        app.start_cell_edit(addr, EditMode::Typing, Some(txt.clone()));
                        return;
                    }
                }
            }
            egui::Event::Ime(egui::ImeEvent::Preedit(txt)) if !txt.is_empty() => {
                if let Some(GridTarget::Cell(addr)) = app.active_target {
                    app.start_cell_edit(addr, EditMode::Typing, Some(String::new()));
                    return;
                }
            }
            _ => {}
        }
    }

    // Atalhos globais de planilha
    ui.input(|i| {
        let cmd = i.modifiers.command || i.modifiers.ctrl;
        if cmd && i.key_pressed(egui::Key::S) {
            app.save();
            return;
        }
        if cmd && i.key_pressed(egui::Key::Z) {
            if i.modifiers.shift {
                app.redo();
            } else {
                app.undo();
            }
            return;
        }
        if cmd && i.key_pressed(egui::Key::Y) {
            app.redo();
            return;
        }
        if i.key_pressed(egui::Key::Escape) && app.internal_clipboard.is_some() {
            app.clear_clipboard_highlight();
            return;
        }
        if cmd && i.key_pressed(egui::Key::C) {
            app.copy_selection();
            return;
        }
        if cmd && i.key_pressed(egui::Key::X) {
            app.cut_selection();
            return;
        }
        if cmd && i.key_pressed(egui::Key::V) {
            if i.modifiers.shift {
                app.paste_special(crate::clipboard::PasteSpecialMode::ValuesOnly);
            } else {
                app.paste_from_clipboard();
            }
            return;
        }
        if cmd && (i.key_pressed(egui::Key::Plus) || i.key_pressed(egui::Key::Equals)) {
            app.insert_column_right_or_row_below();
            return;
        }
        if cmd && i.key_pressed(egui::Key::Minus) {
            app.delete_selected_columns_or_rows();
            return;
        }
        if cmd && i.key_pressed(egui::Key::Space) {
            if let Some(GridTarget::Cell(addr)) = app.active_target {
                if let Some((tid, _)) = app.document.schema.find_field(addr.field_id) {
                    app.select_column(tid, addr.field_id, false, false);
                }
            }
            return;
        }
        if i.modifiers.alt && i.key_pressed(egui::Key::ArrowDown) {
            if let Some(GridTarget::Cell(addr)) = app.active_target {
                let anchor = app
                    .col_header_rects
                    .get(&addr.field_id)
                    .map(|r| egui::pos2(r.left(), r.bottom() + 2.0))
                    .unwrap_or_else(|| egui::pos2(200.0, 180.0));
                app.open_filter_popover(addr.field_id, anchor);
            }
            return;
        }
        if i.modifiers.alt && i.modifiers.shift && i.key_pressed(egui::Key::ArrowRight) {
            app.group_selected_columns();
            return;
        }
        if i.modifiers.alt && i.modifiers.shift && i.key_pressed(egui::Key::ArrowLeft) {
            app.ungroup_selected_columns();
            return;
        }
        // R51 / R54: acessibilidade por teclado em cabeçalhos focados
        if let Some(fh) = app.focused_header {
            match fh {
                FocusedHeaderTarget::Column(tid, fid) => {
                    if i.key_pressed(egui::Key::F2) {
                        app.start_rename_column_inline(tid, fid);
                        return;
                    }
                    if i.key_pressed(egui::Key::Insert) {
                        let idx = app
                            .document
                            .schema
                            .type_def(tid)
                            .and_then(|td| td.fields.iter().position(|f| f.id == fid))
                            .map(|p| p + 1)
                            .unwrap_or(0);
                        app.start_insert_column_inline(tid, idx);
                        return;
                    }
                    if i.key_pressed(egui::Key::Delete) {
                        app.delete_columns_with_toast(vec![(tid, fid)]);
                        return;
                    }
                }
                FocusedHeaderTarget::Block(tid) => {
                    if i.key_pressed(egui::Key::F2) {
                        app.start_rename_block_inline(tid);
                        return;
                    }
                    if i.key_pressed(egui::Key::Insert) {
                        let idx = app
                            .document
                            .schema
                            .type_def(tid)
                            .map(|td| td.fields.len())
                            .unwrap_or(0);
                        app.start_insert_column_inline(tid, idx);
                        return;
                    }
                    if i.key_pressed(egui::Key::Delete) && tid != app.document.schema.root_type {
                        app.delete_block_with_toast(tid);
                        return;
                    }
                    if !i.modifiers.alt && !cmd && i.key_pressed(egui::Key::ArrowLeft) {
                        if let Some((_, cfid)) = app.document.schema.parent_of_type(tid) {
                            app.view.collapsed_blocks.insert(cfid);
                            app.rebuild_view_and_layout();
                            return;
                        }
                    }
                    if !i.modifiers.alt && !cmd && i.key_pressed(egui::Key::ArrowRight) {
                        if let Some((_, cfid)) = app.document.schema.parent_of_type(tid) {
                            app.view.collapsed_blocks.remove(&cfid);
                            app.rebuild_view_and_layout();
                            return;
                        }
                    }
                }
            }
        }
        if i.key_pressed(egui::Key::F2) {
            if let Some(GridTarget::Cell(addr)) = app.active_target {
                let is_calc = app
                    .document
                    .schema
                    .find_field(addr.field_id)
                    .is_some_and(|(_, f)| f.is_calculated());
                let has_literal_ov = matches!(
                    app.document.cell_overrides.get(&addr),
                    Some(CellOverride::Literal(_))
                );
                let has_formula_ov = matches!(
                    app.document.cell_overrides.get(&addr),
                    Some(CellOverride::Formula(_))
                );
                if has_formula_ov || (is_calc && !has_literal_ov) {
                    if let Some(rec) = app.document.record(addr.record_id) {
                        app.start_formula_edit(
                            FormulaTarget::Cell {
                                address: addr,
                                type_id: rec.type_id,
                            },
                            None,
                        );
                    }
                } else {
                    app.edit_literal_override = is_calc && has_literal_ov;
                    app.start_cell_edit(addr, EditMode::Editing, None);
                }
            }
            return;
        }
        if i.key_pressed(egui::Key::Delete) {
            app.clear_selected_cells();
            return;
        }
        if i.key_pressed(egui::Key::Enter) {
            if let Some(GridTarget::AddChildSlot {
                parent_id,
                collection_field,
                child_type,
            }) = app.active_target.clone()
            {
                app.insert_child_record(parent_id, collection_field, child_type);
            } else {
                app.navigate(
                    if i.modifiers.shift {
                        MoveDirection::Up
                    } else {
                        MoveDirection::Down
                    },
                    false,
                );
            }
            return;
        }
        if i.key_pressed(egui::Key::Tab) {
            app.navigate(
                if i.modifiers.shift {
                    MoveDirection::BackTab
                } else {
                    MoveDirection::Tab
                },
                false,
            );
            return;
        }

        let shift = i.modifiers.shift;
        if cmd && i.key_pressed(egui::Key::Home) {
            app.navigate(MoveDirection::DocHome, shift);
        } else if cmd && i.key_pressed(egui::Key::End) {
            app.navigate(MoveDirection::DocEnd, shift);
        } else if cmd && i.key_pressed(egui::Key::ArrowLeft) {
            app.navigate(MoveDirection::JumpLeft, shift);
        } else if cmd && i.key_pressed(egui::Key::ArrowRight) {
            app.navigate(MoveDirection::JumpRight, shift);
        } else if cmd && i.key_pressed(egui::Key::ArrowUp) {
            app.navigate(MoveDirection::JumpUp, shift);
        } else if cmd && i.key_pressed(egui::Key::ArrowDown) {
            app.navigate(MoveDirection::JumpDown, shift);
        } else if i.key_pressed(egui::Key::Home) {
            app.navigate(MoveDirection::Home, shift);
        } else if i.key_pressed(egui::Key::End) {
            app.navigate(MoveDirection::End, shift);
        } else if !cmd && i.key_pressed(egui::Key::PageUp) {
            app.navigate(MoveDirection::PageUp, shift);
        } else if !cmd && i.key_pressed(egui::Key::PageDown) {
            app.navigate(MoveDirection::PageDown, shift);
        } else if i.key_pressed(egui::Key::ArrowLeft) {
            app.navigate(MoveDirection::Left, shift);
        } else if i.key_pressed(egui::Key::ArrowRight) {
            app.navigate(MoveDirection::Right, shift);
        } else if i.key_pressed(egui::Key::ArrowUp) {
            app.navigate(MoveDirection::Up, shift);
        } else if i.key_pressed(egui::Key::ArrowDown) {
            app.navigate(MoveDirection::Down, shift);
        } else if cmd && i.key_pressed(egui::Key::A) {
            app.select_all_smart();
        }
    });

    let _ = RecordSubtree::new_empty;
}
