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

/// Popover ancorado de configuração da coluna (tipo, formato rápido, decimais, alinhamento, lista de opções — R49 / R105).
pub(super) fn draw_column_config_popover(ctx: &egui::Context, app: &mut EditorApp, pal: &Palette) {
    let t = app.t();
    let Some(mut st) = app.col_config_popover.take() else {
        return;
    };
    let Some((_, fdef)) = app.document.schema.find_field(st.field_id) else {
        return;
    };
    let current_kind = fdef.scalar_kind().unwrap_or(ScalarKind::Text);
    let col_fmt = fdef.format.clone();
    let list_opts = fdef.list_options.clone();
    let col_name = fdef.name.clone();
    let cur_unique_policy = fdef.unique_policy;
    let cur_unique_scope = fdef.unique_scope;

    let mut keep_open = true;
    let anchor = clamp_menu_pos(ctx, st.anchor_pos, 310.0, 380.0);
    let resp = egui::Area::new(egui::Id::new("col_config_popover_area"))
        .order(egui::Order::Foreground)
        .fixed_pos(anchor)
        .show(ctx, |ui| {
            menu_surface_frame(pal).show(ui, |ui| {
                ui.set_width(300.0);
                menu_section_label(ui, &format!("{}: {col_name}", t.dialogs.col_cfg_title), pal);

                ui.label(egui::RichText::new(&t.dialogs.col_cfg_type).size(pal.fonts.small));
                ui.horizontal(|ui| {
                    for sk in [
                        ScalarKind::Text,
                        ScalarKind::Number,
                        ScalarKind::Date,
                        ScalarKind::Boolean,
                    ] {
                        if ui
                            .selectable_label(current_kind == sk, app.scalar_kind_label(sk))
                            .clicked()
                            && sk != current_kind
                        {
                            let lbl = t.messages.op_change_col_type.clone();
                            app.pending_auto_infer_columns.remove(&st.field_id);
                            app.apply_op(
                                Operation::Schema(SchemaOp::ChangeFieldKind {
                                    type_id: st.type_id,
                                    field_id: st.field_id,
                                    new_kind: FieldKind::Scalar(sk),
                                    default_year: NaiveDate::current_system_year(),
                                }),
                                &lbl,
                            );
                        }
                    }
                });
                if secondary_button(ui, &t.context_menu.interpret_column, pal).clicked() {
                    app.interpret_column_type_and_format(st.type_id, st.field_id);
                    keep_open = false;
                }

                menu_separator(ui, pal);
                ui.label(egui::RichText::new(&t.dialogs.col_cfg_align).size(pal.fonts.small));
                ui.horizontal(|ui| {
                    for (al, lbl) in [
                        (Alignment::Left, t.dialogs.align_short_left.as_str()),
                        (Alignment::Center, t.dialogs.align_short_center.as_str()),
                        (Alignment::Right, t.dialogs.align_short_right.as_str()),
                    ] {
                        let active = col_fmt.alignment == Some(al);
                        if ui.selectable_label(active, lbl).clicked() {
                            app.select_column(st.type_id, st.field_id, false, false);
                            app.apply_format_to_selection(|f| f.alignment = Some(al));
                        }
                    }
                });

                menu_separator(ui, pal);
                ui.label(egui::RichText::new(&t.dialogs.col_cfg_format).size(pal.fonts.small));
                ui.horizontal_wrapped(|ui| {
                    let presets: Vec<(&str, NumberFormat)> = vec![
                        (&t.ribbon.fmt_general, NumberFormat::General),
                        (&t.ribbon.fmt_integer, NumberFormat::Integer),
                        (&t.ribbon.fmt_decimal, NumberFormat::Decimal(2)),
                        (
                            &t.ribbon.currency_symbol,
                            NumberFormat::currency(&t.ribbon.currency_symbol, 2),
                        ),
                        (&t.ribbon.pct_btn, NumberFormat::Percent { decimals: 2 }),
                    ];
                    for (lbl, nf) in presets {
                        let on = col_fmt.number_format.as_ref() == Some(&nf);
                        if ui.selectable_label(on, lbl).clicked() {
                            app.select_column(st.type_id, st.field_id, false, false);
                            app.apply_number_format_to_selection(nf);
                        }
                    }
                });

                // Opções da lista (R105)
                menu_separator(ui, pal);
                ui.label(
                    egui::RichText::new(&t.dialogs.col_cfg_list_options).size(pal.fonts.small),
                );
                let mut next_opts = list_opts;
                let mut opts_changed = false;
                let mut remove_idx = None;
                for (idx, opt) in next_opts.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        let col32 = opt
                            .color
                            .map(EditorApp::to_color32)
                            .unwrap_or(pal.accent_soft);
                        let (sr, sresp) =
                            ui.allocate_exact_size(egui::vec2(16.0, 16.0), egui::Sense::click());
                        ui.painter()
                            .rect_filled(sr, egui::CornerRadius::same(3), col32);
                        if sresp.clicked() {
                            // Alterna cor padrão de destaque ao clicar no chip
                            let palette_cycle = [
                                Some(ColorRgba::new(33, 115, 70, 255)),
                                Some(ColorRgba::new(68, 114, 196, 255)),
                                Some(ColorRgba::new(237, 125, 49, 255)),
                                Some(ColorRgba::new(196, 43, 28, 255)),
                                None,
                            ];
                            let cur_i = palette_cycle
                                .iter()
                                .position(|c| *c == opt.color)
                                .unwrap_or(0);
                            opt.color = palette_cycle[(cur_i + 1) % palette_cycle.len()];
                            opts_changed = true;
                        }
                        ui.label(&opt.value);
                        if ui.small_button("×").clicked() {
                            remove_idx = Some(idx);
                        }
                    });
                }
                if let Some(ri) = remove_idx {
                    next_opts.remove(ri);
                    opts_changed = true;
                }
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut st.new_option_text)
                            .desired_width(190.0)
                            .hint_text(&t.dialogs.col_cfg_add_option_hint),
                    );
                    if secondary_button(ui, &t.dialogs.col_cfg_add_option_btn, pal).clicked()
                        && !st.new_option_text.trim().is_empty()
                    {
                        next_opts.push(ListOption {
                            value: st.new_option_text.trim().to_string(),
                            color: Some(ColorRgba::new(33, 115, 70, 255)),
                        });
                        st.new_option_text.clear();
                        opts_changed = true;
                    }
                });
                if opts_changed {
                    app.set_field_list_options(st.type_id, st.field_id, next_opts);
                }

                // Unicidade (I32 / I65 / E30)
                menu_separator(ui, pal);
                ui.label(egui::RichText::new(&t.dialogs.col_cfg_unique).size(pal.fonts.small));
                ui.horizontal(|ui| {
                    for (pol, lbl) in [
                        (
                            nestor_core::UniquePolicy::None,
                            &t.dialogs.col_cfg_unique_none,
                        ),
                        (
                            nestor_core::UniquePolicy::Warn,
                            &t.dialogs.col_cfg_unique_warn,
                        ),
                        (
                            nestor_core::UniquePolicy::Enforce,
                            &t.dialogs.col_cfg_unique_enforce,
                        ),
                    ] {
                        if ui.selectable_label(cur_unique_policy == pol, lbl).clicked()
                            && cur_unique_policy != pol
                        {
                            app.set_field_uniqueness(
                                st.type_id,
                                st.field_id,
                                pol,
                                cur_unique_scope,
                            );
                        }
                    }
                });
                if cur_unique_policy != nestor_core::UniquePolicy::None {
                    ui.horizontal(|ui| {
                        for (sc, lbl) in [
                            (
                                nestor_core::UniqueScope::Block,
                                &t.dialogs.col_cfg_unique_scope_block,
                            ),
                            (
                                nestor_core::UniqueScope::WithinParent,
                                &t.dialogs.col_cfg_unique_scope_parent,
                            ),
                        ] {
                            if ui.selectable_label(cur_unique_scope == sc, lbl).clicked()
                                && cur_unique_scope != sc
                            {
                                app.set_field_uniqueness(
                                    st.type_id,
                                    st.field_id,
                                    cur_unique_policy,
                                    sc,
                                );
                            }
                        }
                    });
                }

                menu_separator(ui, pal);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if primary_green_button(ui, &t.dialogs.close_btn, pal).clicked() {
                        keep_open = false;
                    }
                });
            });
        });

    if st.just_opened {
        st.just_opened = false;
    } else if ctx.input(|i| i.key_pressed(egui::Key::Escape))
        || (ctx.input(|i| i.pointer.any_pressed())
            && !resp
                .response
                .rect
                .contains(ctx.input(|i| i.pointer.interact_pos().unwrap_or(egui::Pos2::ZERO))))
    {
        keep_open = false;
    }

    if keep_open {
        app.col_config_popover = Some(st);
    }
}

