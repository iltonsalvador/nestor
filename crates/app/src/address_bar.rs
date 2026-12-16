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

//! Barra de endereço e edição (equivalente à barra de fórmulas do Excel).
//!
//! Exibe o caminho legível do alvo selecionado e mantém buffer próprio sincronizado
//! com a célula ativa ou com `FormulaEditSession` para edição contínua sem abrir o
//! editor inline na grade (`docs/02-interface-e-interacao.md`).

use crate::formula_ui::{
    apply_completion_item, build_formula_layouter, byte_idx_to_char_idx, char_idx_to_byte_idx,
    draw_formula_completion_and_signature_popup, FormulaHelpState, FormulaTarget, FxBrowserState,
};
use crate::icons::{draw_icon, Icon};
use crate::menu::{primary_green_button, secondary_button};
use crate::state::EditorApp;
use crate::theme::Palette;
use nestor_core::{CellOverride, DataOp, NaiveDate, Operation, ScalarKind};
use nestor_format::parse_user_input_with_format;
use nestor_formulas::completion_context;
use nestor_i18n::{fmt1, fmt2};
use nestor_layout::GridTarget;
use nestor_view::Selection;

pub fn draw_address_bar(ui: &mut egui::Ui, app: &mut EditorApp, pal: &Palette) {
    let t = app.t();
    let frame = egui::Frame::new()
        .fill(if pal.dark_mode {
            egui::Color32::from_rgb(30, 32, 35)
        } else {
            egui::Color32::WHITE
        })
        .inner_margin(egui::Margin::symmetric(8, 4))
        .stroke(egui::Stroke::new(1.0_f32, pal.ribbon_border));

    frame.show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.horizontal(|ui| {
            let addr_label = if let Some(Selection::AllVisible) = &app.view.selection {
                if let Some(&first_rid) = app.view_cache.visible_roots.first() {
                    let base = app.document.readable_record_address_with_fallbacks(
                        first_rid,
                        &t.schema_defaults.fallback_collection,
                        &t.schema_defaults.fallback_record,
                    );
                    let cnt = app.view_cache.visible_roots.len();
                    if cnt > 1 {
                        fmt2(&t.address_bar.selected_count, base, cnt)
                    } else {
                        base
                    }
                } else {
                    t.address_bar.no_selection.clone()
                }
            } else if let Some(Selection::Records(rids)) = &app.view.selection {
                if let Some(&first_rid) = rids.first() {
                    let base = app.document.readable_record_address_with_fallbacks(
                        first_rid,
                        &t.schema_defaults.fallback_collection,
                        &t.schema_defaults.fallback_record,
                    );
                    if rids.len() > 1 {
                        fmt2(&t.address_bar.selected_count, base, rids.len())
                    } else {
                        base
                    }
                } else {
                    t.address_bar.no_selection.clone()
                }
            } else if let Some(Selection::Columns(cols)) = &app.view.selection {
                if cols.len() == 1 {
                    let (type_id, fid) = cols[0];
                    let block_path = app.document.schema.block_path(type_id).join(" › ");
                    let fname = app
                        .document
                        .schema
                        .find_field(fid)
                        .map(|(_, f)| f.name.as_str())
                        .unwrap_or(&t.address_bar.fallback_column);
                    fmt2(&t.address_bar.col_single, block_path, fname)
                } else if let Some(&(first_tid, _)) = cols.first() {
                    let same_block = cols.iter().all(|(tid, _)| *tid == first_tid);
                    let block_path = if same_block {
                        app.document.schema.block_path(first_tid).join(" › ")
                    } else {
                        t.address_bar.fallback_block.clone()
                    };
                    fmt2(&t.address_bar.col_multi, block_path, cols.len())
                } else {
                    t.address_bar.no_selection.clone()
                }
            } else {
                match &app.active_target {
                    Some(GridTarget::Cell(addr)) => app.document.readable_address_with_fallbacks(
                        *addr,
                        &t.schema_defaults.fallback_collection,
                        &t.schema_defaults.fallback_record,
                        &t.schema_defaults.fallback_field,
                    ),
                    Some(GridTarget::AddChildSlot {
                        collection_field, ..
                    }) => {
                        let name = app
                            .document
                            .schema
                            .find_field(*collection_field)
                            .map(|(_, f)| f.name.as_str())
                            .unwrap_or(&t.address_bar.fallback_collection);
                        fmt1(&t.address_bar.add_in, name)
                    }
                    Some(GridTarget::CollapsedBadge {
                        collection_field, ..
                    }) => {
                        let name = app
                            .document
                            .schema
                            .find_field(*collection_field)
                            .map(|(_, f)| f.name.as_str())
                            .unwrap_or(&t.address_bar.fallback_block);
                        fmt1(&t.address_bar.collapsed_item, name)
                    }
                    None => t.address_bar.no_selection.clone(),
                }
            };

            egui::Frame::new()
                .fill(pal.ribbon_bg)
                .corner_radius(egui::CornerRadius::same(3))
                .inner_margin(egui::Margin::symmetric(8, 3))
                .stroke(egui::Stroke::new(1.0_f32, pal.ribbon_border))
                .show(ui, |ui| {
                    ui.set_min_width(240.0);
                    ui.label(
                        egui::RichText::new(addr_label)
                            .color(pal.text_accent)
                            .strong(),
                    );
                });

            egui::Frame::new()
                .fill(pal.ribbon_bg)
                .corner_radius(egui::CornerRadius::same(3))
                .inner_margin(egui::Margin::symmetric(6, 3))
                .show(ui, |ui| {
                    ui.label(
                        egui::RichText::new(&t.address_bar.value_label)
                            .size(pal.fonts.small)
                            .color(pal.text_muted),
                    );
                });

            let (fx_rect, fx_resp) =
                ui.allocate_exact_size(egui::vec2(24.0, 22.0), egui::Sense::click());
            if fx_resp.hovered() || app.fx_browser.is_some() {
                ui.painter()
                    .rect_filled(fx_rect, egui::CornerRadius::same(4), pal.accent_soft);
            }
            draw_icon(
                ui.painter(),
                fx_rect.shrink(4.0),
                Icon::Fx,
                if app.formula_edit.is_some() {
                    pal.accent
                } else {
                    pal.text_primary
                },
            );
            if fx_resp.on_hover_text(&t.formulas.fx_tooltip).clicked() {
                app.fx_browser = Some(FxBrowserState {
                    anchor_pos: fx_rect.left_bottom(),
                    search: String::new(),
                    category: None,
                    just_opened: true,
                });
            }

            if app.formula_edit.is_some() {
                draw_formula_editor_controls(ui, app, pal);
            } else {
                draw_standard_address_input(ui, app, pal);
            }
        });

        if let Some(rem) = app.pending_formula_removal.clone() {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new(fmt1(&app.t().formulas.remove_prompt, &rem.field_name))
                        .size(pal.fonts.small)
                        .color(pal.text_primary),
                );
                if primary_green_button(ui, &app.t().formulas.freeze_values, pal).clicked() {
                    app.remove_column_formula(rem.type_id, rem.field_id, true);
                }
                if secondary_button(ui, &app.t().formulas.clear_values, pal).clicked() {
                    app.remove_column_formula(rem.type_id, rem.field_id, false);
                }
                if secondary_button(ui, &app.t().formulas.cancel, pal).clicked() {
                    app.pending_formula_removal = None;
                }
            });
        }

        if let Some(err) = app.formula_edit.as_ref().and_then(|s| s.error.as_ref()) {
            ui.add_space(2.0);
            ui.label(
                egui::RichText::new(&err.message)
                    .size(pal.fonts.small)
                    .color(pal.invalid_fg),
            );
        }
    });
}

