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

//! Popovers (Filtro/Ordenação estilo Excel, Totais Σ, Menu de Contexto) e diálogos.

use crate::state::{ActiveDialog, ContextTarget, EditorApp, RibbonPopoverKind};
use crate::theme::Palette;
use nestor_core::{
    ColorRgba, DataOp, FieldDef, FieldKind, Operation, RecordSubtree, ScalarKind, SchemaOp, TypeDef,
};
use nestor_i18n::{fmt1, fmt2, fmt3, Locale};
use nestor_import_export::{build_paste_batch, MAX_IMPORT_BYTES};
use nestor_layout::{GridTarget, LayoutMetrics, MAX_ROW_HEIGHT, MIN_ROW_HEIGHT, ROW_HEIGHT};
use nestor_store::Store;
use nestor_view::{AggKind, BlockSort, ColumnFilter, FilterCondition, FilterOp, SortDirection};

pub fn draw_popovers_and_dialogs(ctx: &egui::Context, app: &mut EditorApp, pal: &Palette) {
    draw_ribbon_popover(ctx, app, pal);
    draw_filter_popover(ctx, app, pal);
    draw_agg_popover(ctx, app);
    draw_context_menu(ctx, app, pal);
    draw_active_dialog(ctx, app);
}

fn clamp_popup_pos(ctx: &egui::Context, pos: egui::Pos2, width: f32, height: f32) -> egui::Pos2 {
    let screen = ctx.screen_rect();
    egui::pos2(
        pos.x.clamp(8.0, (screen.right() - width - 8.0).max(8.0)),
        pos.y.clamp(8.0, (screen.bottom() - height - 8.0).max(8.0)),
    )
}

fn draw_filter_popover(ctx: &egui::Context, app: &mut EditorApp, pal: &Palette) {
    let t = app.t();
    let Some(mut st) = app.filter_popover.take() else {
        return;
    };
    let mut keep_open = true;
    let mut apply_filter = false;
    let mut sort_to_apply: Option<SortDirection> = None;
    let mut clear_col_filter = false;

    let col_info = app
        .document
        .schema
        .find_field(st.field_id)
        .map(|(tid, f)| (tid, f.name.clone()));

    let anchor = clamp_popup_pos(ctx, st.anchor_pos, 456.0, 300.0);
    let prev_combo_rect = st.last_combo_rect;
    let mut cur_combo_rect: Option<egui::Rect> = None;

    let resp = egui::Area::new(egui::Id::new("excel_filter_popover"))
        .order(egui::Order::Foreground)
        .fixed_pos(anchor)
        .show(ctx, |ui| {
            egui::Frame::popup(ui.style())
                .fill(if pal.dark_mode {
                    egui::Color32::from_rgb(38, 40, 44)
                } else {
                    egui::Color32::WHITE
                })
                .inner_margin(egui::Margin::same(10))
                .show(ui, |ui| {
                    ui.set_width(440.0);
                    ui.set_max_width(440.0);
                    let title = col_info
                        .as_ref()
                        .map(|(_, n)| fmt1(&t.filter.title_named, n))
                        .unwrap_or_else(|| t.filter.title_default.clone());
                    ui.strong(title);
                    ui.separator();

                    ui.horizontal_top(|ui| {
                        // Coluna esquerda: Ordenação e Condição
                        let left_resp = ui.vertical(|ui| {
                            ui.set_width(200.0);
                            if ui.button(&t.filter.sort_az).clicked() {
                                sort_to_apply = Some(SortDirection::Asc);
                                keep_open = false;
                            }
                            if ui.button(&t.filter.sort_za).clicked() {
                                sort_to_apply = Some(SortDirection::Desc);
                                keep_open = false;
                            }
                            ui.separator();
                            if ui.button(&t.filter.clear_column_filter).clicked() {
                                clear_col_filter = true;
                                keep_open = false;
                            }
                            ui.add_space(4.0);
                            ui.label(&t.filter.condition_label);
                            let ops = FilterOp::all();
                            let cur_label = if st.cond_op_idx == 0 {
                                &t.filter.none_option
                            } else {
                                app.filter_op_label(ops[st.cond_op_idx - 1])
                            };
                            egui::ComboBox::from_id_salt("filter_op_combo")
                                .selected_text(cur_label)
                                .width(190.0)
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(
                                        &mut st.cond_op_idx,
                                        0,
                                        &t.filter.none_option,
                                    );
                                    for (i, &op) in ops.iter().enumerate() {
                                        ui.selectable_value(
                                            &mut st.cond_op_idx,
                                            i + 1,
                                            app.filter_op_label(op),
                                        );
                                    }
                                    cur_combo_rect = Some(ui.min_rect().expand(12.0));
                                });
                            if st.cond_op_idx > 0 && ops[st.cond_op_idx - 1].needs_operand() {
                                ui.add(
                                    egui::TextEdit::singleline(&mut st.cond_operand)
                                        .desired_width(190.0)
                                        .hint_text(&t.filter.value_hint),
                                );
                            }
                            ui.add_space(4.0);
                            ui.label(
                                egui::RichText::new(&t.filter.operators_hint)
                                    .size(pal.fonts.small)
                                    .color(pal.text_muted),
                            );
                        });

                        let sep_x = ui.cursor().left() + 4.0;
                        ui.add_space(9.0);

                        // Coluna direita: Busca e Valores distintos
                        let right_resp = ui.vertical(|ui| {
                            ui.set_width(220.0);
                            ui.add(
                                egui::TextEdit::singleline(&mut st.search_text)
                                    .desired_width(214.0)
                                    .hint_text(&t.filter.search_hint),
                            );

                            if ui
                                .checkbox(&mut st.all_selected, &t.filter.select_all)
                                .changed()
                            {
                                if st.all_selected {
                                    st.selected_distinct =
                                        st.distinct_items.iter().map(|(s, _)| s.clone()).collect();
                                    st.include_empty = true;
                                } else {
                                    st.selected_distinct.clear();
                                    st.include_empty = false;
                                }
                            }

                            let search_q = st.search_text.trim().to_lowercase();
                            egui::ScrollArea::vertical()
                                .id_salt("filter_distinct_scroll")
                                .min_scrolled_height(120.0)
                                .max_height(150.0)
                                .auto_shrink([false, true])
                                .show(ui, |ui| {
                                    for (val_str, count) in &st.distinct_items {
                                        if !search_q.is_empty()
                                            && !val_str.to_lowercase().contains(&search_q)
                                        {
                                            continue;
                                        }
                                        let mut checked = st.selected_distinct.contains(val_str);
                                        ui.horizontal(|ui| {
                                            ui.set_width(204.0);
                                            if ui.checkbox(&mut checked, val_str).changed() {
                                                if checked {
                                                    st.selected_distinct.insert(val_str.clone());
                                                } else {
                                                    st.selected_distinct.remove(val_str);
                                                    st.all_selected = false;
                                                }
                                            }
                                            ui.with_layout(
                                                egui::Layout::right_to_left(egui::Align::Center),
                                                |ui| {
                                                    ui.label(
                                                        egui::RichText::new(format!("({count})"))
                                                            .size(pal.fonts.small)
                                                            .color(pal.text_muted),
                                                    );
                                                },
                                            );
                                        });
                                    }
                                    if st.empty_count > 0
                                        && (search_q.is_empty()
                                            || t.filter.empty_search_keyword.contains(&search_q))
                                    {
                                        ui.horizontal(|ui| {
                                            ui.set_width(204.0);
                                            if ui
                                                .checkbox(
                                                    &mut st.include_empty,
                                                    &t.filter.empty_item,
                                                )
                                                .changed()
                                                && !st.include_empty
                                            {
                                                st.all_selected = false;
                                            }
                                            ui.with_layout(
                                                egui::Layout::right_to_left(egui::Align::Center),
                                                |ui| {
                                                    ui.label(
                                                        egui::RichText::new(format!(
                                                            "({})",
                                                            st.empty_count
                                                        ))
                                                        .size(pal.fonts.small)
                                                        .color(pal.text_muted),
                                                    );
                                                },
                                            );
                                        });
                                    }
                                });
                        });

                        let sep_top = left_resp
                            .response
                            .rect
                            .top()
                            .min(right_resp.response.rect.top());
                        let sep_bottom = left_resp
                            .response
                            .rect
                            .bottom()
                            .max(right_resp.response.rect.bottom());
                        ui.painter().line_segment(
                            [egui::pos2(sep_x, sep_top), egui::pos2(sep_x, sep_bottom)],
                            egui::Stroke::new(1.0_f32, pal.ribbon_border),
                        );
                    });

                    ui.separator();
                    ui.horizontal(|ui| {
                        ui.set_width(440.0);
                        ui.checkbox(&mut st.show_empty_parents, &t.filter.show_empty_parents);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.button(&t.filter.cancel).clicked() {
                                keep_open = false;
                            }
                            if ui
                                .add(
                                    egui::Button::new(
                                        egui::RichText::new(&t.filter.ok)
                                            .color(egui::Color32::WHITE)
                                            .strong(),
                                    )
                                    .fill(pal.accent),
                                )
                                .clicked()
                            {
                                apply_filter = true;
                                keep_open = false;
                            }
                        });
                    });
                });
        });

    st.last_combo_rect = cur_combo_rect;

    if st.just_opened {
        st.just_opened = false;
    } else if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        keep_open = false;
        apply_filter = false;
        sort_to_apply = None;
        clear_col_filter = false;
    } else if ctx.input(|i| i.pointer.any_pressed() || i.pointer.any_click()) {
        let pos = ctx.input(|i| {
            i.pointer
                .interact_pos()
                .or_else(|| i.pointer.hover_pos())
                .unwrap_or(egui::Pos2::ZERO)
        });
        let in_popover = resp.response.rect.contains(pos);
        let in_combo = cur_combo_rect.is_some_and(|r| r.contains(pos))
            || prev_combo_rect.is_some_and(|r| r.contains(pos));
        if !in_popover && !in_combo {
            keep_open = false;
            apply_filter = false;
            sort_to_apply = None;
            clear_col_filter = false;
            app.suppress_grid_click_until_release = true;
        }
    } else if ctx.input(|i| i.key_pressed(egui::Key::Enter)) {
        apply_filter = true;
        keep_open = false;
    }

    if !keep_open && ctx.input(|i| i.pointer.any_down() || i.pointer.any_click()) {
        app.suppress_grid_click_until_release = true;
    }

    if let Some(dir) = sort_to_apply {
        if let Some((tid, _)) = col_info {
            app.view.sorts.insert(
                tid,
                BlockSort {
                    field_id: st.field_id,
                    direction: dir,
                },
            );
            app.rebuild_view_and_layout();
        }
    } else if clear_col_filter {
        app.view.filters.remove(&st.field_id);
        if let Some((tid, _)) = col_info {
            if app
                .view
                .sorts
                .get(&tid)
                .is_some_and(|s| s.field_id == st.field_id)
            {
                app.view.sorts.remove(&tid);
            }
        }
        app.rebuild_view_and_layout();
    } else if apply_filter {
        let condition = if st.cond_op_idx > 0 {
            Some(FilterCondition {
                op: FilterOp::all()[st.cond_op_idx - 1],
                operand: st.cond_operand.clone(),
            })
        } else {
            None
        };
        let total_items_match = st.selected_distinct.len() == st.distinct_items.len()
            && (st.empty_count == 0 || st.include_empty);
        let allowed_distinct = if total_items_match {
            None
        } else {
            Some(st.selected_distinct.clone())
        };
        let cf = ColumnFilter {
            condition,
            allowed_distinct,
            include_empty_in_distinct: st.include_empty,
            show_empty_parents: st.show_empty_parents,
        };
        if cf.is_noop() {
            app.view.filters.remove(&st.field_id);
        } else {
            app.view.filters.insert(st.field_id, cf);
        }
        app.rebuild_view_and_layout();
    }

    if keep_open {
        app.filter_popover = Some(st);
    }
}

