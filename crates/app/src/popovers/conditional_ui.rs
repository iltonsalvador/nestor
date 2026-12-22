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

//! UI não modal de Formatação Condicional (`0.4.0`).

use super::*;
use crate::icons::draw_conditional_icon;
use nestor_core::{
    ColorScaleStop, ConditionalFormatRule, ConditionalRuleKind, DataBarFill, FieldId, Format,
    HighlightCondition, IconSetStyle, RelativeDateKind, ThresholdValue, UnderlineStyle,
    UniqueScope,
};
use nestor_formulas::{canonical_to_display, compile_user_formula, DependencyGraph, FormulaLocale};

const QUICK_PALETTE: &[ColorRgba] = &[
    ColorRgba::new(0, 0, 0, 255),
    ColorRgba::new(255, 255, 255, 255),
    ColorRgba::new(156, 0, 6, 255),
    ColorRgba::new(220, 68, 68, 255),
    ColorRgba::new(255, 199, 206, 255),
    ColorRgba::new(156, 101, 0, 255),
    ColorRgba::new(255, 235, 156, 255),
    ColorRgba::new(0, 97, 0, 255),
    ColorRgba::new(198, 239, 206, 255),
    ColorRgba::new(15, 76, 129, 255),
    ColorRgba::new(99, 142, 198, 255),
    ColorRgba::new(217, 234, 247, 255),
];

pub(super) fn draw_conditional_format_popover(
    ui: &mut egui::Ui,
    app: &mut EditorApp,
    pal: &Palette,
    keep_open: &mut bool,
) {
    let t = app.t();
    ui.set_width(290.0);
    let target_fid = app.active_column_field_id();

    menu_section_label(ui, &t.conditional.sec_highlight, pal);
    if let Some(fid) = target_fid {
        let red_style = Format {
            foreground: Some(ColorRgba::new(156, 0, 6, 255)),
            background: Some(ColorRgba::new(255, 199, 206, 255)),
            ..Format::default()
        };
        let green_style = Format {
            foreground: Some(ColorRgba::new(0, 97, 0, 255)),
            background: Some(ColorRgba::new(198, 239, 206, 255)),
            ..Format::default()
        };
        let yellow_style = Format {
            foreground: Some(ColorRgba::new(156, 101, 0, 255)),
            background: Some(ColorRgba::new(255, 235, 156, 255)),
            ..Format::default()
        };

        for (label, cond, style) in [
            (
                t.conditional.cond_gt.as_str(),
                HighlightCondition::GreaterThan("0".into()),
                green_style.clone(),
            ),
            (
                t.conditional.cond_lt.as_str(),
                HighlightCondition::LessThan("0".into()),
                red_style.clone(),
            ),
            (
                t.conditional.cond_between.as_str(),
                HighlightCondition::Between {
                    min: "0".into(),
                    max: "100".into(),
                },
                yellow_style.clone(),
            ),
            (
                t.conditional.cond_contains.as_str(),
                HighlightCondition::Contains(String::new()),
                yellow_style,
            ),
            (
                t.conditional.cond_duplicate.as_str(),
                HighlightCondition::Duplicate,
                red_style,
            ),
            (
                t.conditional.cond_above_avg.as_str(),
                HighlightCondition::AboveAverage,
                green_style,
            ),
            (
                t.conditional.cond_formula.as_str(),
                HighlightCondition::Formula(String::new()),
                Format {
                    bold: Some(true),
                    foreground: Some(ColorRgba::new(15, 76, 129, 255)),
                    background: Some(ColorRgba::new(217, 234, 247, 255)),
                    ..Format::default()
                },
            ),
        ] {
            if menu_item(ui, MenuItem::new(label), pal).1 {
                let rule = ConditionalFormatRule::new(
                    fid,
                    ConditionalRuleKind::Highlight {
                        condition: cond,
                        style,
                    },
                );
                app.add_conditional_rule(rule, &t.conditional.op_update_rules.clone());
                app.open_cf_panel(Some(fid));
                *keep_open = false;
            }
        }

        menu_separator(ui, pal);
        menu_section_label(ui, &t.conditional.sec_data_bars, pal);
        ui.horizontal(|ui| {
            ui.add_space(6.0);
            for (col, fill, tip) in [
                (
                    ColorRgba::new(99, 142, 198, 255),
                    DataBarFill::Gradient,
                    "Azul (gradiente)",
                ),
                (
                    ColorRgba::new(99, 195, 132, 255),
                    DataBarFill::Gradient,
                    "Verde (gradiente)",
                ),
                (
                    ColorRgba::new(255, 85, 90, 255),
                    DataBarFill::Gradient,
                    "Vermelho (gradiente)",
                ),
                (
                    ColorRgba::new(255, 182, 40, 255),
                    DataBarFill::Gradient,
                    "Laranja (gradiente)",
                ),
                (
                    ColorRgba::new(99, 142, 198, 255),
                    DataBarFill::Solid,
                    "Azul (sólido)",
                ),
                (
                    ColorRgba::new(99, 195, 132, 255),
                    DataBarFill::Solid,
                    "Verde (sólido)",
                ),
            ] {
                let (rect, resp) =
                    ui.allocate_exact_size(egui::vec2(40.0, 22.0), egui::Sense::click());
                ui.painter().rect(
                    rect,
                    egui::CornerRadius::same(3),
                    if resp.hovered() {
                        pal.btn_hover
                    } else {
                        pal.band_even
                    },
                    egui::Stroke::new(1.0_f32, pal.ribbon_border),
                    egui::StrokeKind::Inside,
                );
                let inner = rect.shrink(3.0);
                let bar_w = inner.width() * 0.72;
                let bar_r = egui::Rect::from_min_size(inner.min, egui::vec2(bar_w, inner.height()));
                let c32 = EditorApp::to_color32(col);
                if fill == DataBarFill::Solid {
                    ui.painter()
                        .rect_filled(bar_r, egui::CornerRadius::same(1), c32);
                } else {
                    let mut mesh = egui::Mesh::default();
                    let light = egui::Color32::from_rgba_unmultiplied(
                        c32.r().saturating_add((255 - c32.r()) / 2),
                        c32.g().saturating_add((255 - c32.g()) / 2),
                        c32.b().saturating_add((255 - c32.b()) / 2),
                        220,
                    );
                    mesh.vertices.extend_from_slice(&[
                        egui::epaint::Vertex {
                            pos: bar_r.left_top(),
                            uv: egui::epaint::WHITE_UV,
                            color: c32,
                        },
                        egui::epaint::Vertex {
                            pos: bar_r.right_top(),
                            uv: egui::epaint::WHITE_UV,
                            color: light,
                        },
                        egui::epaint::Vertex {
                            pos: bar_r.right_bottom(),
                            uv: egui::epaint::WHITE_UV,
                            color: light,
                        },
                        egui::epaint::Vertex {
                            pos: bar_r.left_bottom(),
                            uv: egui::epaint::WHITE_UV,
                            color: c32,
                        },
                    ]);
                    mesh.indices.extend_from_slice(&[0, 1, 2, 0, 2, 3]);
                    ui.painter().add(egui::Shape::mesh(mesh));
                }
                if resp.on_hover_text(tip).clicked() {
                    let rule = ConditionalFormatRule::new(
                        fid,
                        ConditionalRuleKind::DataBar {
                            min: ThresholdValue::AutoMin,
                            max: ThresholdValue::AutoMax,
                            fill,
                            color: col,
                            negative_color: Some(ColorRgba::new(220, 68, 68, 255)),
                            border_color: None,
                            show_value: true,
                        },
                    );
                    app.add_conditional_rule(rule, &t.conditional.op_update_rules.clone());
                    *keep_open = false;
                }
            }
        });

        menu_separator(ui, pal);
        menu_section_label(ui, &t.conditional.sec_color_scales, pal);
        let scales: &[(ColorRgba, Option<ColorRgba>, ColorRgba, &str)] = &[
            (
                ColorRgba::new(248, 105, 107, 255),
                Some(ColorRgba::new(255, 235, 132, 255)),
                ColorRgba::new(99, 190, 123, 255),
                "Vermelho → Amarelo → Verde",
            ),
            (
                ColorRgba::new(99, 190, 123, 255),
                Some(ColorRgba::new(255, 235, 132, 255)),
                ColorRgba::new(248, 105, 107, 255),
                "Verde → Amarelo → Vermelho",
            ),
            (
                ColorRgba::new(90, 138, 198, 255),
                Some(ColorRgba::new(252, 252, 255, 255)),
                ColorRgba::new(248, 105, 107, 255),
                "Azul → Branco → Vermelho",
            ),
            (
                ColorRgba::new(252, 252, 255, 255),
                None,
                ColorRgba::new(99, 190, 123, 255),
                "Branco → Verde",
            ),
            (
                ColorRgba::new(252, 252, 255, 255),
                None,
                ColorRgba::new(90, 138, 198, 255),
                "Branco → Azul",
            ),
        ];
        ui.horizontal(|ui| {
            ui.add_space(6.0);
            for &(c_min, c_mid, c_max, tip) in scales {
                let (rect, resp) =
                    ui.allocate_exact_size(egui::vec2(48.0, 20.0), egui::Sense::click());
                let inner = rect.shrink(2.0);
                let steps = 8usize;
                let sw = inner.width() / (steps as f32);
                for s in 0..steps {
                    let frac = (s as f32) / ((steps - 1) as f32);
                    let c = if let Some(cm) = c_mid {
                        if frac <= 0.5 {
                            nestor_view::interpolate_color(c_min, cm, frac * 2.0)
                        } else {
                            nestor_view::interpolate_color(cm, c_max, (frac - 0.5) * 2.0)
                        }
                    } else {
                        nestor_view::interpolate_color(c_min, c_max, frac)
                    };
                    let seg = egui::Rect::from_min_size(
                        egui::pos2(inner.left() + (s as f32) * sw, inner.top()),
                        egui::vec2(sw + 0.5, inner.height()),
                    );
                    ui.painter().rect_filled(
                        seg,
                        egui::CornerRadius::ZERO,
                        EditorApp::to_color32(c),
                    );
                }
                ui.painter().rect_stroke(
                    rect,
                    egui::CornerRadius::same(3),
                    egui::Stroke::new(
                        1.0_f32,
                        if resp.hovered() {
                            pal.accent
                        } else {
                            pal.ribbon_border
                        },
                    ),
                    egui::StrokeKind::Inside,
                );
                if resp.on_hover_text(tip).clicked() {
                    let rule = ConditionalFormatRule::new(
                        fid,
                        ConditionalRuleKind::ColorScale {
                            min: ColorScaleStop {
                                value: ThresholdValue::AutoMin,
                                color: c_min,
                            },
                            mid: c_mid.map(|mc| ColorScaleStop {
                                value: ThresholdValue::Percentile(Decimal::from_i64(50)),
                                color: mc,
                            }),
                            max: ColorScaleStop {
                                value: ThresholdValue::AutoMax,
                                color: c_max,
                            },
                        },
                    );
                    app.add_conditional_rule(rule, &t.conditional.op_update_rules.clone());
                    *keep_open = false;
                }
            }
        });

        menu_separator(ui, pal);
        menu_section_label(ui, &t.conditional.sec_icon_sets, pal);
        let quick_icons = [
            IconSetStyle::TrafficLights3,
            IconSetStyle::TrafficLights3Rimmed,
            IconSetStyle::TrafficLights4,
            IconSetStyle::Arrows3,
            IconSetStyle::Arrows5,
            IconSetStyle::Symbols3,
            IconSetStyle::Flags3,
            IconSetStyle::Stars3,
            IconSetStyle::Ratings4,
            IconSetStyle::Quarters5,
        ];
        ui.horizontal_wrapped(|ui| {
            ui.add_space(6.0);
            for style in quick_icons {
                let n = style.level_count();
                let w = (n as f32) * 16.0 + 8.0;
                let (rect, resp) =
                    ui.allocate_exact_size(egui::vec2(w, 22.0), egui::Sense::click());
                ui.painter().rect(
                    rect,
                    egui::CornerRadius::same(3),
                    if resp.hovered() {
                        pal.btn_hover
                    } else {
                        pal.band_even
                    },
                    egui::Stroke::new(1.0_f32, pal.ribbon_border),
                    egui::StrokeKind::Inside,
                );
                for lvl in 0..n {
                    let ic_r = egui::Rect::from_center_size(
                        egui::pos2(rect.left() + 12.0 + (lvl as f32) * 15.0, rect.center().y),
                        egui::vec2(13.0, 13.0),
                    );
                    draw_conditional_icon(ui.painter(), ic_r, style, lvl);
                }
                if resp.on_hover_text(icon_style_label(style, t)).clicked() {
                    let rule = ConditionalFormatRule::new(
                        fid,
                        ConditionalRuleKind::IconSet {
                            style,
                            thresholds: style.default_thresholds(),
                            reverse_order: false,
                            show_icon_only: false,
                        },
                    );
                    app.add_conditional_rule(rule, &t.conditional.op_update_rules.clone());
                    *keep_open = false;
                }
            }
        });
    }

    menu_separator(ui, pal);
    if menu_item(
        ui,
        MenuItem::new(&t.conditional.manage_rules).icon(Icon::ConditionalFormat),
        pal,
    )
    .1
    {
        app.open_cf_panel(target_fid);
        *keep_open = false;
    }
    if let Some(fid) = target_fid {
        let has_col_rules = app
            .document
            .schema
            .conditional_formats
            .iter()
            .any(|r| r.field_id == fid);
        if menu_item(
            ui,
            MenuItem::new(&t.conditional.clear_col_rules)
                .icon(Icon::Eraser)
                .enabled(has_col_rules),
            pal,
        )
        .1
        {
            app.clear_conditional_rules_for_field(fid);
            *keep_open = false;
        }
    }
    if menu_item(
        ui,
        MenuItem::new(&t.conditional.clear_all_rules)
            .icon(Icon::Trash)
            .destructive(true)
            .enabled(!app.document.schema.conditional_formats.is_empty()),
        pal,
    )
    .1
    {
        app.clear_all_conditional_rules();
        *keep_open = false;
    }
}

