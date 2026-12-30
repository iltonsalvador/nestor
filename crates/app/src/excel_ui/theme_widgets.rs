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

#[derive(Copy, Clone, Debug)]
pub(super) struct WizardTheme {
    pub(super) canvas_bg: egui::Color32,
    pub(super) surface_bg: egui::Color32,
    pub(super) border: egui::Color32,
    pub(super) input_border: egui::Color32,
    pub(super) subtle_pill_bg: egui::Color32,
    pub(super) mono_fg: egui::Color32,
    pub(super) seg_track_bg: egui::Color32,
    pub(super) accent: egui::Color32,
    pub(super) accent_halo: egui::Color32,
    pub(super) root_pill_bg: egui::Color32,
    pub(super) root_pill_fg: egui::Color32,
    pub(super) ok_pill_bg: egui::Color32,
    pub(super) ok_icon: egui::Color32,
    pub(super) ok_fg: egui::Color32,
    pub(super) warn_pill_bg: egui::Color32,
    pub(super) warn_icon: egui::Color32,
    pub(super) warn_fg: egui::Color32,
    pub(super) warn_bar: egui::Color32,
    pub(super) info_bg: egui::Color32,
    pub(super) info_border: egui::Color32,
    pub(super) info_icon: egui::Color32,
    pub(super) info_fg: egui::Color32,
    pub(super) tree_line: egui::Color32,
    pub(super) bar_track: egui::Color32,
    pub(super) step_line_pending: egui::Color32,
    pub(super) step_circle_border: egui::Color32,
    pub(super) text_primary: egui::Color32,
    pub(super) text_muted: egui::Color32,
    pub(super) text_prefix: egui::Color32,
    pub(super) small_font: f32,
    pub(super) body_font: f32,
}

impl WizardTheme {
    pub(super) fn from_palette(pal: &Palette) -> Self {
        if pal.dark_mode {
            Self {
                canvas_bg: egui::Color32::from_rgb(24, 27, 26),
                surface_bg: egui::Color32::from_rgb(34, 38, 37),
                border: egui::Color32::from_rgb(58, 66, 62),
                input_border: egui::Color32::from_rgb(72, 82, 77),
                subtle_pill_bg: egui::Color32::from_rgb(44, 51, 48),
                mono_fg: egui::Color32::from_rgb(186, 214, 198),
                seg_track_bg: egui::Color32::from_rgb(42, 48, 45),
                accent: egui::Color32::from_rgb(46, 160, 96),
                accent_halo: egui::Color32::from_rgb(32, 68, 49),
                root_pill_bg: egui::Color32::from_rgb(31, 66, 47),
                root_pill_fg: egui::Color32::from_rgb(138, 224, 174),
                ok_pill_bg: egui::Color32::from_rgb(29, 64, 46),
                ok_icon: egui::Color32::from_rgb(46, 168, 106),
                ok_fg: egui::Color32::from_rgb(138, 224, 174),
                warn_pill_bg: egui::Color32::from_rgb(66, 51, 24),
                warn_icon: egui::Color32::from_rgb(228, 162, 46),
                warn_fg: egui::Color32::from_rgb(248, 206, 118),
                warn_bar: egui::Color32::from_rgb(228, 162, 46),
                info_bg: egui::Color32::from_rgb(28, 44, 62),
                info_border: egui::Color32::from_rgb(56, 88, 122),
                info_icon: egui::Color32::from_rgb(84, 158, 224),
                info_fg: egui::Color32::from_rgb(178, 214, 246),
                tree_line: egui::Color32::from_rgb(78, 96, 86),
                bar_track: egui::Color32::from_rgb(48, 55, 52),
                step_line_pending: egui::Color32::from_rgb(64, 72, 68),
                step_circle_border: egui::Color32::from_rgb(84, 94, 89),
                text_primary: pal.text_primary,
                text_muted: pal.text_muted,
                text_prefix: egui::Color32::from_rgb(136, 148, 141),
                small_font: pal.fonts.small,
                body_font: pal.fonts.body,
            }
        } else {
            Self {
                canvas_bg: egui::Color32::from_rgb(243, 246, 244),
                surface_bg: egui::Color32::WHITE,
                border: egui::Color32::from_rgb(221, 228, 224),
                input_border: egui::Color32::from_rgb(201, 212, 206),
                subtle_pill_bg: egui::Color32::from_rgb(233, 239, 236),
                mono_fg: egui::Color32::from_rgb(47, 67, 57),
                seg_track_bg: egui::Color32::from_rgb(227, 234, 230),
                accent: egui::Color32::from_rgb(27, 106, 72),
                accent_halo: egui::Color32::from_rgb(214, 236, 223),
                root_pill_bg: egui::Color32::from_rgb(217, 238, 225),
                root_pill_fg: egui::Color32::from_rgb(23, 87, 59),
                ok_pill_bg: egui::Color32::from_rgb(225, 244, 233),
                ok_icon: egui::Color32::from_rgb(30, 138, 90),
                ok_fg: egui::Color32::from_rgb(23, 101, 63),
                warn_pill_bg: egui::Color32::from_rgb(253, 240, 211),
                warn_icon: egui::Color32::from_rgb(217, 146, 26),
                warn_fg: egui::Color32::from_rgb(138, 90, 0),
                warn_bar: egui::Color32::from_rgb(224, 160, 43),
                info_bg: egui::Color32::from_rgb(234, 243, 251),
                info_border: egui::Color32::from_rgb(188, 214, 236),
                info_icon: egui::Color32::from_rgb(47, 120, 183),
                info_fg: egui::Color32::from_rgb(36, 75, 107),
                tree_line: egui::Color32::from_rgb(179, 196, 187),
                bar_track: egui::Color32::from_rgb(230, 236, 233),
                step_line_pending: egui::Color32::from_rgb(211, 221, 216),
                step_circle_border: egui::Color32::from_rgb(195, 207, 201),
                text_primary: egui::Color32::from_rgb(31, 42, 36),
                text_muted: egui::Color32::from_rgb(107, 122, 114),
                text_prefix: egui::Color32::from_rgb(123, 138, 130),
                small_font: pal.fonts.small,
                body_font: pal.fonts.body,
            }
        }
    }
}

pub(super) fn draw_full_width_hline(ui: &mut egui::Ui, color: egui::Color32) {
    let w = ui.available_width().max(1.0);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(w, 1.0), egui::Sense::hover());
    ui.painter()
        .rect_filled(rect, egui::CornerRadius::ZERO, color);
}

pub(super) fn draw_wizard_card(
    ui: &mut egui::Ui,
    wt: &WizardTheme,
    add_contents: impl FnOnce(&mut egui::Ui),
) {
    egui::Frame::new()
        .fill(wt.surface_bg)
        .stroke(egui::Stroke::new(1.0_f32, wt.border))
        .corner_radius(egui::CornerRadius::same(12))
        .inner_margin(egui::Margin::same(16))
        .show(ui, |ui| {
            ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.set_width(ui.available_width().max(200.0));
                ui.spacing_mut().item_spacing.y = 8.0;
                add_contents(ui);
            });
        });
}

pub(super) fn draw_section_label(ui: &mut egui::Ui, text: &str, wt: &WizardTheme) {
    ui.label(
        egui::RichText::new(text.trim_end_matches(':').to_uppercase())
            .size(10.5)
            .color(wt.text_muted)
            .strong(),
    );
}

pub(super) fn draw_count_pill(
    ui: &mut egui::Ui,
    text: &str,
    is_accent: bool,
    wt: &WizardTheme,
    pal: &Palette,
) {
    let (bg, fg) = if is_accent {
        (wt.root_pill_bg, wt.root_pill_fg)
    } else {
        (wt.subtle_pill_bg, wt.text_muted)
    };
    egui::Frame::new()
        .fill(bg)
        .corner_radius(egui::CornerRadius::same(12))
        .inner_margin(egui::Margin::symmetric(10, 4))
        .show(ui, |ui| {
            ui.label(
                egui::RichText::new(text)
                    .size(pal.fonts.small)
                    .color(fg)
                    .strong(),
            );
        });
}