fn draw_agg_popover(ctx: &egui::Context, app: &mut EditorApp) {
    let t = app.t();
    let Some(mut st) = app.agg_popover.take() else {
        return;
    };
    let mut keep_open = true;
    let anchor = clamp_popup_pos(ctx, st.anchor_pos, 200.0, 230.0);
    let resp = egui::Area::new(egui::Id::new("agg_popover"))
        .order(egui::Order::Foreground)
        .fixed_pos(anchor)
        .show(ctx, |ui| {
            egui::Frame::popup(ui.style())
                .inner_margin(egui::Margin::same(8))
                .show(ui, |ui| {
                    ui.set_width(190.0);
                    ui.strong(&t.aggregations.title);
                    ui.separator();
                    let active = app
                        .view
                        .aggregations
                        .get(&st.field_id)
                        .cloned()
                        .unwrap_or_default();
                    for &kind in AggKind::all() {
                        let mut on = active.contains(&kind);
                        if ui.checkbox(&mut on, app.agg_kind_label(kind)).changed() {
                            app.toggle_column_agg(st.field_id, kind);
                        }
                    }
                    ui.separator();
                    if ui
                        .checkbox(
                            &mut app.view.include_filtered_in_totals,
                            &t.aggregations.include_hidden,
                        )
                        .changed()
                    {
                        app.rebuild_view_and_layout();
                    }
                    if ui.button(&t.aggregations.close).clicked() {
                        keep_open = false;
                    }
                });
        });

    if st.just_opened {
        st.just_opened = false;
    } else {
        let clicked_outside = ctx.input(|i| i.pointer.any_pressed() || i.pointer.any_click())
            && !resp.response.rect.contains(ctx.input(|i| {
                i.pointer
                    .interact_pos()
                    .or_else(|| i.pointer.hover_pos())
                    .unwrap_or(egui::Pos2::ZERO)
            }));
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) || clicked_outside {
            keep_open = false;
        }
    }

    if !keep_open && ctx.input(|i| i.pointer.any_down() || i.pointer.any_click()) {
        app.suppress_grid_click_until_release = true;
    }

    if keep_open {
        app.agg_popover = Some(st);
    }
}

