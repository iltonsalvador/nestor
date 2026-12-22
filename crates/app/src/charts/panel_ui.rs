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

//! Interface não modal de configuração de gráficos (popover da Ribbon + painel lateral direito).
//!
//! Permite configurar minigráficos de preenchimento (atalho para Barra de Dados) e gráficos
//! de Gantt de irmãos (mapeamento de Tarefa, Início, Fim, Realizado e largura), sem janelas modais.

use super::color_ui::{draw_gantt_color_section, draw_gantt_legend, draw_gantt_scope_selector};
use crate::icons::Icon;
use crate::menu::{menu_item, menu_separator, primary_green_button, secondary_button, MenuItem};
use crate::state::EditorApp;
use crate::theme::Palette;
use nestor_core::{
    BlockChartDef, ChartId, ChartKind, ColorRgba, ConditionalFormatRule, ConditionalRuleKind,
    DataBarFill, FieldId, ThresholdValue, TypeId,
};
use nestor_view::suggest_gantt_fields;

/// Popover da Ribbon (`Gráficos ▾`): atalhos diretos para minigráfico de preenchimento e Gantt.
pub fn draw_charts_ribbon_popover(
    ui: &mut egui::Ui,
    app: &mut EditorApp,
    pal: &Palette,
    keep_open: &mut bool,
) {
    let t = app.t();
    ui.set_width(260.0);

    if menu_item(
        ui,
        MenuItem::new(&t.charts.menu_fill_bar).icon(Icon::ConditionalFormat),
        pal,
    )
    .1
    {
        if let Some(fid) = app.active_column_field_id() {
            let has_bar = app.document.schema.conditional_formats.iter().any(|r| {
                r.field_id == fid && matches!(r.kind, ConditionalRuleKind::DataBar { .. })
            });
            if !has_bar {
                let rule = ConditionalFormatRule::new(
                    fid,
                    ConditionalRuleKind::DataBar {
                        min: ThresholdValue::AutoMin,
                        max: ThresholdValue::AutoMax,
                        fill: DataBarFill::Solid,
                        color: ColorRgba::new(59, 130, 246, 255),
                        negative_color: None,
                        border_color: None,
                        show_value: true,
                    },
                );
                let lbl = t.conditional.add_rule.clone();
                app.add_conditional_rule(rule, &lbl);
            }
            app.open_cf_panel(Some(fid));
        }
        *keep_open = false;
    }

    if menu_item(
        ui,
        MenuItem::new(&t.charts.menu_gantt_block).icon(Icon::ChartGantt),
        pal,
    )
    .1
    {
        let target_tid = app.active_block_type_id();
        app.open_or_create_gantt_for_block(target_tid);
        *keep_open = false;
    }

    menu_separator(ui, pal);
    if menu_item(
        ui,
        MenuItem::new(&t.charts.menu_manage_charts).icon(Icon::ColumnGear),
        pal,
    )
    .1
    {
        let target_tid = app.active_block_type_id();
        app.open_charts_panel(Some(target_tid), None);
        *keep_open = false;
    }
}

/// Painel lateral direito não modal para configurar gráficos de irmãos (Gantt).
pub fn draw_charts_side_panel(ctx: &egui::Context, app: &mut EditorApp, pal: &Palette) {
    if !app.show_charts_panel {
        return;
    }
    let t = app.t();
    let mut open = app.show_charts_panel;

    egui::SidePanel::right("charts_side_panel")
        .resizable(true)
        .default_width(340.0)
        .min_width(290.0)
        .max_width(480.0)
        .frame(
            egui::Frame::new()
                .fill(pal.band_even)
                .stroke(egui::Stroke::new(1.0_f32, pal.ribbon_border))
                .inner_margin(egui::Margin::symmetric(12, 10)),
        )
        .show(ctx, |ui| {
            draw_panel_header(ui, &t.charts.panel_title, pal, &mut open);
            menu_separator(ui, pal);

            let mut charts = app.document.schema.charts.clone();
            let mut changed = false;

            if primary_green_button(ui, &t.charts.add_gantt, pal).clicked() {
                let target_tid = app
                    .charts_panel_type
                    .filter(|tid| app.document.schema.type_def(*tid).is_some())
                    .unwrap_or_else(|| app.active_block_type_id());
                if let Some(cfg) = suggest_gantt_fields(&app.document, target_tid) {
                    let chart = BlockChartDef::new_gantt(
                        target_tid,
                        t.charts.default_gantt_title.clone(),
                        cfg,
                    );
                    let new_id = chart.id;
                    charts.push(chart);
                    app.charts_panel_selected = Some(new_id);
                    app.charts_panel_type = Some(target_tid);
                    changed = true;
                }
            }
            ui.add_space(6.0);

            if charts.is_empty() {
                ui.label(
                    egui::RichText::new(&t.charts.no_charts_hint)
                        .size(pal.fonts.small)
                        .color(pal.text_muted),
                );
            } else {
                ensure_selected_chart(&charts, &mut app.charts_panel_selected);
                egui::ScrollArea::vertical().show(ui, |ui| {
                    draw_chart_list(ui, app, &mut charts, &mut changed);
                    let mut selected_idx = None;
                    if let Some(sel_id) = app.charts_panel_selected {
                        if let Some(idx) = charts.iter().position(|c| c.id == sel_id) {
                            menu_separator(ui, pal);
                            draw_gantt_editor(ui, app, pal, &mut charts[idx], &mut changed);
                            selected_idx = Some(idx);
                        }
                    }
                    ui.add_space(8.0);
                    let selected_ref = selected_idx.and_then(|i| charts.get(i));
                    draw_gantt_legend(ui, app, pal, selected_ref);
                });
            }

            if changed {
                let lbl = t.charts.op_update_charts.clone();
                app.set_charts(charts, &lbl);
            }
        });

    app.show_charts_panel = open;
}

