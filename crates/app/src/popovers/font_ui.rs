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

//! Popovers da guia Fonte (família com busca/recentes/fallback ausente, tamanho digitável,
//! sublinhado e painel completo com pré-visualização ao vivo).

use super::*;
use crate::state::RibbonPopoverState;
use nestor_core::{Format, TextScript, UnderlineStyle};

const EXCEL_FONT_SIZES: &[u16] = &[
    80, 90, 100, 110, 120, 140, 160, 180, 200, 220, 240, 260, 280, 360, 480, 720,
];

pub(super) fn format_pt_tenths(tenths: u16) -> String {
    if tenths.is_multiple_of(10) {
        format!("{}", tenths / 10)
    } else {
        format!("{:.1}", f32::from(tenths) / 10.0)
    }
}

/// Interpreta um tamanho de fonte digitado pelo usuário (`"12"`, `"11.5"`, `"11,5"`, `"14 pt"`),
/// devolvendo décimos de ponto dentro da faixa segura `6,0..=72,0 pt`.
#[must_use]
pub(crate) fn parse_font_size_input(raw: &str) -> Option<u16> {
    let stripped = raw
        .trim()
        .trim_end_matches("pt")
        .trim_end_matches("PT")
        .trim()
        .replace(',', ".");
    if stripped.is_empty() {
        return None;
    }
    let val = stripped.parse::<f32>().ok()?;
    if !val.is_finite() || val <= 0.0 {
        return None;
    }
    Some(Format::font_size_from_pt(val))
}

fn matches_font_query(label: &str, query: &str) -> bool {
    query.is_empty() || label.to_ascii_lowercase().contains(query)
}

fn draw_font_family_item(
    ui: &mut egui::Ui,
    app: &mut EditorApp,
    pal: &Palette,
    label: &str,
    family_val: Option<&str>,
    is_active: bool,
    keep_open: &mut bool,
) {
    let mut item = MenuItem::new(label).checked(is_active);
    if let Some(fam) = family_val {
        if let Some(efam) = app.cell_fonts.loaded_regular_family(fam) {
            item = item.font_family(efam);
        }
    }
    if menu_item(ui, item, pal).1 {
        app.apply_font_family_to_selection(family_val.map(str::to_owned));
        *keep_open = false;
    }
}

fn draw_missing_active_font_entry(
    ui: &mut egui::Ui,
    app: &EditorApp,
    pal: &Palette,
    active_fam: Option<&str>,
    query: &str,
) {
    let Some(fam) = active_fam else {
        return;
    };
    if app.cell_fonts.is_family_installed(fam) != Some(false) {
        return;
    }
    if !matches_font_query(fam, query) {
        return;
    }
    let t = app.t();
    let badge = format!("({})", t.font_ui.not_installed_badge);
    let _ = menu_item(ui, MenuItem::new(fam).shortcut(&badge).checked(true), pal);
    menu_separator(ui, pal);
}

fn draw_recent_fonts_section(
    ui: &mut egui::Ui,
    app: &mut EditorApp,
    pal: &Palette,
    active_fam: Option<&str>,
    query: &str,
    keep_open: &mut bool,
) {
    let recents: Vec<String> = app
        .session_state
        .recent_fonts
        .iter()
        .filter(|fam| matches_font_query(fam, query))
        .cloned()
        .collect();
    if recents.is_empty() {
        return;
    }
    let t = app.t();
    menu_section_label(ui, &t.font_ui.recent_section, pal);
    for fam in recents {
        let is_active = active_fam.is_some_and(|a| a.eq_ignore_ascii_case(&fam));
        draw_font_family_item(ui, app, pal, &fam, Some(&fam), is_active, keep_open);
    }
    menu_separator(ui, pal);
}