fn draw_context_menu(ctx: &egui::Context, app: &mut EditorApp, pal: &Palette) {
    let t = app.t();
    let Some(mut cm) = app.context_menu.take() else {
        return;
    };
    let mut keep_open = true;

    let anchor = clamp_popup_pos(ctx, cm.pos, 250.0, 320.0);
    let resp = egui::Area::new(egui::Id::new("grid_context_menu"))
        .order(egui::Order::Foreground)
        .fixed_pos(anchor)
        .show(ctx, |ui| {
            egui::Frame::popup(ui.style())
                .inner_margin(egui::Margin::same(6))
                .show(ui, |ui| {
                    ui.set_min_width(235.0);
                    match &cm.target {
                        ContextTarget::Cell { address } => {
                            if menu_shortcut_btn(ui, &t.context_menu.cut, "Ctrl+X", pal).clicked() {
                                app.copy_selection();
                                app.clear_selected_cells();
                                keep_open = false;
                            }
                            if menu_shortcut_btn(ui, &t.context_menu.copy_tsv, "Ctrl+C", pal)
                                .clicked()
                            {
                                app.copy_selection();
                                keep_open = false;
                            }
                            if menu_shortcut_btn(ui, &t.context_menu.paste, "Ctrl+V", pal).clicked()
                            {
                                app.paste_from_clipboard();
                                keep_open = false;
                            }
                            ui.separator();
                            if menu_shortcut_btn(ui, &t.context_menu.clear_content, "Delete", pal)
                                .clicked()
                            {
                                app.clear_selected_cells();
                                keep_open = false;
                            }
                            if ui.button(&t.context_menu.clear_cell_format).clicked() {
                                app.clear_selection_formats();
                                keep_open = false;
                            }
                            if ui.button(&t.context_menu.format_or_change_type).clicked() {
                                if let Some((tid, fdef)) =
                                    app.document.schema.find_field(address.field_id)
                                {
                                    let sk = fdef.scalar_kind().unwrap_or(ScalarKind::Text);
                                    app.dialog = Some(ActiveDialog::ChangeFieldKind {
                                        type_id: tid,
                                        field_id: address.field_id,
                                        current_kind: sk,
                                        new_kind: sk,
                                    });
                                }
                                keep_open = false;
                            }
                        }
                        ContextTarget::RecordBar { record_id, type_id } => {
                            let block_name = app
                                .document
                                .schema
                                .type_def(*type_id)
                                .map(|td| td.name.clone())
                                .unwrap_or_else(|| t.context_menu.fallback_record.clone());
                            ui.label(
                                egui::RichText::new(fmt1(
                                    &t.context_menu.record_bar_title,
                                    block_name,
                                ))
                                .size(pal.fonts.small)
                                .color(pal.text_muted)
                                .strong(),
                            );
                            ui.separator();

                            let is_sorted = app.view.sorts.contains_key(type_id);
                            if ui
                                .add_enabled(
                                    !is_sorted,
                                    egui::Button::new(&t.context_menu.insert_above),
                                )
                                .clicked()
                            {
                                app.insert_sibling_record(*record_id, false);
                                keep_open = false;
                            }
                            if ui
                                .add_enabled(
                                    !is_sorted,
                                    egui::Button::new(&t.context_menu.insert_below),
                                )
                                .clicked()
                            {
                                app.insert_sibling_record(*record_id, true);
                                keep_open = false;
                            }
                            if is_sorted && ui.button(&t.context_menu.insert_at_end).clicked() {
                                app.insert_sibling_record(*record_id, true);
                                keep_open = false;
                            }

                            let list_fields: Vec<(
                                nestor_core::FieldId,
                                String,
                                nestor_core::TypeId,
                            )> = app
                                .document
                                .schema
                                .type_def(*type_id)
                                .map(|td| {
                                    td.list_fields()
                                        .filter_map(|f| {
                                            f.list_item_type().map(|ct| (f.id, f.name.clone(), ct))
                                        })
                                        .collect()
                                })
                                .unwrap_or_default();
                            for (cfid, cname, ctid) in list_fields {
                                if ui
                                    .add(
                                        egui::Button::new(
                                            egui::RichText::new(fmt1(
                                                &t.context_menu.insert_child,
                                                cname,
                                            ))
                                            .color(pal.text_accent)
                                            .strong(),
                                        )
                                        .fill(pal.accent_soft),
                                    )
                                    .clicked()
                                {
                                    app.insert_child_record(*record_id, cfid, ctid);
                                    keep_open = false;
                                }
                            }

                            ui.separator();
                            if menu_shortcut_btn(
                                ui,
                                &t.context_menu.select_record,
                                "Shift+Space",
                                pal,
                            )
                            .clicked()
                            {
                                app.select_record(*record_id, false, false);
                                keep_open = false;
                            }
                            if menu_shortcut_btn(ui, &t.context_menu.copy_record, "Ctrl+C", pal)
                                .clicked()
                            {
                                app.select_record(*record_id, false, false);
                                app.copy_selection();
                                keep_open = false;
                            }
                            if menu_shortcut_btn(ui, &t.context_menu.paste_in_record, "Ctrl+V", pal)
                                .clicked()
                            {
                                app.select_record(*record_id, false, false);
                                app.paste_from_clipboard();
                                keep_open = false;
                            }
                            if ui.button(&t.context_menu.row_height).clicked() {
                                let cur_h = LayoutMetrics::base_row_height(&app.view, *record_id);
                                app.dialog = Some(ActiveDialog::SetRowHeight {
                                    record_id: *record_id,
                                    height_text: cur_h.to_string(),
                                });
                                keep_open = false;
                            }
                            if ui.button(&t.context_menu.fit_content).clicked() {
                                app.auto_fit_row_height(*record_id);
                                keep_open = false;
                            }
                            if ui.button(&t.context_menu.hide_row).clicked() {
                                app.hide_record(*record_id);
                                keep_open = false;
                            }
                            if app.view.has_hidden_records()
                                && ui.button(&t.context_menu.unhide_rows).clicked()
                            {
                                app.unhide_all_records();
                                keep_open = false;
                            }

                            ui.separator();
                            let descendants = app.document.count_descendants(*record_id);
                            let del_label = if descendants > 0 {
                                fmt1(&t.context_menu.delete_with_children, descendants)
                            } else {
                                t.context_menu.delete_record.clone()
                            };
                            if ui
                                .add(egui::Button::new(
                                    egui::RichText::new(fmt1(
                                        &t.context_menu.delete_shortcut_fmt,
                                        del_label,
                                    ))
                                    .color(pal.invalid_fg),
                                ))
                                .clicked()
                            {
                                app.apply_op(
                                    Operation::Data(DataOp::DeleteRecord {
                                        record_id: *record_id,
                                    }),
                                    &t.messages.op_delete_record,
                                );
                                keep_open = false;
                            }
                            if is_sorted {
                                ui.label(
                                    egui::RichText::new(&t.context_menu.sorted_insert_hint)
                                        .size(pal.fonts.small)
                                        .color(pal.text_muted),
                                );
                            }
                        }
                        ContextTarget::HeaderColumn { type_id, field_id } => {
                            if let Some((_, fdef)) = app.document.schema.find_field(*field_id) {
                                let fname = fdef.name.clone();
                                let sk = fdef.scalar_kind().unwrap_or(ScalarKind::Text);
                                if menu_shortcut_btn(
                                    ui,
                                    &t.context_menu.select_column,
                                    "Ctrl+Space",
                                    pal,
                                )
                                .clicked()
                                {
                                    app.select_column(*type_id, *field_id, false, false);
                                    keep_open = false;
                                }
                                if menu_shortcut_btn(ui, &t.context_menu.copy_column, "Ctrl+C", pal)
                                    .clicked()
                                {
                                    app.select_column(*type_id, *field_id, false, false);
                                    app.copy_selection();
                                    keep_open = false;
                                }
                                if menu_shortcut_btn(
                                    ui,
                                    &t.context_menu.paste_in_column,
                                    "Ctrl+V",
                                    pal,
                                )
                                .clicked()
                                {
                                    app.select_column(*type_id, *field_id, false, false);
                                    app.paste_from_clipboard();
                                    keep_open = false;
                                }
                                if ui.button(&t.context_menu.clear_column_format).clicked() {
                                    app.select_column(*type_id, *field_id, false, false);
                                    app.clear_selection_formats();
                                    keep_open = false;
                                }
                                ui.separator();
                                if ui.button(&t.context_menu.rename_column).clicked() {
                                    app.dialog = Some(ActiveDialog::RenameField {
                                        type_id: *type_id,
                                        field_id: *field_id,
                                        name: fname.clone(),
                                    });
                                    keep_open = false;
                                }
                                if ui.button(&t.context_menu.change_column_type).clicked() {
                                    app.dialog = Some(ActiveDialog::ChangeFieldKind {
                                        type_id: *type_id,
                                        field_id: *field_id,
                                        current_kind: sk,
                                        new_kind: sk,
                                    });
                                    keep_open = false;
                                }
                                if ui.button(&t.context_menu.totals_ellipsis).clicked() {
                                    app.agg_popover = Some(crate::state::AggPopoverState {
                                        field_id: *field_id,
                                        anchor_pos: cm.pos,
                                        just_opened: true,
                                    });
                                    keep_open = false;
                                }
                                ui.separator();
                                if ui.button(&t.context_menu.remove_column_ellipsis).clicked() {
                                    let affected =
                                        app.document.count_non_null_in_field(*type_id, *field_id);
                                    app.dialog = Some(ActiveDialog::ConfirmDeleteField {
                                        type_id: *type_id,
                                        field_id: *field_id,
                                        field_name: fname,
                                        affected_values: affected,
                                    });
                                    keep_open = false;
                                }
                            }
                        }
                        ContextTarget::HeaderBlock {
                            type_id,
                            collection_field,
                        } => {
                            if ui.button(&t.context_menu.add_column).clicked() {
                                app.dialog = Some(ActiveDialog::AddField {
                                    type_id: *type_id,
                                    name: String::new(),
                                    kind: ScalarKind::Text,
                                });
                                keep_open = false;
                            }
                            if ui.button(&t.context_menu.add_child_collection).clicked() {
                                app.dialog = Some(ActiveDialog::AddCollection {
                                    parent_type_id: *type_id,
                                    name: String::new(),
                                    first_col_name: t.context_menu.default_first_col_name.clone(),
                                });
                                keep_open = false;
                            }
                            if ui.button(&t.context_menu.rename_block).clicked() {
                                let name = app
                                    .document
                                    .schema
                                    .type_def(*type_id)
                                    .map(|td| td.name.clone())
                                    .unwrap_or_default();
                                app.dialog = Some(ActiveDialog::RenameBlock {
                                    type_id: *type_id,
                                    name,
                                });
                                keep_open = false;
                            }
                            if *type_id != app.document.schema.root_type {
                                if let Some(cfid) = collection_field {
                                    let collapsed = app.view.collapsed_blocks.contains(cfid);
                                    let lbl = if collapsed {
                                        &t.context_menu.expand_block
                                    } else {
                                        &t.context_menu.collapse_block
                                    };
                                    if ui.button(lbl).clicked() {
                                        if collapsed {
                                            app.view.collapsed_blocks.remove(cfid);
                                        } else {
                                            app.view.collapsed_blocks.insert(*cfid);
                                        }
                                        app.rebuild_view_and_layout();
                                        keep_open = false;
                                    }
                                }
                                ui.separator();
                                if ui.button(&t.context_menu.remove_block).clicked() {
                                    app.apply_op(
                                        Operation::Schema(SchemaOp::RemoveRecordType {
                                            type_id: *type_id,
                                        }),
                                        &t.messages.op_remove_collection,
                                    );
                                    keep_open = false;
                                }
                            } else if ui.button(&t.context_menu.insert_new_root).clicked() {
                                app.insert_root_record();
                                keep_open = false;
                            }
                        }
                    }
                });
        });

    if cm.just_opened {
        cm.just_opened = false;
    } else {
        let clicked_outside = ctx.input(|i| i.pointer.any_pressed() || i.pointer.any_click())
            && !resp.response.rect.contains(ctx.input(|i| {
                i.pointer
                    .interact_pos()
                    .or_else(|| i.pointer.hover_pos())
                    .unwrap_or(egui::Pos2::ZERO)
            }));
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) || clicked_outside {
            keep_open = false;
        }
    }

    if !keep_open && ctx.input(|i| i.pointer.any_down() || i.pointer.any_click()) {
        app.suppress_grid_click_until_release = true;
    }

    if keep_open {
        app.context_menu = Some(cm);
    }
}

