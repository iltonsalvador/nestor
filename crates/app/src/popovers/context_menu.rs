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

pub(super) fn draw_context_menu(ctx: &egui::Context, app: &mut EditorApp, pal: &Palette) {
    let t = app.t();
    let Some(mut cm) = app.context_menu.take() else {
        return;
    };
    let mut keep_open = true;
    let target = cm.target.clone();
    cm.nav.begin_frame(ctx);

    let anchor = clamp_menu_pos(ctx, cm.pos, 276.0, 380.0);
    let resp = egui::Area::new(egui::Id::new("grid_context_menu"))
        .order(egui::Order::Foreground)
        .fixed_pos(anchor)
        .show(ctx, |ui| {
            menu_surface_frame(pal).show(ui, |ui| {
                ui.set_width(268.0);
                let mut menu_item = |ui: &mut egui::Ui, spec: MenuItem<'_>, pal: &Palette| {
                    menu_item_nav(ui, spec, pal, Some(&mut cm.nav))
                };
                match &target {
                    ContextTarget::Cell { address } => {
                        menu_section_label(ui, &t.context_menu.sec_clipboard, pal);
                        if menu_item(
                            ui,
                            MenuItem::new(&t.context_menu.cut)
                                .icon(Icon::Scissors)
                                .shortcut("Ctrl+X"),
                            pal,
                        )
                        .1
                        {
                            app.cut_selection();
                            keep_open = false;
                        }
                        if menu_item(
                            ui,
                            MenuItem::new(&t.context_menu.copy_tsv)
                                .icon(Icon::Copy)
                                .shortcut("Ctrl+C"),
                            pal,
                        )
                        .1
                        {
                            app.copy_selection();
                            keep_open = false;
                        }
                        if menu_item(
                            ui,
                            MenuItem::new(&t.context_menu.paste)
                                .icon(Icon::Paste)
                                .shortcut("Ctrl+V"),
                            pal,
                        )
                        .1
                        {
                            app.paste_from_clipboard();
                            keep_open = false;
                        }
                        if menu_item(
                            ui,
                            MenuItem::new(&t.clipboard.paste_values)
                                .icon(Icon::Paste)
                                .shortcut("Ctrl+Shift+V"),
                            pal,
                        )
                        .1
                        {
                            app.paste_special(crate::clipboard::PasteSpecialMode::ValuesOnly);
                            keep_open = false;
                        }
                        if app.internal_clipboard.is_some() {
                            if menu_item(
                                ui,
                                MenuItem::new(&t.clipboard.paste_formulas).icon(Icon::Fx),
                                pal,
                            )
                            .1
                            {
                                app.paste_special(crate::clipboard::PasteSpecialMode::FormulasOnly);
                                keep_open = false;
                            }
                            if menu_item(
                                ui,
                                MenuItem::new(&t.clipboard.paste_format).icon(Icon::Palette),
                                pal,
                            )
                            .1
                            {
                                app.paste_special(crate::clipboard::PasteSpecialMode::FormatOnly);
                                keep_open = false;
                            }
                        }
                        menu_separator(ui, pal);
                        menu_section_label(ui, &t.context_menu.sec_format, pal);
                        if menu_item(
                            ui,
                            MenuItem::new(&t.context_menu.clear_content)
                                .icon(Icon::Eraser)
                                .shortcut("Delete"),
                            pal,
                        )
                        .1
                        {
                            app.clear_selected_cells();
                            keep_open = false;
                        }
                        if menu_item(
                            ui,
                            MenuItem::new(&t.context_menu.clear_cell_format)
                                .icon(Icon::EraserBrush),
                            pal,
                        )
                        .1
                        {
                            app.clear_selection_formats();
                            keep_open = false;
                        }
                        let col_has_data_bar =
                            app.document.schema.conditional_formats.iter().any(|r| {
                                r.enabled
                                    && r.field_id == address.field_id
                                    && matches!(
                                        r.kind,
                                        nestor_core::ConditionalRuleKind::DataBar { .. }
                                    )
                            });
                        if col_has_data_bar {
                            let is_ignored = app
                                .document
                                .cell_formats
                                .get(address)
                                .and_then(|f| f.ignore_data_bar)
                                .unwrap_or(false);
                            let lbl = if is_ignored {
                                &t.context_menu.restore_data_bar_cell
                            } else {
                                &t.context_menu.ignore_data_bar_cell
                            };
                            if menu_item(ui, MenuItem::new(lbl).icon(Icon::ConditionalFormat), pal)
                                .1
                            {
                                let next_val = if is_ignored { None } else { Some(true) };
                                app.apply_format_to_selection(|f| f.ignore_data_bar = next_val);
                                keep_open = false;
                            }
                        }
                        if menu_item(
                            ui,
                            MenuItem::new(&t.context_menu.col_config_popover)
                                .icon(Icon::ColumnGear),
                            pal,
                        )
                        .1
                        {
                            if let Some((tid, _)) = app.document.schema.find_field(address.field_id)
                            {
                                app.open_column_config_popover(tid, address.field_id, cm.pos);
                            }
                            keep_open = false;
                        }
                        menu_separator(ui, pal);
                        if menu_item(
                            ui,
                            MenuItem::new(&t.formulas.ctx_edit_cell_formula).icon(Icon::Fx),
                            pal,
                        )
                        .1
                        {
                            if let Some(rec) = app.document.record(address.record_id) {
                                app.start_formula_edit(
                                    FormulaTarget::Cell {
                                        address: *address,
                                        type_id: rec.type_id,
                                    },
                                    None,
                                );
                            }
                            keep_open = false;
                        }
                        let is_calc_cell = app
                            .document
                            .schema
                            .find_field(address.field_id)
                            .is_some_and(|(_, f)| f.is_calculated());
                        if is_calc_cell
                            && menu_item(
                                ui,
                                MenuItem::new(&t.formulas.ctx_set_cell_literal).icon(Icon::Pencil),
                                pal,
                            )
                            .1
                        {
                            app.edit_literal_override = true;
                            app.start_cell_edit(*address, EditMode::Editing, None);
                            keep_open = false;
                        }
                        if app.is_cell_overridden(*address)
                            && menu_item(
                                ui,
                                MenuItem::new(&t.formulas.ctx_restore_column_formula)
                                    .icon(Icon::Eraser),
                                pal,
                            )
                            .1
                        {
                            let lbl = t.formulas.op_clear_override.clone();
                            app.apply_op(
                                Operation::Data(DataOp::ClearCellOverride { address: *address }),
                                &lbl,
                            );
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
                        menu_section_label(
                            ui,
                            &fmt1(&t.context_menu.record_bar_title, block_name),
                            pal,
                        );
                        let is_sorted = app.view.sorts.contains_key(type_id);
                        if menu_item(
                            ui,
                            MenuItem::new(&t.context_menu.insert_above)
                                .icon(Icon::ArrowUp)
                                .enabled(!is_sorted)
                                .disabled_tip(&t.context_menu.sorted_insert_hint),
                            pal,
                        )
                        .1
                        {
                            app.insert_sibling_record(*record_id, false);
                            keep_open = false;
                        }
                        if menu_item(
                            ui,
                            MenuItem::new(&t.context_menu.insert_below)
                                .icon(Icon::ArrowDown)
                                .enabled(!is_sorted)
                                .disabled_tip(&t.context_menu.sorted_insert_hint),
                            pal,
                        )
                        .1
                        {
                            app.insert_sibling_record(*record_id, true);
                            keep_open = false;
                        }
                        if is_sorted
                            && menu_item(
                                ui,
                                MenuItem::new(&t.context_menu.insert_at_end).icon(Icon::ArrowDown),
                                pal,
                            )
                            .1
                        {
                            app.insert_sibling_record(*record_id, true);
                            keep_open = false;
                        }
                        let list_fields: Vec<(nestor_core::FieldId, String, nestor_core::TypeId)> =
                            app.document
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
                            let lbl = fmt1(&t.context_menu.insert_child, cname);
                            if menu_item(ui, MenuItem::new(&lbl).icon(Icon::ArrowNested), pal).1 {
                                app.insert_child_record(*record_id, cfid, ctid);
                                keep_open = false;
                            }
                        }

                        menu_separator(ui, pal);
                        menu_section_label(ui, &t.context_menu.sec_view, pal);
                        if menu_item(
                            ui,
                            MenuItem::new(&t.context_menu.select_record)
                                .icon(Icon::DashedRect)
                                .shortcut("Shift+Space"),
                            pal,
                        )
                        .1
                        {
                            app.select_record(*record_id, false, false);
                            keep_open = false;
                        }
                        if menu_item(
                            ui,
                            MenuItem::new(&t.clipboard.cut_btn)
                                .icon(Icon::Scissors)
                                .shortcut("Ctrl+X"),
                            pal,
                        )
                        .1
                        {
                            app.select_record(*record_id, false, false);
                            app.cut_selection();
                            keep_open = false;
                        }
                        if menu_item(
                            ui,
                            MenuItem::new(&t.context_menu.copy_record)
                                .icon(Icon::Copy)
                                .shortcut("Ctrl+C"),
                            pal,
                        )
                        .1
                        {
                            app.select_record(*record_id, false, false);
                            app.copy_selection();
                            keep_open = false;
                        }
                        if menu_item(
                            ui,
                            MenuItem::new(&t.context_menu.paste_in_record)
                                .icon(Icon::Paste)
                                .shortcut("Ctrl+V"),
                            pal,
                        )
                        .1
                        {
                            app.select_record(*record_id, false, false);
                            app.paste_from_clipboard();
                            keep_open = false;
                        }
                        if menu_item(
                            ui,
                            MenuItem::new(&t.context_menu.row_height).icon(Icon::ResizeVertical),
                            pal,
                        )
                        .1
                        {
                            let cur_h = LayoutMetrics::base_row_height(&app.view, *record_id);
                            app.dialog = Some(ActiveDialog::SetRowHeight {
                                record_id: *record_id,
                                height_text: cur_h.to_string(),
                            });
                            keep_open = false;
                        }
                        if menu_item(
                            ui,
                            MenuItem::new(&t.context_menu.fit_content).icon(Icon::FitContent),
                            pal,
                        )
                        .1
                        {
                            app.auto_fit_row_height(*record_id);
                            keep_open = false;
                        }
                        if menu_item(
                            ui,
                            MenuItem::new(&t.context_menu.hide_row).icon(Icon::EyeOff),
                            pal,
                        )
                        .1
                        {
                            app.hide_record(*record_id);
                            keep_open = false;
                        }
                        if app.view.has_hidden_records()
                            && menu_item(
                                ui,
                                MenuItem::new(&t.context_menu.unhide_rows).icon(Icon::Eye),
                                pal,
                            )
                            .1
                        {
                            app.unhide_all_records();
                            keep_open = false;
                        }

                        menu_separator(ui, pal);
                        menu_section_label(ui, &t.context_menu.sec_danger, pal);
                        let descendants = app.document.count_descendants(*record_id);
                        let del_label = if descendants > 0 {
                            fmt1(&t.context_menu.delete_with_children, descendants)
                        } else {
                            t.context_menu.delete_record.clone()
                        };
                        if menu_item(
                            ui,
                            MenuItem::new(&del_label)
                                .icon(Icon::Trash)
                                .shortcut("Ctrl+−")
                                .destructive(true),
                            pal,
                        )
                        .1
                        {
                            app.apply_op(
                                Operation::Data(DataOp::DeleteRecord {
                                    record_id: *record_id,
                                }),
                                &t.messages.op_delete_record,
                            );
                            keep_open = false;
                        }
                    }
                    ContextTarget::HeaderColumn { type_id, field_id } => {
                        if app.document.schema.find_field(*field_id).is_some() {
                            menu_section_label(ui, &t.context_menu.sec_clipboard, pal);
                            if menu_item(
                                ui,
                                MenuItem::new(&t.context_menu.select_column)
                                    .icon(Icon::DashedRect)
                                    .shortcut("Ctrl+Space"),
                                pal,
                            )
                            .1
                            {
                                app.select_column(*type_id, *field_id, false, false);
                                keep_open = false;
                            }
                            if menu_item(
                                ui,
                                MenuItem::new(&t.clipboard.cut_btn)
                                    .icon(Icon::Scissors)
                                    .shortcut("Ctrl+X"),
                                pal,
                            )
                            .1
                            {
                                app.select_column(*type_id, *field_id, false, false);
                                app.cut_selection();
                                keep_open = false;
                            }
                            if menu_item(
                                ui,
                                MenuItem::new(&t.context_menu.copy_column)
                                    .icon(Icon::Copy)
                                    .shortcut("Ctrl+C"),
                                pal,
                            )
                            .1
                            {
                                app.select_column(*type_id, *field_id, false, false);
                                app.copy_selection();
                                keep_open = false;
                            }
                            if menu_item(
                                ui,
                                MenuItem::new(&t.context_menu.paste_in_column)
                                    .icon(Icon::Paste)
                                    .shortcut("Ctrl+V"),
                                pal,
                            )
                            .1
                            {
                                app.select_column(*type_id, *field_id, false, false);
                                app.paste_from_clipboard();
                                keep_open = false;
                            }

                            menu_separator(ui, pal);
                            menu_section_label(ui, &t.context_menu.sec_format, pal);
                            if menu_item(
                                ui,
                                MenuItem::new(&t.context_menu.col_config_popover)
                                    .icon(Icon::ColumnGear),
                                pal,
                            )
                            .1
                            {
                                app.open_column_config_popover(*type_id, *field_id, cm.pos);
                                keep_open = false;
                            }
                            if menu_item(
                                ui,
                                MenuItem::new(&t.context_menu.interpret_column).icon(Icon::Check),
                                pal,
                            )
                            .1
                            {
                                app.interpret_column_type_and_format(*type_id, *field_id);
                                keep_open = false;
                            }
                            if menu_item(
                                ui,
                                MenuItem::new(&t.conditional.manage_rules)
                                    .icon(Icon::ConditionalFormat),
                                pal,
                            )
                            .1
                            {
                                app.open_cf_panel(Some(*field_id));
                                keep_open = false;
                            }
                            if menu_item(
                                ui,
                                MenuItem::new(&t.charts.ctx_configure_gantt).icon(Icon::ChartGantt),
                                pal,
                            )
                            .1
                            {
                                app.open_or_create_gantt_for_block(*type_id);
                                keep_open = false;
                            }
                            if menu_item(
                                ui,
                                MenuItem::new(&t.context_menu.clear_column_format)
                                    .icon(Icon::EraserBrush),
                                pal,
                            )
                            .1
                            {
                                app.select_column(*type_id, *field_id, false, false);
                                app.clear_selection_formats();
                                keep_open = false;
                            }
                            if menu_item(
                                ui,
                                MenuItem::new(&t.context_menu.totals_ellipsis).icon(Icon::Sigma),
                                pal,
                            )
                            .1
                            {
                                app.agg_popover = Some(crate::state::AggPopoverState {
                                    field_id: *field_id,
                                    anchor_pos: cm.pos,
                                    just_opened: true,
                                });
                                keep_open = false;
                            }

                            menu_separator(ui, pal);
                            menu_section_label(ui, &t.context_menu.sec_structure, pal);
                            if menu_item(
                                ui,
                                MenuItem::new(&t.formulas.ctx_edit_formula).icon(Icon::Fx),
                                pal,
                            )
                            .1
                            {
                                app.start_formula_edit(
                                    FormulaTarget::Column {
                                        type_id: *type_id,
                                        field_id: *field_id,
                                    },
                                    None,
                                );
                                keep_open = false;
                            }
                            let col_has_formula = app
                                .document
                                .schema
                                .find_field(*field_id)
                                .is_some_and(|(_, f)| f.is_calculated());
                            if col_has_formula {
                                let missing_n =
                                    *cm.missing_children_count.get_or_insert_with(|| {
                                        app.document.count_parents_without_child(*type_id)
                                    });
                                if missing_n > 0
                                    && menu_item(
                                        ui,
                                        MenuItem::new(&fmt1(
                                            &t.formulas.create_missing_children,
                                            missing_n,
                                        ))
                                        .icon(Icon::ArrowNested),
                                        pal,
                                    )
                                    .1
                                {
                                    app.create_missing_children_for_type(*type_id);
                                    keep_open = false;
                                }
                                if menu_item(
                                    ui,
                                    MenuItem::new(&t.formulas.ctx_remove_formula)
                                        .icon(Icon::Eraser),
                                    pal,
                                )
                                .1
                                {
                                    app.request_remove_column_formula(*type_id, *field_id);
                                    keep_open = false;
                                }
                            }
                            if menu_item(
                                ui,
                                MenuItem::new(&t.formulas.ctx_duplicate_column).icon(Icon::Copy),
                                pal,
                            )
                            .1
                            {
                                app.duplicate_column(*type_id, *field_id);
                                keep_open = false;
                            }
                            if menu_item(
                                ui,
                                MenuItem::new(&t.context_menu.rename_column)
                                    .icon(Icon::Pencil)
                                    .shortcut("F2"),
                                pal,
                            )
                            .1
                            {
                                app.start_rename_column_inline(*type_id, *field_id);
                                keep_open = false;
                            }
                            if menu_item(
                                ui,
                                MenuItem::new(&t.context_menu.add_column)
                                    .icon(Icon::ColumnPlus)
                                    .shortcut("Ctrl++"),
                                pal,
                            )
                            .1
                            {
                                let idx = app
                                    .document
                                    .schema
                                    .type_def(*type_id)
                                    .and_then(|td| td.fields.iter().position(|f| f.id == *field_id))
                                    .map(|p| p + 1)
                                    .unwrap_or(0);
                                app.start_insert_column_inline(*type_id, idx);
                                keep_open = false;
                            }
                            if menu_item(
                                ui,
                                MenuItem::new(&t.context_menu.group_columns)
                                    .icon(Icon::GroupCols)
                                    .shortcut("Alt+Shift+→"),
                                pal,
                            )
                            .1
                            {
                                app.group_selected_columns();
                                keep_open = false;
                            }
                            if menu_item(
                                ui,
                                MenuItem::new(&t.context_menu.ungroup_columns)
                                    .icon(Icon::UngroupCols)
                                    .shortcut("Alt+Shift+←"),
                                pal,
                            )
                            .1
                            {
                                app.ungroup_selected_columns();
                                keep_open = false;
                            }

                            menu_separator(ui, pal);
                            menu_section_label(ui, &t.context_menu.sec_danger, pal);
                            if menu_item(
                                ui,
                                MenuItem::new(&t.context_menu.remove_column_ellipsis)
                                    .icon(Icon::Trash)
                                    .shortcut("Ctrl+−")
                                    .destructive(true),
                                pal,
                            )
                            .1
                            {
                                app.delete_columns_with_toast(vec![(*type_id, *field_id)]);
                                keep_open = false;
                            }
                        }
                    }
                    ContextTarget::HeaderBlock {
                        type_id,
                        collection_field,
                    } => {
                        menu_section_label(ui, &t.context_menu.sec_structure, pal);
                        if menu_item(
                            ui,
                            MenuItem::new(&t.context_menu.add_column).icon(Icon::ColumnPlus),
                            pal,
                        )
                        .1
                        {
                            let idx = app
                                .document
                                .schema
                                .type_def(*type_id)
                                .map(|td| td.fields.len())
                                .unwrap_or(0);
                            app.start_insert_column_inline(*type_id, idx);
                            keep_open = false;
                        }
                        if menu_item(
                            ui,
                            MenuItem::new(&t.context_menu.add_child_collection)
                                .icon(Icon::BlocksPlus),
                            pal,
                        )
                        .1
                        {
                            app.start_insert_collection_inline(*type_id);
                            keep_open = false;
                        }
                        if menu_item(
                            ui,
                            MenuItem::new(&t.context_menu.rename_block)
                                .icon(Icon::Pencil)
                                .shortcut("F2"),
                            pal,
                        )
                        .1
                        {
                            app.start_rename_block_inline(*type_id);
                            keep_open = false;
                        }
                        if *type_id == app.document.schema.root_type
                            && menu_item(
                                ui,
                                MenuItem::new(&t.context_menu.insert_new_root).icon(Icon::Plus),
                                pal,
                            )
                            .1
                        {
                            app.insert_root_record();
                            keep_open = false;
                        }

                        menu_separator(ui, pal);
                        menu_section_label(ui, &t.context_menu.sec_view, pal);
                        if menu_item(
                            ui,
                            MenuItem::new(&t.charts.ctx_configure_gantt).icon(Icon::ChartGantt),
                            pal,
                        )
                        .1
                        {
                            app.open_or_create_gantt_for_block(*type_id);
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
                                let ic = if collapsed {
                                    Icon::ExpandAll
                                } else {
                                    Icon::CollapseAll
                                };
                                if menu_item(ui, MenuItem::new(lbl).icon(ic), pal).1 {
                                    if collapsed {
                                        app.view.collapsed_blocks.remove(cfid);
                                    } else {
                                        app.view.collapsed_blocks.insert(*cfid);
                                    }
                                    app.rebuild_view_and_layout();
                                    keep_open = false;
                                }
                            }
                            if menu_item(
                                ui,
                                MenuItem::new(&t.context_menu.collapse_others)
                                    .icon(Icon::CollapseAll),
                                pal,
                            )
                            .1
                            {
                                app.collapse_other_blocks(*type_id);
                                keep_open = false;
                            }
                            let sibling_count = app
                                .document
                                .schema
                                .parent_of_type(*type_id)
                                .and_then(|(ptid, _)| app.document.schema.type_def(ptid))
                                .map(|ptd| ptd.list_fields().count())
                                .unwrap_or(0);
                            if sibling_count > 1 {
                                if menu_item(
                                    ui,
                                    MenuItem::new(&t.context_menu.move_block_left)
                                        .icon(Icon::ArrowUp),
                                    pal,
                                )
                                .1
                                {
                                    app.move_block_sibling(*type_id, -1);
                                    keep_open = false;
                                }
                                if menu_item(
                                    ui,
                                    MenuItem::new(&t.context_menu.move_block_right)
                                        .icon(Icon::ArrowDown),
                                    pal,
                                )
                                .1
                                {
                                    app.move_block_sibling(*type_id, 1);
                                    keep_open = false;
                                }
                            }
                        }
                        if !app.document.schema.groups_for_type(*type_id).is_empty()
                            && menu_item(
                                ui,
                                MenuItem::new(&t.context_menu.ungroup_all_block)
                                    .icon(Icon::UngroupCols),
                                pal,
                            )
                            .1
                        {
                            app.ungroup_all_in_block(*type_id);
                            keep_open = false;
                        }

                        if *type_id != app.document.schema.root_type {
                            menu_separator(ui, pal);
                            menu_section_label(ui, &t.context_menu.sec_danger, pal);
                            if menu_item(
                                ui,
                                MenuItem::new(&t.context_menu.remove_block)
                                    .icon(Icon::Trash)
                                    .destructive(true),
                                pal,
                            )
                            .1
                            {
                                app.delete_block_with_toast(*type_id);
                                keep_open = false;
                            }
                        }
                    }
                }
            });
        });
    cm.nav.end_frame();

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

pub(super) const THEME_COLOR_RGBS: [[[u8; 3]; 10]; 6] = [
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

pub(super) const STANDARD_COLOR_RGBS: [[u8; 3]; 10] = [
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