pub(super) fn draw_font_family_popover(
    ui: &mut egui::Ui,
    st: &mut RibbonPopoverState,
    app: &mut EditorApp,
    pal: &Palette,
    keep_open: &mut bool,
) {
    let t = app.t();
    ui.set_width(252.0);
    app.cell_fonts.ensure_family_list(ui.ctx());

    let active_fam = app
        .active_resolved_format()
        .and_then(|r| r.font_family.clone());

    ui.add(
        egui::TextEdit::singleline(&mut st.font_search)
            .hint_text(&t.font_ui.search_placeholder)
            .desired_width(236.0),
    );
    ui.add_space(4.0);

    let q = st.font_search.trim().to_ascii_lowercase();
    let builtins: Vec<(Option<&str>, String)> = vec![
        (None, t.font_ui.default_family.clone()),
        (Some("Liberation Sans"), "Liberation Sans".to_owned()),
        (Some("Liberation Mono"), "Liberation Mono".to_owned()),
    ];

    egui::ScrollArea::vertical()
        .max_height(280.0)
        .show(ui, |ui| {
            draw_missing_active_font_entry(ui, app, pal, active_fam.as_deref(), &q);

            for (val, label) in builtins {
                if !matches_font_query(&label, &q) {
                    continue;
                }
                let is_active = active_fam.as_deref() == val;
                draw_font_family_item(ui, app, pal, &label, val, is_active, keep_open);
            }
            menu_separator(ui, pal);

            draw_recent_fonts_section(ui, app, pal, active_fam.as_deref(), &q, keep_open);

            menu_section_label(ui, &t.font_ui.all_fonts_section, pal);
            match app.cell_fonts.available_families.clone() {
                None => {
                    ui.label(
                        egui::RichText::new(&t.font_ui.loading_fonts)
                            .size(pal.fonts.small)
                            .color(pal.text_muted),
                    );
                }
                Some(fams) => {
                    for fam in fams {
                        if !matches_font_query(&fam, &q) {
                            continue;
                        }
                        let is_active = active_fam
                            .as_deref()
                            .is_some_and(|a| a.eq_ignore_ascii_case(&fam));
                        draw_font_family_item(ui, app, pal, &fam, Some(&fam), is_active, keep_open);
                    }
                }
            }
        });
}

pub(super) fn draw_font_size_popover(
    ui: &mut egui::Ui,
    st: &mut RibbonPopoverState,
    app: &mut EditorApp,
    pal: &Palette,
    keep_open: &mut bool,
) {
    let t = app.t();
    ui.set_width(136.0);
    let cur = app.active_resolved_format().and_then(|r| r.font_size);

    ui.horizontal(|ui| {
        let resp = ui.add(
            egui::TextEdit::singleline(&mut st.font_size_input)
                .hint_text(&t.font_ui.size_input_hint)
                .desired_width(78.0),
        );
        let parsed = parse_font_size_input(&st.font_size_input);
        let enter_pressed = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        let apply_clicked = ui
            .add_enabled(parsed.is_some(), egui::Button::new("✓"))
            .clicked();
        if let Some(sz) = parsed.filter(|_| enter_pressed || apply_clicked) {
            app.apply_format_to_selection(|f| f.font_size = Some(sz));
            *keep_open = false;
        }
    });
    menu_separator(ui, pal);

    egui::ScrollArea::vertical()
        .max_height(240.0)
        .show(ui, |ui| {
            for &sz in EXCEL_FONT_SIZES {
                let lbl = format!("{} pt", format_pt_tenths(sz));
                let active = cur == Some(sz);
                if menu_item(ui, MenuItem::new(&lbl).checked(active), pal).1 {
                    app.apply_format_to_selection(|f| f.font_size = Some(sz));
                    *keep_open = false;
                }
            }
        });
}

pub(super) fn draw_underline_popover(
    ui: &mut egui::Ui,
    app: &mut EditorApp,
    pal: &Palette,
    keep_open: &mut bool,
) {
    let t = app.t();
    ui.set_width(200.0);
    let cur = app
        .active_resolved_format()
        .map(|r| r.underline)
        .unwrap_or(UnderlineStyle::None);
    for (ul, lbl) in [
        (UnderlineStyle::None, t.font_ui.underline_none.as_str()),
        (UnderlineStyle::Single, t.font_ui.underline_single.as_str()),
        (UnderlineStyle::Double, t.font_ui.underline_double.as_str()),
    ] {
        if menu_item(ui, MenuItem::new(lbl).checked(cur == ul), pal).1 {
            app.apply_format_to_selection(|f| f.underline = Some(ul));
            *keep_open = false;
        }
    }
}

fn draw_details_family_combo(
    ui: &mut egui::Ui,
    st: &mut RibbonPopoverState,
    app: &mut EditorApp,
    pal: &Palette,
    cur_fam: Option<&str>,
) {
    let t = app.t();
    ui.label(
        egui::RichText::new(&t.font_ui.family_label)
            .size(pal.fonts.small)
            .color(pal.text_muted),
    );
    let fam_disp = match cur_fam {
        Some(fam) if app.cell_fonts.is_family_installed(fam) == Some(false) => {
            format!("{fam} ({})", t.font_ui.not_installed_badge)
        }
        Some(fam) => fam.to_owned(),
        None => t.font_ui.default_family.clone(),
    };
    egui::ComboBox::from_id_salt("font_details_family")
        .selected_text(fam_disp)
        .width(150.0)
        .show_ui(ui, |ui| {
            draw_details_family_combo_items(ui, st, app, cur_fam);
        });
}