const THEME_COLOR_RGBS: [[[u8; 3]; 10]; 6] = [
    [
        [255, 255, 255],
        [0, 0, 0],
        [231, 230, 230],
        [68, 84, 106],
        [68, 114, 196],
        [237, 125, 49],
        [165, 165, 165],
        [255, 192, 0],
        [91, 155, 213],
        [33, 115, 70],
    ],
    [
        [242, 242, 242],
        [127, 127, 127],
        [208, 206, 206],
        [214, 220, 228],
        [217, 225, 242],
        [252, 228, 214],
        [237, 237, 237],
        [255, 242, 204],
        [221, 235, 247],
        [230, 242, 235],
    ],
    [
        [217, 217, 217],
        [89, 89, 89],
        [174, 170, 170],
        [172, 185, 202],
        [180, 198, 231],
        [248, 203, 173],
        [219, 219, 219],
        [255, 230, 153],
        [189, 215, 238],
        [198, 224, 208],
    ],
    [
        [191, 191, 191],
        [64, 64, 64],
        [117, 113, 113],
        [132, 151, 176],
        [142, 169, 219],
        [244, 176, 132],
        [201, 201, 201],
        [255, 217, 102],
        [155, 194, 230],
        [156, 204, 174],
    ],
    [
        [166, 166, 166],
        [38, 38, 38],
        [58, 56, 56],
        [51, 63, 79],
        [48, 84, 150],
        [198, 89, 17],
        [123, 123, 123],
        [191, 143, 0],
        [47, 117, 181],
        [24, 92, 55],
    ],
    [
        [128, 128, 128],
        [13, 13, 13],
        [23, 22, 22],
        [34, 43, 53],
        [32, 55, 100],
        [131, 60, 12],
        [82, 82, 82],
        [128, 96, 0],
        [31, 78, 120],
        [16, 62, 37],
    ],
];

const STANDARD_COLOR_RGBS: [[u8; 3]; 10] = [
    [192, 0, 0],
    [255, 0, 0],
    [255, 192, 0],
    [255, 255, 0],
    [146, 208, 80],
    [0, 176, 80],
    [0, 176, 240],
    [0, 112, 192],
    [0, 32, 96],
    [112, 48, 160],
];