/// Painel lateral direito não modal de gerenciamento e edição ao vivo de regras condicionais (`0.4.0`).
pub fn draw_conditional_side_panel(ctx: &egui::Context, app: &mut EditorApp, pal: &Palette) {
    if !app.show_cf_panel {
        return;
    }
    let t = app.t();
    let mut open = app.show_cf_panel;

    egui::SidePanel::right("cf_side_panel")
        .resizable(true)
        .default_width(372.0)
        .min_width(310.0)
        .max_width(540.0)
        .frame(
            egui::Frame::new()
                .fill(pal.ribbon_bg)
                .inner_margin(egui::Margin::same(10))
                .stroke(egui::Stroke::new(1.0_f32, pal.ribbon_border)),
        )
        .show(ctx, |ui| {
            // Cabeçalho fixo do painel
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new(&t.conditional.panel_title)
                        .strong()
                        .size(pal.fonts.heading.min(15.0))
                        .color(pal.text_primary),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let (cr, cresp) =
                        ui.allocate_exact_size(egui::vec2(22.0, 22.0), egui::Sense::click());
                    if cresp.hovered() {
                        ui.painter()
                            .rect_filled(cr, egui::CornerRadius::same(4), pal.accent_soft);
                    }
                    draw_icon(ui.painter(), cr.shrink(5.0), Icon::Close, pal.text_primary);
                    if cresp.on_hover_text(&t.title_bar.close_tooltip).clicked() {
                        open = false;
                    }
                });
            });
            ui.separator();

            // Coleta metadados de colunas escalares para filtro e nomes legíveis
            let mut name_counts: std::collections::HashMap<String, usize> =
                std::collections::HashMap::new();
            let all_fields: Vec<(FieldId, String, String)> = app
                .document
                .schema
                .preorder_types()
                .into_iter()
                .flat_map(|(tid, _)| {
                    let td = &app.document.schema.types[&tid];
                    let block_name = td.name.clone();
                    td.scalar_fields()
                        .map(|f| {
                            *name_counts.entry(f.name.clone()).or_insert(0) += 1;
                            (f.id, format!("{block_name} › {}", f.name), f.name.clone())
                        })
                        .collect::<Vec<_>>()
                })
                .collect();

            let mut rules = app.document.schema.conditional_formats.clone();
            let mut changed = false;

            egui::ScrollArea::vertical()
                .id_salt("cf_panel_main_scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    // ── Seção 1: Coluna ─────────────────────────────────────────────
                    draw_cf_section(ui, &t.conditional.sec_column, pal, |ui| {
                        ui.horizontal(|ui| {
                            let selected_lbl = match app.cf_panel_field {
                                None => t.conditional.show_all_cols.clone(),
                                Some(fid) => all_fields
                                    .iter()
                                    .find(|(id, _, _)| *id == fid)
                                    .map(|(_, full, _)| full.clone())
                                    .unwrap_or_else(|| t.conditional.show_this_col.clone()),
                            };
                            let combo_w = (ui.available_width() - 108.0).clamp(130.0, 260.0);
                            egui::ComboBox::from_id_salt("cf_panel_col_filter")
                                .selected_text(selected_lbl)
                                .width(combo_w)
                                .show_ui(ui, |ui| {
                                    if ui
                                        .selectable_label(
                                            app.cf_panel_field.is_none(),
                                            &t.conditional.show_all_cols,
                                        )
                                        .clicked()
                                    {
                                        app.cf_panel_field = None;
                                    }
                                    for (fid, full_name, _) in &all_fields {
                                        if ui
                                            .selectable_label(
                                                app.cf_panel_field == Some(*fid),
                                                full_name,
                                            )
                                            .clicked()
                                        {
                                            app.cf_panel_field = Some(*fid);
                                        }
                                    }
                                });

                            let add_fid = app
                                .cf_panel_field
                                .or_else(|| app.active_column_field_id())
                                .or_else(|| all_fields.first().map(|(id, _, _)| *id));
                            if let Some(fid) = add_fid {
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if primary_green_button(ui, &t.conditional.add_rule, pal)
                                            .clicked()
                                        {
                                            let new_rule = ConditionalFormatRule::new(
                                                fid,
                                                ConditionalRuleKind::Highlight {
                                                    condition: HighlightCondition::GreaterThan(
                                                        "0".into(),
                                                    ),
                                                    style: Format {
                                                        foreground: Some(ColorRgba::new(
                                                            0, 97, 0, 255,
                                                        )),
                                                        background: Some(ColorRgba::new(
                                                            198, 239, 206, 255,
                                                        )),
                                                        ..Format::default()
                                                    },
                                                },
                                            );
                                            let new_id = new_rule.id;
                                            rules.push(new_rule);
                                            app.cf_panel_selected = Some(new_id);
                                            app.cf_formula_draft.clear();
                                            app.cf_formula_err = None;
                                            changed = true;
                                        }
                                    },
                                );
                            }
                        });
                    });

                    ui.add_space(6.0);

                    let visible_indices: Vec<usize> = rules
                        .iter()
                        .enumerate()
                        .filter(|(_, r)| app.cf_panel_field.is_none_or(|fid| r.field_id == fid))
                        .map(|(i, _)| i)
                        .collect();

                    // ── Seção 2: Regras ─────────────────────────────────────────────
                    let mut delete_idx: Option<usize> = None;
                    let drag_mem_id = egui::Id::new("cf_panel_drag_rule_id");
                    let mut dragging_id: Option<nestor_core::ConditionalFormatId> =
                        ctx.data(|d| d.get_temp(drag_mem_id));

                    draw_cf_section(ui, &t.conditional.sec_rules, pal, |ui| {
                        if visible_indices.is_empty() {
                            ui.label(
                                egui::RichText::new(&t.conditional.no_rules)
                                    .size(pal.fonts.body)
                                    .color(pal.text_muted),
                            );
                            return;
                        }

                        if app
                            .cf_panel_selected
                            .is_none_or(|sid| !visible_indices.iter().any(|&i| rules[i].id == sid))
                        {
                            app.cf_panel_selected = Some(rules[visible_indices[0]].id);
                            app.cf_formula_draft.clear();
                            app.cf_formula_err = None;
                        }

                        let mut row_rects: Vec<egui::Rect> =
                            Vec::with_capacity(visible_indices.len());

                        egui::ScrollArea::vertical()
                            .id_salt("cf_rules_list")
                            .max_height(190.0)
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                for &idx in &visible_indices {
                                    let rule_id = rules[idx].id;
                                    let is_sel = app.cf_panel_selected == Some(rule_id);
                                    let is_dragged = dragging_id == Some(rule_id);
                                    let col_label = all_fields
                                        .iter()
                                        .find(|(id, _, _)| *id == rules[idx].field_id)
                                        .map(|(_, full, short)| {
                                            if name_counts.get(short).copied().unwrap_or(0) > 1 {
                                                full.as_str()
                                            } else {
                                                short.as_str()
                                            }
                                        })
                                        .unwrap_or("?");
                                    let summary = rule_short_summary(&rules[idx], t);
                                    let rule_text = format!("{col_label}: {summary}");
                                    let rule_snapshot = rules[idx].clone();

                                    let row_fill = if is_dragged {
                                        pal.accent.linear_multiply(0.18)
                                    } else if is_sel {
                                        pal.selection_fill
                                    } else {
                                        pal.ribbon_bg
                                    };
                                    let row_stroke = if is_sel || is_dragged {
                                        egui::Stroke::new(1.5_f32, pal.accent)
                                    } else {
                                        egui::Stroke::new(1.0_f32, pal.ribbon_border)
                                    };

                                    let card_resp = egui::Frame::new()
                                        .fill(row_fill)
                                        .corner_radius(egui::CornerRadius::same(5))
                                        .inner_margin(egui::Margin::symmetric(6, 4))
                                        .stroke(row_stroke)
                                        .show(ui, |ui| {
                                            ui.horizontal(|ui| {
                                                ui.spacing_mut().item_spacing.x = 5.0;
                                                // Alça de arraste para reordenar prioridade
                                                let (grip_r, grip_resp) = ui.allocate_exact_size(
                                                    egui::vec2(14.0, 20.0),
                                                    egui::Sense::click_and_drag(),
                                                );
                                                draw_icon(
                                                    ui.painter(),
                                                    grip_r.shrink2(egui::vec2(1.0, 2.0)),
                                                    Icon::GripDots,
                                                    if is_dragged || grip_resp.hovered() {
                                                        pal.accent
                                                    } else {
                                                        pal.text_muted
                                                    },
                                                );
                                                if grip_resp.drag_started() {
                                                    dragging_id = Some(rule_id);
                                                    app.cf_panel_selected = Some(rule_id);
                                                }
                                                let grip_tip = grip_resp
                                                    .on_hover_text(&t.conditional.drag_reorder_tip);
                                                if grip_tip.hovered() {
                                                    ui.ctx()
                                                        .set_cursor_icon(egui::CursorIcon::Grab);
                                                }

                                                // Ativar / desativar regra
                                                if ui
                                                    .checkbox(&mut rules[idx].enabled, "")
                                                    .on_hover_text(&t.conditional.toggle_rule_tip)
                                                    .changed()
                                                {
                                                    changed = true;
                                                }

                                                // Texto legível clicável (seleciona e também permite arrastar)
                                                let right_reserve = 64.0;
                                                let text_w = (ui.available_width() - right_reserve)
                                                    .max(70.0);
                                                let (lbl_r, lbl_resp) = ui.allocate_exact_size(
                                                    egui::vec2(text_w, 20.0),
                                                    egui::Sense::click_and_drag(),
                                                );
                                                let text_col = if !rules[idx].enabled {
                                                    pal.text_muted
                                                } else {
                                                    pal.text_primary
                                                };
                                                let mut job = egui::text::LayoutJob::single_section(
                                                    rule_text.clone(),
                                                    egui::TextFormat {
                                                        font_id: pal.fonts.body_font(),
                                                        color: text_col,
                                                        ..Default::default()
                                                    },
                                                );
                                                job.wrap = egui::text::TextWrapping {
                                                    max_width: text_w,
                                                    max_rows: 1,
                                                    break_anywhere: true,
                                                    overflow_character: Some('…'),
                                                };
                                                let galley = ui.fonts(|f| f.layout_job(job));
                                                let ty = lbl_r.center().y - galley.size().y * 0.5;
                                                ui.painter().galley(
                                                    egui::pos2(lbl_r.left(), ty),
                                                    galley,
                                                    text_col,
                                                );
                                                if lbl_resp.clicked() {
                                                    app.cf_panel_selected = Some(rule_id);
                                                    app.cf_formula_draft.clear();
                                                    app.cf_formula_err = None;
                                                }
                                                if lbl_resp.drag_started() {
                                                    dragging_id = Some(rule_id);
                                                    app.cf_panel_selected = Some(rule_id);
                                                }
                                                lbl_resp.on_hover_text(&rule_text);

                                                // Direita: excluir + miniatura do formato
                                                ui.with_layout(
                                                    egui::Layout::right_to_left(
                                                        egui::Align::Center,
                                                    ),
                                                    |ui| {
                                                        ui.spacing_mut().item_spacing.x = 5.0;
                                                        let (del_r, del_resp) = ui
                                                            .allocate_exact_size(
                                                                egui::vec2(20.0, 20.0),
                                                                egui::Sense::click(),
                                                            );
                                                        if del_resp.hovered() {
                                                            ui.painter().rect_filled(
                                                                del_r,
                                                                egui::CornerRadius::same(4),
                                                                pal.invalid_bg,
                                                            );
                                                        }
                                                        draw_icon(
                                                            ui.painter(),
                                                            del_r.shrink(3.5),
                                                            Icon::Trash,
                                                            if del_resp.hovered() {
                                                                pal.invalid_fg
                                                            } else {
                                                                pal.text_muted
                                                            },
                                                        );
                                                        if del_resp
                                                            .on_hover_text(
                                                                &t.conditional.delete_rule,
                                                            )
                                                            .clicked()
                                                        {
                                                            delete_idx = Some(idx);
                                                        }

                                                        draw_rule_thumbnail(
                                                            ui,
                                                            &rule_snapshot,
                                                            pal,
                                                        );
                                                    },
                                                );
                                            });
                                        });
                                    row_rects.push(card_resp.response.rect);
                                    ui.add_space(3.0);
                                }

                                // Indicador visual de soltura durante arraste
                                if let Some(drag_id) = dragging_id {
                                    ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                                    let ptr_y = ui.input(|i| {
                                        i.pointer.interact_pos().or(i.pointer.hover_pos())
                                    });
                                    if let Some(pos) = ptr_y {
                                        if !row_rects.is_empty() {
                                            let drop_vis = compute_drop_slot(&row_rects, pos.y);
                                            let line_y = if drop_vis == 0 {
                                                row_rects[0].top() - 1.5
                                            } else if drop_vis >= row_rects.len() {
                                                row_rects[row_rects.len() - 1].bottom() + 1.5
                                            } else {
                                                0.5 * (row_rects[drop_vis - 1].bottom()
                                                    + row_rects[drop_vis].top())
                                            };
                                            let x0 = row_rects[0].left() + 2.0;
                                            let x1 = row_rects[0].right() - 2.0;
                                            let p = ui.painter();
                                            p.line_segment(
                                                [egui::pos2(x0, line_y), egui::pos2(x1, line_y)],
                                                egui::Stroke::new(2.5_f32, pal.accent),
                                            );
                                            p.circle_filled(
                                                egui::pos2(x0, line_y),
                                                3.0,
                                                pal.accent,
                                            );
                                            p.circle_filled(
                                                egui::pos2(x1, line_y),
                                                3.0,
                                                pal.accent,
                                            );

                                            if !ui.input(|i| i.pointer.primary_down()) {
                                                if reorder_conditional_rules(
                                                    &mut rules,
                                                    &visible_indices,
                                                    drag_id,
                                                    drop_vis,
                                                ) {
                                                    changed = true;
                                                }
                                                dragging_id = None;
                                            }
                                        }
                                    } else if !ui.input(|i| i.pointer.primary_down()) {
                                        dragging_id = None;
                                    }
                                }
                            });
                    });

                    ctx.data_mut(|d| {
                        if let Some(id) = dragging_id {
                            d.insert_temp(drag_mem_id, id);
                        } else {
                            d.remove::<nestor_core::ConditionalFormatId>(drag_mem_id);
                        }
                    });

                    if let Some(didx) = delete_idx {
                        let removed = rules.remove(didx);
                        if app.cf_panel_selected == Some(removed.id) {
                            app.cf_panel_selected = None;
                        }
                        changed = true;
                    }

                    // ── Editor da regra selecionada: Condição, Escopo, Formato ───────
                    if let Some(sel_id) = app.cf_panel_selected {
                        if let Some(rule) = rules.iter_mut().find(|r| r.id == sel_id) {
                            ui.add_space(6.0);
                            if draw_rule_editor_sections(ui, rule, app, pal) {
                                changed = true;
                            }
                        }
                    }
                });

            if changed {
                let lbl = t.conditional.op_update_rules.clone();
                app.set_conditional_formats(rules, &lbl);
            }
        });

    app.show_cf_panel = open;
}