fn draw_details_family_combo_items(
    ui: &mut egui::Ui,
    st: &mut RibbonPopoverState,
    app: &mut EditorApp,
    cur_fam: Option<&str>,
) {
    let t = app.t();
    ui.add(
        egui::TextEdit::singleline(&mut st.font_search).hint_text(&t.font_ui.search_placeholder),
    );
    let q = st.font_search.trim().to_ascii_lowercase();
    if ui
        .selectable_label(cur_fam.is_none(), &t.font_ui.default_family)
        .clicked()
    {
        app.apply_font_family_to_selection(None);
    }
    for builtin in ["Liberation Sans", "Liberation Mono"] {
        if matches_font_query(builtin, &q)
            && ui
                .selectable_label(cur_fam == Some(builtin), builtin)
                .clicked()
        {
            app.apply_font_family_to_selection(Some(builtin.to_owned()));
        }
    }
    if let Some(fams) = app.cell_fonts.available_families.clone() {
        for fam in fams {
            if !matches_font_query(&fam, &q) {
                continue;
            }
            let sel = cur_fam.is_some_and(|a| a.eq_ignore_ascii_case(&fam));
            if ui.selectable_label(sel, &fam).clicked() {
                app.apply_font_family_to_selection(Some(fam));
            }
        }
    }
}

fn draw_details_size_combo(
    ui: &mut egui::Ui,
    st: &mut RibbonPopoverState,
    app: &mut EditorApp,
    pal: &Palette,
    cur_sz: u16,
) {
    let t = app.t();
    ui.label(
        egui::RichText::new(&t.font_ui.size_label)
            .size(pal.fonts.small)
            .color(pal.text_muted),
    );
    egui::ComboBox::from_id_salt("font_details_size")
        .selected_text(format_pt_tenths(cur_sz))
        .width(56.0)
        .show_ui(ui, |ui| {
            let resp =
                ui.add(egui::TextEdit::singleline(&mut st.font_size_input).desired_width(42.0));
            let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if let Some(sz) = parse_font_size_input(&st.font_size_input).filter(|_| enter) {
                app.apply_format_to_selection(|f| f.font_size = Some(sz));
            }
            for &sz in EXCEL_FONT_SIZES {
                if ui
                    .selectable_label(cur_sz == sz, format_pt_tenths(sz))
                    .clicked()
                {
                    st.font_size_input = format_pt_tenths(sz);
                    app.apply_format_to_selection(|f| f.font_size = Some(sz));
                }
            }
        });
}

fn draw_font_details_family_size_row(
    ui: &mut egui::Ui,
    st: &mut RibbonPopoverState,
    app: &mut EditorApp,
    pal: &Palette,
    cur_fam: Option<&str>,
    cur_sz: u16,
) {
    ui.horizontal(|ui| {
        draw_details_family_combo(ui, st, app, pal, cur_fam);
        draw_details_size_combo(ui, st, app, pal, cur_sz);
    });
}

struct FontPreviewSpec<'a> {
    family: Option<&'a str>,
    monospace: bool,
    size_tenths: u16,
    bold: bool,
    italic: bool,
    underline: UnderlineStyle,
    strikethrough: bool,
    script: TextScript,
    fg: Option<ColorRgba>,
    bg: Option<ColorRgba>,
}