fn draw_ribbon_popover(ctx: &egui::Context, app: &mut EditorApp, pal: &Palette) {
    let t = app.t();
    let Some(mut st) = app.ribbon_popover.take() else {
        return;
    };
    let mut keep_open = true;
    let (est_w, est_h) = match st.kind {
        RibbonPopoverKind::ImportExport => (220.0, 230.0),
        RibbonPopoverKind::TextColor | RibbonPopoverKind::FillColor => (240.0, 300.0),
        RibbonPopoverKind::NumberFormat => (210.0, 235.0),
        RibbonPopoverKind::ExtraLevels => (185.0, 145.0),
        RibbonPopoverKind::Totals => (230.0, 255.0),
        RibbonPopoverKind::More => (225.0, 220.0),
        RibbonPopoverKind::Language => (200.0, 95.0),
    };
    let anchor = clamp_popup_pos(ctx, st.anchor_pos, est_w, est_h);

    let resp = egui::Area::new(egui::Id::new("ribbon_unified_popover"))
        .order(egui::Order::Foreground)
        .fixed_pos(anchor)
        .show(ctx, |ui| {
            egui::Frame::popup(ui.style())
                .fill(if pal.dark_mode {
                    egui::Color32::from_rgb(38, 40, 44)
                } else {
                    egui::Color32::WHITE
                })
                .inner_margin(egui::Margin::same(8))
                .show(ui, |ui| match st.kind {
                    RibbonPopoverKind::ImportExport => {
                        ui.set_min_width(200.0);
                        if ui.button(&t.ribbon.imp_open_demo).clicked() {
                            app.load_demo();
                            keep_open = false;
                        }
                        ui.separator();
                        if ui.button(&t.ribbon.imp_json).clicked() {
                            app.start_json_import();
                            keep_open = false;
                        }
                        if ui.button(&t.ribbon.imp_csv).clicked() {
                            app.start_csv_import();
                            keep_open = false;
                        }
                        ui.separator();
                        if ui.button(&t.ribbon.exp_json_all).clicked() {
                            app.export_json_dialog(false);
                            keep_open = false;
                        }
                        if ui.button(&t.ribbon.exp_json_visible).clicked() {
                            app.export_json_dialog(true);
                            keep_open = false;
                        }
                        if ui.button(&t.ribbon.exp_csv_block).clicked() {
                            app.dialog = Some(ActiveDialog::CsvExportPick {
                                selected_type: app.document.schema.root_type,
                                delimiter: if app.locale == Locale::PtBr { ';' } else { ',' },
                                only_visible: true,
                            });
                            keep_open = false;
                        }
                        ui.separator();
                        if ui.button(&t.ribbon.save_as).clicked() {
                            app.save_as();
                            keep_open = false;
                        }
                    }
                    RibbonPopoverKind::TextColor | RibbonPopoverKind::FillColor => {
                        let is_fill = st.kind == RibbonPopoverKind::FillColor;
                        let current_col = app.active_resolved_format().and_then(|r| {
                            if is_fill {
                                r.background
                            } else {
                                r.foreground
                            }
                        });
                        ui.set_width(220.0);
                        let reset_lbl = if is_fill {
                            &t.ribbon.color_no_fill
                        } else {
                            &t.ribbon.color_auto
                        };
                        if ui
                            .add(egui::Button::new(reset_lbl).min_size(egui::vec2(216.0, 22.0)))
                            .clicked()
                        {
                            app.apply_format_to_selection(|f| {
                                if is_fill {
                                    f.background = None;
                                } else {
                                    f.foreground = None;
                                }
                            });
                            keep_open = false;
                        }
                        ui.add_space(4.0);
                        ui.label(
                            egui::RichText::new(&t.ribbon.color_theme)
                                .size(pal.fonts.small)
                                .color(pal.text_muted)
                                .strong(),
                        );
                        ui.add_space(2.0);
                        let mut picked: Option<ColorRgba> = None;
                        for (r_idx, row) in THEME_COLOR_RGBS.iter().enumerate() {
                            if r_idx == 1 {
                                ui.add_space(3.0);
                            }
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing = egui::vec2(3.0, 0.0);
                                for (c_idx, &rgb) in row.iter().enumerate() {
                                    let rgba = ColorRgba::new(rgb[0], rgb[1], rgb[2], 255);
                                    let name = &t.colors.theme_names[r_idx][c_idx];
                                    if color_swatch_btn(
                                        ui,
                                        rgba,
                                        name,
                                        current_col == Some(rgba),
                                        pal,
                                    ) {
                                        picked = Some(rgba);
                                    }
                                }
                            });
                            ui.add_space(2.0);
                        }
                        ui.add_space(4.0);
                        ui.label(
                            egui::RichText::new(&t.ribbon.color_standard)
                                .size(pal.fonts.small)
                                .color(pal.text_muted)
                                .strong(),
                        );
                        ui.add_space(2.0);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing = egui::vec2(3.0, 0.0);
                            for (c_idx, &rgb) in STANDARD_COLOR_RGBS.iter().enumerate() {
                                let rgba = ColorRgba::new(rgb[0], rgb[1], rgb[2], 255);
                                let name = &t.colors.standard_names[c_idx];
                                if color_swatch_btn(ui, rgba, name, current_col == Some(rgba), pal)
                                {
                                    picked = Some(rgba);
                                }
                            }
                        });
                        ui.separator();
                        if ui.button(&t.ribbon.color_more_hex).clicked() {
                            st.show_custom = !st.show_custom;
                            if st.show_custom && st.custom_hex.is_empty() {
                                let cur = if is_fill {
                                    app.last_fill_color
                                } else {
                                    app.last_text_color
                                };
                                st.custom_hex =
                                    format!("#{:02X}{:02X}{:02X}", cur.0[0], cur.0[1], cur.0[2]);
                            }
                        }
                        if st.show_custom {
                            ui.horizontal(|ui| {
                                ui.add(
                                    egui::TextEdit::singleline(&mut st.custom_hex)
                                        .desired_width(82.0)
                                        .hint_text("#RRGGBB"),
                                );
                                let parsed = parse_hex_color(&st.custom_hex);
                                if let Some(c) = parsed {
                                    let (r, _) = ui.allocate_exact_size(
                                        egui::vec2(18.0, 18.0),
                                        egui::Sense::hover(),
                                    );
                                    ui.painter().rect(
                                        r,
                                        egui::CornerRadius::same(2),
                                        EditorApp::to_color32(c),
                                        egui::Stroke::new(1.0_f32, pal.ribbon_border),
                                        egui::StrokeKind::Inside,
                                    );
                                }
                                if ui
                                    .add_enabled(
                                        parsed.is_some(),
                                        egui::Button::new(&t.ribbon.color_apply),
                                    )
                                    .clicked()
                                {
                                    picked = parsed;
                                }
                            });
                        }
                        if let Some(col) = picked {
                            if is_fill {
                                app.last_fill_color = col;
                                app.apply_format_to_selection(|f| f.background = Some(col));
                            } else {
                                app.last_text_color = col;
                                app.apply_format_to_selection(|f| f.foreground = Some(col));
                            }
                            keep_open = false;
                        }
                    }
                    RibbonPopoverKind::NumberFormat => {
                        ui.set_min_width(190.0);
                        if ui.button(&t.ribbon.num_general).clicked() {
                            app.apply_number_format_to_selection(
                                nestor_core::NumberFormat::General,
                            );
                            keep_open = false;
                        }
                        if ui.button(&t.ribbon.num_integer).clicked() {
                            app.apply_number_format_to_selection(
                                nestor_core::NumberFormat::Integer,
                            );
                            keep_open = false;
                        }
                        if ui.button(&t.ribbon.num_decimal_2).clicked() {
                            app.apply_number_format_to_selection(
                                nestor_core::NumberFormat::Decimal(2),
                            );
                            keep_open = false;
                        }
                        if ui.button(&t.ribbon.num_currency).clicked() {
                            app.apply_number_format_to_selection(
                                nestor_core::NumberFormat::Currency {
                                    symbol: t.ribbon.currency_symbol.clone(),
                                    decimals: 2,
                                },
                            );
                            keep_open = false;
                        }
                        ui.separator();
                        if ui.button(&t.ribbon.date_pt_br).clicked() {
                            app.apply_date_format_to_selection(nestor_core::DateFormat::PtBr);
                            keep_open = false;
                        }
                        if ui.button(&t.ribbon.date_month_year).clicked() {
                            app.apply_date_format_to_selection(nestor_core::DateFormat::MonthYear);
                            keep_open = false;
                        }
                        if ui.button(&t.ribbon.date_iso).clicked() {
                            app.apply_date_format_to_selection(nestor_core::DateFormat::Iso);
                            keep_open = false;
                        }
                    }
                    RibbonPopoverKind::ExtraLevels => {
                        ui.set_min_width(170.0);
                        for lvl in 4..=6 {
                            if ui.button(fmt1(&t.ribbon.level_up_to, lvl)).clicked() {
                                app.view.expand_to_level(&app.document.schema, lvl);
                                app.active_level_filter = Some(lvl);
                                app.rebuild_view_and_layout();
                                keep_open = false;
                            }
                        }
                        ui.separator();
                        if ui.button(&t.ribbon.new_root_record).clicked() {
                            app.insert_root_record();
                            keep_open = false;
                        }
                    }
                    RibbonPopoverKind::Totals => {
                        ui.set_min_width(210.0);
                        let active_fid = match &app.view.selection {
                            Some(nestor_view::Selection::Columns { fields, .. }) => {
                                fields.first().copied()
                            }
                            _ => match app.active_target {
                                Some(GridTarget::Cell(addr)) => Some(addr.field_id),
                                _ => None,
                            },
                        };
                        if let Some(fid) = active_fid {
                            let col_name = app
                                .document
                                .schema
                                .find_field(fid)
                                .map(|(_, f)| f.name.clone())
                                .unwrap_or_else(|| t.address_bar.fallback_column.clone());
                            ui.strong(fmt1(&t.ribbon.totals_of, col_name));
                            ui.separator();
                            let active =
                                app.view.aggregations.get(&fid).cloned().unwrap_or_default();
                            for &kind in AggKind::all() {
                                let mut on = active.contains(&kind);
                                if ui.checkbox(&mut on, app.agg_kind_label(kind)).changed() {
                                    app.toggle_column_agg(fid, kind);
                                }
                            }
                        } else {
                            ui.label(&t.ribbon.totals_select_hint);
                        }
                        ui.separator();
                        if ui
                            .checkbox(
                                &mut app.view.include_filtered_in_totals,
                                &t.ribbon.totals_include_hidden,
                            )
                            .changed()
                        {
                            app.rebuild_view_and_layout();
                        }
                    }
                    RibbonPopoverKind::More => {
                        ui.set_min_width(210.0);
                        if ui.button(&t.ribbon.new_root_record).clicked() {
                            app.insert_root_record();
                            keep_open = false;
                        }
                        if app.view.has_hidden_records() {
                            let n = app.view.hidden_records.len();
                            if ui.button(fmt1(&t.ribbon.more_unhide_rows, n)).clicked() {
                                app.unhide_all_records();
                                keep_open = false;
                            }
                        }
                        if ui.button(&t.ribbon.more_clear_all_filters).clicked() {
                            app.view.clear_all_filters();
                            app.rebuild_view_and_layout();
                            keep_open = false;
                        }
                        if ui
                            .checkbox(
                                &mut app.view.include_filtered_in_totals,
                                &t.ribbon.more_include_hidden_totals,
                            )
                            .changed()
                        {
                            app.rebuild_view_and_layout();
                        }
                        ui.separator();
                        ui.label(
                            egui::RichText::new(fmt1(
                                &t.ribbon.more_language,
                                app.locale.native_name(),
                            ))
                            .size(pal.fonts.small)
                            .color(pal.text_muted),
                        );
                        ui.horizontal(|ui| {
                            for &loc in Locale::all() {
                                if ui
                                    .selectable_label(app.locale == loc, loc.native_name())
                                    .clicked()
                                {
                                    app.set_locale(loc);
                                    keep_open = false;
                                }
                            }
                        });
                        ui.separator();
                        if ui.button(&t.ribbon.more_about).clicked() {
                            app.dialog = Some(ActiveDialog::About);
                            keep_open = false;
                        }
                    }
                    RibbonPopoverKind::Language => {
                        ui.set_min_width(180.0);
                        for &loc in Locale::all() {
                            let is_selected = app.locale == loc;
                            let check = if is_selected { "✔ " } else { "   " };
                            let label_text =
                                format!("{check}{} ({})", loc.native_name(), loc.short_badge());
                            if ui.selectable_label(is_selected, label_text).clicked() {
                                app.set_locale(loc);
                                keep_open = false;
                            }
                        }
                    }
                });
        });

    if st.just_opened {
        st.just_opened = false;
    } else {
        let clicked_outside = ctx.input(|i| i.pointer.any_pressed() || i.pointer.any_click())
            && !resp.response.rect.contains(ctx.input(|i| {
                i.pointer
                    .interact_pos()
                    .or_else(|| i.pointer.hover_pos())
                    .unwrap_or(egui::Pos2::ZERO)
            }));
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) || clicked_outside {
            keep_open = false;
        }
    }

    if !keep_open && ctx.input(|i| i.pointer.any_down() || i.pointer.any_click()) {
        app.suppress_grid_click_until_release = true;
    }

    if keep_open {
        app.ribbon_popover = Some(st);
    }
}