pub(super) fn wiz_small_action_button(
    ui: &mut egui::Ui,
    label: &str,
    wt: &WizardTheme,
) -> egui::Response {
    let btn = egui::Button::new(egui::RichText::new(label).color(wt.text_primary))
        .fill(wt.surface_bg)
        .stroke(egui::Stroke::new(1.0_f32, wt.input_border))
        .corner_radius(egui::CornerRadius::same(7))
        .min_size(egui::vec2(72.0, 28.0));
    let resp = ui.add(btn);
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

pub(super) fn wiz_segmented_tabs(
    ui: &mut egui::Ui,
    id_salt: impl std::hash::Hash,
    items: &[&str],
    active: &mut usize,
    wt: &WizardTheme,
    pal: &Palette,
) {
    if items.is_empty() {
        return;
    }
    let galleys: Vec<Arc<egui::Galley>> = items
        .iter()
        .map(|lbl| {
            ui.fonts(|f| {
                f.layout_no_wrap(
                    (*lbl).to_string(),
                    egui::FontId::proportional(pal.fonts.body),
                    wt.text_muted,
                )
            })
        })
        .collect();
    let seg_widths: Vec<f32> = galleys
        .iter()
        .map(|g| (g.size().x + 40.0).max(96.0))
        .collect();
    let pad = 4.0_f32;
    let total_needed: f32 = seg_widths.iter().sum::<f32>() + pad * 2.0;
    let avail = ui.available_width().max(220.0);
    let track_w = total_needed.max(avail.min(total_needed));
    let (track_rect, _) = ui.allocate_exact_size(egui::vec2(track_w, 36.0), egui::Sense::hover());
    ui.painter()
        .rect_filled(track_rect, egui::CornerRadius::same(9), wt.seg_track_bg);

    let base_id = ui.make_persistent_id(id_salt);
    let mut cur_x = track_rect.left() + pad;
    for (idx, (lbl, seg_w)) in items.iter().zip(seg_widths.iter()).enumerate() {
        let seg_rect = egui::Rect::from_min_size(
            egui::pos2(cur_x, track_rect.top() + pad),
            egui::vec2(*seg_w, track_rect.height() - pad * 2.0),
        );
        let resp = ui.interact(seg_rect, base_id.with(idx), egui::Sense::click());
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if resp.clicked() {
            *active = idx;
        }
        if *active == idx {
            ui.painter().rect(
                seg_rect,
                egui::CornerRadius::same(7),
                wt.surface_bg,
                egui::Stroke::new(1.0_f32, wt.border),
                egui::StrokeKind::Inside,
            );
            let dot_x = seg_rect.left() + 14.0;
            ui.painter()
                .circle_filled(egui::pos2(dot_x, seg_rect.center().y), 4.0, wt.accent);
            let tx = dot_x + 10.0;
            let clip = egui::Rect::from_min_max(
                egui::pos2(tx, seg_rect.top()),
                egui::pos2(seg_rect.right() - 8.0, seg_rect.bottom()),
            );
            ui.painter().with_clip_rect(clip).text(
                egui::pos2(tx, seg_rect.center().y),
                egui::Align2::LEFT_CENTER,
                *lbl,
                egui::FontId::proportional(pal.fonts.body),
                wt.accent,
            );
        } else {
            if resp.hovered() {
                ui.painter().rect_filled(
                    seg_rect,
                    egui::CornerRadius::same(7),
                    egui::Color32::from_rgba_unmultiplied(255, 255, 255, 16),
                );
            }
            ui.painter()
                .with_clip_rect(seg_rect.shrink2(egui::vec2(6.0, 0.0)))
                .text(
                    seg_rect.center(),
                    egui::Align2::CENTER_CENTER,
                    *lbl,
                    egui::FontId::proportional(pal.fonts.body),
                    wt.text_muted,
                );
        }
        cur_x += *seg_w;
    }
}

pub(super) fn wiz_checkbox_pill(
    ui: &mut egui::Ui,
    checked: &mut bool,
    label: &str,
    wt: &WizardTheme,
    pal: &Palette,
) -> egui::Response {
    let (bg, border, fg) = if *checked {
        (wt.root_pill_bg, wt.accent, wt.root_pill_fg)
    } else {
        (wt.surface_bg, wt.input_border, wt.text_primary)
    };
    let fr = egui::Frame::new()
        .fill(bg)
        .stroke(egui::Stroke::new(1.0_f32, border))
        .corner_radius(egui::CornerRadius::same(8))
        .inner_margin(egui::Margin::symmetric(10, 5))
        .show(ui, |ui| {
            ui.checkbox(
                checked,
                egui::RichText::new(label).size(pal.fonts.body).color(fg),
            )
        });
    fr.inner
}

pub(super) fn wiz_styled_text_input(
    ui: &mut egui::Ui,
    id_salt: impl std::hash::Hash,
    value: &mut String,
    width: f32,
    wt: &WizardTheme,
) -> egui::Response {
    let id = ui.make_persistent_id(id_salt);
    let is_focused = ui.memory(|m| m.has_focus(id));
    let border = if is_focused {
        wt.accent
    } else {
        wt.input_border
    };
    egui::Frame::new()
        .fill(wt.surface_bg)
        .stroke(egui::Stroke::new(1.0_f32, border))
        .corner_radius(egui::CornerRadius::same(8))
        .inner_margin(egui::Margin::symmetric(10, 5))
        .show(ui, |ui| {
            ui.set_height(20.0);
            ui.add(
                egui::TextEdit::singleline(value)
                    .id(id)
                    .frame(false)
                    .desired_width((width - 20.0).max(60.0)),
            )
        })
        .inner
}

pub(super) fn draw_progress_bar_styled(
    ui: &mut egui::Ui,
    frac: f32,
    label_left: &str,
    wt: &WizardTheme,
    pal: &Palette,
) {
    let pct = (frac.clamp(0.0, 1.0) * 100.0).round() as usize;
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new(label_left)
                .color(wt.text_primary)
                .strong(),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            draw_count_pill(ui, &format!("{pct}%"), true, wt, pal);
        });
    });
    ui.add_space(6.0);
    let track_w = ui.available_width().max(160.0);
    let (bar_rect, _) = ui.allocate_exact_size(egui::vec2(track_w, 8.0), egui::Sense::hover());
    ui.painter()
        .rect_filled(bar_rect, egui::CornerRadius::same(4), wt.bar_track);
    if frac > 0.0 {
        let fill_w = (track_w * frac.clamp(0.0, 1.0)).max(8.0);
        let fill_rect = egui::Rect::from_min_size(bar_rect.min, egui::vec2(fill_w, 8.0));
        ui.painter()
            .rect_filled(fill_rect, egui::CornerRadius::same(4), wt.ok_icon);
    }
}

pub(super) fn draw_file_badge(ui: &mut egui::Ui, path: &Path, wt: &WizardTheme, pal: &Palette) {
    let full_path = path.display().to_string();
    let w = ui.available_width().max(160.0);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 32.0), egui::Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, egui::CornerRadius::same(8), wt.subtle_pill_bg);

    // Ícone vetorial de documento
    let ix = rect.left() + 14.0;
    let iy = rect.center().y - 8.0;
    let stroke = egui::Stroke::new(1.6_f32, wt.accent);
    p.line_segment([egui::pos2(ix, iy), egui::pos2(ix + 7.0, iy)], stroke);
    p.line_segment(
        [egui::pos2(ix + 7.0, iy), egui::pos2(ix + 11.0, iy + 4.0)],
        stroke,
    );
    p.line_segment(
        [
            egui::pos2(ix + 11.0, iy + 4.0),
            egui::pos2(ix + 11.0, iy + 15.0),
        ],
        stroke,
    );
    p.line_segment(
        [egui::pos2(ix + 11.0, iy + 15.0), egui::pos2(ix, iy + 15.0)],
        stroke,
    );
    p.line_segment([egui::pos2(ix, iy + 15.0), egui::pos2(ix, iy)], stroke);

    let text_left = rect.left() + 36.0;
    let max_text_w = (rect.right() - text_left - 12.0).max(40.0);
    let clip = egui::Rect::from_min_max(
        egui::pos2(text_left, rect.top()),
        egui::pos2(text_left + max_text_w, rect.bottom()),
    );
    p.with_clip_rect(clip).text(
        egui::pos2(text_left, rect.center().y),
        egui::Align2::LEFT_CENTER,
        &full_path,
        egui::FontId::proportional(pal.fonts.body),
        wt.text_primary,
    );
    resp.on_hover_text(full_path);
}

