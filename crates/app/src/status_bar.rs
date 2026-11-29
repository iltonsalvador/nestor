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

use crate::state::EditorApp;
use crate::theme::Palette;
use nestor_i18n::{fmt1, fmt2, fmt4};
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
                    ui.label(egui::RichText::new(format!("⚠ {err}")).color(pal.invalid_fg));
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
                ui.label(egui::RichText::new(format!("ℹ {warn_text}")).size(pal.fonts.small));
            });
    }

    egui::Frame::new()
        .fill(pal.ribbon_bg)
        .inner_margin(egui::Margin::symmetric(8, 4))
        .stroke(egui::Stroke::new(1.0_f32, pal.ribbon_border))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(&app.status_message).size(pal.fonts.small));
                ui.separator();

                let addr_str = if let Some(Selection::Records(rids)) = &app.view.selection {
                    if let Some(&first_rid) = rids.first() {
                        app.document.readable_record_address_with_fallbacks(
                            first_rid,
                            &t.schema_defaults.fallback_collection,
                            &t.schema_defaults.fallback_record,
                        )
                    } else {
                        "—".to_string()
                    }
                } else if let Some(Selection::Columns { type_id, fields }) = &app.view.selection {
                    let block_path = app.document.schema.block_path(*type_id).join(" › ");
                    if fields.len() == 1 {
                        let fname = app
                            .document
                            .schema
                            .find_field(fields[0])
                            .map(|(_, f)| f.name.as_str())
                            .unwrap_or(&t.address_bar.fallback_column);
                        fmt2(&t.address_bar.col_single, block_path, fname)
                    } else {
                        fmt2(&t.address_bar.col_multi, block_path, fields.len())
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
                let counts_text = if app.view.has_active_filters() || hidden_total > 0 {
                    fmt4(
                        &t.status_bar.counts_filtered,
                        vis_roots,
                        tot_roots,
                        root_name,
                        hidden_total,
                    )
                } else {
                    fmt1(&t.status_bar.counts_total, tot_roots)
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

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        egui::RichText::new(&t.status_bar.local_mode)
                            .size(pal.fonts.small)
                            .color(pal.text_muted),
                    );
                    ui.separator();

                    let saved_text = if app.history.is_dirty() {
                        egui::RichText::new(&t.status_bar.unsaved)
                            .size(pal.fonts.small)
                            .color(pal.invalid_fg)
                            .strong()
                    } else {
                        egui::RichText::new(&t.status_bar.saved)
                            .size(pal.fonts.small)
                            .color(pal.text_accent)
                            .strong()
                    };
                    ui.label(saved_text);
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