fn draw_panel_header(ui: &mut egui::Ui, title: &str, pal: &Palette, open: &mut bool) {
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new(title)
                .size(pal.fonts.heading)
                .strong()
                .color(pal.text_primary),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button("×").clicked() {
                *open = false;
            }
        });
    });
}

fn ensure_selected_chart(charts: &[BlockChartDef], selected: &mut Option<ChartId>) {
    if selected.is_none_or(|id| !charts.iter().any(|c| c.id == id)) {
        *selected = charts.first().map(|c| c.id);
    }
}

fn draw_chart_list(
    ui: &mut egui::Ui,
    app: &mut EditorApp,
    charts: &mut Vec<BlockChartDef>,
    changed: &mut bool,
) {
    let delete_tip = app.t().charts.delete_chart.clone();
    let mut remove_idx: Option<usize> = None;
    for (idx, chart) in charts.iter_mut().enumerate() {
        let block_name = app
            .document
            .schema
            .type_def(chart.type_id)
            .map(|td| td.name.clone())
            .unwrap_or_else(|| "—".to_owned());
        let is_sel = app.charts_panel_selected == Some(chart.id);
        let lbl = format!("{} — {block_name}", chart.title);
        ui.horizontal(|ui| {
            if ui.checkbox(&mut chart.enabled, "").changed() {
                *changed = true;
            }
            if ui.selectable_label(is_sel, lbl).clicked() {
                app.charts_panel_selected = Some(chart.id);
                app.charts_panel_type = Some(chart.type_id);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.small_button("×").on_hover_text(&delete_tip).clicked() {
                    remove_idx = Some(idx);
                }
            });
        });
    }
    if let Some(idx) = remove_idx {
        charts.remove(idx);
        *changed = true;
    }
}

fn draw_chart_block_selector(
    ui: &mut egui::Ui,
    app: &EditorApp,
    pal: &Palette,
    chart: &mut BlockChartDef,
) -> bool {
    let mut changed = false;
    let t = app.t();
    let types: Vec<(TypeId, String)> = app
        .document
        .schema
        .preorder_types()
        .into_iter()
        .filter_map(|(tid, _)| {
            app.document
                .schema
                .type_def(tid)
                .map(|td| (tid, td.name.clone()))
        })
        .collect();
    let cur_block_name = types
        .iter()
        .find(|(tid, _)| *tid == chart.type_id)
        .map(|(_, n)| n.as_str())
        .unwrap_or("—");

    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new(&t.charts.block_label)
                .size(pal.fonts.small)
                .color(pal.text_muted),
        );
        egui::ComboBox::from_id_salt(("chart_block", chart.id))
            .selected_text(cur_block_name)
            .width(190.0)
            .show_ui(ui, |ui| {
                for (tid, name) in &types {
                    if ui.selectable_label(*tid == chart.type_id, name).clicked()
                        && *tid != chart.type_id
                    {
                        chart.type_id = *tid;
                        if let Some(cfg) = suggest_gantt_fields(&app.document, *tid) {
                            chart.kind = ChartKind::Gantt(cfg);
                        }
                        changed = true;
                    }
                }
            });
    });
    changed
}

