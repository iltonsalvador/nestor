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

//! Popovers e menus unificados (Filtro Excel, Totais Σ, Catálogo de Formatos, Personalizado, Menu de Contexto).
//!
//! Todos os popovers são desenhados em `egui::Area` com `Order::Foreground` e IDs
//! explícitos para isolar foco de teclado e fechamento por `Esc`/clique externo sem
//! interferir nos cliques da grade (`docs/02-interface-e-interacao.md`).

use crate::excel_ui::draw_excel_wizards;
use crate::formula_ui::{draw_formula_help_popover, draw_fx_browser_popover, FormulaTarget};
use crate::icons::{draw_icon, Icon};
use crate::menu::{
    clamp_menu_pos, menu_footer_ok_cancel, menu_item, menu_item_nav, menu_section_label,
    menu_separator, menu_surface_frame, primary_green_button, secondary_button, MenuItem,
};
use crate::prefs::{MAX_GRID_FONT_SIZE, MIN_GRID_FONT_SIZE};
use crate::state::{ActiveDialog, ContextTarget, EditMode, EditorApp, RibbonPopoverKind};
use crate::theme::Palette;
use nestor_core::{
    Alignment, BoolFormat, ColorRgba, CurrencyPosition, DataOp, DateFormat, Decimal, FieldKind,
    ListOption, NaiveDate, NegativeStyle, NumberFormat, Operation, RecordSubtree, ScalarKind,
    SchemaOp, SpecialFormat, Value,
};
use nestor_format::{
    apply_custom_format, format_value_with_locale, localized_to_canonical, parse_user_input,
    resolve_format, validate_custom_format,
};
use nestor_i18n::{fmt1, fmt2, fmt3, Locale};
use nestor_import_export::{build_paste_batch, MAX_IMPORT_BYTES};
use nestor_layout::{
    GridTarget, LayoutMetrics, COLLAPSED_BLOCK_MAX_WIDTH, COLLAPSED_BLOCK_MIN_WIDTH,
    COLLAPSED_BLOCK_WIDTH, MAX_ROW_HEIGHT, MIN_ROW_HEIGHT, ROW_HEIGHT,
};
use nestor_store::Store;
use nestor_view::{
    AggKind, BlockSort, ColumnFilter, FilterCondition, FilterOp, Selection, SortDirection,
};

pub fn draw_popovers_and_dialogs(ctx: &egui::Context, app: &mut EditorApp, pal: &Palette) {
    draw_ribbon_popover(ctx, app, pal);
    draw_filter_popover(ctx, app, pal);
    draw_agg_popover(ctx, app, pal);
    draw_context_menu(ctx, app, pal);
    draw_column_config_popover(ctx, app, pal);
    draw_custom_format_popover(ctx, app, pal);
    draw_fx_browser_popover(ctx, app, pal);
    draw_formula_help_popover(ctx, app, pal);
    draw_active_dialog(ctx, app, pal);
    draw_import_history_window(ctx, app, pal);
    draw_excel_wizards(ctx, app, pal);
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
            app.rebuild_view_and_layout();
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
        app.rebuild_view_and_layout();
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
        app.rebuild_view_and_layout();
    }

    if keep_open {
        app.filter_popover = Some(st);
    }
}

fn tri_state_checkbox(ui: &mut egui::Ui, state: Option<bool>, label: &str, pal: &Palette) -> bool {
    let w = 135.0;
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 20.0), egui::Sense::click());
    let box_r = egui::Rect::from_min_size(
        egui::pos2(rect.left() + 2.0, rect.center().y - 7.0),
        egui::vec2(14.0, 14.0),
    );
    let filled = state.is_some();
    ui.painter().rect(
        box_r,
        egui::CornerRadius::same(3),
        if filled { pal.accent } else { pal.band_odd },
        egui::Stroke::new(
            1.0_f32,
            if filled {
                pal.accent
            } else {
                pal.ribbon_border
            },
        ),
        egui::StrokeKind::Inside,
    );
    if state == Some(true) {
        draw_icon(
            ui.painter(),
            box_r.shrink(2.0),
            Icon::Check,
            egui::Color32::WHITE,
        );
    } else if state == Some(false) {
        draw_icon(
            ui.painter(),
            box_r.shrink(2.0),
            Icon::CheckIndeterminate,
            egui::Color32::WHITE,
        );
    }
    ui.painter().text(
        egui::pos2(box_r.right() + 6.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        label,
        pal.fonts.body_font(),
        pal.text_primary,
    );
    resp.clicked()
}