fn draw_standard_address_input(ui: &mut egui::Ui, app: &mut EditorApp, pal: &Palette) {
    let t = app.t();
    let has_cell = matches!(app.active_target, Some(GridTarget::Cell(_)));
    let is_calc_cell = match app.active_target {
        Some(GridTarget::Cell(addr)) => app
            .document
            .schema
            .find_field(addr.field_id)
            .is_some_and(|(_, f)| f.is_calculated()),
        _ => false,
    };

    let mut edit = egui::TextEdit::singleline(&mut app.address_bar_buffer)
        .id(egui::Id::new("address_bar_input"))
        .desired_width(ui.available_width())
        .hint_text(&t.address_bar.input_hint);
    if is_calc_cell {
        edit = edit.text_color(pal.text_accent);
    }
    let edit_resp = ui.add_enabled(has_cell, edit);

    if edit_resp.changed() {
        app.address_bar_dirty = true;
        if app.address_bar_buffer.starts_with('=') {
            if let Some(GridTarget::Cell(addr)) = app.active_target {
                if let Some(rec) = app.document.record(addr.record_id) {
                    let initial = app.address_bar_buffer.clone();
                    app.start_formula_edit(
                        FormulaTarget::Cell {
                            address: addr,
                            type_id: rec.type_id,
                        },
                        Some(initial),
                    );
                    return;
                }
            }
        }
    }

    if edit_resp.clicked() && is_calc_cell && app.address_bar_buffer.starts_with('=') {
        if let Some(GridTarget::Cell(addr)) = app.active_target {
            if let Some(rec) = app.document.record(addr.record_id) {
                app.start_formula_edit(
                    FormulaTarget::Cell {
                        address: addr,
                        type_id: rec.type_id,
                    },
                    None,
                );
                return;
            }
        }
    }

    if (edit_resp.lost_focus() && app.address_bar_dirty)
        || (edit_resp.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)))
    {
        commit_address_bar(app);
    } else if edit_resp.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        if let Some(GridTarget::Cell(addr)) = app.active_target {
            app.sync_address_bar_from_cell(addr);
        }
        edit_resp.surrender_focus();
    }
}