fn draw_font_preview_box(
    ui: &mut egui::Ui,
    app: &mut EditorApp,
    pal: &Palette,
    spec: FontPreviewSpec<'_>,
) {
    let t = app.t();
    ui.label(
        egui::RichText::new(&t.font_ui.preview_label)
            .size(pal.fonts.small)
            .color(pal.text_muted),
    );
    let preview_bg = spec.bg.map_or(pal.band_even, EditorApp::to_color32);
    let preview_fg = spec.fg.map_or(pal.text_primary, EditorApp::to_color32);
    let (p_rect, _) = ui.allocate_exact_size(egui::vec2(314.0, 42.0), egui::Sense::hover());
    ui.painter().rect(
        p_rect,
        egui::CornerRadius::same(4),
        preview_bg,
        egui::Stroke::new(1.0_f32, pal.ribbon_border),
        egui::StrokeKind::Inside,
    );
    let base_pt = (f32::from(spec.size_tenths) / 10.0).clamp(8.0, 24.0);
    let (draw_pt, y_shift) = match spec.script {
        TextScript::Normal => (base_pt, 0.0),
        TextScript::Superscript => ((base_pt * 0.72).max(6.0), -4.0),
        TextScript::Subscript => ((base_pt * 0.72).max(6.0), 4.0),
    };
    let sys_ui = app.system_ui_font_family().map(str::to_owned);
    let allow_sys = app.font_source == crate::prefs::FontSource::System;
    let (efam, s_bold, s_ital) = app.cell_fonts.resolve_for_cell(
        crate::fonts::CellFontQuery {
            family: spec.family,
            monospace: spec.monospace,
            bold: spec.bold,
            italic: spec.italic,
            system_ui_family: sys_ui.as_deref(),
            allow_system_fonts: allow_sys,
        },
        ui.ctx(),
    );
    let mut job = egui::text::LayoutJob::default();
    job.append(
        &t.font_ui.preview_sample,
        0.0,
        egui::TextFormat {
            font_id: egui::FontId::new(draw_pt, efam),
            color: preview_fg,
            italics: s_ital,
            underline: if spec.underline != UnderlineStyle::None {
                egui::Stroke::new(1.0_f32, preview_fg)
            } else {
                egui::Stroke::NONE
            },
            strikethrough: if spec.strikethrough {
                egui::Stroke::new(1.0_f32, preview_fg)
            } else {
                egui::Stroke::NONE
            },
            ..Default::default()
        },
    );
    let galley = ui.fonts(|f| f.layout_job(job));
    let pos = egui::pos2(
        p_rect.center().x - galley.size().x * 0.5,
        p_rect.center().y - galley.size().y * 0.5 + y_shift,
    );
    let gw = galley.size().x;
    let gh = galley.size().y;
    let clip = ui.painter().with_clip_rect(p_rect.shrink(2.0));
    clip.galley(pos, galley.clone(), preview_fg);
    if s_bold {
        clip.galley(pos + egui::vec2(0.55, 0.0), galley, preview_fg);
    }
    if spec.underline == UnderlineStyle::Double {
        let y2 = pos.y + gh + 1.5;
        clip.line_segment(
            [egui::pos2(pos.x, y2), egui::pos2(pos.x + gw, y2)],
            egui::Stroke::new(1.0_f32, preview_fg),
        );
    }
}

fn draw_font_style_and_underline_rows(
    ui: &mut egui::Ui,
    app: &mut EditorApp,
    pal: &Palette,
    cur_bold: bool,
    cur_italic: bool,
    cur_ul: UnderlineStyle,
) {
    let t = app.t();
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new(&t.font_ui.style_label)
                .size(pal.fonts.small)
                .color(pal.text_muted),
        );
        if ui.selectable_label(cur_bold, &t.ribbon.bold_tip).clicked() {
            app.apply_format_to_selection(|f| f.bold = Some(!cur_bold));
        }
        if ui
            .selectable_label(cur_italic, &t.ribbon.italic_tip)
            .clicked()
        {
            app.apply_format_to_selection(|f| f.italic = Some(!cur_italic));
        }
    });
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new(&t.font_ui.underline_label)
                .size(pal.fonts.small)
                .color(pal.text_muted),
        );
        for (ul, lbl) in [
            (UnderlineStyle::None, t.font_ui.underline_none.as_str()),
            (UnderlineStyle::Single, t.font_ui.underline_single.as_str()),
            (UnderlineStyle::Double, t.font_ui.underline_double.as_str()),
        ] {
            if ui.selectable_label(cur_ul == ul, lbl).clicked() {
                app.apply_format_to_selection(|f| f.underline = Some(ul));
            }
        }
    });
}

fn draw_font_effects_rows(
    ui: &mut egui::Ui,
    app: &mut EditorApp,
    pal: &Palette,
    cur_strike: bool,
    cur_script: TextScript,
) {
    let t = app.t();
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new(&t.font_ui.effects_label)
                .size(pal.fonts.small)
                .color(pal.text_muted),
        );
        let mut strike_val = cur_strike;
        if ui
            .checkbox(&mut strike_val, &t.font_ui.strike_tip)
            .changed()
        {
            app.apply_format_to_selection(|f| f.strikethrough = Some(strike_val));
        }
    });
    ui.horizontal(|ui| {
        for (sc, lbl) in [
            (TextScript::Normal, t.font_ui.normal_script.as_str()),
            (TextScript::Superscript, t.font_ui.superscript.as_str()),
            (TextScript::Subscript, t.font_ui.subscript.as_str()),
        ] {
            if ui.selectable_label(cur_script == sc, lbl).clicked() {
                app.apply_format_to_selection(|f| f.script = Some(sc));
            }
        }
    });
}