pub(super) fn draw_step_strip(
    ui: &mut egui::Ui,
    steps: &[&str],
    active_idx: usize,
    wt: &WizardTheme,
    pal: &Palette,
) {
    let clean_labels: Vec<&str> = steps
        .iter()
        .map(|s| s.split_once(". ").map_or(*s, |(_, rest)| rest))
        .collect();
    let label_galleys: Vec<Arc<egui::Galley>> = clean_labels
        .iter()
        .enumerate()
        .map(|(i, lbl)| {
            let color = if i == active_idx {
                wt.accent
            } else {
                wt.text_muted
            };
            ui.fonts(|f| {
                f.layout_no_wrap(
                    (*lbl).to_string(),
                    egui::FontId::proportional(pal.fonts.body),
                    color,
                )
            })
        })
        .collect();

    let n = clean_labels.len();
    let circle_d = 26.0;
    let gap_circle_label = 8.0;
    let total_items_w: f32 = label_galleys
        .iter()
        .map(|g| circle_d + gap_circle_label + g.size().x)
        .sum();
    let avail_w = ui.available_width().max(260.0);
    let connectors = n.saturating_sub(1).max(1) as f32;
    let raw_gap = (avail_w - total_items_w) / connectors;
    let (line_pad, line_w) = if raw_gap >= 28.0 {
        (10.0_f32, (raw_gap - 20.0).max(8.0))
    } else {
        let pad = (raw_gap * 0.25).max(2.0);
        (pad, (raw_gap - pad * 2.0).max(0.0))
    };

    let (row_rect, _) = ui.allocate_exact_size(egui::vec2(avail_w, 28.0), egui::Sense::hover());
    let p = ui.painter().with_clip_rect(row_rect);
    let cy = row_rect.center().y;
    let mut x = row_rect.left();

    for (i, gal) in label_galleys.iter().enumerate() {
        let cx = x + 13.0;
        if i < active_idx {
            p.circle_filled(egui::pos2(cx, cy), 11.0, wt.accent);
            let check = [
                egui::pos2(cx - 4.5, cy),
                egui::pos2(cx - 1.0, cy + 3.5),
                egui::pos2(cx + 5.0, cy - 3.5),
            ];
            p.line_segment(
                [check[0], check[1]],
                egui::Stroke::new(2.0_f32, egui::Color32::WHITE),
            );
            p.line_segment(
                [check[1], check[2]],
                egui::Stroke::new(2.0_f32, egui::Color32::WHITE),
            );
        } else if i == active_idx {
            p.circle_filled(egui::pos2(cx, cy), 13.0, wt.accent_halo);
            p.circle_filled(egui::pos2(cx, cy), 11.0, wt.accent);
            p.text(
                egui::pos2(cx, cy),
                egui::Align2::CENTER_CENTER,
                (i + 1).to_string(),
                egui::FontId::proportional(pal.fonts.small),
                egui::Color32::WHITE,
            );
        } else {
            p.circle_filled(egui::pos2(cx, cy), 10.5, wt.surface_bg);
            p.circle_stroke(
                egui::pos2(cx, cy),
                10.5,
                egui::Stroke::new(1.5_f32, wt.step_circle_border),
            );
            p.text(
                egui::pos2(cx, cy),
                egui::Align2::CENTER_CENTER,
                (i + 1).to_string(),
                egui::FontId::proportional(pal.fonts.small),
                wt.text_muted,
            );
        }

        let lbl_x = x + circle_d + gap_circle_label;
        let lbl_y = cy - gal.size().y * 0.5;
        let lbl_color = if i == active_idx {
            wt.accent
        } else {
            wt.text_muted
        };
        p.galley(egui::pos2(lbl_x, lbl_y), Arc::clone(gal), lbl_color);
        if i == active_idx {
            p.galley(egui::pos2(lbl_x + 0.35, lbl_y), Arc::clone(gal), lbl_color);
        }
        x = lbl_x + gal.size().x;

        if i + 1 < n {
            let line_x0 = (x + line_pad).min(row_rect.right());
            let line_x1 = (line_x0 + line_w).min(row_rect.right());
            if line_x1 > line_x0 + 2.0 {
                let lcol = if i < active_idx {
                    wt.accent
                } else {
                    wt.step_line_pending
                };
                p.line_segment(
                    [egui::pos2(line_x0, cy), egui::pos2(line_x1, cy)],
                    egui::Stroke::new(2.0_f32, lcol),
                );
            }
            x = line_x1 + line_pad;
        }
    }
}

pub(super) fn draw_mode_segmented_control(
    ui: &mut egui::Ui,
    mode: &mut ExcelImportMode,
    ex: &ExcelStrings,
    new_sheet_label: &str,
    wt: &WizardTheme,
    pal: &Palette,
) {
    let options = [
        (ExcelImportMode::NewFile, ex.mode_new_file.as_str()),
        (ExcelImportMode::NewSheet, new_sheet_label),
        (ExcelImportMode::AppendCurrent, ex.mode_append.as_str()),
        (ExcelImportMode::Merge, ex.mode_merge.as_str()),
    ];
    let galleys: Vec<Arc<egui::Galley>> = options
        .iter()
        .map(|(_, lbl)| {
            ui.fonts(|f| {
                f.layout_no_wrap(
                    (*lbl).to_string(),
                    egui::FontId::proportional(pal.fonts.body),
                    wt.text_muted,
                )
            })
        })
        .collect();
    let seg_widths: Vec<f32> = galleys
        .iter()
        .map(|g| (g.size().x + 48.0).max(140.0))
        .collect();
    let pad = 4.0_f32;
    let total_needed: f32 = seg_widths.iter().sum::<f32>() + pad * 2.0;
    let avail = ui.available_width().max(320.0);
    let track_w = total_needed.min(avail);
    let scale = if total_needed > avail {
        (avail - pad * 2.0) / (total_needed - pad * 2.0)
    } else {
        1.0
    };

    let (track_rect, _) = ui.allocate_exact_size(egui::vec2(track_w, 40.0), egui::Sense::hover());
    ui.painter()
        .rect_filled(track_rect, egui::CornerRadius::same(10), wt.seg_track_bg);

    let mut cur_x = track_rect.left() + pad;
    for (idx, ((opt_mode, lbl), raw_w)) in options.iter().zip(seg_widths.iter()).enumerate() {
        let w = *raw_w * scale;
        let seg_rect = egui::Rect::from_min_size(
            egui::pos2(cur_x, track_rect.top() + pad),
            egui::vec2(w, track_rect.height() - pad * 2.0),
        );
        let id = ui.make_persistent_id(("xl_mode_seg", idx));
        let resp = ui.interact(seg_rect, id, egui::Sense::click());
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if resp.clicked() {
            *mode = *opt_mode;
        }
        let active = *mode == *opt_mode;
        if active {
            ui.painter().rect(
                seg_rect,
                egui::CornerRadius::same(8),
                wt.surface_bg,
                egui::Stroke::new(1.0_f32, wt.border),
                egui::StrokeKind::Inside,
            );
            let dot_x = seg_rect.left() + 18.0;
            ui.painter()
                .circle_filled(egui::pos2(dot_x, seg_rect.center().y), 4.5, wt.accent);
            let tx = dot_x + 12.0;
            let clip = egui::Rect::from_min_max(
                egui::pos2(tx, seg_rect.top()),
                egui::pos2(seg_rect.right() - 8.0, seg_rect.bottom()),
            );
            ui.painter().with_clip_rect(clip).text(
                egui::pos2(tx, seg_rect.center().y),
                egui::Align2::LEFT_CENTER,
                *lbl,
                egui::FontId::proportional(pal.fonts.body),
                wt.accent,
            );
        } else {
            if resp.hovered() {
                ui.painter().rect_filled(
                    seg_rect,
                    egui::CornerRadius::same(8),
                    egui::Color32::from_rgba_unmultiplied(255, 255, 255, 18),
                );
            }
            ui.painter()
                .with_clip_rect(seg_rect.shrink2(egui::vec2(8.0, 0.0)))
                .text(
                    seg_rect.center(),
                    egui::Align2::CENTER_CENTER,
                    *lbl,
                    egui::FontId::proportional(pal.fonts.body),
                    wt.text_muted,
                );
        }
        cur_x += w;
    }
}