fn draw_formula_editor_controls(ui: &mut egui::Ui, app: &mut EditorApp, pal: &Palette) {
    let t = app.t();
    let ui_locale = app.locale;
    let formula_locale = app.formula_locale();

    let Some(mut session) = app.formula_edit.take() else {
        return;
    };

    let (ok_rect, ok_resp) = ui.allocate_exact_size(egui::vec2(22.0, 22.0), egui::Sense::click());
    if ok_resp.hovered() {
        ui.painter()
            .rect_filled(ok_rect, egui::CornerRadius::same(4), pal.accent_soft);
    }
    draw_icon(ui.painter(), ok_rect.shrink(4.0), Icon::Check, pal.accent);
    let confirm_clicked = ok_resp.on_hover_text(&t.formulas.confirm).clicked();

    let (cancel_rect, cancel_resp) =
        ui.allocate_exact_size(egui::vec2(22.0, 22.0), egui::Sense::click());
    if cancel_resp.hovered() {
        ui.painter()
            .rect_filled(cancel_rect, egui::CornerRadius::same(4), pal.accent_soft);
    }
    draw_icon(
        ui.painter(),
        cancel_rect.shrink(4.0),
        Icon::Close,
        pal.invalid_fg,
    );
    let cancel_clicked = cancel_resp.on_hover_text(&t.formulas.cancel).clicked();

    let mut scope_changed = false;
    if matches!(session.target, FormulaTarget::Cell { .. }) {
        if ui
            .selectable_label(!session.apply_whole_column, &t.formulas.scope_cell_only)
            .clicked()
            && session.apply_whole_column
        {
            session.apply_whole_column = false;
            scope_changed = true;
        }
        if ui
            .selectable_label(session.apply_whole_column, &t.formulas.scope_whole_column)
            .clicked()
            && !session.apply_whole_column
        {
            session.apply_whole_column = true;
            scope_changed = true;
        }
    }

    if session.apply_whole_column && session.show_keep_overrides_option {
        ui.checkbox(
            &mut session.keep_existing_as_overrides,
            &t.formulas.keep_data_as_overrides,
        );
    }

    let comp_before = completion_context(
        &session.buffer,
        session.cursor_byte,
        session.target.context_type(),
        &app.document.schema,
        formula_locale,
    );
    let has_items = !session.completion_dismissed && !comp_before.items.is_empty();

    let mut move_sel = 0i32;
    let mut tab_accept = false;
    let mut enter_pressed = false;
    let mut esc_pressed = false;
    let mut f1_pressed = false;
    let input_id = egui::Id::new("address_bar_input");
    let had_focus = ui.memory(|m| m.has_focus(input_id));

    if had_focus {
        ui.input_mut(|i| {
            if has_items && i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown) {
                move_sel = 1;
            } else if has_items && i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp) {
                move_sel = -1;
            } else if has_items && i.consume_key(egui::Modifiers::NONE, egui::Key::Tab) {
                tab_accept = true;
            }
            if i.key_pressed(egui::Key::Enter) {
                enter_pressed = true;
            }
            if i.key_pressed(egui::Key::Escape) {
                esc_pressed = true;
            }
            if i.consume_key(egui::Modifiers::NONE, egui::Key::F1) {
                f1_pressed = true;
            }
        });
    }

    let refs_clone = session.active_refs.clone();
    let font_id = pal.fonts.mono_font();
    let base_color = pal.text_primary;
    let desired_w = ui.available_width().max(180.0);
    let mut layouter = build_formula_layouter(pal, &refs_clone, font_id, base_color);

    let mut output = egui::TextEdit::singleline(&mut session.buffer)
        .id(input_id)
        .desired_width(desired_w)
        .layouter(&mut layouter)
        .show(ui);

    if session.request_focus {
        output.response.request_focus();
        session.request_focus = false;
    }

    if let Some(target_byte) = session.set_cursor_to.take() {
        let char_idx = byte_idx_to_char_idx(&session.buffer, target_byte);
        output
            .state
            .cursor
            .set_char_range(Some(egui::text::CCursorRange::one(
                egui::text::CCursor::new(char_idx),
            )));
        output.state.store(ui.ctx(), output.response.id);
    } else if let Some(cr) = output.state.cursor.char_range() {
        session.cursor_byte = char_idx_to_byte_idx(&session.buffer, cr.primary.index);
    }

    let text_changed = output.response.changed();
    if text_changed {
        session.completion_dismissed = false;
        session.selected_completion = 0;
    }

    if move_sel != 0 && has_items {
        let len = comp_before.items.len() as i32;
        session.selected_completion =
            ((session.selected_completion as i32 + move_sel).rem_euclid(len)) as usize;
    }

    if tab_accept && has_items {
        let idx = session
            .selected_completion
            .min(comp_before.items.len().saturating_sub(1));
        if let Some(item) = comp_before.items.get(idx) {
            apply_completion_item(&mut session, &comp_before, item, ui_locale);
        }
    }

    if f1_pressed {
        if let Some(meta) = comp_before
            .cursor_func
            .or_else(|| comp_before.active_func.map(|(m, _)| m))
        {
            app.formula_help = Some(FormulaHelpState {
                func: meta,
                anchor_pos: output.response.rect.left_bottom(),
                just_opened: true,
            });
        }
    }

    let edit_rect = output.response.rect;
    app.formula_edit = Some(session);

    if text_changed || scope_changed || tab_accept {
        app.revalidate_formula_edit();
    }

    if cancel_clicked {
        app.cancel_formula_edit();
        return;
    }
    if esc_pressed {
        if has_items {
            if let Some(s) = app.formula_edit.as_mut() {
                s.completion_dismissed = true;
            }
        } else {
            app.cancel_formula_edit();
            output.response.surrender_focus();
        }
        return;
    }

    if confirm_clicked || enter_pressed {
        let _ = app.commit_formula_edit();
        return;
    }

    draw_formula_completion_and_signature_popup(ui.ctx(), app, pal, edit_rect);
}