fn draw_cf_section(
    ui: &mut egui::Ui,
    title: &str,
    pal: &Palette,
    add_contents: impl FnOnce(&mut egui::Ui),
) {
    ui.label(
        egui::RichText::new(title)
            .strong()
            .size(pal.fonts.small)
            .color(pal.text_muted),
    );
    ui.add_space(2.0);
    egui::Frame::new()
        .fill(pal.band_even)
        .corner_radius(egui::CornerRadius::same(6))
        .inner_margin(egui::Margin::same(8))
        .stroke(egui::Stroke::new(1.0_f32, pal.ribbon_border))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add_contents(ui);
        });
}

fn compute_drop_slot(row_rects: &[egui::Rect], pointer_y: f32) -> usize {
    for (i, rect) in row_rects.iter().enumerate() {
        if pointer_y < rect.center().y {
            return i;
        }
    }
    row_rects.len()
}

pub(crate) fn reorder_conditional_rules(
    rules: &mut Vec<ConditionalFormatRule>,
    visible_indices: &[usize],
    drag_id: nestor_core::ConditionalFormatId,
    drop_vis_pos: usize,
) -> bool {
    let Some(src_vis) = visible_indices
        .iter()
        .position(|&idx| rules.get(idx).is_some_and(|r| r.id == drag_id))
    else {
        return false;
    };
    let clamped_vis = drop_vis_pos.min(visible_indices.len());
    if clamped_vis == src_vis || clamped_vis == src_vis + 1 {
        return false;
    }
    let src_idx = visible_indices[src_vis];
    let raw_target = if clamped_vis < visible_indices.len() {
        visible_indices[clamped_vis]
    } else {
        visible_indices.last().map_or(rules.len(), |&last| last + 1)
    };
    let item = rules.remove(src_idx);
    let dst = if raw_target > src_idx {
        raw_target - 1
    } else {
        raw_target
    }
    .min(rules.len());
    rules.insert(dst, item);
    dst != src_idx
}

