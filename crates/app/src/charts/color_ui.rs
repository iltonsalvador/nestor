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

//! Controles de escopo de escala, escolha de cores (seletor livre + swatches rápidos)
//! e legenda sincronizada para gráficos de Gantt no painel lateral.

use crate::menu::{menu_section_label, menu_separator, secondary_button};
use crate::state::EditorApp;
use crate::theme::Palette;
use nestor_core::{
    BlockChartDef, ChartKind, ColorRgba, GanttChartConfig, GanttScaleScope,
    GANTT_DEFAULT_DONE_COLOR, GANTT_DEFAULT_REMAINING_COLOR, GANTT_DEFAULT_ZERO_COLOR,
};

const GANTT_QUICK_SWATCHES: &[ColorRgba] = &[
    GANTT_DEFAULT_DONE_COLOR,
    ColorRgba::new(22, 163, 74, 255),
    ColorRgba::new(13, 148, 136, 255),
    ColorRgba::new(99, 102, 241, 255),
    ColorRgba::new(147, 51, 234, 255),
    GANTT_DEFAULT_REMAINING_COLOR,
    ColorRgba::new(245, 158, 11, 255),
    ColorRgba::new(220, 68, 68, 255),
    GANTT_DEFAULT_ZERO_COLOR,
    ColorRgba::new(100, 116, 139, 255),
];

/// Seletor segmentado de escopo da escala horizontal: `Irmãs (mesmo pai)` vs `Bloco inteiro`.
pub(super) fn draw_gantt_scope_selector(
    ui: &mut egui::Ui,
    app: &EditorApp,
    pal: &Palette,
    cfg: &mut GanttChartConfig,
) -> bool {
    let t = app.t();
    let mut changed = false;
    ui.horizontal_wrapped(|ui| {
        ui.label(
            egui::RichText::new(&t.charts.scale_scope_label)
                .size(pal.fonts.small)
                .color(pal.text_muted),
        );
        for (scope, lbl) in [
            (
                GanttScaleScope::WithinParent,
                t.charts.scope_within_parent.as_str(),
            ),
            (
                GanttScaleScope::WholeBlock,
                t.charts.scope_whole_block.as_str(),
            ),
        ] {
            if ui.selectable_label(cfg.scale_scope == scope, lbl).clicked()
                && cfg.scale_scope != scope
            {
                cfg.scale_scope = scope;
                changed = true;
            }
        }
    });
    changed
}

/// Seção de escolha de cores do Gantt (seletor livre RGB/HEX + swatches rápidos + restaurar padrão).
pub(super) fn draw_gantt_color_section(
    ui: &mut egui::Ui,
    app: &EditorApp,
    pal: &Palette,
    cfg: &mut GanttChartConfig,
) -> bool {
    let t = app.t();
    let mut changed = false;

    menu_separator(ui, pal);
    ui.horizontal(|ui| {
        menu_section_label(ui, &t.charts.colors_section, pal);
        if cfg.has_custom_colors() {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if secondary_button(ui, &t.charts.reset_colors, pal).clicked() {
                    cfg.done_color = None;
                    cfg.remaining_color = None;
                    cfg.zero_color = None;
                    changed = true;
                }
            });
        }
    });

    changed |= draw_gantt_color_row(
        ui,
        &t.charts.legend_done,
        &mut cfg.done_color,
        GANTT_DEFAULT_DONE_COLOR,
        pal,
    );
    ui.add_space(4.0);
    changed |= draw_gantt_color_row(
        ui,
        &t.charts.legend_remaining,
        &mut cfg.remaining_color,
        GANTT_DEFAULT_REMAINING_COLOR,
        pal,
    );
    ui.add_space(4.0);
    changed |= draw_gantt_color_row(
        ui,
        &t.charts.legend_zero,
        &mut cfg.zero_color,
        GANTT_DEFAULT_ZERO_COLOR,
        pal,
    );
    changed
}

fn draw_gantt_color_row(
    ui: &mut egui::Ui,
    label: &str,
    slot: &mut Option<ColorRgba>,
    default_color: ColorRgba,
    pal: &Palette,
) -> bool {
    let mut changed = false;
    let effective = slot.unwrap_or(default_color);
    let mut c32 = EditorApp::to_color32(effective);

    ui.horizontal(|ui| {
        if egui::color_picker::color_edit_button_srgba(
            ui,
            &mut c32,
            egui::color_picker::Alpha::Opaque,
        )
        .changed()
        {
            let picked = ColorRgba::new(c32.r(), c32.g(), c32.b(), 255);
            *slot = (picked != default_color).then_some(picked);
            changed = true;
        }
        ui.label(
            egui::RichText::new(label)
                .size(pal.fonts.small)
                .color(pal.text_primary),
        );
    });

    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
        for &swatch in GANTT_QUICK_SWATCHES {
            let (rect, resp) = ui.allocate_exact_size(egui::vec2(17.0, 17.0), egui::Sense::click());
            let is_sel = effective == swatch;
            ui.painter().rect(
                rect,
                egui::CornerRadius::same(3),
                EditorApp::to_color32(swatch),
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
            if resp.clicked() && effective != swatch {
                *slot = (swatch != default_color).then_some(swatch);
                changed = true;
            }
        }
    });
    changed
}

/// Legenda sincronizada com as cores e o escopo do gráfico selecionado.
pub(super) fn draw_gantt_legend(
    ui: &mut egui::Ui,
    app: &EditorApp,
    pal: &Palette,
    selected: Option<&BlockChartDef>,
) {
    let t = app.t();
    let (done_c, rem_c, zero_c, scope) = match selected {
        Some(BlockChartDef {
            kind: ChartKind::Gantt(cfg),
            ..
        }) => (
            cfg.resolved_done_color(),
            cfg.resolved_remaining_color(),
            cfg.resolved_zero_color(),
            cfg.scale_scope,
        ),
        None => (
            GANTT_DEFAULT_DONE_COLOR,
            GANTT_DEFAULT_REMAINING_COLOR,
            GANTT_DEFAULT_ZERO_COLOR,
            GanttScaleScope::WithinParent,
        ),
    };

    menu_separator(ui, pal);
    menu_section_label(ui, &t.charts.default_gantt_title, pal);
    ui.horizontal_wrapped(|ui| {
        for (rgba, lbl) in [
            (done_c, t.charts.legend_done.as_str()),
            (rem_c, t.charts.legend_remaining.as_str()),
            (zero_c, t.charts.legend_zero.as_str()),
        ] {
            let (r, _) = ui.allocate_exact_size(egui::vec2(12.0, 10.0), egui::Sense::hover());
            ui.painter()
                .rect_filled(r, egui::CornerRadius::same(2), EditorApp::to_color32(rgba));
            ui.label(
                egui::RichText::new(lbl)
                    .size(pal.fonts.small)
                    .color(pal.text_muted),
            );
            ui.add_space(6.0);
        }
    });
    ui.add_space(4.0);
    let note = match scope {
        GanttScaleScope::WithinParent => &t.charts.scale_note,
        GanttScaleScope::WholeBlock => &t.charts.scale_note_whole_block,
    };
    ui.label(
        egui::RichText::new(note)
            .size((pal.fonts.small - 0.5).max(9.5))
            .color(pal.text_muted),
    );
}