fn color_swatch_btn(
    ui: &mut egui::Ui,
    col: ColorRgba,
    name: &str,
    selected: bool,
    pal: &Palette,
) -> bool {
    let size = egui::vec2(18.0, 18.0);
    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
    let stroke = if selected {
        egui::Stroke::new(2.0_f32, pal.accent)
    } else if resp.hovered() {
        egui::Stroke::new(1.5_f32, pal.text_primary)
    } else {
        egui::Stroke::new(1.0_f32, pal.ribbon_border)
    };
    ui.painter().rect(
        rect,
        egui::CornerRadius::same(2),
        EditorApp::to_color32(col),
        stroke,
        egui::StrokeKind::Inside,
    );
    let hex = format!("#{:02X}{:02X}{:02X}", col.0[0], col.0[1], col.0[2]);
    resp.on_hover_text(format!("{name} ({hex})")).clicked()
}

fn parse_hex_color(raw: &str) -> Option<ColorRgba> {
    let hex = raw.trim().strip_prefix('#').unwrap_or(raw.trim());
    if hex.len() != 6 {
        return None;
    }
    let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
    let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
    let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
    Some(ColorRgba::new(r, g, b, 255))
}

fn menu_shortcut_btn(
    ui: &mut egui::Ui,
    label: &str,
    shortcut: &str,
    _pal: &Palette,
) -> egui::Response {
    ui.button(format!("{label}  ({shortcut})"))
}