pub(super) fn draw_info_banner(
    ui: &mut egui::Ui,
    text: &str,
    is_warning: bool,
    wt: &WizardTheme,
    pal: &Palette,
) {
    let (bg, border, icon_col, fg) = if is_warning {
        (wt.warn_pill_bg, wt.warn_icon, wt.warn_icon, wt.warn_fg)
    } else {
        (wt.info_bg, wt.info_border, wt.info_icon, wt.info_fg)
    };
    egui::Frame::new()
        .fill(bg)
        .stroke(egui::Stroke::new(1.0_f32, border))
        .corner_radius(egui::CornerRadius::same(9))
        .inner_margin(egui::Margin::symmetric(14, 9))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let (icon_rect, _) =
                    ui.allocate_exact_size(egui::vec2(18.0, 18.0), egui::Sense::hover());
                let c = icon_rect.center();
                ui.painter().circle_filled(c, 8.0, icon_col);
                if is_warning {
                    ui.painter().rect_filled(
                        egui::Rect::from_center_size(
                            egui::pos2(c.x, c.y - 2.0),
                            egui::vec2(2.0, 6.0),
                        ),
                        egui::CornerRadius::ZERO,
                        egui::Color32::WHITE,
                    );
                    ui.painter().circle_filled(
                        egui::pos2(c.x, c.y + 3.8),
                        1.2,
                        egui::Color32::WHITE,
                    );
                } else {
                    ui.painter().circle_filled(
                        egui::pos2(c.x, c.y - 3.6),
                        1.2,
                        egui::Color32::WHITE,
                    );
                    ui.painter().rect_filled(
                        egui::Rect::from_center_size(
                            egui::pos2(c.x, c.y + 1.5),
                            egui::vec2(2.0, 5.5),
                        ),
                        egui::CornerRadius::ZERO,
                        egui::Color32::WHITE,
                    );
                }
                ui.add_space(4.0);
                ui.add(
                    egui::Label::new(egui::RichText::new(text).size(pal.fonts.body).color(fg))
                        .wrap(),
                );
            });
        });
}

pub(super) fn compute_multi_tree_order(
    specs: &[MultiSourceSpec],
) -> Vec<(usize, usize, Option<usize>)> {
    fn visit(
        idx: usize,
        depth: usize,
        parent: Option<usize>,
        specs: &[MultiSourceSpec],
        visited: &mut [bool],
        out: &mut Vec<(usize, usize, Option<usize>)>,
    ) {
        if visited[idx] {
            return;
        }
        visited[idx] = true;
        out.push((idx, depth, parent));
        for (ci, child) in specs.iter().enumerate() {
            if matches!(
                child.role,
                MultiSourceRole::ChildOfImported { parent_source_idx } if parent_source_idx == idx
            ) {
                visit(ci, depth + 1, Some(idx), specs, visited, out);
            }
        }
    }

    let n = specs.len();
    let mut visited = vec![false; n];
    let mut out = Vec::with_capacity(n);
    for (i, sp) in specs.iter().enumerate() {
        if matches!(sp.role, MultiSourceRole::Root) {
            visit(i, 0, None, specs, &mut visited, &mut out);
        }
    }
    for i in 0..n {
        if !visited[i] {
            visit(i, 0, None, specs, &mut visited, &mut out);
        }
    }
    out
}

pub(super) struct RenderedTreeNode {
    pub(super) spec_idx: usize,
    pub(super) parent_spec_idx: Option<usize>,
    pub(super) card_rect: egui::Rect,
    pub(super) header_y: f32,
}

pub(super) fn paint_tree_connectors(
    painter: &egui::Painter,
    nodes: &[RenderedTreeNode],
    color: egui::Color32,
) {
    let stroke = egui::Stroke::new(2.0_f32, color);
    for parent in nodes {
        let children: Vec<&RenderedTreeNode> = nodes
            .iter()
            .filter(|n| n.parent_spec_idx == Some(parent.spec_idx))
            .collect();
        if children.is_empty() {
            continue;
        }
        let stem_x = parent.card_rect.left() + 20.0;
        let top_y = parent.card_rect.bottom();
        let bottom_y = children.iter().map(|c| c.header_y).fold(top_y, f32::max);
        if bottom_y > top_y {
            painter.line_segment(
                [egui::pos2(stem_x, top_y), egui::pos2(stem_x, bottom_y)],
                stroke,
            );
        }
        for child in children {
            let end_x = child.card_rect.left();
            if end_x > stem_x {
                painter.line_segment(
                    [
                        egui::pos2(stem_x, child.header_y),
                        egui::pos2(end_x, child.header_y),
                    ],
                    stroke,
                );
            }
        }
    }
}

pub(super) fn draw_source_mono_badge(
    ui: &mut egui::Ui,
    text: &str,
    wt: &WizardTheme,
    pal: &Palette,
) {
    egui::Frame::new()
        .fill(wt.subtle_pill_bg)
        .corner_radius(egui::CornerRadius::same(7))
        .inner_margin(egui::Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.label(
                egui::RichText::new(text)
                    .font(pal.fonts.mono_font())
                    .color(wt.mono_fg)
                    .strong(),
            );
        });
}

pub(super) fn wiz_inline_prefixed_text_edit(
    ui: &mut egui::Ui,
    id_salt: impl std::hash::Hash,
    prefix: &str,
    value: &mut String,
    width: f32,
    wt: &WizardTheme,
    pal: &Palette,
) {
    let focused_id = ui.make_persistent_id(id_salt);
    let is_focused = ui.memory(|m| m.has_focus(focused_id));
    let border_col = if is_focused {
        wt.accent
    } else {
        wt.input_border
    };
    egui::Frame::new()
        .fill(wt.surface_bg)
        .stroke(egui::Stroke::new(1.0_f32, border_col))
        .corner_radius(egui::CornerRadius::same(8))
        .inner_margin(egui::Margin::symmetric(10, 5))
        .show(ui, |ui| {
            ui.set_height(20.0);
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new(prefix)
                        .size(pal.fonts.small)
                        .color(wt.text_prefix),
                );
                let text_w = (width - 68.0).max(80.0);
                ui.add(
                    egui::TextEdit::singleline(value)
                        .id(focused_id)
                        .frame(false)
                        .desired_width(text_w),
                );
            });
        });
}