fn draw_gantt_field_mappings(
    ui: &mut egui::Ui,
    app: &EditorApp,
    pal: &Palette,
    chart: &mut BlockChartDef,
) -> bool {
    let t = app.t();
    let scalars: Vec<(FieldId, String)> = app
        .document
        .schema
        .type_def(chart.type_id)
        .map(|td| td.scalar_fields().map(|f| (f.id, f.name.clone())).collect())
        .unwrap_or_default();

    let ChartKind::Gantt(cfg) = &mut chart.kind;
    let id_salt = chart.id;
    let mut changed = false;

    changed |= draw_optional_field_combo(
        ui,
        ("chart_task", id_salt),
        &t.charts.task_col_label,
        &t.charts.none_option,
        &scalars,
        &mut cfg.task_field,
        pal,
    );
    changed |= draw_required_field_combo(
        ui,
        ("chart_start", id_salt),
        &t.charts.start_col_label,
        &scalars,
        &mut cfg.start_field,
        pal,
    );
    changed |= draw_required_field_combo(
        ui,
        ("chart_end", id_salt),
        &t.charts.end_col_label,
        &scalars,
        &mut cfg.end_field,
        pal,
    );
    changed |= draw_optional_field_combo(
        ui,
        ("chart_prog", id_salt),
        &t.charts.progress_col_label,
        &t.charts.none_option,
        &scalars,
        &mut cfg.progress_field,
        pal,
    );
    changed
}

fn draw_chart_width_row(
    ui: &mut egui::Ui,
    app: &EditorApp,
    pal: &Palette,
    chart: &mut BlockChartDef,
) -> bool {
    let t = app.t();
    let mut changed = false;
    let mut w_u16 = chart.width_px;
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new(&t.charts.width_label)
                .size(pal.fonts.small)
                .color(pal.text_muted),
        );
        if ui
            .add(
                egui::Slider::new(
                    &mut w_u16,
                    BlockChartDef::MIN_WIDTH_PX..=BlockChartDef::MAX_WIDTH_PX,
                )
                .suffix(" px"),
            )
            .changed()
        {
            chart.width_px = w_u16;
            changed = true;
        }
    });
    changed
}

fn draw_gantt_editor(
    ui: &mut egui::Ui,
    app: &EditorApp,
    pal: &Palette,
    chart: &mut BlockChartDef,
    changed: &mut bool,
) {
    let t = app.t();
    *changed |= draw_chart_block_selector(ui, app, pal, chart);

    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new(&t.charts.title_label)
                .size(pal.fonts.small)
                .color(pal.text_muted),
        );
        if ui
            .add(egui::TextEdit::singleline(&mut chart.title).desired_width(190.0))
            .changed()
        {
            *changed = true;
        }
    });

    *changed |= draw_gantt_field_mappings(ui, app, pal, chart);
    ui.add_space(4.0);
    {
        let ChartKind::Gantt(cfg) = &mut chart.kind;
        *changed |= draw_gantt_scope_selector(ui, app, pal, cfg);
    }
    ui.add_space(4.0);
    *changed |= draw_chart_width_row(ui, app, pal, chart);
    ui.add_space(4.0);
    if secondary_button(ui, &t.charts.enabled_label, pal).clicked() {
        chart.enabled = !chart.enabled;
        *changed = true;
    }
    let ChartKind::Gantt(cfg) = &mut chart.kind;
    *changed |= draw_gantt_color_section(ui, app, pal, cfg);
}

fn draw_required_field_combo(
    ui: &mut egui::Ui,
    salt: (&str, ChartId),
    label: &str,
    scalars: &[(FieldId, String)],
    selected: &mut FieldId,
    pal: &Palette,
) -> bool {
    let mut changed = false;
    let cur_name = scalars
        .iter()
        .find(|(fid, _)| *fid == *selected)
        .map(|(_, n)| n.as_str())
        .unwrap_or("—");
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new(label)
                .size(pal.fonts.small)
                .color(pal.text_muted),
        );
        egui::ComboBox::from_id_salt(salt)
            .selected_text(cur_name)
            .width(175.0)
            .show_ui(ui, |ui| {
                for (fid, name) in scalars {
                    if ui.selectable_label(*fid == *selected, name).clicked() && *fid != *selected {
                        *selected = *fid;
                        changed = true;
                    }
                }
            });
    });
    changed
}

fn draw_optional_field_combo(
    ui: &mut egui::Ui,
    salt: (&str, ChartId),
    label: &str,
    none_label: &str,
    scalars: &[(FieldId, String)],
    selected: &mut Option<FieldId>,
    pal: &Palette,
) -> bool {
    let mut changed = false;
    let cur_name = selected
        .and_then(|s| scalars.iter().find(|(fid, _)| *fid == s))
        .map(|(_, n)| n.as_str())
        .unwrap_or(none_label);
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new(label)
                .size(pal.fonts.small)
                .color(pal.text_muted),
        );
        egui::ComboBox::from_id_salt(salt)
            .selected_text(cur_name)
            .width(175.0)
            .show_ui(ui, |ui| {
                if ui
                    .selectable_label(selected.is_none(), none_label)
                    .clicked()
                    && selected.is_some()
                {
                    *selected = None;
                    changed = true;
                }
                for (fid, name) in scalars {
                    if ui.selectable_label(*selected == Some(*fid), name).clicked()
                        && *selected != Some(*fid)
                    {
                        *selected = Some(*fid);
                        changed = true;
                    }
                }
            });
    });
    changed
}