fn draw_rule_thumbnail(ui: &mut egui::Ui, rule: &ConditionalFormatRule, pal: &Palette) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(34.0, 18.0), egui::Sense::hover());
    let p = ui.painter();
    match &rule.kind {
        ConditionalRuleKind::Highlight { style, .. } => {
            let bg = style
                .background
                .map(EditorApp::to_color32)
                .unwrap_or(pal.band_even);
            let fg = style
                .foreground
                .map(EditorApp::to_color32)
                .unwrap_or(pal.text_primary);
            p.rect(
                rect,
                egui::CornerRadius::same(3),
                bg,
                egui::Stroke::new(1.0_f32, pal.ribbon_border),
                egui::StrokeKind::Inside,
            );
            let mut job = egui::text::LayoutJob::default();
            job.append(
                "Aa",
                0.0,
                egui::TextFormat {
                    font_id: egui::FontId::proportional(10.5),
                    color: fg,
                    italics: style.italic.unwrap_or(false),
                    ..Default::default()
                },
            );
            let galley = ui.fonts(|f| f.layout_job(job));
            let pos = egui::pos2(
                rect.center().x - galley.size().x * 0.5,
                rect.center().y - galley.size().y * 0.5,
            );
            p.galley(pos, galley.clone(), fg);
            if style.bold.unwrap_or(false) {
                p.galley(pos + egui::vec2(0.55, 0.0), galley.clone(), fg);
            }
            let x0 = pos.x;
            let x1 = pos.x + galley.size().x;
            match style.underline.unwrap_or(UnderlineStyle::None) {
                UnderlineStyle::None => {}
                UnderlineStyle::Single => {
                    let uy = pos.y + galley.size().y - 1.0;
                    p.line_segment(
                        [egui::pos2(x0, uy), egui::pos2(x1, uy)],
                        egui::Stroke::new(1.0_f32, fg),
                    );
                }
                UnderlineStyle::Double => {
                    let uy = pos.y + galley.size().y - 1.5;
                    p.line_segment(
                        [egui::pos2(x0, uy), egui::pos2(x1, uy)],
                        egui::Stroke::new(0.9_f32, fg),
                    );
                    p.line_segment(
                        [egui::pos2(x0, uy + 2.0), egui::pos2(x1, uy + 2.0)],
                        egui::Stroke::new(0.9_f32, fg),
                    );
                }
            }
            if style.strikethrough.unwrap_or(false) {
                let sy = rect.center().y;
                p.line_segment(
                    [egui::pos2(x0, sy), egui::pos2(x1, sy)],
                    egui::Stroke::new(1.0_f32, fg),
                );
            }
        }
        ConditionalRuleKind::ColorScale { min, mid, max } => {
            let inner = rect.shrink2(egui::vec2(1.0, 2.0));
            let c_min = EditorApp::to_color32(min.color);
            let c_max = EditorApp::to_color32(max.color);
            let c_mid = mid.as_ref().map(|m| EditorApp::to_color32(m.color));
            let steps = 12usize;
            for i in 0..steps {
                let t0 = i as f32 / steps as f32;
                let t1 = (i + 1) as f32 / steps as f32;
                let tm = 0.5 * (t0 + t1);
                let col = lerp_scale_color(c_min, c_mid, c_max, tm);
                let seg = egui::Rect::from_min_max(
                    egui::pos2(inner.left() + inner.width() * t0, inner.top()),
                    egui::pos2(inner.left() + inner.width() * t1, inner.bottom()),
                );
                p.rect_filled(seg, egui::CornerRadius::ZERO, col);
            }
            p.rect_stroke(
                inner,
                egui::CornerRadius::same(2),
                egui::Stroke::new(1.0_f32, pal.ribbon_border),
                egui::StrokeKind::Inside,
            );
        }
        ConditionalRuleKind::DataBar { color, fill, .. } => {
            let inner = rect.shrink2(egui::vec2(1.0, 2.0));
            p.rect(
                inner,
                egui::CornerRadius::same(2),
                pal.band_even,
                egui::Stroke::new(1.0_f32, pal.ribbon_border),
                egui::StrokeKind::Inside,
            );
            let bar_w = (inner.width() - 2.0) * 0.68;
            let bar_r = egui::Rect::from_min_max(
                egui::pos2(inner.left() + 1.0, inner.top() + 1.0),
                egui::pos2(inner.left() + 1.0 + bar_w, inner.bottom() - 1.0),
            );
            paint_data_bar_rect(p, bar_r, EditorApp::to_color32(*color), *fill);
        }
        ConditionalRuleKind::IconSet {
            style,
            reverse_order,
            ..
        } => {
            let levels = style.level_count();
            let sample = [0usize, levels / 2, levels.saturating_sub(1)];
            let slot_w = rect.width() / 3.0;
            for (k, &lvl) in sample.iter().enumerate() {
                let actual = if *reverse_order {
                    levels.saturating_sub(1).saturating_sub(lvl)
                } else {
                    lvl
                };
                let ir = egui::Rect::from_center_size(
                    egui::pos2(rect.left() + slot_w * (k as f32 + 0.5), rect.center().y),
                    egui::vec2(10.0, 10.0),
                );
                draw_conditional_icon(p, ir, *style, actual);
            }
        }
    }
}