pub(super) fn wiz_dropdown(
    ui: &mut egui::Ui,
    id_salt: impl std::hash::Hash,
    prefix: Option<&str>,
    selected_text: &str,
    width: f32,
    wt: &WizardTheme,
    add_items: impl FnOnce(&mut egui::Ui),
) {
    let btn_id = ui.make_persistent_id(id_salt);
    let popup_id = btn_id.with("popup");
    let open = ui.memory(|m| m.is_popup_open(popup_id));
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, 30.0), egui::Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if resp.clicked() {
        ui.memory_mut(|m| m.toggle_popup(popup_id));
    }
    let border = if open || resp.hovered() {
        wt.accent
    } else {
        wt.input_border
    };
    let p = ui.painter();
    p.rect(
        rect,
        egui::CornerRadius::same(8),
        wt.surface_bg,
        egui::Stroke::new(1.0_f32, border),
        egui::StrokeKind::Inside,
    );

    let mut text_x = rect.left() + 12.0;
    if let Some(pre) = prefix {
        let gal = ui.fonts(|f| {
            f.layout_no_wrap(
                pre.to_string(),
                egui::FontId::proportional(wt.small_font),
                wt.text_prefix,
            )
        });
        let pw = gal.size().x;
        p.galley(
            egui::pos2(text_x, rect.center().y - gal.size().y * 0.5),
            gal,
            wt.text_prefix,
        );
        text_x += pw + 8.0;
    }

    let chev_x = rect.right() - 16.0;
    let cy = rect.center().y;
    let chev_stroke = egui::Stroke::new(1.7_f32, wt.text_muted);
    p.line_segment(
        [
            egui::pos2(chev_x - 4.5, cy - 2.0),
            egui::pos2(chev_x, cy + 2.5),
        ],
        chev_stroke,
    );
    p.line_segment(
        [
            egui::pos2(chev_x, cy + 2.5),
            egui::pos2(chev_x + 4.5, cy - 2.0),
        ],
        chev_stroke,
    );

    let max_val_w = (chev_x - 10.0 - text_x).max(20.0);
    let clip = egui::Rect::from_min_max(
        egui::pos2(text_x, rect.top()),
        egui::pos2(text_x + max_val_w, rect.bottom()),
    );
    p.with_clip_rect(clip).text(
        egui::pos2(text_x, cy),
        egui::Align2::LEFT_CENTER,
        selected_text,
        egui::FontId::proportional(wt.body_font),
        wt.text_primary,
    );

    egui::popup_below_widget(
        ui,
        popup_id,
        &resp,
        egui::PopupCloseBehavior::CloseOnClickOutside,
        |ui| {
            ui.set_min_width(width.max(160.0));
            egui::ScrollArea::vertical()
                .max_height(240.0)
                .show(ui, |ui| {
                    add_items(ui);
                });
        },
    );
}

pub(super) fn draw_root_pill_selector(
    ui: &mut egui::Ui,
    id_salt: impl std::hash::Hash,
    label: &str,
    can_switch_to_child: bool,
    wt: &WizardTheme,
    pal: &Palette,
    add_items: impl FnOnce(&mut egui::Ui),
) {
    let gal = ui.fonts(|f| {
        f.layout_no_wrap(
            label.to_string(),
            egui::FontId::proportional(pal.fonts.body),
            wt.root_pill_fg,
        )
    });
    let w = (gal.size().x + 44.0).clamp(150.0, 240.0);
    let sense = if can_switch_to_child {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 30.0), sense);
    if can_switch_to_child && resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let p = ui.painter();
    p.rect_filled(rect, egui::CornerRadius::same(15), wt.root_pill_bg);
    if can_switch_to_child && resp.hovered() {
        p.rect_stroke(
            rect,
            egui::CornerRadius::same(15),
            egui::Stroke::new(1.0_f32, wt.accent),
            egui::StrokeKind::Inside,
        );
    }
    p.text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        label,
        egui::FontId::proportional(pal.fonts.body),
        wt.root_pill_fg,
    );

    if can_switch_to_child {
        let popup_id = ui.make_persistent_id(id_salt);
        if resp.clicked() {
            ui.memory_mut(|m| m.toggle_popup(popup_id));
        }
        egui::popup_below_widget(
            ui,
            popup_id,
            &resp,
            egui::PopupCloseBehavior::CloseOnClickOutside,
            |ui| {
                ui.set_min_width(w.max(170.0));
                add_items(ui);
            },
        );
    }
}

pub(super) fn draw_link_status_pill(
    ui: &mut egui::Ui,
    val_sum: &LinkValidationSummary,
    has_cols: bool,
    ex: &ExcelStrings,
    wt: &WizardTheme,
    pal: &Palette,
) {
    if !has_cols || val_sum.total_child_rows == 0 {
        let text = "—";
        egui::Frame::new()
            .fill(wt.subtle_pill_bg)
            .corner_radius(egui::CornerRadius::same(15))
            .inner_margin(egui::Margin::symmetric(14, 6))
            .show(ui, |ui| {
                ui.label(
                    egui::RichText::new(text)
                        .size(pal.fonts.body)
                        .color(wt.text_muted),
                );
            });
        return;
    }

    let ok = val_sum.orphan_rows == 0;
    let text = fmt2(
        &ex.link_match_stats,
        val_sum.matched_rows,
        val_sum.total_child_rows,
    );
    let (pill_bg, icon_col, text_col) = if ok {
        (wt.ok_pill_bg, wt.ok_icon, wt.ok_fg)
    } else {
        (wt.warn_pill_bg, wt.warn_icon, wt.warn_fg)
    };
    let gal = ui.fonts(|f| {
        f.layout_no_wrap(
            text.clone(),
            egui::FontId::proportional(pal.fonts.small),
            text_col,
        )
    });
    let w = (gal.size().x + 44.0).max(164.0);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(w, 30.0), egui::Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, egui::CornerRadius::same(15), pill_bg);
    let ic = egui::pos2(rect.left() + 17.0, rect.center().y);
    if ok {
        p.circle_filled(ic, 7.5, icon_col);
        p.line_segment(
            [
                egui::pos2(ic.x - 3.5, ic.y),
                egui::pos2(ic.x - 1.0, ic.y + 2.5),
            ],
            egui::Stroke::new(1.8_f32, egui::Color32::WHITE),
        );
        p.line_segment(
            [
                egui::pos2(ic.x - 1.0, ic.y + 2.5),
                egui::pos2(ic.x + 3.5, ic.y - 2.5),
            ],
            egui::Stroke::new(1.8_f32, egui::Color32::WHITE),
        );
    } else {
        p.add(egui::Shape::convex_polygon(
            vec![
                egui::pos2(ic.x, ic.y - 7.0),
                egui::pos2(ic.x + 7.5, ic.y + 6.0),
                egui::pos2(ic.x - 7.5, ic.y + 6.0),
            ],
            icon_col,
            egui::Stroke::NONE,
        ));
        p.rect_filled(
            egui::Rect::from_center_size(egui::pos2(ic.x, ic.y - 0.5), egui::vec2(1.8, 4.8)),
            egui::CornerRadius::ZERO,
            egui::Color32::WHITE,
        );
        p.circle_filled(egui::pos2(ic.x, ic.y + 3.8), 1.0, egui::Color32::WHITE);
    }
    p.text(
        egui::pos2(rect.left() + 31.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        text,
        egui::FontId::proportional(pal.fonts.small),
        text_col,
    );
}

pub(super) fn draw_single_new_root_card(
    ui: &mut egui::Ui,
    wiz: &mut ExcelImportWizardState,
    card_w: f32,
    ex: &ExcelStrings,
    wt: &WizardTheme,
    pal: &Palette,
) {
    let badge = wiz
        .sources
        .get(wiz.selected_sheet_idx)
        .map(|s| {
            s.source
                .table_name
                .clone()
                .unwrap_or_else(|| s.source.display_name.clone())
        })
        .unwrap_or_default();
    let inner_w = (card_w - 38.0).max(240.0);
    let name_w = (inner_w * 0.30).clamp(150.0, 240.0);
    let frame_resp = egui::Frame::new()
        .fill(wt.surface_bg)
        .stroke(egui::Stroke::new(1.0_f32, wt.border))
        .corner_radius(egui::CornerRadius::same(12))
        .inner_margin(egui::Margin {
            left: 20,
            right: 18,
            top: 16,
            bottom: 16,
        })
        .show(ui, |ui| {
            ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.set_min_width(inner_w);
                ui.set_max_width(inner_w);
                ui.horizontal(|ui| {
                    draw_source_mono_badge(ui, &badge, wt, pal);
                    ui.add_space(6.0);
                    wiz_inline_prefixed_text_edit(
                        ui,
                        "xl_single_root_name",
                        &ex.card_name_prefix,
                        &mut wiz.root_block_name,
                        name_w,
                        wt,
                        pal,
                    );
                    ui.add_space(6.0);
                    let pill_lbl = fmt1(&ex.role_root, wiz.root_block_name.as_str());
                    draw_root_pill_selector(
                        ui,
                        "xl_single_root_pill",
                        &pill_lbl,
                        false,
                        wt,
                        pal,
                        |_| {},
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            egui::RichText::new(&ex.root_hierarchy_caption)
                                .size(pal.fonts.body)
                                .color(wt.text_muted),
                        );
                    });
                });
            });
        });
    paint_root_left_stripe(ui.painter(), frame_resp.response.rect, wt.accent);
}