fn draw_font_details_footer(
    ui: &mut egui::Ui,
    app: &mut EditorApp,
    pal: &Palette,
    keep_open: &mut bool,
) {
    let t = app.t();
    menu_separator(ui, pal);
    ui.horizontal(|ui| {
        if secondary_button(ui, &t.font_ui.reset_font, pal).clicked() {
            app.apply_format_to_selection(|f| {
                f.font_family = None;
                f.font_size = None;
                f.bold = None;
                f.italic = None;
                f.underline = None;
                f.strikethrough = None;
                f.script = None;
                f.monospace = None;
            });
            *keep_open = false;
        }
        if secondary_button(ui, &t.ribbon.clear_format, pal).clicked() {
            app.clear_selection_formats();
            *keep_open = false;
        }
    });
}

pub(super) fn draw_font_details_popover(
    ui: &mut egui::Ui,
    st: &mut RibbonPopoverState,
    app: &mut EditorApp,
    pal: &Palette,
    keep_open: &mut bool,
) {
    let t = app.t();
    ui.set_width(330.0);
    app.cell_fonts.ensure_family_list(ui.ctx());

    let resolved = app.active_resolved_format();
    let cur_fam = resolved.as_ref().and_then(|r| r.font_family.clone());
    let cur_sz = resolved
        .as_ref()
        .and_then(|r| r.font_size)
        .unwrap_or_else(|| Format::font_size_from_pt(pal.fonts.body));
    let cur_bold = resolved.as_ref().is_some_and(|r| r.bold);
    let cur_italic = resolved.as_ref().is_some_and(|r| r.italic);
    let cur_ul = resolved
        .as_ref()
        .map(|r| r.underline)
        .unwrap_or(UnderlineStyle::None);
    let cur_strike = resolved.as_ref().is_some_and(|r| r.strikethrough);
    let cur_script = resolved
        .as_ref()
        .map(|r| r.script)
        .unwrap_or(TextScript::Normal);
    let cur_fg = resolved.as_ref().and_then(|r| r.foreground);
    let cur_bg = resolved.as_ref().and_then(|r| r.background);

    menu_section_label(ui, &t.font_ui.title, pal);
    ui.add_space(4.0);
    draw_font_details_family_size_row(ui, st, app, pal, cur_fam.as_deref(), cur_sz);
    ui.add_space(6.0);
    draw_font_style_and_underline_rows(ui, app, pal, cur_bold, cur_italic, cur_ul);
    ui.add_space(4.0);
    draw_font_effects_rows(ui, app, pal, cur_strike, cur_script);
    ui.add_space(6.0);
    draw_font_preview_box(
        ui,
        app,
        pal,
        FontPreviewSpec {
            family: cur_fam.as_deref(),
            monospace: resolved.as_ref().is_some_and(|r| r.monospace),
            size_tenths: cur_sz,
            bold: cur_bold,
            italic: cur_italic,
            underline: cur_ul,
            strikethrough: cur_strike,
            script: cur_script,
            fg: cur_fg,
            bg: cur_bg,
        },
    );
    ui.add_space(6.0);
    draw_font_details_footer(ui, app, pal, keep_open);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_font_size_input_accepts_integers_decimals_pt_and_clamps() {
        assert_eq!(parse_font_size_input("12"), Some(120));
        assert_eq!(parse_font_size_input("11.5"), Some(115));
        assert_eq!(parse_font_size_input("11,5 pt"), Some(115));
        assert_eq!(parse_font_size_input("2"), Some(60));
        assert_eq!(parse_font_size_input("150"), Some(720));
        assert_eq!(parse_font_size_input("0"), None);
        assert_eq!(parse_font_size_input("-5"), None);
        assert_eq!(parse_font_size_input("abc"), None);
        assert_eq!(parse_font_size_input(""), None);
    }

    #[test]
    fn recent_fonts_and_missing_font_detection_behave_cleanly() {
        let mut session = crate::prefs::AppSessionState::default();
        session.record_recent_font("Fira Code");
        session.record_recent_font("Inter");
        session.record_recent_font("fira code");
        assert_eq!(session.recent_fonts, vec!["fira code", "Inter"]);

        let mut reg = crate::fonts::CellFontRegistry::default();
        assert_eq!(reg.is_family_installed("Liberation Sans"), Some(true));
        assert_eq!(reg.is_family_installed("UnknownFont"), None);
        reg.available_families = Some(vec!["DejaVu Sans".to_owned(), "Ubuntu".to_owned()]);
        assert_eq!(reg.is_family_installed("dejavu sans"), Some(true));
        assert_eq!(reg.is_family_installed("MissingCorpFont"), Some(false));
    }
}