fn lerp_color32(a: egui::Color32, b: egui::Color32, t: f32) -> egui::Color32 {
    let t = t.clamp(0.0, 1.0);
    let mix = |x: u8, y: u8| -> u8 {
        (f32::from(x) + (f32::from(y) - f32::from(x)) * t)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    egui::Color32::from_rgb(mix(a.r(), b.r()), mix(a.g(), b.g()), mix(a.b(), b.b()))
}

fn lerp_scale_color(
    c_min: egui::Color32,
    c_mid: Option<egui::Color32>,
    c_max: egui::Color32,
    t: f32,
) -> egui::Color32 {
    if let Some(mid) = c_mid {
        if t < 0.5 {
            lerp_color32(c_min, mid, t * 2.0)
        } else {
            lerp_color32(mid, c_max, (t - 0.5) * 2.0)
        }
    } else {
        lerp_color32(c_min, c_max, t)
    }
}

fn contrast_text_for_bg(bg: egui::Color32) -> egui::Color32 {
    let luma = 0.299 * f32::from(bg.r()) + 0.587 * f32::from(bg.g()) + 0.114 * f32::from(bg.b());
    if luma < 140.0 {
        egui::Color32::WHITE
    } else {
        egui::Color32::from_rgb(24, 24, 24)
    }
}

fn paint_data_bar_rect(
    painter: &egui::Painter,
    rect: egui::Rect,
    base: egui::Color32,
    fill: DataBarFill,
) {
    match fill {
        DataBarFill::Solid => {
            painter.rect_filled(rect, egui::CornerRadius::same(1), base);
        }
        DataBarFill::Gradient => {
            let light = lerp_color32(base, egui::Color32::WHITE, 0.72);
            let steps = 10usize;
            for i in 0..steps {
                let t0 = i as f32 / steps as f32;
                let t1 = (i + 1) as f32 / steps as f32;
                let col = lerp_color32(base, light, 0.5 * (t0 + t1));
                let seg = egui::Rect::from_min_max(
                    egui::pos2(rect.left() + rect.width() * t0, rect.top()),
                    egui::pos2(rect.left() + rect.width() * t1, rect.bottom()),
                );
                painter.rect_filled(seg, egui::CornerRadius::ZERO, col);
            }
        }
    }
}

fn draw_segmented_two(
    ui: &mut egui::Ui,
    left_label: &str,
    left_tip: Option<&str>,
    right_label: &str,
    right_tip: Option<&str>,
    is_right_active: bool,
    pal: &Palette,
) -> Option<bool> {
    let mut clicked_right = None;
    let total_w = ui.available_width().max(150.0);
    let half_w = (total_w * 0.5).floor();
    let h = 24.0;
    let (outer, _) = ui.allocate_exact_size(egui::vec2(total_w, h), egui::Sense::hover());
    let left_rect = egui::Rect::from_min_size(outer.min, egui::vec2(half_w, h));
    let right_rect = egui::Rect::from_min_size(
        egui::pos2(outer.min.x + half_w, outer.min.y),
        egui::vec2(total_w - half_w, h),
    );
    let left_resp = ui.interact(
        left_rect,
        ui.make_persistent_id(("seg_l", left_label)),
        egui::Sense::click(),
    );
    let right_resp = ui.interact(
        right_rect,
        ui.make_persistent_id(("seg_r", right_label)),
        egui::Sense::click(),
    );

    let p = ui.painter();
    p.rect_filled(outer, egui::CornerRadius::same(5), pal.ribbon_bg);
    for (seg_r, active, hovered, lbl) in [
        (left_rect, !is_right_active, left_resp.hovered(), left_label),
        (
            right_rect,
            is_right_active,
            right_resp.hovered(),
            right_label,
        ),
    ] {
        if active {
            p.rect_filled(seg_r.shrink(1.0), egui::CornerRadius::same(4), pal.accent);
        } else if hovered {
            p.rect_filled(
                seg_r.shrink(1.0),
                egui::CornerRadius::same(4),
                pal.accent_soft,
            );
        }
        let text_col = if active {
            egui::Color32::WHITE
        } else {
            pal.text_primary
        };
        p.text(
            seg_r.center(),
            egui::Align2::CENTER_CENTER,
            lbl,
            pal.fonts.small_font(),
            text_col,
        );
    }
    p.rect_stroke(
        outer,
        egui::CornerRadius::same(5),
        egui::Stroke::new(1.0_f32, pal.ribbon_border),
        egui::StrokeKind::Inside,
    );

    let lr = if let Some(tip) = left_tip {
        left_resp.on_hover_text(tip)
    } else {
        left_resp
    };
    let rr = if let Some(tip) = right_tip {
        right_resp.on_hover_text(tip)
    } else {
        right_resp
    };
    if lr.clicked() && is_right_active {
        clicked_right = Some(false);
    }
    if rr.clicked() && !is_right_active {
        clicked_right = Some(true);
    }
    clicked_right
}

fn sample_real_column_value(app: &EditorApp, field_id: FieldId) -> String {
    let t = app.t();
    let Some((owner_tid, field_def)) = app.document.schema.find_field(field_id) else {
        return t.font_ui.preview_sample.clone();
    };
    let kind = field_def.scalar_kind().unwrap_or(ScalarKind::Text);
    let resolved = resolve_format(Some(&field_def.format), None, kind);
    let num_locale = app.number_locale();
    let is_en = app.locale == Locale::En;
    let is_calc = field_def.is_calculated();

    let eval_and_format = |rid: nestor_core::RecordId| -> Option<String> {
        let addr = nestor_core::CellAddress::new(rid, field_id);
        let val = if is_calc || app.document.cell_overrides.contains_key(&addr) {
            app.view_cache
                .eval_cell_locale(&app.document, addr, is_en)
                .to_core_value_locale(is_en)
        } else {
            app.document.record(rid)?.get_scalar(field_id).clone()
        };
        if val.is_null() {
            return None;
        }
        let s = format_value_with_locale(&val, &resolved, num_locale);
        (!s.trim().is_empty()).then_some(s)
    };

    // 1) Prioriza a célula ativa se pertencer à mesma coluna
    if let Some(GridTarget::Cell(addr)) = app.active_target {
        if addr.field_id == field_id {
            if let Some(s) = eval_and_format(addr.record_id) {
                return s;
            }
        }
    }

    // 2) Busca limitada (O(1) amortizado) do primeiro valor real não vazio da coluna
    let mut checked = 0usize;
    for rec in app.document.iter_records() {
        if rec.type_id != owner_tid {
            continue;
        }
        if let Some(s) = eval_and_format(rec.id) {
            return s;
        }
        checked += 1;
        if checked >= 256 {
            break;
        }
    }

    // 3) Fallback realista respeitando o tipo/formato da coluna quando toda vazia
    match field_def.scalar_kind() {
        Some(ScalarKind::Number) => {
            let sample = Value::Number(
                Decimal::parse_canonical("1234.56").unwrap_or_else(|_| Decimal::from_i64(1234)),
            );
            format_value_with_locale(&sample, &resolved, num_locale)
        }
        Some(ScalarKind::Date) => {
            let sample = Value::Date(NaiveDate::from_ymd(2026, 3, 15).unwrap());
            format_value_with_locale(&sample, &resolved, num_locale)
        }
        Some(ScalarKind::Boolean) => {
            format_value_with_locale(&Value::Boolean(true), &resolved, num_locale)
        }
        _ => t.font_ui.preview_sample.clone(),
    }
}

fn draw_rule_editor_sections(
    ui: &mut egui::Ui,
    rule: &mut ConditionalFormatRule,
    app: &mut EditorApp,
    pal: &Palette,
) -> bool {
    let t = app.t();
    let mut changed = false;

    // ── Seção 3: Condição ───────────────────────────────────────────────────
    draw_cf_section(ui, &t.conditional.sec_condition, pal, |ui| {
        let cur_kind_idx = match rule.kind {
            ConditionalRuleKind::Highlight { .. } => 0,
            ConditionalRuleKind::ColorScale { .. } => 1,
            ConditionalRuleKind::DataBar { .. } => 2,
            ConditionalRuleKind::IconSet { .. } => 3,
        };
        let kind_labels = [
            t.conditional.kind_highlight.as_str(),
            t.conditional.kind_color_scale.as_str(),
            t.conditional.kind_data_bar.as_str(),
            t.conditional.kind_icon_set.as_str(),
        ];

        draw_labeled_row(ui, &t.conditional.rule_type_label, pal, |ui| {
            let w = ui.available_width().max(140.0);
            egui::ComboBox::from_id_salt(("cf_kind", rule.id))
                .selected_text(kind_labels[cur_kind_idx])
                .width(w)
                .show_ui(ui, |ui| {
                    for (i, lbl) in kind_labels.iter().enumerate() {
                        if ui.selectable_label(cur_kind_idx == i, *lbl).clicked()
                            && i != cur_kind_idx
                        {
                            rule.kind = match i {
                                0 => ConditionalRuleKind::Highlight {
                                    condition: HighlightCondition::GreaterThan("0".into()),
                                    style: Format {
                                        foreground: Some(ColorRgba::new(0, 97, 0, 255)),
                                        background: Some(ColorRgba::new(198, 239, 206, 255)),
                                        ..Format::default()
                                    },
                                },
                                1 => ConditionalRuleKind::ColorScale {
                                    min: ColorScaleStop {
                                        value: ThresholdValue::AutoMin,
                                        color: ColorRgba::new(248, 105, 107, 255),
                                    },
                                    mid: Some(ColorScaleStop {
                                        value: ThresholdValue::Percentile(Decimal::from_i64(50)),
                                        color: ColorRgba::new(255, 235, 132, 255),
                                    }),
                                    max: ColorScaleStop {
                                        value: ThresholdValue::AutoMax,
                                        color: ColorRgba::new(99, 190, 123, 255),
                                    },
                                },
                                2 => ConditionalRuleKind::DataBar {
                                    min: ThresholdValue::AutoMin,
                                    max: ThresholdValue::AutoMax,
                                    fill: DataBarFill::Gradient,
                                    color: ColorRgba::new(99, 142, 198, 255),
                                    negative_color: Some(ColorRgba::new(220, 68, 68, 255)),
                                    border_color: None,
                                    show_value: true,
                                },
                                _ => ConditionalRuleKind::IconSet {
                                    style: IconSetStyle::TrafficLights3,
                                    thresholds: IconSetStyle::TrafficLights3.default_thresholds(),
                                    reverse_order: false,
                                    show_icon_only: false,
                                },
                            };
                            changed = true;
                        }
                    }
                });
        });

        ui.add_space(4.0);

        match &mut rule.kind {
            ConditionalRuleKind::Highlight { condition, .. } => {
                if draw_highlight_condition_fields(ui, rule.field_id, condition, app, pal) {
                    changed = true;
                }
            }
            ConditionalRuleKind::ColorScale { min, mid, max } => {
                let is_3 = mid.is_some();
                draw_labeled_row(ui, &t.conditional.scale_points_label, pal, |ui| {
                    if let Some(pick_3) = draw_segmented_two(
                        ui,
                        &t.conditional.color_2,
                        None,
                        &t.conditional.color_3,
                        None,
                        is_3,
                        pal,
                    ) {
                        if pick_3 {
                            *mid = Some(ColorScaleStop {
                                value: ThresholdValue::Percentile(Decimal::from_i64(50)),
                                color: ColorRgba::new(255, 235, 132, 255),
                            });
                        } else {
                            *mid = None;
                        }
                        changed = true;
                    }
                });
                ui.add_space(4.0);
                if draw_threshold_row(
                    ui,
                    ("cs_min", rule.id),
                    &t.conditional.min_label,
                    &mut min.value,
                    true,
                    t,
                    pal,
                ) {
                    changed = true;
                }
                if let Some(m) = mid {
                    ui.add_space(3.0);
                    if draw_threshold_row(
                        ui,
                        ("cs_mid", rule.id),
                        &t.conditional.mid_label,
                        &mut m.value,
                        false,
                        t,
                        pal,
                    ) {
                        changed = true;
                    }
                }
                ui.add_space(3.0);
                if draw_threshold_row(
                    ui,
                    ("cs_max", rule.id),
                    &t.conditional.max_label,
                    &mut max.value,
                    false,
                    t,
                    pal,
                ) {
                    changed = true;
                }
            }
            ConditionalRuleKind::DataBar { min, max, .. } => {
                if draw_threshold_row(
                    ui,
                    ("bar_min", rule.id),
                    &t.conditional.min_label,
                    min,
                    true,
                    t,
                    pal,
                ) {
                    changed = true;
                }
                ui.add_space(3.0);
                if draw_threshold_row(
                    ui,
                    ("bar_max", rule.id),
                    &t.conditional.max_label,
                    max,
                    false,
                    t,
                    pal,
                ) {
                    changed = true;
                }
            }
            ConditionalRuleKind::IconSet {
                style,
                thresholds,
                reverse_order,
                ..
            } => {
                ui.label(
                    egui::RichText::new(&t.conditional.thresholds_label)
                        .size(pal.fonts.small)
                        .color(pal.text_muted),
                );
                ui.add_space(2.0);
                let needed = style.level_count().saturating_sub(1);
                if thresholds.len() != needed {
                    *thresholds = style.default_thresholds();
                    changed = true;
                }
                for (idx, th) in thresholds.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        let lvl_show = if *reverse_order {
                            (style.level_count() - 1).saturating_sub(idx + 1)
                        } else {
                            idx + 1
                        };
                        let (ir, _) =
                            ui.allocate_exact_size(egui::vec2(16.0, 16.0), egui::Sense::hover());
                        draw_conditional_icon(ui.painter(), ir, *style, lvl_show);
                        let op_lbl = if th.inclusive { "≥" } else { ">" };
                        if ui.small_button(op_lbl).clicked() {
                            th.inclusive = !th.inclusive;
                            changed = true;
                        }
                        if draw_threshold_inline(
                            ui,
                            ("ic_th", rule.id, idx),
                            &mut th.value,
                            false,
                            t,
                        ) {
                            changed = true;
                        }
                    });
                }
            }
        }
    });

    ui.add_space(6.0);

    // ── Seção 4: Escopo ─────────────────────────────────────────────────────
    draw_cf_section(ui, &t.conditional.sec_scope, pal, |ui| {
        if rule.needs_column_stats() {
            if let Some(pick_parent) = draw_segmented_two(
                ui,
                &t.conditional.scope_block,
                Some(&t.conditional.scope_block_tip),
                &t.conditional.scope_parent,
                Some(&t.conditional.scope_parent_tip),
                rule.scope == UniqueScope::WithinParent,
                pal,
            ) {
                rule.scope = if pick_parent {
                    UniqueScope::WithinParent
                } else {
                    UniqueScope::Block
                };
                changed = true;
            }
            ui.add_space(5.0);
        }
        if ui
            .checkbox(&mut rule.respect_filter, &t.conditional.respect_filter)
            .on_hover_text(&t.conditional.respect_filter_tip)
            .changed()
        {
            changed = true;
        }
        if ui
            .checkbox(&mut rule.stop_if_true, &t.conditional.stop_if_true)
            .on_hover_text(&t.conditional.stop_if_true_tip)
            .changed()
        {
            changed = true;
        }
    });

    ui.add_space(6.0);

    // ── Seção 5: Formato ────────────────────────────────────────────────────
    let sample_text = sample_real_column_value(app, rule.field_id);
    draw_cf_section(ui, &t.conditional.sec_format, pal, |ui| {
        // Prévia ao vivo com valor real da coluna
        ui.label(
            egui::RichText::new(&t.conditional.preview_label)
                .size(pal.fonts.small)
                .color(pal.text_muted),
        );
        ui.add_space(2.0);
        draw_live_rule_preview(ui, rule, &sample_text, app, pal);
        ui.add_space(8.0);

        match &mut rule.kind {
            ConditionalRuleKind::Highlight { style, .. } => {
                if draw_highlight_format_controls(ui, style, t, pal) {
                    changed = true;
                }
            }
            ConditionalRuleKind::ColorScale { min, mid, max } => {
                if draw_color_palette_labeled(ui, &t.conditional.min_label, &mut min.color, pal) {
                    changed = true;
                }
                if let Some(m) = mid {
                    ui.add_space(4.0);
                    if draw_color_palette_labeled(ui, &t.conditional.mid_label, &mut m.color, pal) {
                        changed = true;
                    }
                }
                ui.add_space(4.0);
                if draw_color_palette_labeled(ui, &t.conditional.max_label, &mut max.color, pal) {
                    changed = true;
                }
            }
            ConditionalRuleKind::DataBar {
                fill,
                color,
                negative_color,
                show_value,
                ..
            } => {
                draw_labeled_row(ui, &t.conditional.bar_fill_label, pal, |ui| {
                    if let Some(pick_solid) = draw_segmented_two(
                        ui,
                        &t.conditional.fill_gradient,
                        None,
                        &t.conditional.fill_solid,
                        None,
                        *fill == DataBarFill::Solid,
                        pal,
                    ) {
                        *fill = if pick_solid {
                            DataBarFill::Solid
                        } else {
                            DataBarFill::Gradient
                        };
                        changed = true;
                    }
                });
                ui.add_space(4.0);
                if ui.checkbox(show_value, &t.conditional.show_value).changed() {
                    changed = true;
                }
                ui.add_space(6.0);
                if draw_color_palette_labeled(ui, &t.conditional.bar_color_label, color, pal) {
                    changed = true;
                }
                ui.add_space(4.0);
                if draw_optional_color_palette(
                    ui,
                    &t.conditional.neg_color_label,
                    negative_color,
                    &t.conditional.no_color,
                    pal,
                ) {
                    changed = true;
                }
            }
            ConditionalRuleKind::IconSet {
                style,
                thresholds,
                reverse_order,
                show_icon_only,
            } => {
                draw_labeled_row(ui, &t.conditional.icon_style_label, pal, |ui| {
                    let w = ui.available_width().max(140.0);
                    egui::ComboBox::from_id_salt(("cf_icon_style", rule.id))
                        .selected_text(icon_style_label(*style, t))
                        .width(w)
                        .show_ui(ui, |ui| {
                            for &s in IconSetStyle::ALL {
                                if ui
                                    .selectable_label(*style == s, icon_style_label(s, t))
                                    .clicked()
                                {
                                    *style = s;
                                    *thresholds = s.default_thresholds();
                                    changed = true;
                                }
                            }
                        });
                });
                ui.add_space(4.0);
                if ui
                    .checkbox(reverse_order, &t.conditional.reverse_order)
                    .changed()
                {
                    changed = true;
                }
                if ui
                    .checkbox(show_icon_only, &t.conditional.show_icon_only)
                    .changed()
                {
                    changed = true;
                }
            }
        }
    });

    changed
}

fn draw_labeled_row(
    ui: &mut egui::Ui,
    label: &str,
    pal: &Palette,
    add_widget: impl FnOnce(&mut egui::Ui),
) {
    ui.horizontal(|ui| {
        ui.add_sized(
            egui::vec2(78.0, 22.0),
            egui::Label::new(
                egui::RichText::new(label)
                    .size(pal.fonts.small)
                    .color(pal.text_muted),
            ),
        );
        add_widget(ui);
    });
}