/// Popover ancorado de formato personalizado estilo Excel (R107–R110).
pub(super) fn draw_custom_format_popover(ctx: &egui::Context, app: &mut EditorApp, pal: &Palette) {
    let t = app.t();
    let Some(mut st) = app.custom_format_popover.take() else {
        return;
    };
    let loc = app.number_locale();
    let active_val = match app.active_target {
        Some(GridTarget::Cell(addr)) => app.view_cache.eval_cell_as_value(&app.document, addr),
        _ => Value::Number(Decimal::parse_canonical("1234.56").unwrap()),
    };

    let mut keep_open = true;
    let anchor = clamp_menu_pos(ctx, st.anchor_pos, 370.0, 420.0);
    let resp = egui::Area::new(egui::Id::new("custom_format_popover_area"))
        .order(egui::Order::Foreground)
        .fixed_pos(anchor)
        .show(ctx, |ui| {
            menu_surface_frame(pal).show(ui, |ui| {
                ui.set_width(356.0);
                menu_section_label(ui, &t.dialogs.custom_fmt_title, pal);

                ui.label(
                    egui::RichText::new(&t.dialogs.custom_fmt_code_label).size(pal.fonts.small),
                );
                let edit_resp = ui.add(
                    egui::TextEdit::singleline(&mut st.code_buffer)
                        .desired_width(346.0)
                        .font(pal.fonts.mono_font()),
                );
                if edit_resp.changed() {
                    st.error_msg = None;
                }

                let canonical = localized_to_canonical(&st.code_buffer, loc);
                let validation = validate_custom_format(&canonical);
                if let Err(err) = &validation {
                    ui.label(
                        egui::RichText::new(err.message_for_locale(app.locale))
                            .size(pal.fonts.small)
                            .color(pal.invalid_fg),
                    );
                } else {
                    let prev = apply_custom_format(&active_val, &canonical, loc);
                    ui.label(
                        egui::RichText::new(fmt1(&t.dialogs.custom_fmt_preview_active, &prev.text))
                            .size(pal.fonts.body)
                            .color(
                                prev.color_override
                                    .map(EditorApp::to_color32)
                                    .unwrap_or(pal.text_accent),
                            )
                            .strong(),
                    );
                    let pos_ex = apply_custom_format(
                        &Value::Number(Decimal::parse_canonical("1234.5").unwrap()),
                        &canonical,
                        loc,
                    );
                    let neg_ex = apply_custom_format(
                        &Value::Number(Decimal::parse_canonical("-42.1").unwrap()),
                        &canonical,
                        loc,
                    );
                    let zero_ex =
                        apply_custom_format(&Value::Number(Decimal::ZERO), &canonical, loc);
                    let txt_ex =
                        apply_custom_format(&Value::Text(t.app.kind_text.clone()), &canonical, loc);
                    ui.label(
                        egui::RichText::new(format!(
                            "+: {}  |  −: {}  |  0: {}  |  Aa: {}",
                            pos_ex.text, neg_ex.text, zero_ex.text, txt_ex.text
                        ))
                        .size(pal.fonts.small)
                        .color(pal.text_muted),
                    );
                }

                menu_separator(ui, pal);
                ui.label(egui::RichText::new(&t.dialogs.custom_fmt_examples).size(pal.fonts.small));
                let currency_sample = format!(
                    "\"{}\" #,##0.00;[Red](#,##0.00);\"—\";@",
                    t.ribbon.currency_symbol
                );
                let samples = [
                    currency_sample.as_str(),
                    "#,##0.00;[Red]-#,##0.00",
                    "0.00%",
                    "dd/mm/yyyy",
                    "\"Nº \"0000",
                ];
                for s in samples {
                    let shown = nestor_format::canonical_to_localized(s, loc);
                    if ui.small_button(&shown).clicked() {
                        st.code_buffer = shown;
                        st.error_msg = None;
                    }
                }

                menu_separator(ui, pal);
                ui.label(
                    egui::RichText::new(&t.dialogs.custom_fmt_save_name_label)
                        .size(pal.fonts.small),
                );
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut st.save_name_buffer).desired_width(220.0),
                    );
                    if ui
                        .add_enabled(
                            validation.is_ok() && !st.save_name_buffer.trim().is_empty(),
                            egui::Button::new(&t.dialogs.custom_fmt_save_btn),
                        )
                        .clicked()
                    {
                        app.save_custom_format(
                            st.save_name_buffer.trim().to_string(),
                            canonical.clone(),
                        );
                        st.save_name_buffer.clear();
                    }
                });

                menu_separator(ui, pal);
                let (cancel, ok) = menu_footer_ok_cancel(
                    ui,
                    &t.dialogs.cancel_btn,
                    &t.dialogs.custom_fmt_apply_btn,
                    pal,
                );
                if cancel {
                    keep_open = false;
                }
                if ok && validation.is_ok() {
                    app.apply_custom_format_to_selection(canonical);
                    keep_open = false;
                }
            });
        });

    if st.just_opened {
        st.just_opened = false;
    } else if ctx.input(|i| i.key_pressed(egui::Key::Escape))
        || (ctx.input(|i| i.pointer.any_pressed())
            && !resp
                .response
                .rect
                .contains(ctx.input(|i| i.pointer.interact_pos().unwrap_or(egui::Pos2::ZERO))))
    {
        keep_open = false;
    }

    if keep_open {
        app.custom_format_popover = Some(st);
    }
}