fn custom_checkbox(ui: &mut egui::Ui, checked: bool, label: &str, pal: &Palette) -> bool {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(215.0, 20.0), egui::Sense::click());
    let box_r = egui::Rect::from_min_size(
        egui::pos2(rect.left() + 2.0, rect.center().y - 6.5),
        egui::vec2(13.0, 13.0),
    );
    ui.painter().rect(
        box_r,
        egui::CornerRadius::same(3),
        if checked { pal.accent } else { pal.band_odd },
        egui::Stroke::new(
            1.0_f32,
            if checked {
                pal.accent
            } else {
                pal.ribbon_border
            },
        ),
        egui::StrokeKind::Inside,
    );
    if checked {
        draw_icon(
            ui.painter(),
            box_r.shrink(1.8),
            Icon::Check,
            egui::Color32::WHITE,
        );
    }
    let clip = ui.painter().with_clip_rect(rect);
    clip.text(
        egui::pos2(box_r.right() + 6.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        label,
        pal.fonts.body_font(),
        pal.text_primary,
    );
    resp.clicked()
}

fn draw_agg_popover(ctx: &egui::Context, app: &mut EditorApp, pal: &Palette) {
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
                    app.rebuild_view_and_layout();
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

fn draw_context_menu(ctx: &egui::Context, app: &mut EditorApp, pal: &Palette) {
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
                            app.copy_selection();
                            app.clear_selected_cells();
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
                            if col_has_formula
                                && menu_item(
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
        RibbonPopoverKind::ImportExport => (240.0, 260.0),
        RibbonPopoverKind::TextColor | RibbonPopoverKind::FillColor => (244.0, 310.0),
        RibbonPopoverKind::NumberFormat => (320.0, 520.0),
        RibbonPopoverKind::ExtraLevels => (220.0, 200.0),
        RibbonPopoverKind::Totals => (245.0, 280.0),
        RibbonPopoverKind::More => (275.0, 360.0),
        RibbonPopoverKind::Language => (210.0, 90.0),
    };
    let anchor = clamp_menu_pos(ctx, st.anchor_pos, est_w, est_h);

    let resp = egui::Area::new(egui::Id::new("ribbon_unified_popover"))
        .order(egui::Order::Foreground)
        .fixed_pos(anchor)
        .show(ctx, |ui| {
            menu_surface_frame(pal).show(ui, |ui| match st.kind {
                RibbonPopoverKind::ImportExport => {
                    ui.set_width(270.0);
                    menu_section_label(ui, &t.ribbon.sec_recent_files, pal);
                    let recents = app.session_state.recent_files.clone();
                    if recents.is_empty() {
                        ui.horizontal(|ui| {
                            ui.add_space(10.0);
                            ui.label(
                                egui::RichText::new(&t.ribbon.recent_empty)
                                    .size(pal.fonts.small)
                                    .color(pal.text_muted),
                            );
                        });
                    } else {
                        for p in recents {
                            let label = p
                                .file_name()
                                .and_then(|n| n.to_str())
                                .map(str::to_string)
                                .unwrap_or_else(|| p.display().to_string());
                            let (resp, clicked) =
                                menu_item(ui, MenuItem::new(&label).icon(Icon::Clock), pal);
                            resp.on_hover_text(p.display().to_string());
                            if clicked {
                                app.open_path(p);
                                keep_open = false;
                            }
                        }
                        if menu_item(
                            ui,
                            MenuItem::new(&t.ribbon.clear_recent_files).icon(Icon::Eraser),
                            pal,
                        )
                        .1
                        {
                            app.clear_recent_files();
                        }
                    }
                    menu_separator(ui, pal);
                    if menu_item(
                        ui,
                        MenuItem::new(&t.ribbon.imp_excel).icon(Icon::ImportSheet),
                        pal,
                    )
                    .1
                    {
                        app.start_excel_import();
                        keep_open = false;
                    }
                    if menu_item(
                        ui,
                        MenuItem::new(&t.ribbon.imp_json).icon(Icon::ImportSheet),
                        pal,
                    )
                    .1
                    {
                        app.start_json_import();
                        keep_open = false;
                    }
                    if menu_item(
                        ui,
                        MenuItem::new(&t.ribbon.imp_csv).icon(Icon::ImportSheet),
                        pal,
                    )
                    .1
                    {
                        app.start_csv_import();
                        keep_open = false;
                    }
                    if menu_item(
                        ui,
                        MenuItem::new(&t.excel.imp_clipboard).icon(Icon::Paste),
                        pal,
                    )
                    .1
                    {
                        app.start_clipboard_import();
                        keep_open = false;
                    }
                    if menu_item(
                        ui,
                        MenuItem::new(&t.excel.imp_eda_blocks).icon(Icon::BlocksPlus),
                        pal,
                    )
                    .1
                    {
                        app.start_eda_blocks_import();
                        keep_open = false;
                    }
                    if menu_item(
                        ui,
                        MenuItem::new(&t.excel.quick_reimport_last).icon(Icon::ImportSheet),
                        pal,
                    )
                    .1
                    {
                        app.quick_reimport_last_excel();
                        keep_open = false;
                    }
                    if menu_item(
                        ui,
                        MenuItem::new(&t.excel.history_menu_item).icon(Icon::Clock),
                        pal,
                    )
                    .1
                    {
                        app.show_import_history = true;
                        keep_open = false;
                    }
                    menu_separator(ui, pal);
                    if menu_item(
                        ui,
                        MenuItem::new(&t.ribbon.exp_excel).icon(Icon::ExportSheet),
                        pal,
                    )
                    .1
                    {
                        app.start_excel_export();
                        keep_open = false;
                    }
                    if menu_item(
                        ui,
                        MenuItem::new(&t.ribbon.exp_json_all).icon(Icon::ExportSheet),
                        pal,
                    )
                    .1
                    {
                        app.export_json_dialog(false);
                        keep_open = false;
                    }
                    if menu_item(
                        ui,
                        MenuItem::new(&t.ribbon.exp_json_visible).icon(Icon::ExportSheet),
                        pal,
                    )
                    .1
                    {
                        app.export_json_dialog(true);
                        keep_open = false;
                    }
                    if menu_item(
                        ui,
                        MenuItem::new(&t.ribbon.exp_csv_block).icon(Icon::ExportSheet),
                        pal,
                    )
                    .1
                    {
                        app.dialog = Some(ActiveDialog::CsvExportPick {
                            selected_type: app.document.schema.root_type,
                            delimiter: if app.locale.uses_decimal_comma() {
                                ';'
                            } else {
                                ','
                            },
                            only_visible: true,
                        });
                        keep_open = false;
                    }
                    menu_separator(ui, pal);
                    if menu_item(ui, MenuItem::new(&t.ribbon.save_as).icon(Icon::Save), pal).1 {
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
                    ui.set_width(224.0);
                    let reset_lbl = if is_fill {
                        &t.ribbon.color_no_fill
                    } else {
                        &t.ribbon.color_auto
                    };
                    if menu_item(ui, MenuItem::new(reset_lbl).icon(Icon::EraserBrush), pal).1 {
                        app.apply_format_to_selection(|f| {
                            if is_fill {
                                f.background = None;
                            } else {
                                f.foreground = None;
                            }
                        });
                        keep_open = false;
                    }
                    menu_separator(ui, pal);
                    menu_section_label(ui, &t.ribbon.color_theme, pal);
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
                                if color_swatch_btn(ui, rgba, name, current_col == Some(rgba), pal)
                                {
                                    picked = Some(rgba);
                                }
                            }
                        });
                        ui.add_space(2.0);
                    }
                    menu_section_label(ui, &t.ribbon.color_standard, pal);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing = egui::vec2(3.0, 0.0);
                        for (c_idx, &rgb) in STANDARD_COLOR_RGBS.iter().enumerate() {
                            let rgba = ColorRgba::new(rgb[0], rgb[1], rgb[2], 255);
                            let name = &t.colors.standard_names[c_idx];
                            if color_swatch_btn(ui, rgba, name, current_col == Some(rgba), pal) {
                                picked = Some(rgba);
                            }
                        }
                    });
                    menu_separator(ui, pal);
                    if menu_item(
                        ui,
                        MenuItem::new(&t.ribbon.color_more_hex).icon(Icon::Palette),
                        pal,
                    )
                    .1
                    {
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
                                    .desired_width(86.0)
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
                            app.set_quick_fill_color(col);
                            app.apply_format_to_selection(|f| f.background = Some(col));
                        } else {
                            app.set_quick_text_color(col);
                            app.apply_format_to_selection(|f| f.foreground = Some(col));
                        }
                        keep_open = false;
                    }
                }
                RibbonPopoverKind::NumberFormat => {
                    draw_format_catalog_menu(ui, app, pal, &mut st, &mut keep_open);
                }
                RibbonPopoverKind::ExtraLevels => {
                    ui.set_width(210.0);
                    for lvl in 4..=6 {
                        let lbl = fmt1(&t.ribbon.level_up_to, lvl);
                        if menu_item(
                            ui,
                            MenuItem::new(&lbl).checked(app.active_level_filter == Some(lvl)),
                            pal,
                        )
                        .1
                        {
                            app.view.expand_to_level(&app.document.schema, lvl);
                            app.active_level_filter = Some(lvl);
                            app.rebuild_view_and_layout();
                            keep_open = false;
                        }
                    }
                    menu_separator(ui, pal);
                    if menu_item(
                        ui,
                        MenuItem::new(&t.ribbon.new_root_record).icon(Icon::Plus),
                        pal,
                    )
                    .1
                    {
                        app.insert_root_record();
                        keep_open = false;
                    }
                }
                RibbonPopoverKind::Totals => {
                    ui.set_width(232.0);
                    let active_fid = match &app.view.selection {
                        Some(Selection::Columns(cols)) => cols.first().map(|&(_, f)| f),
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
                        menu_section_label(ui, &fmt1(&t.ribbon.totals_of, col_name), pal);
                        let active = app.view.aggregations.get(&fid).cloned().unwrap_or_default();
                        for &kind in AggKind::all() {
                            if menu_item(
                                ui,
                                MenuItem::new(app.agg_kind_label(kind))
                                    .checked(active.contains(&kind)),
                                pal,
                            )
                            .1
                            {
                                app.toggle_column_agg(fid, kind);
                            }
                        }
                    } else {
                        ui.label(&t.ribbon.totals_select_hint);
                    }
                    menu_separator(ui, pal);
                    if menu_item(
                        ui,
                        MenuItem::new(&t.ribbon.totals_include_hidden)
                            .checked(app.view.include_filtered_in_totals),
                        pal,
                    )
                    .1
                    {
                        app.view.include_filtered_in_totals = !app.view.include_filtered_in_totals;
                        app.rebuild_view_and_layout();
                    }
                }
                RibbonPopoverKind::More => {
                    ui.set_width(260.0);
                    if menu_item(
                        ui,
                        MenuItem::new(&t.ribbon.new_root_record).icon(Icon::Plus),
                        pal,
                    )
                    .1
                    {
                        app.insert_root_record();
                        keep_open = false;
                    }
                    if app.view.has_hidden_records() {
                        let n = app.view.hidden_records.len();
                        let lbl = fmt1(&t.ribbon.more_unhide_rows, n);
                        if menu_item(ui, MenuItem::new(&lbl).icon(Icon::Eye), pal).1 {
                            app.unhide_all_records();
                            keep_open = false;
                        }
                    }
                    if menu_item(
                        ui,
                        MenuItem::new(&t.ribbon.more_clear_all_filters)
                            .icon(Icon::FilterClear)
                            .enabled(app.view.has_active_filters())
                            .disabled_tip(&t.filter.none_option),
                        pal,
                    )
                    .1
                    {
                        app.view.clear_all_filters();
                        app.rebuild_view_and_layout();
                        keep_open = false;
                    }
                    menu_separator(ui, pal);
                    if menu_item(
                        ui,
                        MenuItem::new(&t.ribbon.more_include_hidden_totals)
                            .checked(app.view.include_filtered_in_totals),
                        pal,
                    )
                    .1
                    {
                        app.view.include_filtered_in_totals = !app.view.include_filtered_in_totals;
                        app.rebuild_view_and_layout();
                    }
                    if menu_item(
                        ui,
                        MenuItem::new(&t.ribbon.more_toggle_hints).checked(app.show_ribbon_hints),
                        pal,
                    )
                    .1
                    {
                        app.show_ribbon_hints = !app.show_ribbon_hints;
                        app.save_prefs();
                    }
                    if menu_item(
                        ui,
                        MenuItem::new(&t.ribbon.more_native_decorations)
                            .checked(app.native_decorations),
                        pal,
                    )
                    .1
                    {
                        app.set_native_decorations(ctx, !app.native_decorations);
                    }
                    if menu_item(
                        ui,
                        MenuItem::new(&t.ribbon.more_number_system)
                            .checked(app.number_locale_follow_system),
                        pal,
                    )
                    .1
                    {
                        app.number_locale_follow_system = !app.number_locale_follow_system;
                        app.update_quick_summary();
                        app.save_prefs();
                    }
                    menu_separator(ui, pal);
                    menu_section_label(ui, &t.ribbon.more_grid_font, pal);
                    let cur_pt = app.grid_font_size.unwrap_or(pal.fonts.body);
                    ui.horizontal(|ui| {
                        ui.add_space(24.0);
                        if ui
                            .add_enabled(
                                cur_pt > MIN_GRID_FONT_SIZE + 0.1,
                                egui::Button::new("−").min_size(egui::vec2(24.0, 20.0)),
                            )
                            .clicked()
                        {
                            app.set_grid_font_override(
                                ctx,
                                Some((cur_pt - 1.0).clamp(MIN_GRID_FONT_SIZE, MAX_GRID_FONT_SIZE)),
                                app.grid_monospace,
                            );
                        }
                        ui.label(format!("{cur_pt:.0} pt"));
                        if ui
                            .add_enabled(
                                cur_pt + 0.1 < MAX_GRID_FONT_SIZE,
                                egui::Button::new("+").min_size(egui::vec2(24.0, 20.0)),
                            )
                            .clicked()
                        {
                            app.set_grid_font_override(
                                ctx,
                                Some((cur_pt + 1.0).clamp(MIN_GRID_FONT_SIZE, MAX_GRID_FONT_SIZE)),
                                app.grid_monospace,
                            );
                        }
                        if ui
                            .add_enabled(
                                app.grid_font_size.is_some(),
                                egui::Button::new(&t.ribbon.more_grid_font_reset),
                            )
                            .clicked()
                        {
                            app.set_grid_font_override(ctx, None, app.grid_monospace);
                        }
                    });
                    if menu_item(
                        ui,
                        MenuItem::new(&t.ribbon.more_grid_mono).checked(app.grid_monospace),
                        pal,
                    )
                    .1
                    {
                        app.set_grid_font_override(ctx, app.grid_font_size, !app.grid_monospace);
                    }
                    menu_separator(ui, pal);
                    menu_section_label(ui, &t.ribbon.more_collapsed_width, pal);
                    let cw = app.collapsed_block_width;
                    ui.horizontal(|ui| {
                        ui.add_space(24.0);
                        if ui
                            .add_enabled(
                                cw > COLLAPSED_BLOCK_MIN_WIDTH + 0.1,
                                egui::Button::new("−").min_size(egui::vec2(24.0, 20.0)),
                            )
                            .clicked()
                        {
                            app.set_collapsed_block_width(cw - 2.0, true);
                        }
                        ui.label(format!("{cw:.0} px"));
                        if ui
                            .add_enabled(
                                cw + 0.1 < COLLAPSED_BLOCK_MAX_WIDTH,
                                egui::Button::new("+").min_size(egui::vec2(24.0, 20.0)),
                            )
                            .clicked()
                        {
                            app.set_collapsed_block_width(cw + 2.0, true);
                        }
                        if ui
                            .add_enabled(
                                (cw - COLLAPSED_BLOCK_WIDTH).abs() > 0.5,
                                egui::Button::new(&t.ribbon.more_grid_font_reset),
                            )
                            .clicked()
                        {
                            app.set_collapsed_block_width(COLLAPSED_BLOCK_WIDTH, true);
                        }
                    });
                    menu_separator(ui, pal);
                    if menu_item(
                        ui,
                        MenuItem::new(&t.ribbon.more_about)
                            .icon(Icon::QuestionMark)
                            .shortcut("F1"),
                        pal,
                    )
                    .1
                    {
                        app.open_about();
                        keep_open = false;
                    }
                }
                RibbonPopoverKind::Language => {
                    ui.set_width(196.0);
                    for &loc in Locale::all() {
                        let lbl = format!("{} ({})", loc.native_name(), loc.short_badge());
                        if menu_item(ui, MenuItem::new(&lbl).checked(app.locale == loc), pal).1 {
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

/// Menu reorganizado do catálogo de formatos (Seção 16: R98–R114) com prévia ao vivo e rodapé de escopo.
fn draw_format_catalog_menu(
    ui: &mut egui::Ui,
    app: &mut EditorApp,
    pal: &Palette,
    st: &mut crate::state::RibbonPopoverState,
    keep_open: &mut bool,
) {
    let t = app.t();
    let loc = app.number_locale();
    let active_res = app.active_resolved_format();
    let sample_num = match app.active_target {
        Some(GridTarget::Cell(addr)) => {
            match app.view_cache.eval_cell_as_value(&app.document, addr) {
                v @ Value::Number(_) => v,
                _ => Value::Number(Decimal::parse_canonical("1234.56").unwrap()),
            }
        }
        _ => Value::Number(Decimal::parse_canonical("1234.56").unwrap()),
    };
    let sample_date = match app.active_target {
        Some(GridTarget::Cell(addr)) => {
            match app.view_cache.eval_cell_as_value(&app.document, addr) {
                v @ Value::Date(_) => v,
                _ => Value::Date(NaiveDate::from_ymd(2026, 11, 10).unwrap()),
            }
        }
        _ => Value::Date(NaiveDate::from_ymd(2026, 11, 10).unwrap()),
    };

    let preview_num = |nf: &NumberFormat| -> String {
        let mut r = resolve_format(None, None, ScalarKind::Number);
        r.number_format = nf.clone();
        format_value_with_locale(&sample_num, &r, loc)
    };
    let preview_date = |df: &DateFormat, val: &Value| -> String {
        let mut r = resolve_format(None, None, ScalarKind::Date);
        r.date_format = df.clone();
        format_value_with_locale(val, &r, loc)
    };

    ui.set_width(305.0);
    egui::ScrollArea::vertical()
        .max_height(430.0)
        .show(ui, |ui| {
            // 1. Geral
            menu_section_label(ui, &t.ribbon.sec_general, pal);
            let p_gen = preview_num(&NumberFormat::General);
            if menu_item(
                ui,
                MenuItem::new(&t.ribbon.num_general)
                    .shortcut(&p_gen)
                    .checked(active_res.as_ref().is_some_and(|r| {
                        !r.force_text
                            && r.custom_format.is_none()
                            && matches!(r.number_format, NumberFormat::General)
                    })),
                pal,
            )
            .1
            {
                app.apply_number_format_to_selection(NumberFormat::General);
                *keep_open = false;
            }

            // 2. Número
            menu_separator(ui, pal);
            menu_section_label(ui, &t.ribbon.sec_number, pal);
            let num_items = [
                (t.ribbon.num_integer.as_str(), NumberFormat::Integer),
                (t.ribbon.num_decimal_2.as_str(), NumberFormat::Decimal(2)),
                (
                    t.ribbon.num_thousands.as_str(),
                    NumberFormat::Thousands {
                        decimals: 2,
                        negative: NegativeStyle::Minus,
                    },
                ),
                (
                    t.ribbon.num_percent.as_str(),
                    NumberFormat::Percent { decimals: 2 },
                ),
                (
                    t.ribbon.num_scientific.as_str(),
                    NumberFormat::Scientific { decimals: 2 },
                ),
                (t.ribbon.num_fraction.as_str(), NumberFormat::Fraction),
            ];
            for (lbl, nf) in num_items {
                let pv = preview_num(&nf);
                let checked = active_res.as_ref().is_some_and(|r| r.number_format == nf);
                if menu_item(ui, MenuItem::new(lbl).shortcut(&pv).checked(checked), pal).1 {
                    app.apply_number_format_to_selection(nf);
                    *keep_open = false;
                }
            }

            // 3. Moeda
            menu_separator(ui, pal);
            menu_section_label(ui, &t.ribbon.sec_currency, pal);
            let cur_nf = NumberFormat::currency(t.ribbon.currency_symbol.clone(), 2);
            let p_cur = preview_num(&cur_nf);
            if menu_item(
                ui,
                MenuItem::new(&t.ribbon.num_currency)
                    .shortcut(&p_cur)
                    .checked(
                        active_res
                            .as_ref()
                            .is_some_and(|r| r.number_format == cur_nf),
                    ),
                pal,
            )
            .1
            {
                app.apply_number_format_to_selection(cur_nf);
                *keep_open = false;
            }
            let acc_nf = NumberFormat::Accounting {
                symbol: t.ribbon.currency_symbol.clone(),
                decimals: 2,
            };
            let p_acc = preview_num(&acc_nf);
            if menu_item(
                ui,
                MenuItem::new(&t.ribbon.num_accounting)
                    .shortcut(&p_acc)
                    .checked(
                        active_res
                            .as_ref()
                            .is_some_and(|r| r.number_format == acc_nf),
                    ),
                pal,
            )
            .1
            {
                app.apply_number_format_to_selection(acc_nf);
                *keep_open = false;
            }
            if menu_item(
                ui,
                MenuItem::new(&t.ribbon.num_other_currencies)
                    .submenu(true)
                    .checked(st.active_submenu == Some(1)),
                pal,
            )
            .1
            {
                st.active_submenu = if st.active_submenu == Some(1) {
                    None
                } else {
                    Some(1)
                };
            }
            if st.active_submenu == Some(1) {
                for (sym, lbl) in [
                    ("R$", t.ribbon.currency_brl.as_str()),
                    ("US$", t.ribbon.currency_usd.as_str()),
                    ("€", t.ribbon.currency_eur.as_str()),
                    ("£", t.ribbon.currency_gbp.as_str()),
                ] {
                    let nf = NumberFormat::Currency {
                        symbol: sym.into(),
                        decimals: 2,
                        position: CurrencyPosition::Prefix,
                        negative: NegativeStyle::RedParens,
                    };
                    let pv = preview_num(&nf);
                    if menu_item(ui, MenuItem::new(lbl).shortcut(&pv), pal).1 {
                        app.apply_number_format_to_selection(nf);
                        *keep_open = false;
                    }
                }
            }

            // 4. Data e hora
            menu_separator(ui, pal);
            menu_section_label(ui, &t.ribbon.sec_date_time, pal);
            let date_items = [
                (
                    t.ribbon.date_pt_br.as_str(),
                    DateFormat::PtBr,
                    sample_date.clone(),
                ),
                (
                    t.ribbon.date_short_year.as_str(),
                    DateFormat::PtBrShortYear,
                    sample_date.clone(),
                ),
                (
                    t.ribbon.date_day_month_name.as_str(),
                    DateFormat::DayMonthNameYear,
                    sample_date.clone(),
                ),
                (
                    t.ribbon.date_long.as_str(),
                    DateFormat::LongPtBr,
                    sample_date.clone(),
                ),
                (
                    t.ribbon.date_weekday.as_str(),
                    DateFormat::WeekdayDayMonth,
                    sample_date.clone(),
                ),
                (
                    t.ribbon.date_month_short_year.as_str(),
                    DateFormat::MonthShortYear,
                    sample_date.clone(),
                ),
                (
                    t.ribbon.date_iso.as_str(),
                    DateFormat::Iso,
                    sample_date.clone(),
                ),
                (
                    t.ribbon.date_time_hm.as_str(),
                    DateFormat::TimeHm,
                    Value::Time(14 * 3600 + 30 * 60),
                ),
                (
                    t.ribbon.date_time_hms.as_str(),
                    DateFormat::TimeHms,
                    Value::Time(14 * 3600 + 30 * 60 + 5),
                ),
                (
                    t.ribbon.date_datetime.as_str(),
                    DateFormat::DateTimePtBr,
                    Value::DateTime {
                        date: NaiveDate::from_ymd(2026, 11, 10).unwrap(),
                        seconds: 14 * 3600 + 30 * 60,
                    },
                ),
                (
                    t.ribbon.date_duration.as_str(),
                    DateFormat::DurationHms,
                    Value::Duration(32 * 3600 + 15 * 60),
                ),
            ];
            for (lbl, df, ex_val) in date_items {
                let pv = preview_date(&df, &ex_val);
                let checked = active_res.as_ref().is_some_and(|r| r.date_format == df);
                if menu_item(
                    ui,
                    MenuItem::new(lbl)
                        .icon(Icon::Clock)
                        .shortcut(&pv)
                        .checked(checked),
                    pal,
                )
                .1
                {
                    app.apply_date_format_to_selection(df);
                    *keep_open = false;
                }
            }

            // 5. Texto e lógicos
            menu_separator(ui, pal);
            menu_section_label(ui, &t.ribbon.sec_text_bool, pal);
            if menu_item(
                ui,
                MenuItem::new(&t.ribbon.num_text)
                    .checked(active_res.as_ref().is_some_and(|r| r.force_text)),
                pal,
            )
            .1
            {
                app.apply_force_text_to_selection();
                *keep_open = false;
            }
            for (lbl, bf) in [
                (t.ribbon.num_bool_yesno.as_str(), BoolFormat::YesNo),
                (t.ribbon.num_bool_truefalse.as_str(), BoolFormat::TrueFalse),
                (t.ribbon.num_bool_checkbox.as_str(), BoolFormat::Checkbox),
            ] {
                if menu_item(
                    ui,
                    MenuItem::new(lbl).checked(
                        active_res
                            .as_ref()
                            .is_some_and(|r| r.bool_format == Some(bf)),
                    ),
                    pal,
                )
                .1
                {
                    app.apply_bool_format_to_selection(bf);
                    *keep_open = false;
                }
            }

            // 6. Especiais
            menu_separator(ui, pal);
            if menu_item(
                ui,
                MenuItem::new(&t.ribbon.num_specials)
                    .submenu(true)
                    .checked(st.active_submenu == Some(2)),
                pal,
            )
            .1
            {
                st.active_submenu = if st.active_submenu == Some(2) {
                    None
                } else {
                    Some(2)
                };
            }
            if st.active_submenu == Some(2) {
                for (lbl, sf, ic) in [
                    (
                        t.ribbon.num_cpf.as_str(),
                        SpecialFormat::Cpf,
                        Icon::DashedRect,
                    ),
                    (
                        t.ribbon.num_cnpj.as_str(),
                        SpecialFormat::Cnpj,
                        Icon::DashedRect,
                    ),
                    (
                        t.ribbon.num_cep.as_str(),
                        SpecialFormat::Cep,
                        Icon::DashedRect,
                    ),
                    (
                        t.ribbon.num_phone.as_str(),
                        SpecialFormat::PhoneBr,
                        Icon::DashedRect,
                    ),
                    (
                        t.ribbon.num_url.as_str(),
                        SpecialFormat::Url,
                        Icon::LinkChain,
                    ),
                ] {
                    if menu_item(
                        ui,
                        MenuItem::new(lbl).icon(ic).checked(
                            active_res
                                .as_ref()
                                .is_some_and(|r| r.special_format == Some(sf)),
                        ),
                        pal,
                    )
                    .1
                    {
                        app.apply_special_format_to_selection(sf);
                        *keep_open = false;
                    }
                }
            }

            // 7. Meus formatos (R110) + Personalizado… (R107)
            if !app.document.schema.custom_formats.is_empty() {
                menu_separator(ui, pal);
                menu_section_label(ui, &t.ribbon.sec_my_formats, pal);
                let saved = app.document.schema.custom_formats.clone();
                for cf in saved {
                    let pv = apply_custom_format(&sample_num, &cf.canonical, loc).text;
                    if menu_item(
                        ui,
                        MenuItem::new(&cf.name).shortcut(&pv).checked(
                            active_res.as_ref().and_then(|r| r.custom_format.as_ref())
                                == Some(&cf.canonical),
                        ),
                        pal,
                    )
                    .1
                    {
                        app.apply_custom_format_to_selection(cf.canonical);
                        *keep_open = false;
                    }
                }
            }

            menu_separator(ui, pal);
            if menu_item(
                ui,
                MenuItem::new(&t.ribbon.num_custom).icon(Icon::ColumnGear),
                pal,
            )
            .1
            {
                app.open_custom_format_popover(st.anchor_pos);
                *keep_open = false;
            }
        });

    // Rodapé explícito de escopo (R114)
    menu_separator(ui, pal);
    let scope_txt = match &app.view.selection {
        Some(Selection::Columns(cols)) if !cols.is_empty() => {
            let cname = app
                .document
                .schema
                .find_field(cols[0].1)
                .map(|(_, f)| f.name.as_str())
                .unwrap_or(&t.address_bar.fallback_column);
            fmt1(&t.ribbon.num_scope_col, cname)
        }
        _ => fmt1(
            &t.ribbon.num_scope_cells,
            app.selected_cell_addresses().len().max(1),
        ),
    };
    ui.label(
        egui::RichText::new(scope_txt)
            .size(pal.fonts.small)
            .color(pal.text_muted),
    );
}

/// Popover ancorado de configuração da coluna (tipo, formato rápido, decimais, alinhamento, lista de opções — R49 / R105).
fn draw_column_config_popover(ctx: &egui::Context, app: &mut EditorApp, pal: &Palette) {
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
fn draw_custom_format_popover(ctx: &egui::Context, app: &mut EditorApp, pal: &Palette) {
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
    if hex.len() != 6 || !hex.is_ascii() {
        return None;
    }
    let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
    let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
    let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
    Some(ColorRgba::new(r, g, b, 255))
}

fn draw_active_dialog(ctx: &egui::Context, app: &mut EditorApp, pal: &Palette) {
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
    }

    let _ = (MAX_IMPORT_BYTES, RecordSubtree::new_empty);

    if keep {
        app.dialog = Some(dlg);
    }
}

fn draw_import_history_window(ctx: &egui::Context, app: &mut EditorApp, pal: &Palette) {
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
                        for entry in &app.document.import_history {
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

pub(crate) fn localized_import_history_mode<'a>(
    mode: &'a str,
    ex: &'a nestor_i18n::ExcelStrings,
) -> &'a str {
    match mode {
        "novo" | "new" => &ex.history_mode_new,
        "incrementar" | "append" => &ex.history_mode_append,
        "mesclar" | "merge" => &ex.history_mode_merge,
        "cli-incrementar" | "cli-append" => &ex.history_mode_cli_append,
        "cli-mesclar" | "cli-merge" => &ex.history_mode_cli_merge,
        _ => mode,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_hex_color_rejects_multibyte_utf8_without_panic() {
        assert_eq!(parse_hex_color("€€"), None);
        assert_eq!(parse_hex_color("中文"), None);
        assert_eq!(parse_hex_color("#€€"), None);
        assert_eq!(
            parse_hex_color("#112233"),
            Some(ColorRgba::new(0x11, 0x22, 0x33, 255))
        );
    }

    #[test]
    fn import_history_window_renders_without_active_dialog() {
        let mut app = EditorApp::new_with_prefs(
            nestor_i18n::Locale::PtBr,
            crate::prefs::UserSettings::default(),
            crate::prefs::AppSessionState::default(),
            None,
        );
        let pal = Palette::from_dark_with_fonts(false, app.fonts);
        app.dialog = None;
        app.show_import_history = true;

        let ctx = egui::Context::default();
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            draw_popovers_and_dialogs(ctx, &mut app, &pal);
        });
        assert!(
            ctx.memory(|m| m
                .area_rect(egui::Id::new("import_history_viewer_win"))
                .is_some()),
            "import history window must render even when app.dialog is None"
        );
    }
}
