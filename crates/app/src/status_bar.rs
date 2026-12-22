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

//! Barra de status inferior com endereço, contagens, resumo rápido e avisos.
//!
//! Exibe métricas da seleção (`Soma`, `Média`, `Contagem`) e alertas não bloqueantes
//! (como arquivo em pasta sincronizada/rede) sem interromper o fluxo de edição
//! (`docs/02-interface-e-interacao.md`).

use crate::icons::{draw_icon, Icon};
use crate::prefs::{MAX_UI_ZOOM, MIN_UI_ZOOM};
use crate::state::EditorApp;
use crate::theme::Palette;
use nestor_i18n::{fmt1, fmt2, fmt4, Locale};
use nestor_layout::GridTarget;
use nestor_store::SyncWarningKind;
use nestor_view::Selection;

pub fn draw_status_bar(ui: &mut egui::Ui, app: &mut EditorApp, pal: &Palette) {
    let t = app.t();

    // Banner opcional de erro ou pasta sincronizada
    if let Some(err) = app.error_banner.clone() {
        egui::Frame::new()
            .fill(pal.invalid_bg)
            .inner_margin(egui::Margin::symmetric(8, 4))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    let (icon_rect, _) =
                        ui.allocate_exact_size(egui::vec2(14.0, 14.0), egui::Sense::hover());
                    draw_icon(ui.painter(), icon_rect, Icon::Warning, pal.invalid_fg);
                    ui.label(egui::RichText::new(err).color(pal.invalid_fg));
                    if ui.small_button(&t.status_bar.close).clicked() {
                        app.error_banner = None;
                    }
                });
            });
    } else if let Some(warn) = &app.sync_warning {
        let warn_text = match warn {
            SyncWarningKind::NetworkShare => t.messages.sync_network.clone(),
            SyncWarningKind::SyncedFolder(marker) => fmt1(&t.messages.sync_folder, marker),
            SyncWarningKind::RemoteMount => t.messages.sync_remote.clone(),
        };
        egui::Frame::new()
            .fill(if pal.dark_mode {
                egui::Color32::from_rgb(66, 52, 24)
            } else {
                egui::Color32::from_rgb(255, 244, 206)
            })
            .inner_margin(egui::Margin::symmetric(8, 3))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    let (icon_rect, _) =
                        ui.allocate_exact_size(egui::vec2(13.0, 13.0), egui::Sense::hover());
                    draw_icon(ui.painter(), icon_rect, Icon::Info, pal.text_muted);
                    ui.label(egui::RichText::new(warn_text).size(pal.fonts.small));
                });
            });
    }

    egui::Frame::new()
        .fill(pal.ribbon_bg)
        .inner_margin(egui::Margin::symmetric(8, 4))
        .stroke(egui::Stroke::new(1.0_f32, pal.ribbon_border))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                if app.is_saving() {
                    ui.label(
                        egui::RichText::new(&t.messages.saving_in_progress)
                            .size(pal.fonts.small)
                            .strong()
                            .color(pal.accent),
                    );
                } else if app.is_opening() {
                    ui.label(
                        egui::RichText::new(&t.messages.opening_in_progress)
                            .size(pal.fonts.small)
                            .strong()
                            .color(pal.accent),
                    );
                } else {
                    ui.label(egui::RichText::new(&app.status_message).size(pal.fonts.small));
                }
                ui.separator();

                let addr_str = if let Some(Selection::AllVisible) = &app.view.selection {
                    if let Some(&first_rid) = app.view_cache.visible_roots.first() {
                        app.document.readable_record_address_with_fallbacks(
                            first_rid,
                            &t.schema_defaults.fallback_collection,
                            &t.schema_defaults.fallback_record,
                        )
                    } else {
                        "—".to_string()
                    }
                } else if let Some(Selection::Records(rids)) = &app.view.selection {
                    if let Some(&first_rid) = rids.first() {
                        app.document.readable_record_address_with_fallbacks(
                            first_rid,
                            &t.schema_defaults.fallback_collection,
                            &t.schema_defaults.fallback_record,
                        )
                    } else {
                        "—".to_string()
                    }
                } else if let Some(Selection::Columns(cols)) = &app.view.selection {
                    if let Some(&(first_tid, first_fid)) = cols.first() {
                        let block_path = app.document.schema.block_path(first_tid).join(" › ");
                        if cols.len() == 1 {
                            let fname = app
                                .document
                                .schema
                                .find_field(first_fid)
                                .map(|(_, f)| f.name.as_str())
                                .unwrap_or(&t.address_bar.fallback_column);
                            fmt2(&t.address_bar.col_single, block_path, fname)
                        } else if cols.iter().all(|(tid, _)| *tid == first_tid) {
                            fmt2(&t.address_bar.col_multi, block_path, cols.len())
                        } else {
                            fmt2(
                                &t.address_bar.col_multi,
                                &t.address_bar.fallback_block,
                                cols.len(),
                            )
                        }
                    } else {
                        String::new()
                    }
                } else {
                    match &app.active_target {
                        Some(GridTarget::Cell(a)) => app.document.readable_address_with_fallbacks(
                            *a,
                            &t.schema_defaults.fallback_collection,
                            &t.schema_defaults.fallback_record,
                            &t.schema_defaults.fallback_field,
                        ),
                        _ => "—".to_string(),
                    }
                };
                ui.label(
                    egui::RichText::new(addr_str)
                        .size(pal.fonts.small)
                        .color(pal.text_accent)
                        .strong(),
                );
                ui.separator();

                let vis_roots = app.view_cache.visible_roots.len();
                let tot_roots = app.document.root_records.len();
                let hidden_total: usize = app.view_cache.hidden_counts.values().sum();
                let root_name = app
                    .document
                    .schema
                    .type_def(app.document.schema.root_type)
                    .map(|td| td.name.to_lowercase())
                    .unwrap_or_else(|| t.status_bar.fallback_records_plural.clone());
                let vis_s = format_int_grouped(vis_roots, app.locale);
                let tot_s = format_int_grouped(tot_roots, app.locale);
                let counts_text = if app.view.has_active_filters() {
                    if hidden_total > 0 {
                        fmt4(
                            &t.status_bar.counts_filtered,
                            &vis_s,
                            &tot_s,
                            root_name,
                            format_int_grouped(hidden_total, app.locale),
                        )
                    } else {
                        fmt4(
                            &t.status_bar.counts_filtered_active,
                            &vis_s,
                            &tot_s,
                            root_name,
                            "",
                        )
                    }
                } else if hidden_total > 0 {
                    fmt4(
                        &t.status_bar.counts_filtered,
                        &vis_s,
                        &tot_s,
                        root_name,
                        format_int_grouped(hidden_total, app.locale),
                    )
                } else {
                    fmt1(&t.status_bar.counts_total, &tot_s)
                };
                ui.label(
                    egui::RichText::new(counts_text)
                        .size(pal.fonts.small)
                        .color(pal.text_muted),
                );
                if app.view.has_hidden_records()
                    && ui
                        .small_button(&t.status_bar.unhide_btn)
                        .on_hover_text(&t.status_bar.unhide_tip)
                        .clicked()
                {
                    app.unhide_all_records();
                }
                if (!app.merge_highlight_cells.is_empty()
                    || !app.merge_highlight_records.is_empty())
                    && ui.small_button(&t.status_bar.clear_merge_hl_btn).clicked()
                {
                    app.clear_merge_highlights();
                }

                let err_cnt = app.formula_error_cells().len();
                if err_cnt > 0 {
                    let err_txt = if err_cnt == 1 {
                        t.formulas.error_count_one.clone()
                    } else {
                        fmt1(&t.formulas.error_count_many, err_cnt)
                    };
                    let err_btn = egui::Button::new(
                        egui::RichText::new(err_txt)
                            .size(pal.fonts.small)
                            .color(pal.invalid_fg),
                    )
                    .fill(pal.invalid_bg)
                    .stroke(egui::Stroke::new(1.0_f32, pal.invalid_fg));
                    if ui
                        .add(err_btn)
                        .on_hover_text(&t.formulas.error_jump_tooltip)
                        .clicked()
                    {
                        app.jump_to_next_formula_error();
                    }
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    // Zoom controls on the far right (RTL places first item rightmost).
                    let zoom_pct = (app.ui_zoom * 100.0).round() as i32;
                    let can_zoom_in = app.ui_zoom + 0.001 < MAX_UI_ZOOM;
                    let can_zoom_out = app.ui_zoom - 0.001 > MIN_UI_ZOOM;
                    if ui
                        .add_enabled(
                            can_zoom_in,
                            egui::Button::new(egui::RichText::new("+").size(pal.fonts.small))
                                .min_size(egui::vec2(20.0, 18.0)),
                        )
                        .on_hover_text(&t.status_bar.zoom_in_tip)
                        .clicked()
                    {
                        app.set_ui_zoom(ui.ctx(), app.ui_zoom + 0.1);
                    }
                    if ui
                        .add(
                            egui::Button::new(
                                egui::RichText::new(format!("{zoom_pct}%"))
                                    .size(pal.fonts.small)
                                    .color(pal.text_muted),
                            )
                            .frame(false)
                            .min_size(egui::vec2(40.0, 18.0)),
                        )
                        .on_hover_text(&t.status_bar.zoom_reset_tip)
                        .clicked()
                    {
                        app.set_ui_zoom(ui.ctx(), 1.0);
                    }
                    if ui
                        .add_enabled(
                            can_zoom_out,
                            egui::Button::new(egui::RichText::new("−").size(pal.fonts.small))
                                .min_size(egui::vec2(20.0, 18.0)),
                        )
                        .on_hover_text(&t.status_bar.zoom_out_tip)
                        .clicked()
                    {
                        app.set_ui_zoom(ui.ctx(), app.ui_zoom - 0.1);
                    }

                    ui.separator();

                    ui.label(
                        egui::RichText::new(&t.status_bar.local_mode)
                            .size(pal.fonts.small)
                            .color(pal.text_muted),
                    );
                    ui.separator();

                    let unsaved = app.has_unsaved_changes();
                    let (dot_color, saved_label) = if unsaved {
                        (pal.invalid_fg, &t.status_bar.unsaved)
                    } else {
                        (pal.text_accent, &t.status_bar.saved)
                    };
                    ui.label(
                        egui::RichText::new(saved_label)
                            .size(pal.fonts.small)
                            .color(dot_color)
                            .strong(),
                    );
                    let (dot_rect, _) =
                        ui.allocate_exact_size(egui::vec2(8.0, 8.0), egui::Sense::hover());
                    ui.painter()
                        .circle_filled(dot_rect.center(), 3.5, dot_color);
                    ui.separator();

                    let (cur, total) = app.history.position();
                    ui.label(
                        egui::RichText::new(fmt2(&t.status_bar.undo_pos, cur, total))
                            .size(pal.fonts.small)
                            .color(pal.text_muted),
                    );

                    if let Some(summary) = &app.quick_summary {
                        ui.separator();
                        ui.label(egui::RichText::new(summary).size(pal.fonts.small).strong());
                    }
                });
            });
        });
}

fn format_int_grouped(n: usize, locale: Locale) -> String {
    let sep = match locale {
        Locale::PtBr | Locale::Es => '.',
        Locale::Fr => ' ',
        Locale::En | Locale::ZhCn => ',',
    };
    let s = n.to_string();
    let bytes = s.as_bytes();
    let len = bytes.len();
    if len <= 3 {
        return s;
    }
    let mut out = String::with_capacity(len + len / 3);
    for (idx, &b) in bytes.iter().enumerate() {
        if idx > 0 && (len - idx).is_multiple_of(3) {
            out.push(sep);
        }
        out.push(b as char);
    }
    out
}
