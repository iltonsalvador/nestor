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

pub(super) fn draw_filter_popover(ctx: &egui::Context, app: &mut EditorApp, pal: &Palette) {
    let t = app.t();
    let Some(mut st) = app.filter_popover.take() else {
        return;
    };
    let mut keep_open = true;
    let mut apply_filter = false;
    let mut sort_to_apply: Option<SortDirection> = None;
    let mut clear_col_filter = false;

    let col_info = app.document.schema.find_field(st.field_id).map(|(tid, f)| {
        (
            tid,
            f.name.clone(),
            f.scalar_kind().unwrap_or(ScalarKind::Text),
            f.format.clone(),
        )
    });

    let active_sort = col_info
        .as_ref()
        .and_then(|(tid, _, _, _)| app.view.sorts.get(tid))
        .filter(|s| s.field_id == st.field_id)
        .map(|s| s.direction);
    let has_col_filter = app
        .view
        .filters
        .get(&st.field_id)
        .is_some_and(|f| !f.is_noop());

    let anchor = clamp_menu_pos(ctx, st.anchor_pos, 310.0, 440.0);
    let ops = FilterOp::all();
    let loc = app.number_locale();

    let resp = egui::Area::new(egui::Id::new("excel_filter_popover"))
        .order(egui::Order::Foreground)
        .fixed_pos(anchor)
        .show(ctx, |ui| {
            menu_surface_frame(pal).show(ui, |ui| {
                ui.set_width(296.0);
                ui.spacing_mut().item_spacing.y = 3.0;

                menu_section_label(ui, &t.filter.sec_sort, pal);
                if menu_item(
                    ui,
                    MenuItem::new(&t.filter.sort_az)
                        .icon(Icon::SortAZ)
                        .checked(active_sort == Some(SortDirection::Asc)),
                    pal,
                )
                .1
                {
                    sort_to_apply = Some(SortDirection::Asc);
                    keep_open = false;
                }
                if menu_item(
                    ui,
                    MenuItem::new(&t.filter.sort_za)
                        .icon(Icon::SortZA)
                        .checked(active_sort == Some(SortDirection::Desc)),
                    pal,
                )
                .1
                {
                    sort_to_apply = Some(SortDirection::Desc);
                    keep_open = false;
                }

                menu_separator(ui, pal);
                menu_section_label(ui, &t.filter.sec_filter, pal);

                if menu_item(
                    ui,
                    MenuItem::new(&t.filter.clear_column_filter)
                        .icon(Icon::FilterClear)
                        .enabled(has_col_filter || active_sort.is_some())
                        .disabled_tip(&t.filter.none_option),
                    pal,
                )
                .1
                {
                    clear_col_filter = true;
                    keep_open = false;
                }

                let cond_label = if st.cond_op_idx > 0 {
                    format!(
                        "{}: {}",
                        t.filter.condition_submenu,
                        app.filter_op_label(ops[st.cond_op_idx - 1])
                    )
                } else {
                    t.filter.condition_submenu.clone()
                };
                if menu_item(
                    ui,
                    MenuItem::new(&cond_label)
                        .icon(Icon::Filter)
                        .submenu(true)
                        .checked(st.cond_op_idx > 0),
                    pal,
                )
                .1
                {
                    st.cond_expanded = !st.cond_expanded;
                }

                if st.cond_expanded {
                    egui::Frame::new()
                        .fill(pal.band_odd)
                        .stroke(egui::Stroke::new(1.0_f32, pal.ribbon_border))
                        .corner_radius(egui::CornerRadius::same(5))
                        .inner_margin(egui::Margin::same(6))
                        .show(ui, |ui| {
                            if menu_item(
                                ui,
                                MenuItem::new(&t.filter.none_option).checked(st.cond_op_idx == 0),
                                pal,
                            )
                            .1
                            {
                                st.cond_op_idx = 0;
                                st.cond_expanded = false;
                            }
                            for (i, &op) in ops.iter().enumerate() {
                                if menu_item(
                                    ui,
                                    MenuItem::new(app.filter_op_label(op))
                                        .checked(st.cond_op_idx == i + 1),
                                    pal,
                                )
                                .1
                                {
                                    st.cond_op_idx = i + 1;
                                    if !op.needs_operand() {
                                        st.cond_expanded = false;
                                    }
                                }
                            }
                        });
                }

                if st.cond_op_idx > 0 && ops[st.cond_op_idx - 1].needs_operand() {
                    ui.horizontal(|ui| {
                        ui.add_space(6.0);
                        ui.add(
                            egui::TextEdit::singleline(&mut st.cond_operand)
                                .desired_width(276.0)
                                .hint_text(&t.filter.value_hint),
                        );
                    });
                }

                menu_separator(ui, pal);

                // Caixa de busca com lupa vetorial e botão limpar (R81)
                egui::Frame::new()
                    .fill(pal.band_odd)
                    .stroke(egui::Stroke::new(1.0_f32, pal.ribbon_border))
                    .corner_radius(egui::CornerRadius::same(4))
                    .inner_margin(egui::Margin::symmetric(6, 3))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let (sr, _) = ui
                                .allocate_exact_size(egui::vec2(14.0, 14.0), egui::Sense::hover());
                            draw_icon(ui.painter(), sr, Icon::Search, pal.text_muted);
                            ui.add(
                                egui::TextEdit::singleline(&mut st.search_text)
                                    .frame(false)
                                    .desired_width(230.0)
                                    .hint_text(&t.filter.search_hint),
                            );
                            if !st.search_text.is_empty() {
                                let (cr, cresp) = ui.allocate_exact_size(
                                    egui::vec2(14.0, 14.0),
                                    egui::Sense::click(),
                                );
                                draw_icon(ui.painter(), cr, Icon::Close, pal.text_muted);
                                if cresp.clicked() {
                                    st.search_text.clear();
                                }
                            }
                        });
                    });

                let search_q = st.search_text.trim().to_lowercase();
                let (sk, col_fmt) = col_info
                    .as_ref()
                    .map(|(_, _, k, f)| (*k, f.clone()))
                    .unwrap_or((ScalarKind::Text, Default::default()));
                let resolved_col_fmt = resolve_format(None, Some(&col_fmt), sk);
                let year = NaiveDate::current_system_year();

                // Índice filtrado com rótulo formatado como a coluna (R81)
                let mut filtered_rows: Vec<(String, String, usize)> = Vec::new();
                for (raw_val, count) in &st.distinct_items {
                    let parsed = parse_user_input(raw_val, sk, year);
                    let display = if parsed.is_invalid() {
                        raw_val.clone()
                    } else {
                        let d = format_value_with_locale(&parsed, &resolved_col_fmt, loc);
                        if d.is_empty() {
                            raw_val.clone()
                        } else {
                            d
                        }
                    };
                    if search_q.is_empty()
                        || display.to_lowercase().contains(&search_q)
                        || raw_val.to_lowercase().contains(&search_q)
                    {
                        filtered_rows.push((raw_val.clone(), display, *count));
                    }
                }
                let show_empty_row = st.empty_count > 0
                    && (search_q.is_empty() || t.filter.empty_search_keyword.contains(&search_q));

                let total_selectable = st.distinct_items.len() + usize::from(st.empty_count > 0);
                let selected_cnt = st.selected_distinct.len()
                    + usize::from(st.empty_count > 0 && st.include_empty);
                st.all_selected = selected_cnt == total_selectable && total_selectable > 0;
                let tri_state = if selected_cnt == 0 {
                    None
                } else if selected_cnt >= total_selectable {
                    Some(true)
                } else {
                    Some(false)
                };

                // (Selecionar tudo) com estado indeterminado + resumo (R81 / R83)
                ui.horizontal(|ui| {
                    if tri_state_checkbox(ui, tri_state, &t.filter.select_all, pal) {
                        let next_all = tri_state != Some(true);
                        if next_all {
                            st.selected_distinct =
                                st.distinct_items.iter().map(|(s, _)| s.clone()).collect();
                            st.include_empty = true;
                        } else {
                            st.selected_distinct.clear();
                            st.include_empty = false;
                        }
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            egui::RichText::new(fmt2(
                                &t.filter.selected_summary,
                                selected_cnt,
                                total_selectable,
                            ))
                            .size(pal.fonts.small)
                            .color(pal.text_muted),
                        );
                    });
                });

                // Lista virtualizada (R81)
                let total_rows = filtered_rows.len() + usize::from(show_empty_row);
                let row_h = 22.0_f32;
                egui::ScrollArea::vertical()
                    .id_salt("filter_distinct_scroll")
                    .min_scrolled_height(130.0)
                    .max_height(165.0)
                    .auto_shrink([false, true])
                    .show_rows(ui, row_h, total_rows, |ui, row_range| {
                        for r_idx in row_range {
                            if r_idx < filtered_rows.len() {
                                let (raw_val, display, count) = &filtered_rows[r_idx];
                                let mut checked = st.selected_distinct.contains(raw_val);
                                ui.horizontal(|ui| {
                                    ui.set_height(row_h - 2.0);
                                    if custom_checkbox(ui, checked, display, pal) {
                                        checked = !checked;
                                        if checked {
                                            st.selected_distinct.insert(raw_val.clone());
                                        } else {
                                            st.selected_distinct.remove(raw_val);
                                        }
                                    }
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            ui.label(
                                                egui::RichText::new(format!("{count}"))
                                                    .size(pal.fonts.small)
                                                    .color(pal.text_muted),
                                            );
                                        },
                                    );
                                });
                            } else if show_empty_row {
                                ui.horizontal(|ui| {
                                    ui.set_height(row_h - 2.0);
                                    if custom_checkbox(
                                        ui,
                                        st.include_empty,
                                        &t.filter.empty_item,
                                        pal,
                                    ) {
                                        st.include_empty = !st.include_empty;
                                    }
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            ui.label(
                                                egui::RichText::new(format!("{}", st.empty_count))
                                                    .size(pal.fonts.small)
                                                    .color(pal.text_muted),
                                            );
                                        },
                                    );
                                });
                            }
                        }
                    });

                menu_separator(ui, pal);

                // Rodapé: ativo em blocos filhos; desabilitado só no raiz com dica (R82)
                let is_child_block = col_info
                    .as_ref()
                    .is_some_and(|(tid, _, _, _)| *tid != app.document.schema.root_type);
                ui.add_enabled_ui(is_child_block, |ui| {
                    ui.checkbox(&mut st.show_empty_parents, &t.filter.show_empty_parents);
                })
                .response
                .on_disabled_hover_text(&t.filter.root_parent_disabled_tip);

                ui.add_space(4.0);
                let (cancel_clicked, ok_clicked) =
                    menu_footer_ok_cancel(ui, &t.filter.cancel, &t.filter.ok, pal);
                if cancel_clicked {
                    keep_open = false;
                }
                if ok_clicked {
                    apply_filter = true;
                    keep_open = false;
                }
            });
        });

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
        if !resp.response.rect.contains(pos) {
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
        if let Some((tid, _, _, _)) = col_info {
            app.view.sorts.insert(
                tid,
                BlockSort {
                    field_id: st.field_id,
                    direction: dir,
                },
            );
            app.rebuild_view_and_layout_responsive(Some(ctx));
        }
    } else if clear_col_filter {
        app.view.filters.remove(&st.field_id);
        if let Some((tid, _, _, _)) = col_info {
            if app
                .view
                .sorts
                .get(&tid)
                .is_some_and(|s| s.field_id == st.field_id)
            {
                app.view.sorts.remove(&tid);
            }
        }
        app.rebuild_view_and_layout_responsive(Some(ctx));
    } else if apply_filter {
        let condition = if st.cond_op_idx > 0 {
            Some(FilterCondition {
                op: ops[st.cond_op_idx - 1],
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
        app.rebuild_view_and_layout_responsive(Some(ctx));
    }

    if keep_open {
        app.filter_popover = Some(st);
    }
}

pub(super) fn draw_agg_popover(ctx: &egui::Context, app: &mut EditorApp, pal: &Palette) {
    let t = app.t();
    let Some(mut st) = app.agg_popover.take() else {
        return;
    };
    let mut keep_open = true;
    let anchor = clamp_menu_pos(ctx, st.anchor_pos, 220.0, 260.0);
    let resp = egui::Area::new(egui::Id::new("agg_popover"))
        .order(egui::Order::Foreground)
        .fixed_pos(anchor)
        .show(ctx, |ui| {
            menu_surface_frame(pal).show(ui, |ui| {
                ui.set_width(210.0);
                menu_section_label(ui, &t.aggregations.title, pal);
                let active = app
                    .view
                    .aggregations
                    .get(&st.field_id)
                    .cloned()
                    .unwrap_or_default();
                for &kind in AggKind::all() {
                    let on = active.contains(&kind);
                    if menu_item(ui, MenuItem::new(app.agg_kind_label(kind)).checked(on), pal).1 {
                        app.toggle_column_agg(st.field_id, kind);
                    }
                }
                menu_separator(ui, pal);
                if menu_item(
                    ui,
                    MenuItem::new(&t.aggregations.include_hidden)
                        .checked(app.view.include_filtered_in_totals),
                    pal,
                )
                .1
                {
                    app.view.include_filtered_in_totals = !app.view.include_filtered_in_totals;
                    app.rebuild_view_and_layout_responsive(Some(ctx));
                }
                menu_separator(ui, pal);
                if secondary_button(ui, &t.aggregations.close, pal).clicked() {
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