pub(super) fn paint_root_left_stripe(
    painter: &egui::Painter,
    rect: egui::Rect,
    color: egui::Color32,
) {
    let stripe_rect = egui::Rect::from_min_max(
        rect.min,
        egui::pos2((rect.left() + 8.0).min(rect.right()), rect.bottom()),
    );
    painter.rect_filled(
        stripe_rect,
        egui::CornerRadius {
            nw: 12,
            sw: 12,
            ne: 0,
            se: 0,
        },
        color,
    );
}

pub(super) struct SourceCardCtx<'a> {
    pub(super) card_w: f32,
    pub(super) doc: &'a Document,
    pub(super) ex: &'a ExcelStrings,
    pub(super) wt: &'a WizardTheme,
    pub(super) pal: &'a Palette,
}

pub(super) fn draw_root_source_card(
    ui: &mut egui::Ui,
    wiz: &mut ExcelImportWizardState,
    spec_idx: usize,
    ctx: &SourceCardCtx<'_>,
    new_root_idx: &mut Option<usize>,
    link_dirty: &mut bool,
) -> (egui::Rect, f32) {
    let SourceCardCtx {
        card_w,
        doc,
        ex,
        wt,
        pal,
    } = *ctx;
    let len = wiz.multi_specs.len();
    let badge = wiz.multi_specs[spec_idx]
        .source
        .table_name
        .clone()
        .unwrap_or_else(|| wiz.multi_specs[spec_idx].source.display_name.clone());
    let inner_w = (card_w - 38.0).max(240.0);
    let name_w = (inner_w * 0.28).clamp(150.0, 230.0);
    let mut header_y = 0.0;
    let frame_resp = egui::Frame::new()
        .fill(wt.surface_bg)
        .stroke(egui::Stroke::new(1.0_f32, wt.border))
        .corner_radius(egui::CornerRadius::same(12))
        .inner_margin(egui::Margin {
            left: 20,
            right: 18,
            top: 16,
            bottom: 16,
        })
        .show(ui, |ui| {
            ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.set_min_width(inner_w);
                ui.set_max_width(inner_w);
                let row_resp = ui.horizontal(|ui| {
                    draw_source_mono_badge(ui, &badge, wt, pal);
                    ui.add_space(6.0);
                    if wiz.mode.is_new_tree() {
                        wiz_inline_prefixed_text_edit(
                            ui,
                            ("xl_multi_root_name", spec_idx),
                            &ex.card_name_prefix,
                            &mut wiz.multi_specs[spec_idx].block_name,
                            name_w,
                            wt,
                            pal,
                        );
                    } else {
                        let cur_tid = wiz.multi_specs[spec_idx]
                            .existing_target_type
                            .unwrap_or(doc.schema.root_type);
                        let cur_lbl = wiz
                            .doc_block_options
                            .iter()
                            .find(|(tid, _)| *tid == cur_tid)
                            .map(|(_, l)| l.as_str())
                            .unwrap_or("-");
                        let mut chosen_tid: Option<TypeId> = None;
                        wiz_dropdown(
                            ui,
                            ("xl_multi_dst", spec_idx),
                            Some(&ex.card_block_prefix),
                            cur_lbl,
                            name_w,
                            wt,
                            |ui| {
                                for (tid, path_lbl) in &wiz.doc_block_options {
                                    if ui.selectable_label(cur_tid == *tid, path_lbl).clicked() {
                                        chosen_tid = Some(*tid);
                                        ui.memory_mut(|m| m.close_popup());
                                    }
                                }
                            },
                        );
                        if let Some(tid) = chosen_tid {
                            wiz.multi_specs[spec_idx].existing_target_type = Some(tid);
                            wiz.multi_specs[spec_idx].append_columns =
                                build_append_mappings(doc, tid, &wiz.multi_specs[spec_idx].columns);
                        }
                    }
                    ui.add_space(6.0);
                    let pill_lbl =
                        fmt1(&ex.role_root, wiz.multi_specs[spec_idx].block_name.as_str());
                    draw_root_pill_selector(
                        ui,
                        ("xl_multi_role", spec_idx),
                        &pill_lbl,
                        len > 1,
                        wt,
                        pal,
                        |ui| {
                            if ui.selectable_label(true, &pill_lbl).clicked() {
                                *new_root_idx = Some(spec_idx);
                                ui.memory_mut(|m| m.close_popup());
                            }
                            if ui.selectable_label(false, &ex.role_child_of).clicked() && len > 1 {
                                let other = usize::from(spec_idx == 0);
                                wiz.multi_specs[spec_idx].role = MultiSourceRole::ChildOfImported {
                                    parent_source_idx: other,
                                };
                                *link_dirty = true;
                                ui.memory_mut(|m| m.close_popup());
                            }
                        },
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            egui::RichText::new(&ex.root_hierarchy_caption)
                                .size(pal.fonts.body)
                                .color(wt.text_muted),
                        );
                    });
                });
                header_y = row_resp.response.rect.center().y;
            });
        });
    let card_rect = frame_resp.response.rect;
    paint_root_left_stripe(ui.painter(), card_rect, wt.accent);
    (card_rect, header_y)
}

