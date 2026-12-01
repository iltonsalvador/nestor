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

use crate::state::EditorApp;
use crate::theme::Palette;
use nestor_core::{DataOp, NaiveDate, Operation, ScalarKind};
use nestor_format::parse_user_input_with_format;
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
            let addr_label = if let Some(Selection::Records(rids)) = &app.view.selection {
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

            let has_cell = matches!(app.active_target, Some(GridTarget::Cell(_)));
            let edit_resp = ui.add_enabled(
                has_cell,
                egui::TextEdit::singleline(&mut app.address_bar_buffer)
                    .id(egui::Id::new("address_bar_input"))
                    .desired_width(ui.available_width())
                    .hint_text(&t.address_bar.input_hint),
            );

            if edit_resp.changed() {
                app.address_bar_dirty = true;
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
        });
    });
}

fn commit_address_bar(app: &mut EditorApp) {
    let t = app.t();
    let Some(GridTarget::Cell(addr)) = app.active_target else {
        return;
    };
    let (kind, col_fmt) = app
        .document
        .schema
        .find_field(addr.field_id)
        .map(|(_, f)| {
            (
                f.scalar_kind().unwrap_or(ScalarKind::Text),
                f.format.clone(),
            )
        })
        .unwrap_or((ScalarKind::Text, Default::default()));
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
    app.apply_op(
        Operation::Data(DataOp::SetCellValue {
            address: addr,
            value: parsed,
        }),
        &t.messages.op_edit_cell_bar,
    );
}