fn commit_address_bar(app: &mut EditorApp) {
    let t = app.t();
    let Some(GridTarget::Cell(addr)) = app.active_target else {
        return;
    };
    if app.address_bar_buffer.starts_with('=') {
        if let Some(rec) = app.document.record(addr.record_id) {
            let buf = app.address_bar_buffer.clone();
            app.start_formula_edit(
                FormulaTarget::Cell {
                    address: addr,
                    type_id: rec.type_id,
                },
                Some(buf),
            );
            let _ = app.commit_formula_edit();
            return;
        }
    }
    let (kind, col_fmt, is_calc) = app
        .document
        .schema
        .find_field(addr.field_id)
        .map(|(_, f)| {
            (
                f.scalar_kind().unwrap_or(ScalarKind::Text),
                f.format.clone(),
                f.is_calculated(),
            )
        })
        .unwrap_or((ScalarKind::Text, Default::default(), false));
    let parsed = parse_user_input_with_format(
        &app.address_bar_buffer,
        kind,
        Some(&col_fmt),
        NaiveDate::current_system_year(),
    );
    if parsed.is_invalid() {
        app.error_banner = Some(fmt2(
            &t.messages.invalid_cell_bar,
            app.scalar_kind_label(kind),
            &app.address_bar_buffer,
        ));
        return;
    }
    app.address_bar_dirty = false;
    if is_calc {
        let lbl = t.formulas.op_set_override.clone();
        app.apply_op(
            Operation::Data(DataOp::SetCellOverride {
                address: addr,
                override_val: CellOverride::Literal(parsed),
            }),
            &lbl,
        );
    } else {
        app.apply_op(
            Operation::Data(DataOp::SetCellValue {
                address: addr,
                value: parsed,
            }),
            &t.messages.op_edit_cell_bar,
        );
    }
}