pub(super) fn draw_child_source_card(
    ui: &mut egui::Ui,
    wiz: &mut ExcelImportWizardState,
    spec_idx: usize,
    ctx: &SourceCardCtx<'_>,
    new_root_idx: &mut Option<usize>,
    link_dirty: &mut bool,
) -> (egui::Rect, f32) {
    let SourceCardCtx {
        card_w,
        doc,
        ex,
        wt,
        pal,
    } = *ctx;
    let len = wiz.multi_specs.len();
    let badge = wiz.multi_specs[spec_idx]
        .source
        .table_name
        .clone()
        .unwrap_or_else(|| wiz.multi_specs[spec_idx].source.display_name.clone());
    let val_sum = wiz
        .multi_link_summaries
        .get(spec_idx)
        .cloned()
        .unwrap_or_default();
    let inner_w = (card_w - 36.0).max(240.0);
    let name_w = (inner_w * 0.28).clamp(150.0, 220.0);
    let role_w = (inner_w * 0.24).clamp(145.0, 185.0);
    let mut header_y = 0.0;

    let frame_resp = egui::Frame::new()
        .fill(wt.surface_bg)
        .stroke(egui::Stroke::new(1.0_f32, wt.border))
        .corner_radius(egui::CornerRadius::same(12))
        .inner_margin(egui::Margin::symmetric(18, 15))
        .show(ui, |ui| {
            ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.set_min_width(inner_w);
                ui.set_max_width(inner_w);
                ui.spacing_mut().item_spacing.y = 12.0;

                // Camada 1: Identificação + Papel + Selo de vínculo
                let row1 = ui.horizontal(|ui| {
                    draw_source_mono_badge(ui, &badge, wt, pal);
                    ui.add_space(6.0);
                    if wiz.mode.is_new_tree() {
                        wiz_inline_prefixed_text_edit(
                            ui,
                            ("xl_multi_name", spec_idx),
                            &ex.card_name_prefix,
                            &mut wiz.multi_specs[spec_idx].block_name,
                            name_w,
                            wt,
                            pal,
                        );
                    } else {
                        let cur_tid = wiz.multi_specs[spec_idx]
                            .existing_target_type
                            .unwrap_or(doc.schema.root_type);
                        let cur_lbl = wiz
                            .doc_block_options
                            .iter()
                            .find(|(tid, _)| *tid == cur_tid)
                            .map(|(_, l)| l.as_str())
                            .unwrap_or("-");
                        let mut chosen_tid: Option<TypeId> = None;
                        wiz_dropdown(
                            ui,
                            ("xl_multi_dst", spec_idx),
                            Some(&ex.card_block_prefix),
                            cur_lbl,
                            name_w,
                            wt,
                            |ui| {
                                for (tid, path_lbl) in &wiz.doc_block_options {
                                    if ui.selectable_label(cur_tid == *tid, path_lbl).clicked() {
                                        chosen_tid = Some(*tid);
                                        ui.memory_mut(|m| m.close_popup());
                                    }
                                }
                            },
                        );
                        if let Some(tid) = chosen_tid {
                            wiz.multi_specs[spec_idx].existing_target_type = Some(tid);
                            wiz.multi_specs[spec_idx].append_columns =
                                build_append_mappings(doc, tid, &wiz.multi_specs[spec_idx].columns);
                        }
                    }
                    ui.add_space(6.0);
                    let root_lbl =
                        fmt1(&ex.role_root, wiz.multi_specs[spec_idx].block_name.as_str());
                    wiz_dropdown(
                        ui,
                        ("xl_multi_role", spec_idx),
                        Some(&ex.card_role_prefix),
                        &ex.role_child_of,
                        role_w,
                        wt,
                        |ui| {
                            if ui.selectable_label(false, &root_lbl).clicked() {
                                *new_root_idx = Some(spec_idx);
                                ui.memory_mut(|m| m.close_popup());
                            }
                            if ui.selectable_label(true, &ex.role_child_of).clicked() {
                                ui.memory_mut(|m| m.close_popup());
                            }
                        },
                    );

                    let has_cols = wiz.multi_specs[spec_idx].link_source_col_idx.is_some()
                        && wiz.multi_specs[spec_idx].parent_key_col_idx.is_some();
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        draw_link_status_pill(ui, &val_sum, has_cols, ex, wt, pal);
                    });
                });
                header_y = row1.response.rect.center().y;

                // Camada 2: 4 campos com rótulos em cima
                if let MultiSourceRole::ChildOfImported { parent_source_idx } =
                    wiz.multi_specs[spec_idx].role
                {
                    let p_idx = parent_source_idx.min(len.saturating_sub(1));
                    let gap = 12.0_f32;
                    let col_w = ((inner_w - gap * 3.0) / 4.0).max(120.0);

                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = gap;

                        // 1) FONTE PAI
                        ui.vertical(|ui| {
                            ui.set_width(col_w);
                            ui.spacing_mut().item_spacing.y = 5.0;
                            draw_section_label(ui, &ex.parent_source_label, wt);
                            let parent_name = wiz.multi_specs[p_idx].block_name.clone();
                            let parent_choices: Vec<(usize, String)> = wiz
                                .multi_specs
                                .iter()
                                .enumerate()
                                .filter(|(pi, _)| *pi != spec_idx)
                                .map(|(pi, s)| (pi, s.block_name.clone()))
                                .collect();
                            let mut next_parent = p_idx;
                            wiz_dropdown(
                                ui,
                                ("xl_multi_par", spec_idx),
                                None,
                                &parent_name,
                                col_w,
                                wt,
                                |ui| {
                                    for (pi, pnm) in &parent_choices {
                                        if ui.selectable_label(*pi == p_idx, pnm).clicked() {
                                            next_parent = *pi;
                                            ui.memory_mut(|m| m.close_popup());
                                        }
                                    }
                                },
                            );
                            if next_parent != p_idx {
                                wiz.multi_specs[spec_idx].role = MultiSourceRole::ChildOfImported {
                                    parent_source_idx: next_parent,
                                };
                                *link_dirty = true;
                            }
                        });

                        // 2) COLUNA DE LIGAÇÃO (NESTA)
                        ui.vertical(|ui| {
                            ui.set_width(col_w);
                            ui.spacing_mut().item_spacing.y = 5.0;
                            draw_section_label(ui, &ex.link_col_source, wt);
                            let cur_l_idx = wiz.multi_specs[spec_idx].link_source_col_idx;
                            let child_cols = wiz
                                .multi_col_options
                                .get(spec_idx)
                                .map(Vec::as_slice)
                                .unwrap_or(&[]);
                            let cur_l_txt = cur_l_idx
                                .and_then(|si| {
                                    child_cols
                                        .iter()
                                        .find(|(c, _)| *c == si)
                                        .map(|(_, n)| n.as_str())
                                })
                                .unwrap_or("-");
                            let mut next_l = cur_l_idx;
                            wiz_dropdown(
                                ui,
                                ("xl_multi_lcol", spec_idx),
                                None,
                                cur_l_txt,
                                col_w,
                                wt,
                                |ui| {
                                    for (si, nm) in child_cols {
                                        if ui.selectable_label(cur_l_idx == Some(*si), nm).clicked()
                                        {
                                            next_l = Some(*si);
                                            ui.memory_mut(|m| m.close_popup());
                                        }
                                    }
                                },
                            );
                            if next_l != cur_l_idx {
                                wiz.multi_specs[spec_idx].link_source_col_idx = next_l;
                                *link_dirty = true;
                            }
                        });

                        // 3) CHAVE NO PAI
                        ui.vertical(|ui| {
                            ui.set_width(col_w);
                            ui.spacing_mut().item_spacing.y = 5.0;
                            draw_section_label(ui, &ex.link_col_parent, wt);
                            let cur_pk_idx = wiz.multi_specs[spec_idx].parent_key_col_idx;
                            let parent_cols = wiz
                                .multi_col_options
                                .get(p_idx)
                                .map(Vec::as_slice)
                                .unwrap_or(&[]);
                            let cur_pk_txt = cur_pk_idx
                                .and_then(|si| {
                                    parent_cols
                                        .iter()
                                        .find(|(c, _)| *c == si)
                                        .map(|(_, n)| n.as_str())
                                })
                                .unwrap_or("-");
                            let mut next_pk = cur_pk_idx;
                            wiz_dropdown(
                                ui,
                                ("xl_multi_pcol", spec_idx),
                                None,
                                cur_pk_txt,
                                col_w,
                                wt,
                                |ui| {
                                    for (si, nm) in parent_cols {
                                        if ui
                                            .selectable_label(cur_pk_idx == Some(*si), nm)
                                            .clicked()
                                        {
                                            next_pk = Some(*si);
                                            ui.memory_mut(|m| m.close_popup());
                                        }
                                    }
                                },
                            );
                            if next_pk != cur_pk_idx {
                                wiz.multi_specs[spec_idx].parent_key_col_idx = next_pk;
                                *link_dirty = true;
                            }
                        });

                        // 4) LINHAS ÓRFÃS (SEM PAI)
                        ui.vertical(|ui| {
                            ui.set_width(col_w);
                            ui.spacing_mut().item_spacing.y = 5.0;
                            draw_section_label(ui, &ex.orphan_policy_label, wt);
                            let cur_orph = wiz.multi_specs[spec_idx].orphan_policy;
                            let o_lbl = match cur_orph {
                                OrphanPolicy::CreateEmptyParent => ex.orphan_create.as_str(),
                                OrphanPolicy::Ignore => ex.orphan_ignore.as_str(),
                                OrphanPolicy::Error => ex.orphan_error.as_str(),
                            };
                            let mut next_orph = cur_orph;
                            wiz_dropdown(
                                ui,
                                ("xl_multi_orph", spec_idx),
                                None,
                                o_lbl,
                                col_w,
                                wt,
                                |ui| {
                                    for (pol, lbl) in [
                                        (OrphanPolicy::CreateEmptyParent, &ex.orphan_create),
                                        (OrphanPolicy::Ignore, &ex.orphan_ignore),
                                        (OrphanPolicy::Error, &ex.orphan_error),
                                    ] {
                                        if ui.selectable_label(cur_orph == pol, lbl).clicked() {
                                            next_orph = pol;
                                            ui.memory_mut(|m| m.close_popup());
                                        }
                                    }
                                },
                            );
                            wiz.multi_specs[spec_idx].orphan_policy = next_orph;
                        });
                    });

                    // Camada 3: Barra de vínculo proporcional + legenda
                    let has_cols = wiz.multi_specs[spec_idx].link_source_col_idx.is_some()
                        && wiz.multi_specs[spec_idx].parent_key_col_idx.is_some();
                    ui.horizontal(|ui| {
                        let track_w = (inner_w * 0.56).clamp(180.0, 480.0);
                        let (bar_rect, _) =
                            ui.allocate_exact_size(egui::vec2(track_w, 6.0), egui::Sense::hover());
                        ui.painter().rect_filled(
                            bar_rect,
                            egui::CornerRadius::same(3),
                            wt.bar_track,
                        );
                        if has_cols && val_sum.total_child_rows > 0 {
                            let frac = (val_sum.matched_rows as f32
                                / val_sum.total_child_rows as f32)
                                .clamp(0.0, 1.0);
                            let fill_w = if val_sum.matched_rows > 0 {
                                (track_w * frac).max(6.0)
                            } else {
                                0.0
                            };
                            if fill_w > 0.0 {
                                let fill_rect = egui::Rect::from_min_size(
                                    bar_rect.min,
                                    egui::vec2(fill_w, bar_rect.height()),
                                );
                                let fill_col = if val_sum.orphan_rows == 0 {
                                    wt.ok_icon
                                } else {
                                    wt.warn_bar
                                };
                                ui.painter().rect_filled(
                                    fill_rect,
                                    egui::CornerRadius::same(3),
                                    fill_col,
                                );
                            }
                        }
                        ui.add_space(10.0);
                        let caption = if !has_cols {
                            ex.link_select_cols_hint.clone()
                        } else if val_sum.orphan_rows == 0 {
                            ex.link_all_have_parent.clone()
                        } else {
                            fmt1(&ex.link_orphan_hint, val_sum.orphan_rows)
                        };
                        ui.label(
                            egui::RichText::new(caption)
                                .size(pal.fonts.small)
                                .color(wt.text_muted),
                        );
                    });
                }
            });
        });
    (frame_resp.response.rect, header_y)
}