fn draw_live_rule_preview(
    ui: &mut egui::Ui,
    rule: &ConditionalFormatRule,
    sample_text: &str,
    app: &mut EditorApp,
    pal: &Palette,
) {
    let w = ui.available_width().max(180.0);
    let (p_rect, _) = ui.allocate_exact_size(egui::vec2(w, 34.0), egui::Sense::hover());
    let p = ui.painter();

    match &rule.kind {
        ConditionalRuleKind::Highlight { style, .. } => {
            let (col_fmt, col_kind) = app
                .document
                .schema
                .find_field(rule.field_id)
                .map(|(_, f)| (Some(&f.format), f.scalar_kind().unwrap_or(ScalarKind::Text)))
                .unwrap_or((None, ScalarKind::Text));
            let merged = resolve_format(col_fmt, Some(style), col_kind);
            let bg = merged
                .background
                .map(EditorApp::to_color32)
                .unwrap_or(pal.ribbon_bg);
            let fg = merged
                .foreground
                .map(EditorApp::to_color32)
                .unwrap_or(pal.text_primary);
            p.rect(
                p_rect,
                egui::CornerRadius::same(4),
                bg,
                egui::Stroke::new(1.0_f32, pal.ribbon_border),
                egui::StrokeKind::Inside,
            );
            let sys_ui = app.system_ui_font_family().map(str::to_owned);
            let allow_sys = app.font_source == crate::prefs::FontSource::System;
            let (efam, s_bold, s_ital) = app.cell_fonts.resolve_for_cell(
                crate::fonts::CellFontQuery {
                    family: merged.font_family.as_deref(),
                    monospace: merged.monospace,
                    bold: merged.bold,
                    italic: merged.italic,
                    system_ui_family: sys_ui.as_deref(),
                    allow_system_fonts: allow_sys,
                },
                ui.ctx(),
            );
            let draw_pt = merged
                .font_size_pt()
                .unwrap_or(pal.fonts.body)
                .clamp(9.0, 18.0);
            let mut job = egui::text::LayoutJob::default();
            job.append(
                sample_text,
                0.0,
                egui::TextFormat {
                    font_id: egui::FontId::new(draw_pt, efam),
                    color: fg,
                    italics: s_ital,
                    ..Default::default()
                },
            );
            let galley = ui.fonts(|f| f.layout_job(job));
            let pos = egui::pos2(
                p_rect.center().x - galley.size().x * 0.5,
                p_rect.center().y - galley.size().y * 0.5,
            );
            let clip = p.with_clip_rect(p_rect.shrink(4.0));
            clip.galley(pos, galley.clone(), fg);
            if s_bold {
                clip.galley(pos + egui::vec2(0.55, 0.0), galley.clone(), fg);
            }
            let x0 = pos.x;
            let x1 = pos.x + galley.size().x;
            match merged.underline {
                UnderlineStyle::None => {}
                UnderlineStyle::Single => {
                    let uy = pos.y + galley.size().y - 1.0;
                    clip.line_segment(
                        [egui::pos2(x0, uy), egui::pos2(x1, uy)],
                        egui::Stroke::new(1.0_f32, fg),
                    );
                }
                UnderlineStyle::Double => {
                    let uy = pos.y + galley.size().y - 2.0;
                    clip.line_segment(
                        [egui::pos2(x0, uy), egui::pos2(x1, uy)],
                        egui::Stroke::new(1.0_f32, fg),
                    );
                    clip.line_segment(
                        [egui::pos2(x0, uy + 2.5), egui::pos2(x1, uy + 2.5)],
                        egui::Stroke::new(1.0_f32, fg),
                    );
                }
            }
            if merged.strikethrough {
                let sy = p_rect.center().y;
                clip.line_segment(
                    [egui::pos2(x0, sy), egui::pos2(x1, sy)],
                    egui::Stroke::new(1.1_f32, fg),
                );
            }
        }
        ConditionalRuleKind::ColorScale { min, mid, max } => {
            let c_min = EditorApp::to_color32(min.color);
            let c_max = EditorApp::to_color32(max.color);
            let c_mid = mid.as_ref().map(|m| EditorApp::to_color32(m.color));
            let steps = 28usize;
            let inner = p_rect.shrink(1.0);
            for i in 0..steps {
                let t0 = i as f32 / steps as f32;
                let t1 = (i + 1) as f32 / steps as f32;
                let col = lerp_scale_color(c_min, c_mid, c_max, 0.5 * (t0 + t1));
                let seg = egui::Rect::from_min_max(
                    egui::pos2(inner.left() + inner.width() * t0, inner.top()),
                    egui::pos2(inner.left() + inner.width() * t1, inner.bottom()),
                );
                p.rect_filled(seg, egui::CornerRadius::ZERO, col);
            }
            p.rect_stroke(
                p_rect,
                egui::CornerRadius::same(4),
                egui::Stroke::new(1.0_f32, pal.ribbon_border),
                egui::StrokeKind::Inside,
            );
            let center_bg = lerp_scale_color(c_min, c_mid, c_max, 0.5);
            p.text(
                p_rect.center(),
                egui::Align2::CENTER_CENTER,
                sample_text,
                pal.fonts.body_font(),
                contrast_text_for_bg(center_bg),
            );
        }
        ConditionalRuleKind::DataBar {
            fill,
            color,
            show_value,
            ..
        } => {
            p.rect(
                p_rect,
                egui::CornerRadius::same(4),
                pal.ribbon_bg,
                egui::Stroke::new(1.0_f32, pal.ribbon_border),
                egui::StrokeKind::Inside,
            );
            let inner = p_rect.shrink(3.0);
            let bar_r = egui::Rect::from_min_size(
                inner.min,
                egui::vec2(inner.width() * 0.68, inner.height()),
            );
            paint_data_bar_rect(p, bar_r, EditorApp::to_color32(*color), *fill);
            if *show_value {
                p.text(
                    egui::pos2(p_rect.right() - 8.0, p_rect.center().y),
                    egui::Align2::RIGHT_CENTER,
                    sample_text,
                    pal.fonts.body_font(),
                    pal.text_primary,
                );
            }
        }
        ConditionalRuleKind::IconSet {
            style,
            reverse_order,
            show_icon_only,
            ..
        } => {
            p.rect(
                p_rect,
                egui::CornerRadius::same(4),
                pal.ribbon_bg,
                egui::Stroke::new(1.0_f32, pal.ribbon_border),
                egui::StrokeKind::Inside,
            );
            let top_lvl = if *reverse_order {
                0
            } else {
                style.level_count().saturating_sub(1)
            };
            let ic_center = if *show_icon_only {
                p_rect.center()
            } else {
                egui::pos2(p_rect.left() + 18.0, p_rect.center().y)
            };
            let ic_r = egui::Rect::from_center_size(ic_center, egui::vec2(16.0, 16.0));
            draw_conditional_icon(p, ic_r, *style, top_lvl);
            if !*show_icon_only {
                p.text(
                    egui::pos2(p_rect.left() + 34.0, p_rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    sample_text,
                    pal.fonts.body_font(),
                    pal.text_primary,
                );
            }
        }
    }
}

fn draw_highlight_condition_fields(
    ui: &mut egui::Ui,
    field_id: FieldId,
    condition: &mut HighlightCondition,
    app: &mut EditorApp,
    pal: &Palette,
) -> bool {
    let t = app.t();
    let mut changed = false;

    let cond_idx = condition_tag_index(condition);
    let cond_names = [
        t.conditional.cond_gt.as_str(),
        t.conditional.cond_gte.as_str(),
        t.conditional.cond_lt.as_str(),
        t.conditional.cond_lte.as_str(),
        t.conditional.cond_eq.as_str(),
        t.conditional.cond_neq.as_str(),
        t.conditional.cond_between.as_str(),
        t.conditional.cond_not_between.as_str(),
        t.conditional.cond_contains.as_str(),
        t.conditional.cond_not_contains.as_str(),
        t.conditional.cond_starts.as_str(),
        t.conditional.cond_ends.as_str(),
        t.conditional.cond_date.as_str(),
        t.conditional.cond_blank.as_str(),
        t.conditional.cond_not_blank.as_str(),
        t.conditional.cond_error.as_str(),
        t.conditional.cond_above_avg.as_str(),
        t.conditional.cond_below_avg.as_str(),
        t.conditional.cond_top_n.as_str(),
        t.conditional.cond_bottom_n.as_str(),
        t.conditional.cond_top_pct.as_str(),
        t.conditional.cond_bottom_pct.as_str(),
        t.conditional.cond_duplicate.as_str(),
        t.conditional.cond_unique.as_str(),
        t.conditional.cond_formula.as_str(),
    ];

    draw_labeled_row(ui, &t.conditional.condition_label, pal, |ui| {
        let w = ui.available_width().max(140.0);
        egui::ComboBox::from_id_salt("cf_hl_cond")
            .selected_text(cond_names[cond_idx])
            .width(w)
            .show_ui(ui, |ui| {
                for (i, lbl) in cond_names.iter().enumerate() {
                    if ui.selectable_label(cond_idx == i, *lbl).clicked() && i != cond_idx {
                        *condition = default_condition_for_index(i);
                        app.cf_formula_draft.clear();
                        app.cf_formula_err = None;
                        changed = true;
                    }
                }
            });
    });

    match condition {
        HighlightCondition::GreaterThan(v)
        | HighlightCondition::GreaterOrEqual(v)
        | HighlightCondition::LessThan(v)
        | HighlightCondition::LessOrEqual(v)
        | HighlightCondition::Equal(v)
        | HighlightCondition::NotEqual(v) => {
            ui.add_space(4.0);
            draw_labeled_row(ui, &t.conditional.value_label, pal, |ui| {
                if ui
                    .add(egui::TextEdit::singleline(v).desired_width(ui.available_width()))
                    .changed()
                {
                    changed = true;
                }
            });
        }
        HighlightCondition::Contains(v)
        | HighlightCondition::NotContains(v)
        | HighlightCondition::StartsWith(v)
        | HighlightCondition::EndsWith(v) => {
            ui.add_space(4.0);
            draw_labeled_row(ui, &t.conditional.text_label, pal, |ui| {
                if ui
                    .add(egui::TextEdit::singleline(v).desired_width(ui.available_width()))
                    .changed()
                {
                    changed = true;
                }
            });
        }
        HighlightCondition::Between { min, max } | HighlightCondition::NotBetween { min, max } => {
            ui.add_space(4.0);
            draw_labeled_row(ui, &t.conditional.min_label, pal, |ui| {
                if ui
                    .add(egui::TextEdit::singleline(min).desired_width(ui.available_width()))
                    .changed()
                {
                    changed = true;
                }
            });
            ui.add_space(3.0);
            draw_labeled_row(ui, &t.conditional.max_label, pal, |ui| {
                if ui
                    .add(egui::TextEdit::singleline(max).desired_width(ui.available_width()))
                    .changed()
                {
                    changed = true;
                }
            });
        }
        HighlightCondition::DateRelative(kind) => {
            ui.add_space(4.0);
            let kinds = [
                (RelativeDateKind::Today, t.conditional.date_today.as_str()),
                (
                    RelativeDateKind::Yesterday,
                    t.conditional.date_yesterday.as_str(),
                ),
                (
                    RelativeDateKind::Tomorrow,
                    t.conditional.date_tomorrow.as_str(),
                ),
                (
                    RelativeDateKind::Last7Days,
                    t.conditional.date_last7.as_str(),
                ),
                (
                    RelativeDateKind::ThisMonth,
                    t.conditional.date_this_month.as_str(),
                ),
                (
                    RelativeDateKind::LastMonth,
                    t.conditional.date_last_month.as_str(),
                ),
                (
                    RelativeDateKind::Overdue,
                    t.conditional.date_overdue.as_str(),
                ),
            ];
            let cur_lbl = kinds
                .iter()
                .find(|(k, _)| k == kind)
                .map(|(_, l)| *l)
                .unwrap_or("");
            draw_labeled_row(ui, &t.conditional.period_label, pal, |ui| {
                let w = ui.available_width().max(140.0);
                egui::ComboBox::from_id_salt("cf_date_rel")
                    .selected_text(cur_lbl)
                    .width(w)
                    .show_ui(ui, |ui| {
                        for (k, lbl) in kinds {
                            if ui.selectable_label(*kind == k, lbl).clicked() {
                                *kind = k;
                                changed = true;
                            }
                        }
                    });
            });
        }
        HighlightCondition::TopN(n) | HighlightCondition::BottomN(n) => {
            ui.add_space(4.0);
            draw_labeled_row(ui, &t.conditional.count_label, pal, |ui| {
                let mut val = *n;
                if ui
                    .add(egui::DragValue::new(&mut val).range(1..=10_000))
                    .changed()
                {
                    *n = val;
                    changed = true;
                }
            });
        }
        HighlightCondition::TopPercent(p) | HighlightCondition::BottomPercent(p) => {
            ui.add_space(4.0);
            draw_labeled_row(ui, &t.conditional.percent_label, pal, |ui| {
                let mut val = *p;
                if ui
                    .add(egui::DragValue::new(&mut val).range(1..=100).suffix("%"))
                    .changed()
                {
                    *p = val;
                    changed = true;
                }
            });
        }
        HighlightCondition::Formula(canon) => {
            ui.add_space(4.0);
            let floc = FormulaLocale::from_i18n(app.locale);
            if app.cf_formula_draft.is_empty() && !canon.is_empty() {
                if let Some((tid, _)) = app.document.schema.find_field(field_id) {
                    app.cf_formula_draft =
                        canonical_to_display(canon, tid, &app.document.schema, floc);
                }
            }
            draw_labeled_row(ui, &t.conditional.formula_label, pal, |ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut app.cf_formula_draft)
                        .hint_text(&t.conditional.formula_hint)
                        .desired_width(ui.available_width()),
                );
            });
            ui.add_space(3.0);
            ui.horizontal(|ui| {
                ui.add_space(82.0);
                if secondary_button(ui, &t.conditional.apply_formula, pal).clicked() {
                    if let Some((tid, _)) = app.document.schema.find_field(field_id) {
                        let dag = DependencyGraph::from_schema(&app.document.schema);
                        let raw = if app.cf_formula_draft.trim().starts_with('=') {
                            app.cf_formula_draft.clone()
                        } else {
                            format!("={}", app.cf_formula_draft.trim())
                        };
                        match compile_user_formula(
                            &raw,
                            tid,
                            None,
                            &app.document.schema,
                            &dag,
                            floc,
                        ) {
                            Ok(comp) => {
                                *canon = comp.canonical;
                                app.cf_formula_err = None;
                                changed = true;
                            }
                            Err(err) => {
                                app.cf_formula_err = Some(err.message);
                            }
                        }
                    }
                }
            });
            if let Some(ref err) = app.cf_formula_err {
                ui.label(
                    egui::RichText::new(err)
                        .size(pal.fonts.small)
                        .color(pal.invalid_fg),
                );
            }
        }
        HighlightCondition::IsBlank
        | HighlightCondition::IsNotBlank
        | HighlightCondition::IsError
        | HighlightCondition::AboveAverage
        | HighlightCondition::BelowAverage
        | HighlightCondition::Duplicate
        | HighlightCondition::Unique => {}
    }

    changed
}