fn draw_active_dialog(ctx: &egui::Context, app: &mut EditorApp) {
    let t = app.t();
    let Some(mut dlg) = app.dialog.take() else {
        return;
    };
    let mut keep = true;

    match &mut dlg {
        ActiveDialog::AddField {
            type_id,
            name,
            kind,
        } => {
            egui::Window::new(&t.dialogs.add_field_title)
                .collapsible(false)
                .resizable(false)
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(&t.dialogs.name_label);
                        ui.text_edit_singleline(name);
                    });
                    ui.horizontal(|ui| {
                        ui.label(&t.dialogs.type_label);
                        for sk in [
                            ScalarKind::Text,
                            ScalarKind::Number,
                            ScalarKind::Date,
                            ScalarKind::Boolean,
                        ] {
                            ui.selectable_value(kind, sk, app.scalar_kind_label(sk));
                        }
                    });
                    ui.horizontal(|ui| {
                        if ui.button(&t.dialogs.add_btn).clicked() && !name.trim().is_empty() {
                            let idx = app
                                .document
                                .schema
                                .type_def(*type_id)
                                .map(|td| td.fields.len())
                                .unwrap_or(0);
                            app.apply_op(
                                Operation::Schema(SchemaOp::AddField {
                                    type_id: *type_id,
                                    field: FieldDef::scalar(name.trim(), *kind),
                                    index: idx,
                                }),
                                &t.messages.op_add_col,
                            );
                            keep = false;
                        }
                        if ui.button(&t.dialogs.cancel_btn).clicked() {
                            keep = false;
                        }
                    });
                });
        }
        ActiveDialog::RenameField {
            type_id,
            field_id,
            name,
        } => {
            egui::Window::new(&t.dialogs.rename_field_title)
                .collapsible(false)
                .resizable(false)
                .show(ctx, |ui| {
                    ui.text_edit_singleline(name);
                    ui.horizontal(|ui| {
                        if ui.button(&t.dialogs.save_btn).clicked() && !name.trim().is_empty() {
                            app.apply_op(
                                Operation::Schema(SchemaOp::RenameField {
                                    type_id: *type_id,
                                    field_id: *field_id,
                                    new_name: name.trim().to_string(),
                                }),
                                &t.messages.op_rename_col,
                            );
                            keep = false;
                        }
                        if ui.button(&t.dialogs.cancel_btn).clicked() {
                            keep = false;
                        }
                    });
                });
        }
        ActiveDialog::ChangeFieldKind {
            type_id,
            field_id,
            current_kind,
            new_kind,
        } => {
            egui::Window::new(&t.dialogs.change_kind_title)
                .collapsible(false)
                .resizable(false)
                .show(ctx, |ui| {
                    ui.label(fmt1(
                        &t.dialogs.current_type,
                        app.scalar_kind_label(*current_kind),
                    ));
                    ui.horizontal(|ui| {
                        for sk in [
                            ScalarKind::Text,
                            ScalarKind::Number,
                            ScalarKind::Date,
                            ScalarKind::Boolean,
                        ] {
                            ui.selectable_value(new_kind, sk, app.scalar_kind_label(sk));
                        }
                    });
                    ui.label(&t.dialogs.change_kind_warning);
                    ui.horizontal(|ui| {
                        if ui.button(&t.dialogs.convert_btn).clicked() {
                            app.apply_op(
                                Operation::Schema(SchemaOp::ChangeFieldKind {
                                    type_id: *type_id,
                                    field_id: *field_id,
                                    new_kind: FieldKind::Scalar(*new_kind),
                                    default_year: nestor_core::NaiveDate::current_system_year(),
                                }),
                                &t.messages.op_change_col_type,
                            );
                            keep = false;
                        }
                        if ui.button(&t.dialogs.cancel_btn).clicked() {
                            keep = false;
                        }
                    });
                });
        }
        ActiveDialog::AddCollection {
            parent_type_id,
            name,
            first_col_name,
        } => {
            egui::Window::new(&t.dialogs.add_collection_title)
                .collapsible(false)
                .resizable(false)
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(&t.dialogs.collection_name_label);
                        ui.text_edit_singleline(name);
                    });
                    ui.horizontal(|ui| {
                        ui.label(&t.dialogs.first_column_label);
                        ui.text_edit_singleline(first_col_name);
                    });
                    ui.horizontal(|ui| {
                        if ui.button(&t.dialogs.create_btn).clicked() && !name.trim().is_empty() {
                            let first_f = if first_col_name.trim().is_empty() {
                                vec![]
                            } else {
                                vec![FieldDef::scalar(first_col_name.trim(), ScalarKind::Text)]
                            };
                            let new_type = TypeDef::new(name.trim(), first_f);
                            let coll_field = FieldDef::list(name.trim(), new_type.id);
                            let idx = app
                                .document
                                .schema
                                .type_def(*parent_type_id)
                                .map(|td| td.fields.len())
                                .unwrap_or(0);
                            app.apply_op(
                                Operation::Schema(SchemaOp::AddRecordType {
                                    parent_type_id: *parent_type_id,
                                    collection_field: coll_field,
                                    new_type,
                                    field_index: idx,
                                }),
                                &t.messages.op_add_collection,
                            );
                            keep = false;
                        }
                        if ui.button(&t.dialogs.cancel_btn).clicked() {
                            keep = false;
                        }
                    });
                });
        }
        ActiveDialog::RenameBlock { type_id, name } => {
            egui::Window::new(&t.dialogs.rename_block_title)
                .collapsible(false)
                .resizable(false)
                .show(ctx, |ui| {
                    ui.text_edit_singleline(name);
                    ui.horizontal(|ui| {
                        if ui.button(&t.dialogs.save_btn).clicked() && !name.trim().is_empty() {
                            app.apply_op(
                                Operation::Schema(SchemaOp::RenameRecordType {
                                    type_id: *type_id,
                                    new_name: name.trim().to_string(),
                                }),
                                &t.messages.op_rename_block,
                            );
                            keep = false;
                        }
                        if ui.button(&t.dialogs.cancel_btn).clicked() {
                            keep = false;
                        }
                    });
                });
        }
        ActiveDialog::ConfirmDeleteField {
            type_id,
            field_id,
            field_name,
            affected_values,
        } => {
            egui::Window::new(&t.dialogs.delete_field_title)
                .collapsible(false)
                .resizable(false)
                .show(ctx, |ui| {
                    ui.label(fmt2(
                        &t.dialogs.delete_field_confirm,
                        field_name,
                        affected_values,
                    ));
                    ui.horizontal(|ui| {
                        if ui.button(&t.dialogs.remove_btn).clicked() {
                            app.apply_op(
                                Operation::Schema(SchemaOp::RemoveField {
                                    type_id: *type_id,
                                    field_id: *field_id,
                                }),
                                &t.messages.op_remove_col,
                            );
                            keep = false;
                        }
                        if ui.button(&t.dialogs.cancel_btn).clicked() {
                            keep = false;
                        }
                    });
                });
        }
        ActiveDialog::JsonImportPreview {
            path,
            bytes,
            preview,
            skip_scalar_arrays,
        } => {
            let mut do_import = false;
            egui::Window::new(&t.dialogs.json_preview_title)
                .collapsible(false)
                .show(ctx, |ui| {
                    ui.label(fmt1(&t.dialogs.file_label, path.display()));
                    ui.label(fmt1(&t.dialogs.json_root_count, preview.root_record_count));
                    ui.separator();
                    for ts in &preview.type_summaries {
                        let cols: Vec<String> = ts
                            .scalar_fields
                            .iter()
                            .map(|(n, k)| format!("{n}: {}", app.scalar_kind_label(*k)))
                            .collect();
                        ui.label(fmt3(
                            &t.dialogs.json_type_summary,
                            &ts.type_name,
                            ts.record_count,
                            cols.join(", "),
                        ));
                    }
                    if !preview.type_conflicts.is_empty() {
                        ui.separator();
                        ui.strong(&t.dialogs.json_type_conflicts);
                        for c in &preview.type_conflicts {
                            ui.label(format!("⚠ {c}"));
                        }
                    }
                    if !preview.scalar_array_warnings.is_empty() {
                        ui.separator();
                        ui.strong(&t.dialogs.json_scalar_arrays);
                        for w in &preview.scalar_array_warnings {
                            ui.label(format!("ℹ {w}"));
                        }
                        ui.checkbox(skip_scalar_arrays, &t.dialogs.json_skip_scalar_arrays);
                    }
                    ui.separator();
                    ui.horizontal(|ui| {
                        if ui.button(&t.dialogs.import_btn).clicked() {
                            do_import = true;
                            keep = false;
                        }
                        if ui.button(&t.dialogs.cancel_btn).clicked() {
                            keep = false;
                        }
                    });
                });
            if do_import {
                app.confirm_json_import(path.clone(), bytes.clone(), *skip_scalar_arrays);
            }
        }
        ActiveDialog::CsvImportPreview {
            path,
            bytes,
            preview,
            delimiter,
        } => {
            let mut do_import = false;
            egui::Window::new(&t.dialogs.csv_preview_title)
                .collapsible(false)
                .show(ctx, |ui| {
                    ui.label(fmt1(&t.dialogs.file_label, path.display()));
                    ui.label(fmt2(
                        &t.dialogs.csv_rows_detected,
                        preview.row_count,
                        *delimiter,
                    ));
                    ui.horizontal(|ui| {
                        ui.label(&t.dialogs.delimiter_label);
                        ui.selectable_value(delimiter, ';', &t.dialogs.semicolon_label);
                        ui.selectable_value(delimiter, ',', &t.dialogs.comma_label);
                    });
                    let cols: Vec<String> = preview
                        .headers
                        .iter()
                        .zip(&preview.inferred_kinds)
                        .map(|(h, k)| format!("{h} ({})", app.scalar_kind_label(*k)))
                        .collect();
                    ui.label(fmt1(&t.dialogs.csv_columns_label, cols.join(", ")));
                    ui.horizontal(|ui| {
                        if ui.button(&t.dialogs.import_btn).clicked() {
                            do_import = true;
                            keep = false;
                        }
                        if ui.button(&t.dialogs.cancel_btn).clicked() {
                            keep = false;
                        }
                    });
                });
            if do_import {
                app.confirm_csv_import(path.clone(), bytes.clone(), *delimiter);
            }
        }
        ActiveDialog::CsvExportPick {
            selected_type,
            delimiter,
            only_visible,
        } => {
            let mut do_export = false;
            egui::Window::new(&t.dialogs.csv_export_title)
                .collapsible(false)
                .show(ctx, |ui| {
                    ui.label(&t.dialogs.csv_export_desc);
                    for (tid, _) in app.document.schema.preorder_types() {
                        let path_lbl = app.document.schema.block_path(tid).join(" › ");
                        ui.radio_value(selected_type, tid, path_lbl);
                    }
                    ui.horizontal(|ui| {
                        ui.label(&t.dialogs.delimiter_label);
                        ui.selectable_value(delimiter, ';', &t.dialogs.semicolon_export_label);
                        ui.selectable_value(delimiter, ',', &t.dialogs.comma_export_label);
                    });
                    ui.checkbox(only_visible, &t.dialogs.export_only_visible);
                    ui.horizontal(|ui| {
                        if ui.button(&t.dialogs.export_btn).clicked() {
                            do_export = true;
                            keep = false;
                        }
                        if ui.button(&t.dialogs.cancel_btn).clicked() {
                            keep = false;
                        }
                    });
                });
            if do_export {
                app.confirm_csv_export(*selected_type, *delimiter, *only_visible);
            }
        }
        ActiveDialog::PasteConfirmExtra {
            start_cell,
            matrix,
            extra_rows,
        } => {
            egui::Window::new(&t.dialogs.paste_extra_title)
                .collapsible(false)
                .resizable(false)
                .show(ctx, |ui| {
                    ui.label(fmt1(&t.dialogs.paste_extra_prompt, *extra_rows));
                    ui.horizontal(|ui| {
                        if ui.button(&t.dialogs.paste_extra_yes).clicked() {
                            if let Some(plan) = build_paste_batch(
                                &app.document,
                                &app.view_cache,
                                *start_cell,
                                matrix,
                                true,
                            ) {
                                app.apply_op(
                                    Operation::Batch(plan.operations),
                                    &t.messages.op_paste_tsv,
                                );
                            }
                            keep = false;
                        }
                        if ui.button(&t.dialogs.paste_extra_only_existing).clicked() {
                            if let Some(plan) = build_paste_batch(
                                &app.document,
                                &app.view_cache,
                                *start_cell,
                                matrix,
                                false,
                            ) {
                                if !plan.operations.is_empty() {
                                    app.apply_op(
                                        Operation::Batch(plan.operations),
                                        &t.messages.op_paste_tsv,
                                    );
                                }
                            }
                            keep = false;
                        }
                        if ui.button(&t.dialogs.cancel_btn).clicked() {
                            keep = false;
                        }
                    });
                });
        }
        ActiveDialog::RecoveryPrompt { path } => {
            egui::Window::new(&t.dialogs.recovery_title)
                .collapsible(false)
                .resizable(false)
                .show(ctx, |ui| {
                    ui.label(&t.dialogs.recovery_prompt);
                    ui.horizontal(|ui| {
                        if ui.button(&t.dialogs.restore_btn).clicked() {
                            if let Ok(Some((rdoc, rview))) = app.store.load_recovery(path) {
                                app.document = rdoc;
                                app.view = rview;
                                app.rebuild_view_and_layout();
                                app.select_first_cell();
                                app.status_message = t.messages.session_recovered.clone();
                            }
                            keep = false;
                        }
                        if ui.button(&t.dialogs.discard_recovery_btn).clicked() {
                            let _ = app.store.clear_recovery(path);
                            keep = false;
                        }
                    });
                });
        }
        ActiveDialog::SetRowHeight {
            record_id,
            height_text,
        } => {
            egui::Window::new(&t.dialogs.row_height_title)
                .collapsible(false)
                .resizable(false)
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(&t.dialogs.height_px_label);
                        ui.add(egui::TextEdit::singleline(height_text).desired_width(80.0));
                        ui.label(format!("({MIN_ROW_HEIGHT}–{MAX_ROW_HEIGHT} px)"));
                    });
                    ui.horizontal(|ui| {
                        if ui.button(&t.dialogs.apply_btn).clicked() {
                            if let Ok(val) = height_text.trim().parse::<i64>() {
                                app.set_row_height(*record_id, val);
                                keep = false;
                            }
                        }
                        if ui
                            .button(fmt1(&t.dialogs.default_height_btn, ROW_HEIGHT))
                            .clicked()
                        {
                            app.set_row_height(*record_id, ROW_HEIGHT);
                            keep = false;
                        }
                        if ui.button(&t.dialogs.cancel_btn).clicked() {
                            keep = false;
                        }
                    });
                });
        }
        ActiveDialog::About => {
            egui::Window::new(&t.dialogs.about_title)
                .collapsible(false)
                .resizable(false)
                .show(ctx, |ui| {
                    ui.heading(&t.dialogs.about_heading);
                    ui.strong(&t.dialogs.about_desc);
                    ui.label(&t.dialogs.about_subtitle);
                    ui.label(&t.dialogs.about_license);
                    ui.label(&t.dialogs.about_repo);
                    ui.separator();
                    ui.label(&t.dialogs.about_libs);
                    let _ = MAX_IMPORT_BYTES;
                    let _ = RecordSubtree::new_empty;
                    if ui.button(&t.dialogs.close_btn).clicked() {
                        keep = false;
                    }
                });
        }
    }

    if keep {
        app.dialog = Some(dlg);
    }
}