pub(super) struct WizardFooterLabels<'a> {
    pub(super) back: Option<&'a str>,
    pub(super) cancel: Option<&'a str>,
    pub(super) primary: Option<&'a str>,
    pub(super) next: &'a str,
    pub(super) primary_enabled: bool,
}

pub(super) fn draw_wizard_footer(
    ui: &mut egui::Ui,
    labels: WizardFooterLabels<'_>,
    wt: &WizardTheme,
    out_back: &mut bool,
    out_cancel: &mut bool,
    out_primary: &mut bool,
) {
    let WizardFooterLabels {
        back: back_label,
        cancel: cancel_label,
        primary: primary_label,
        next: next_label,
        primary_enabled,
    } = labels;
    draw_full_width_hline(ui, wt.border);
    egui::Frame::new()
        .fill(wt.surface_bg)
        .inner_margin(egui::Margin::symmetric(24, 14))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                if let Some(lbl) = back_label {
                    let btn = egui::Button::new(
                        egui::RichText::new(format!("‹  {lbl}"))
                            .color(wt.text_primary)
                            .strong(),
                    )
                    .fill(wt.surface_bg)
                    .stroke(egui::Stroke::new(1.0_f32, wt.input_border))
                    .corner_radius(egui::CornerRadius::same(8))
                    .min_size(egui::vec2(102.0, 36.0));
                    if ui.add(btn).clicked() {
                        *out_back = true;
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    if let Some(lbl) = primary_label {
                        let txt = if lbl == next_label {
                            format!("{lbl}  ›")
                        } else {
                            lbl.to_string()
                        };
                        ui.add_enabled_ui(primary_enabled, |ui| {
                            let btn = egui::Button::new(
                                egui::RichText::new(txt)
                                    .color(egui::Color32::WHITE)
                                    .strong(),
                            )
                            .fill(wt.accent)
                            .stroke(egui::Stroke::new(1.0_f32, wt.accent))
                            .corner_radius(egui::CornerRadius::same(8))
                            .min_size(egui::vec2(110.0, 36.0));
                            if ui.add(btn).clicked() {
                                *out_primary = true;
                            }
                        });
                    }
                    if let Some(lbl) = cancel_label {
                        let btn = egui::Button::new(
                            egui::RichText::new(lbl).color(wt.text_primary).strong(),
                        )
                        .fill(wt.surface_bg)
                        .stroke(egui::Stroke::new(1.0_f32, wt.input_border))
                        .corner_radius(egui::CornerRadius::same(8))
                        .min_size(egui::vec2(102.0, 36.0));
                        if ui.add(btn).clicked() {
                            *out_cancel = true;
                        }
                    }
                });
            });
        });
}

pub(super) fn draw_table_header_strip(ui: &mut egui::Ui, cols: &[(&str, f32)], wt: &WizardTheme) {
    let total_w: f32 =
        cols.iter().map(|(_, w)| *w).sum::<f32>() + (cols.len().saturating_sub(1) as f32) * 10.0;
    let (rect, _) =
        ui.allocate_exact_size(egui::vec2(total_w.max(200.0), 30.0), egui::Sense::hover());
    ui.painter()
        .rect_filled(rect, egui::CornerRadius::same(7), wt.subtle_pill_bg);
    let mut x = rect.left() + 10.0;
    for (title, w) in cols {
        let clip = egui::Rect::from_min_max(
            egui::pos2(x, rect.top()),
            egui::pos2((x + *w).min(rect.right()), rect.bottom()),
        );
        ui.painter().with_clip_rect(clip).text(
            egui::pos2(x, rect.center().y),
            egui::Align2::LEFT_CENTER,
            title.to_uppercase(),
            egui::FontId::proportional(10.5),
            wt.text_muted,
        );
        x += *w + 10.0;
    }
}

pub(super) fn draw_sample_preview_table(
    ui: &mut egui::Ui,
    prev: &ExcelSheetPreview,
    ex: &ExcelStrings,
    wt: &WizardTheme,
    pal: &Palette,
) {
    ui.horizontal(|ui| {
        ui.strong(prev.sheet_name.as_str());
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            draw_count_pill(
                ui,
                &fmt1(&ex.preview_rows_info, prev.total_data_rows),
                true,
                wt,
                pal,
            );
        });
    });
    egui::ScrollArea::both()
        .id_salt(("xl_sample_table_scroll", &prev.sheet_name))
        .max_height(260.0)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            egui::Grid::new(("xl_sample_grid", &prev.sheet_name))
                .num_columns(prev.columns.len().max(1))
                .striped(true)
                .spacing([14.0, 6.0])
                .show(ui, |ui| {
                    for col in &prev.columns {
                        egui::Frame::new()
                            .fill(wt.subtle_pill_bg)
                            .corner_radius(egui::CornerRadius::same(5))
                            .inner_margin(egui::Margin::symmetric(8, 4))
                            .show(ui, |ui| {
                                ui.label(
                                    egui::RichText::new(&col.target_name)
                                        .size(pal.fonts.small)
                                        .color(wt.text_primary)
                                        .strong(),
                                );
                            });
                    }
                    ui.end_row();
                    for row in &prev.sample_rows {
                        for cell in row {
                            ui.label(
                                egui::RichText::new(cell)
                                    .size(pal.fonts.small)
                                    .color(wt.text_primary),
                            );
                        }
                        ui.end_row();
                    }
                });
        });
}