pub(super) fn draw_active_dialog(ctx: &egui::Context, app: &mut EditorApp, pal: &Palette) {
    let t = app.t();
    let Some(mut dlg) = app.dialog.take() else {
        return;
    };
    let mut keep = true;

    match &mut dlg {
        ActiveDialog::JsonImportPreview {
            path,
            bytes,
            preview,
            skip_scalar_arrays,
            as_new_sheet,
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
                            ui.horizontal(|ui| {
                                let (r, _) = ui.allocate_exact_size(
                                    egui::vec2(13.0, 13.0),
                                    egui::Sense::hover(),
                                );
                                draw_icon(ui.painter(), r, Icon::Warning, pal.invalid_fg);
                                ui.label(c);
                            });
                        }
                    }
                    if !preview.scalar_array_warnings.is_empty() {
                        ui.separator();
                        ui.strong(&t.dialogs.json_scalar_arrays);
                        for w in &preview.scalar_array_warnings {
                            ui.horizontal(|ui| {
                                let (r, _) = ui.allocate_exact_size(
                                    egui::vec2(13.0, 13.0),
                                    egui::Sense::hover(),
                                );
                                draw_icon(ui.painter(), r, Icon::Info, pal.text_muted);
                                ui.label(w);
                            });
                        }
                        ui.checkbox(skip_scalar_arrays, &t.dialogs.json_skip_scalar_arrays);
                    }
                    ui.separator();
                    ui.checkbox(as_new_sheet, &t.tabs.dest_new_sheet);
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
                app.confirm_json_import(
                    path.clone(),
                    bytes.clone(),
                    *skip_scalar_arrays,
                    *as_new_sheet,
                );
            }
        }
        ActiveDialog::CsvImportPreview {
            path,
            bytes,
            preview,
            delimiter,
            as_new_sheet,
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
                    ui.checkbox(as_new_sheet, &t.tabs.dest_new_sheet);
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
                app.confirm_csv_import(path.clone(), bytes.clone(), *delimiter, *as_new_sheet);
            }
        }
        ActiveDialog::EdaImportSheetPick {
            path,
            sheets,
            selected_sheet,
            as_new_sheet,
        } => {
            let mut do_import = false;
            egui::Window::new(&t.excel.imp_eda_blocks)
                .collapsible(false)
                .show(ctx, |ui| {
                    ui.label(fmt1(&t.dialogs.file_label, path.display()));
                    ui.label(&t.tabs.source_sheet_label);
                    for (sid, sname) in sheets.iter() {
                        ui.radio_value(selected_sheet, *sid, sname);
                    }
                    ui.separator();
                    ui.checkbox(as_new_sheet, &t.tabs.dest_new_sheet);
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
                app.confirm_eda_sheet_import(path.clone(), *selected_sheet, *as_new_sheet);
            }
        }
        ActiveDialog::CsvExportPick {
            selected_type,
            delimiter,
            only_visible,
        } => {
            let mut do_export = false;
            let show_sheet_prefix = app.sheets.len() > 1;
            let sheet_prefix = app.active_sheet_name().to_string();
            egui::Window::new(&t.dialogs.csv_export_title)
                .collapsible(false)
                .show(ctx, |ui| {
                    ui.label(&t.dialogs.csv_export_desc);
                    for (tid, _) in app.document.schema.preorder_types() {
                        let block_path = app.document.schema.block_path(tid).join(" › ");
                        let path_lbl = if show_sheet_prefix {
                            format!("{sheet_prefix} › {block_path}")
                        } else {
                            block_path
                        };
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
        ActiveDialog::PasteValidationConflict {
            source,
            target_selection,
            mode,
            issues,
            valid_count,
        } => {
            let mut paste_valid = false;
            egui::Window::new(&t.clipboard.conflict_title)
                .collapsible(false)
                .resizable(true)
                .default_width(420.0)
                .show(ctx, |ui| {
                    ui.label(fmt1(&t.clipboard.conflict_intro, issues.len()));
                    ui.add_space(6.0);
                    egui::ScrollArea::vertical()
                        .max_height(210.0)
                        .show(ui, |ui| {
                            for issue in issues.iter().take(100) {
                                let kind_lbl = app.scalar_kind_label(issue.expected_kind);
                                ui.label(format!(
                                    "• {} — \"{}\" → {}",
                                    issue.column_name, issue.raw_value, kind_lbl
                                ));
                            }
                        });
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        let valid_lbl = fmt1(&t.clipboard.conflict_paste_valid, *valid_count);
                        if *valid_count > 0 && primary_green_button(ui, &valid_lbl, pal).clicked() {
                            paste_valid = true;
                            keep = false;
                        }
                        if secondary_button(ui, &t.dialogs.cancel_btn, pal).clicked() {
                            keep = false;
                        }
                    });
                });
            if paste_valid {
                app.confirm_paste_valid_only((**source).clone(), target_selection.clone(), *mode);
            }
        }
        ActiveDialog::RecoveryPrompt { path } => {
            egui::Window::new(&t.dialogs.recovery_title)
                .collapsible(false)
                .resizable(false)
                .show(ctx, |ui| {
                    ui.label(&t.dialogs.recovery_prompt);
                    ui.horizontal(|ui| {
                        if ui.button(&t.dialogs.restore_btn).clicked() {
                            if let Ok(Some((rwb, rviews))) = app.store.load_recovery(path) {
                                app.install_workbook(rwb, rviews);
                                app.status_message = t.messages.session_recovered.clone();
                            }
                            keep = false;
                        }
                        if ui.button(&t.dialogs.discard_recovery_btn).clicked() {
                            if let Err(err) = app.store.clear_recovery(path) {
                                app.error_banner = Some(app.format_store_error(&err));
                            }
                            keep = false;
                        }
                    });
                });
        }
        ActiveDialog::StaleLockPrompt { path, detail, pid } => {
            let path_cloned = path.clone();
            let detail_cloned = detail.clone();
            let pid_val = *pid;
            egui::Window::new(&t.dialogs.stale_lock_title)
                .collapsible(false)
                .resizable(false)
                .show(ctx, |ui| {
                    ui.label(fmt2(&t.dialogs.stale_lock_prompt, &detail_cloned, pid_val));
                    ui.horizontal(|ui| {
                        if ui.button(&t.dialogs.take_lock_btn).clicked() {
                            app.open_path_replacing_stale_lock(path_cloned);
                            keep = false;
                        }
                        if ui.button(&t.dialogs.cancel_btn).clicked() {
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
                        let default_h = app.layout.default_row_height();
                        if ui
                            .button(fmt1(&t.dialogs.default_height_btn, default_h))
                            .clicked()
                        {
                            app.set_row_height(*record_id, default_h);
                            keep = false;
                        }
                        if ui.button(&t.dialogs.cancel_btn).clicked() {
                            keep = false;
                        }
                    });
                });
        }
        ActiveDialog::DashboardBrowserSettings {
            detected,
            custom_path,
            custom_app_mode,
        } => {
            use nestor_dashboard::DashboardBrowserPref;
            let mut open = true;
            let mut changed = false;
            let mut cur_pref = app.prefs.dashboard_browser.clone();
            egui::Window::new(&t.dashboard.browser_dialog_title)
                .id(egui::Id::new("dashboard_browser_settings_win"))
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .default_width(420.0)
                .show(ctx, |ui| {
                    ui.label(&t.dashboard.browser_dialog_desc);
                    ui.add_space(6.0);

                    let is_auto = matches!(cur_pref, DashboardBrowserPref::Auto);
                    if ui.radio(is_auto, &t.dashboard.browser_opt_auto).clicked() {
                        cur_pref = DashboardBrowserPref::Auto;
                        changed = true;
                    }
                    ui.horizontal(|ui| {
                        ui.add_space(22.0);
                        ui.label(
                            egui::RichText::new(&t.dashboard.browser_opt_auto_hint)
                                .size(pal.fonts.small)
                                .color(pal.text_muted),
                        );
                    });

                    let is_sys = matches!(cur_pref, DashboardBrowserPref::SystemDefault);
                    if ui.radio(is_sys, &t.dashboard.browser_opt_system).clicked() {
                        cur_pref = DashboardBrowserPref::SystemDefault;
                        changed = true;
                    }

                    ui.separator();
                    ui.label(
                        egui::RichText::new(&t.dashboard.browser_opt_detected_section)
                            .size(pal.fonts.small)
                            .strong()
                            .color(pal.text_muted),
                    );
                    if detected.is_empty() {
                        ui.label(
                            egui::RichText::new(&t.dashboard.browser_opt_none_detected)
                                .size(pal.fonts.small)
                                .color(pal.text_muted),
                        );
                    } else {
                        for b in detected.iter() {
                            let selected = matches!(
                                &cur_pref,
                                DashboardBrowserPref::Detected { id } if id == &b.id
                            );
                            if ui.radio(selected, &b.display_name).clicked() {
                                cur_pref = DashboardBrowserPref::Detected { id: b.id.clone() };
                                changed = true;
                            }
                        }
                    }

                    ui.separator();
                    let is_custom = matches!(cur_pref, DashboardBrowserPref::Custom { .. });
                    if ui
                        .radio(is_custom, &t.dashboard.browser_opt_custom)
                        .clicked()
                    {
                        cur_pref = DashboardBrowserPref::Custom {
                            path: std::path::PathBuf::from(custom_path.trim()),
                            app_mode: *custom_app_mode,
                        };
                        changed = true;
                    }
                    ui.horizontal(|ui| {
                        ui.add_space(22.0);
                        let resp = ui.add(
                            egui::TextEdit::singleline(custom_path)
                                .desired_width(260.0)
                                .hint_text(&t.dashboard.browser_custom_path_hint),
                        );
                        if resp.changed() && matches!(cur_pref, DashboardBrowserPref::Custom { .. })
                        {
                            cur_pref = DashboardBrowserPref::Custom {
                                path: std::path::PathBuf::from(custom_path.trim()),
                                app_mode: *custom_app_mode,
                            };
                            changed = true;
                        }
                        if ui.button(&t.dashboard.browser_custom_browse).clicked() {
                            if let Some(picked) = app.new_file_dialog().pick_file() {
                                *custom_path = picked.display().to_string();
                                cur_pref = DashboardBrowserPref::Custom {
                                    path: picked,
                                    app_mode: *custom_app_mode,
                                };
                                changed = true;
                            }
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.add_space(22.0);
                        if ui
                            .checkbox(custom_app_mode, &t.dashboard.browser_custom_app_mode)
                            .changed()
                            && matches!(cur_pref, DashboardBrowserPref::Custom { .. })
                        {
                            cur_pref = DashboardBrowserPref::Custom {
                                path: std::path::PathBuf::from(custom_path.trim()),
                                app_mode: *custom_app_mode,
                            };
                            changed = true;
                        }
                    });

                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button(&t.status_bar.close).clicked() {
                            keep = false;
                        }
                    });
                });
            if changed {
                app.prefs.dashboard_browser = cur_pref;
                app.save_prefs();
            }
            if !open {
                keep = false;
            }
        }
        ActiveDialog::DashboardLaunchFallback {
            url,
            reason,
            copied,
        } => {
            let mut stop_server = false;
            egui::Window::new(&t.dashboard.fallback_title)
                .id(egui::Id::new("dashboard_launch_fallback_win"))
                .collapsible(false)
                .resizable(false)
                .default_width(480.0)
                .show(ctx, |ui| {
                    let desc = match reason {
                        Some(detail) => fmt1(&t.dashboard.fallback_launch_desc, detail),
                        None => t.dashboard.fallback_timeout_desc.clone(),
                    };
                    ui.label(desc);
                    ui.add_space(6.0);
                    let mut readonly_url = url.clone();
                    ui.add(
                        egui::TextEdit::singleline(&mut readonly_url)
                            .desired_width(450.0)
                            .interactive(true),
                    );
                    if *copied {
                        ui.label(
                            egui::RichText::new(&t.dashboard.fallback_copied_msg)
                                .size(pal.fonts.small)
                                .color(pal.accent),
                        );
                    }
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if primary_green_button(ui, &t.dashboard.fallback_copy_btn, pal).clicked() {
                            app.pending_os_clipboard_text = Some(url.clone());
                            *copied = true;
                        }
                        if secondary_button(ui, &t.dashboard.fallback_stop_btn, pal).clicked() {
                            stop_server = true;
                            keep = false;
                        }
                    });
                });
            if stop_server {
                app.close_dashboard_session();
            }
        }
    }

    let _ = (MAX_IMPORT_BYTES, RecordSubtree::new_empty);

    if keep {
        app.dialog = Some(dlg);
    }
}