fn draw_highlight_format_controls(
    ui: &mut egui::Ui,
    style: &mut Format,
    t: &nestor_i18n::Translations,
    pal: &Palette,
) -> bool {
    let mut changed = false;

    // Predefinições exibidas com as próprias cores
    ui.label(
        egui::RichText::new(&t.conditional.presets_label)
            .size(pal.fonts.small)
            .color(pal.text_muted),
    );
    ui.add_space(2.0);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(5.0, 4.0);
        for (lbl, fg, bg) in [
            (
                t.conditional.preset_red.as_str(),
                ColorRgba::new(156, 0, 6, 255),
                ColorRgba::new(255, 199, 206, 255),
            ),
            (
                t.conditional.preset_yellow.as_str(),
                ColorRgba::new(156, 101, 0, 255),
                ColorRgba::new(255, 235, 156, 255),
            ),
            (
                t.conditional.preset_green.as_str(),
                ColorRgba::new(0, 97, 0, 255),
                ColorRgba::new(198, 239, 206, 255),
            ),
            (
                t.conditional.preset_blue.as_str(),
                ColorRgba::new(15, 76, 129, 255),
                ColorRgba::new(217, 234, 247, 255),
            ),
        ] {
            let active = style.foreground == Some(fg) && style.background == Some(bg);
            let fg32 = EditorApp::to_color32(fg);
            let bg32 = EditorApp::to_color32(bg);
            let galley =
                ui.fonts(|f| f.layout_no_wrap(lbl.to_owned(), pal.fonts.small_font(), fg32));
            let sz = egui::vec2((galley.size().x + 14.0).max(52.0), 22.0);
            let (rect, resp) = ui.allocate_exact_size(sz, egui::Sense::click());
            ui.painter().rect(
                rect,
                egui::CornerRadius::same(4),
                bg32,
                egui::Stroke::new(
                    if active { 2.0_f32 } else { 1.0_f32 },
                    if active {
                        pal.accent
                    } else if resp.hovered() {
                        fg32
                    } else {
                        fg32.linear_multiply(0.45)
                    },
                ),
                egui::StrokeKind::Inside,
            );
            ui.painter().galley(
                egui::pos2(
                    rect.center().x - galley.size().x * 0.5,
                    rect.center().y - galley.size().y * 0.5,
                ),
                galley,
                fg32,
            );
            if resp.clicked() {
                style.foreground = Some(fg);
                style.background = Some(bg);
                changed = true;
            }
        }
    });

    ui.add_space(6.0);

    // Botões de estilo vetoriais com ícones e dicas claras
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 5.0;
        let bold_active = style.bold.unwrap_or(false);
        if draw_style_icon_button(
            ui,
            Icon::TextBold,
            bold_active,
            &t.conditional.style_bold_tip,
            pal,
        )
        .clicked()
        {
            style.bold = if bold_active { None } else { Some(true) };
            changed = true;
        }

        let ital_active = style.italic.unwrap_or(false);
        if draw_style_icon_button(
            ui,
            Icon::TextItalic,
            ital_active,
            &t.conditional.style_italic_tip,
            pal,
        )
        .clicked()
        {
            style.italic = if ital_active { None } else { Some(true) };
            changed = true;
        }

        let ul_single = style.underline == Some(UnderlineStyle::Single);
        if draw_style_icon_button(
            ui,
            Icon::TextUnderline,
            ul_single,
            &t.conditional.style_underline_single_tip,
            pal,
        )
        .clicked()
        {
            style.underline = if ul_single {
                None
            } else {
                Some(UnderlineStyle::Single)
            };
            changed = true;
        }

        let ul_double = style.underline == Some(UnderlineStyle::Double);
        if draw_style_icon_button(
            ui,
            Icon::TextUnderlineDouble,
            ul_double,
            &t.conditional.style_underline_double_tip,
            pal,
        )
        .clicked()
        {
            style.underline = if ul_double {
                None
            } else {
                Some(UnderlineStyle::Double)
            };
            changed = true;
        }

        let strike_active = style.strikethrough.unwrap_or(false);
        if draw_style_icon_button(
            ui,
            Icon::TextStrikethrough,
            strike_active,
            &t.conditional.style_strike_tip,
            pal,
        )
        .clicked()
        {
            style.strikethrough = if strike_active { None } else { Some(true) };
            changed = true;
        }
    });

    ui.add_space(6.0);

    // Paletas rotuladas "Texto" e "Fundo", com opção "Sem cor"
    if draw_optional_color_palette(
        ui,
        &t.conditional.text_color_label,
        &mut style.foreground,
        &t.conditional.no_color,
        pal,
    ) {
        changed = true;
    }
    ui.add_space(4.0);
    if draw_optional_color_palette(
        ui,
        &t.conditional.bg_color_label,
        &mut style.background,
        &t.conditional.no_color,
        pal,
    ) {
        changed = true;
    }

    changed
}

fn draw_style_icon_button(
    ui: &mut egui::Ui,
    icon: Icon,
    active: bool,
    tip: &str,
    pal: &Palette,
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(28.0, 24.0), egui::Sense::click());
    let fill = if active {
        pal.accent.linear_multiply(0.22)
    } else if resp.hovered() {
        pal.accent_soft
    } else {
        pal.ribbon_bg
    };
    let border = if active {
        pal.accent
    } else {
        pal.ribbon_border
    };
    let fg = if active { pal.accent } else { pal.text_primary };
    ui.painter().rect(
        rect,
        egui::CornerRadius::same(4),
        fill,
        egui::Stroke::new(if active { 1.5_f32 } else { 1.0_f32 }, border),
        egui::StrokeKind::Inside,
    );
    draw_icon(ui.painter(), rect.shrink2(egui::vec2(6.0, 4.0)), icon, fg);
    resp.on_hover_text(tip)
}

fn draw_threshold_row(
    ui: &mut egui::Ui,
    id_salt: impl std::hash::Hash,
    label: &str,
    th: &mut ThresholdValue,
    is_min: bool,
    t: &nestor_i18n::Translations,
    pal: &Palette,
) -> bool {
    let mut changed = false;
    draw_labeled_row(ui, label, pal, |ui| {
        if draw_threshold_inline(ui, id_salt, th, is_min, t) {
            changed = true;
        }
    });
    changed
}

fn draw_threshold_inline(
    ui: &mut egui::Ui,
    id_salt: impl std::hash::Hash,
    th: &mut ThresholdValue,
    is_min: bool,
    t: &nestor_i18n::Translations,
) -> bool {
    let mut changed = false;
    let cur = match th {
        ThresholdValue::AutoMin | ThresholdValue::AutoMax => 0,
        ThresholdValue::Number(_) => 1,
        ThresholdValue::Percent(_) => 2,
        ThresholdValue::Percentile(_) => 3,
    };
    let names = [
        t.conditional.th_auto.as_str(),
        t.conditional.th_number.as_str(),
        t.conditional.th_percent.as_str(),
        t.conditional.th_percentile.as_str(),
    ];
    egui::ComboBox::from_id_salt(id_salt)
        .selected_text(names[cur])
        .width(104.0)
        .show_ui(ui, |ui| {
            for (i, lbl) in names.iter().enumerate() {
                if ui.selectable_label(cur == i, *lbl).clicked() && i != cur {
                    *th = match i {
                        0 => {
                            if is_min {
                                ThresholdValue::AutoMin
                            } else {
                                ThresholdValue::AutoMax
                            }
                        }
                        1 => ThresholdValue::Number(Decimal::from_i64(0)),
                        2 => ThresholdValue::Percent(Decimal::from_i64(50)),
                        _ => ThresholdValue::Percentile(Decimal::from_i64(50)),
                    };
                    changed = true;
                }
            }
        });

    match th {
        ThresholdValue::Number(d) | ThresholdValue::Percent(d) | ThresholdValue::Percentile(d) => {
            let mut v = d.to_f64();
            if ui.add(egui::DragValue::new(&mut v).speed(1.0)).changed() {
                if let Ok(nd) = Decimal::parse_canonical(&format!("{v:.2}")) {
                    *d = nd;
                    changed = true;
                }
            }
        }
        ThresholdValue::AutoMin | ThresholdValue::AutoMax => {}
    }
    changed
}