pub(super) fn draw_import_history_window(ctx: &egui::Context, app: &mut EditorApp, pal: &Palette) {
    if !app.show_import_history {
        return;
    }
    let t = app.t();
    let mut open = true;
    let hist_title = t.excel.history_title.clone();
    egui::Window::new(hist_title)
        .id(egui::Id::new("import_history_viewer_win"))
        .open(&mut open)
        .resizable(true)
        .default_size([720.0, 380.0])
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                if secondary_button(ui, &t.excel.open_backups_folder, pal).clicked() {
                    let bdir = app.backup_folder_path();
                    let _ = std::fs::create_dir_all(&bdir);
                    #[cfg(target_os = "windows")]
                    let _ = std::process::Command::new("explorer").arg(&bdir).spawn();
                    #[cfg(target_os = "macos")]
                    let _ = std::process::Command::new("open").arg(&bdir).spawn();
                    #[cfg(all(unix, not(target_os = "macos")))]
                    let _ = std::process::Command::new("xdg-open").arg(&bdir).spawn();
                }
                ui.checkbox(
                    &mut app.prefs.auto_backup_on_import,
                    &t.excel.auto_backup_check,
                );
                ui.add(
                    egui::TextEdit::singleline(&mut app.import_history_filter)
                        .desired_width(140.0)
                        .hint_text(&t.excel.history_filter_hint),
                );
            });
            ui.separator();
            let filter_q = app.import_history_filter.trim().to_lowercase();
            egui::ScrollArea::both().show(ui, |ui| {
                egui::Grid::new("import_hist_grid")
                    .num_columns(7)
                    .striped(true)
                    .spacing([12.0, 6.0])
                    .show(ui, |ui| {
                        ui.strong(&t.excel.history_col_file);
                        ui.strong(&t.excel.history_col_mode);
                        ui.strong(&t.excel.history_col_blocks);
                        ui.strong(&t.excel.history_col_new);
                        ui.strong(&t.excel.history_col_updated);
                        ui.strong(&t.excel.history_col_deleted);
                        ui.strong(&t.excel.history_col_backup);
                        ui.end_row();
                        for entry in &app.workbook_import_history {
                            let mode_label = localized_import_history_mode(&entry.mode, &t.excel);
                            if !filter_q.is_empty()
                                && !entry.source_file.to_lowercase().contains(&filter_q)
                                && !entry.mode.to_lowercase().contains(&filter_q)
                                && !mode_label.to_lowercase().contains(&filter_q)
                            {
                                continue;
                            }
                            ui.label(&entry.source_file);
                            ui.label(mode_label);
                            ui.label(entry.target_blocks.join(", "));
                            ui.label(entry.inserted.to_string());
                            ui.label(entry.updated.to_string());
                            ui.label(entry.deleted.to_string());
                            ui.label(entry.backup_file.as_deref().unwrap_or("-"));
                            ui.end_row();
                        }
                    });
            });
        });
    if !open {
        app.show_import_history = false;
    }
}