fn draw_color_palette_labeled(
    ui: &mut egui::Ui,
    label: &str,
    selected: &mut ColorRgba,
    pal: &Palette,
) -> bool {
    let mut changed = false;
    ui.label(
        egui::RichText::new(label)
            .size(pal.fonts.small)
            .color(pal.text_muted),
    );
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
        for &c in QUICK_PALETTE {
            let (rect, resp) = ui.allocate_exact_size(egui::vec2(18.0, 18.0), egui::Sense::click());
            let is_sel = *selected == c;
            ui.painter().rect(
                rect,
                egui::CornerRadius::same(3),
                EditorApp::to_color32(c),
                egui::Stroke::new(
                    if is_sel { 2.0_f32 } else { 1.0_f32 },
                    if is_sel {
                        pal.accent
                    } else {
                        pal.ribbon_border
                    },
                ),
                egui::StrokeKind::Inside,
            );
            if resp.clicked() {
                *selected = c;
                changed = true;
            }
        }
    });
    changed
}

fn draw_optional_color_palette(
    ui: &mut egui::Ui,
    label: &str,
    selected: &mut Option<ColorRgba>,
    no_color_label: &str,
    pal: &Palette,
) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new(label)
                .size(pal.fonts.small)
                .color(pal.text_muted),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let is_none = selected.is_none();
            if ui.selectable_label(is_none, no_color_label).clicked() && !is_none {
                *selected = None;
                changed = true;
            }
        });
    });
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
        // Swatch rápido "sem cor" (diagonal vermelha)
        let (none_r, none_resp) =
            ui.allocate_exact_size(egui::vec2(18.0, 18.0), egui::Sense::click());
        let is_none = selected.is_none();
        ui.painter().rect(
            none_r,
            egui::CornerRadius::same(3),
            pal.ribbon_bg,
            egui::Stroke::new(
                if is_none { 2.0_f32 } else { 1.0_f32 },
                if is_none {
                    pal.accent
                } else {
                    pal.ribbon_border
                },
            ),
            egui::StrokeKind::Inside,
        );
        ui.painter().line_segment(
            [
                egui::pos2(none_r.left() + 3.0, none_r.bottom() - 3.0),
                egui::pos2(none_r.right() - 3.0, none_r.top() + 3.0),
            ],
            egui::Stroke::new(1.5_f32, pal.invalid_fg),
        );
        if none_resp.on_hover_text(no_color_label).clicked() && !is_none {
            *selected = None;
            changed = true;
        }

        for &c in QUICK_PALETTE {
            let (rect, resp) = ui.allocate_exact_size(egui::vec2(18.0, 18.0), egui::Sense::click());
            let is_sel = *selected == Some(c);
            ui.painter().rect(
                rect,
                egui::CornerRadius::same(3),
                EditorApp::to_color32(c),
                egui::Stroke::new(
                    if is_sel { 2.0_f32 } else { 1.0_f32 },
                    if is_sel {
                        pal.accent
                    } else {
                        pal.ribbon_border
                    },
                ),
                egui::StrokeKind::Inside,
            );
            if resp.clicked() {
                *selected = Some(c);
                changed = true;
            }
        }
    });
    changed
}

pub(crate) fn rule_short_summary(
    rule: &ConditionalFormatRule,
    t: &nestor_i18n::Translations,
) -> String {
    match &rule.kind {
        ConditionalRuleKind::Highlight { condition, .. } => match condition {
            HighlightCondition::GreaterThan(v) => format!("> {v}"),
            HighlightCondition::GreaterOrEqual(v) => format!("≥ {v}"),
            HighlightCondition::LessThan(v) => format!("< {v}"),
            HighlightCondition::LessOrEqual(v) => format!("≤ {v}"),
            HighlightCondition::Equal(v) => format!("= {v}"),
            HighlightCondition::NotEqual(v) => format!("≠ {v}"),
            HighlightCondition::Between { min, max } => fmt2(&t.conditional.sum_between, min, max),
            HighlightCondition::NotBetween { min, max } => {
                fmt2(&t.conditional.sum_not_between, min, max)
            }
            HighlightCondition::Contains(v) => format!("{} \"{v}\"", t.conditional.cond_contains),
            HighlightCondition::NotContains(v) => {
                format!("{} \"{v}\"", t.conditional.cond_not_contains)
            }
            HighlightCondition::StartsWith(v) => format!("{} \"{v}\"", t.conditional.cond_starts),
            HighlightCondition::EndsWith(v) => format!("{} \"{v}\"", t.conditional.cond_ends),
            HighlightCondition::DateRelative(k) => match k {
                RelativeDateKind::Today => t.conditional.date_today.clone(),
                RelativeDateKind::Yesterday => t.conditional.date_yesterday.clone(),
                RelativeDateKind::Tomorrow => t.conditional.date_tomorrow.clone(),
                RelativeDateKind::Last7Days => t.conditional.date_last7.clone(),
                RelativeDateKind::ThisMonth => t.conditional.date_this_month.clone(),
                RelativeDateKind::LastMonth => t.conditional.date_last_month.clone(),
                RelativeDateKind::Overdue => t.conditional.date_overdue.clone(),
            },
            HighlightCondition::IsBlank => t.conditional.cond_blank.clone(),
            HighlightCondition::IsNotBlank => t.conditional.cond_not_blank.clone(),
            HighlightCondition::IsError => t.conditional.cond_error.clone(),
            HighlightCondition::AboveAverage => t.conditional.cond_above_avg.clone(),
            HighlightCondition::BelowAverage => t.conditional.cond_below_avg.clone(),
            HighlightCondition::TopN(1) => t.conditional.sum_top_one.clone(),
            HighlightCondition::TopN(n) => fmt1(&t.conditional.sum_top_many, n),
            HighlightCondition::BottomN(1) => t.conditional.sum_bottom_one.clone(),
            HighlightCondition::BottomN(n) => fmt1(&t.conditional.sum_bottom_many, n),
            HighlightCondition::TopPercent(p) => fmt1(&t.conditional.sum_top_pct, p),
            HighlightCondition::BottomPercent(p) => fmt1(&t.conditional.sum_bottom_pct, p),
            HighlightCondition::Duplicate => t.conditional.cond_duplicate.clone(),
            HighlightCondition::Unique => t.conditional.cond_unique.clone(),
            HighlightCondition::Formula(_) => t.conditional.cond_formula.clone(),
        },
        ConditionalRuleKind::ColorScale { mid, .. } => {
            if mid.is_some() {
                format!(
                    "{} ({})",
                    t.conditional.kind_color_scale, t.conditional.color_3
                )
            } else {
                format!(
                    "{} ({})",
                    t.conditional.kind_color_scale, t.conditional.color_2
                )
            }
        }
        ConditionalRuleKind::DataBar { fill, .. } => {
            let f = match fill {
                DataBarFill::Solid => &t.conditional.fill_solid,
                DataBarFill::Gradient => &t.conditional.fill_gradient,
            };
            format!("{} ({f})", t.conditional.kind_data_bar)
        }
        ConditionalRuleKind::IconSet { style, .. } => icon_style_label(*style, t).to_owned(),
    }
}

fn icon_style_label(style: IconSetStyle, t: &nestor_i18n::Translations) -> &str {
    match style {
        IconSetStyle::TrafficLights3 => &t.conditional.icon_traffic3,
        IconSetStyle::TrafficLights3Rimmed => &t.conditional.icon_traffic3_rim,
        IconSetStyle::TrafficLights4 => &t.conditional.icon_traffic4,
        IconSetStyle::Arrows3 => &t.conditional.icon_arrows3,
        IconSetStyle::Arrows4 => &t.conditional.icon_arrows4,
        IconSetStyle::Arrows5 => &t.conditional.icon_arrows5,
        IconSetStyle::Symbols3 => &t.conditional.icon_symbols3,
        IconSetStyle::Flags3 => &t.conditional.icon_flags3,
        IconSetStyle::Stars3 => &t.conditional.icon_stars3,
        IconSetStyle::Ratings4 => &t.conditional.icon_ratings4,
        IconSetStyle::Quarters5 => &t.conditional.icon_quarters5,
    }
}

fn condition_tag_index(c: &HighlightCondition) -> usize {
    match c {
        HighlightCondition::GreaterThan(_) => 0,
        HighlightCondition::GreaterOrEqual(_) => 1,
        HighlightCondition::LessThan(_) => 2,
        HighlightCondition::LessOrEqual(_) => 3,
        HighlightCondition::Equal(_) => 4,
        HighlightCondition::NotEqual(_) => 5,
        HighlightCondition::Between { .. } => 6,
        HighlightCondition::NotBetween { .. } => 7,
        HighlightCondition::Contains(_) => 8,
        HighlightCondition::NotContains(_) => 9,
        HighlightCondition::StartsWith(_) => 10,
        HighlightCondition::EndsWith(_) => 11,
        HighlightCondition::DateRelative(_) => 12,
        HighlightCondition::IsBlank => 13,
        HighlightCondition::IsNotBlank => 14,
        HighlightCondition::IsError => 15,
        HighlightCondition::AboveAverage => 16,
        HighlightCondition::BelowAverage => 17,
        HighlightCondition::TopN(_) => 18,
        HighlightCondition::BottomN(_) => 19,
        HighlightCondition::TopPercent(_) => 20,
        HighlightCondition::BottomPercent(_) => 21,
        HighlightCondition::Duplicate => 22,
        HighlightCondition::Unique => 23,
        HighlightCondition::Formula(_) => 24,
    }
}

fn default_condition_for_index(i: usize) -> HighlightCondition {
    match i {
        0 => HighlightCondition::GreaterThan("0".into()),
        1 => HighlightCondition::GreaterOrEqual("0".into()),
        2 => HighlightCondition::LessThan("0".into()),
        3 => HighlightCondition::LessOrEqual("0".into()),
        4 => HighlightCondition::Equal(String::new()),
        5 => HighlightCondition::NotEqual(String::new()),
        6 => HighlightCondition::Between {
            min: "0".into(),
            max: "100".into(),
        },
        7 => HighlightCondition::NotBetween {
            min: "0".into(),
            max: "100".into(),
        },
        8 => HighlightCondition::Contains(String::new()),
        9 => HighlightCondition::NotContains(String::new()),
        10 => HighlightCondition::StartsWith(String::new()),
        11 => HighlightCondition::EndsWith(String::new()),
        12 => HighlightCondition::DateRelative(RelativeDateKind::Today),
        13 => HighlightCondition::IsBlank,
        14 => HighlightCondition::IsNotBlank,
        15 => HighlightCondition::IsError,
        16 => HighlightCondition::AboveAverage,
        17 => HighlightCondition::BelowAverage,
        18 => HighlightCondition::TopN(10),
        19 => HighlightCondition::BottomN(10),
        20 => HighlightCondition::TopPercent(10),
        21 => HighlightCondition::BottomPercent(10),
        22 => HighlightCondition::Duplicate,
        23 => HighlightCondition::Unique,
        _ => HighlightCondition::Formula(String::new()),
    }
}
