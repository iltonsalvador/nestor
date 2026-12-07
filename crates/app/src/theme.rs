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

//! Paleta de cores inspirada no Excel desktop (modos Claro e Escuro).
//!
//! Centraliza tokens semânticos de superfície, grupos de comandos da Ribbon e destaque
//! sutil de parentesco (`related_row_*`) para manter contraste consistente em ambos os temas.

use crate::fonts::UiFonts;
use egui::Color32;
use nestor_i18n::Translations;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ThemeMode {
    System,
    Light,
    Dark,
}

impl ThemeMode {
    #[must_use]
    pub fn localized_label(self, t: &Translations) -> &str {
        match self {
            Self::System => &t.app.theme_system,
            Self::Light => &t.app.theme_light,
            Self::Dark => &t.app.theme_dark,
        }
    }

    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::System => Self::Light,
            Self::Light => Self::Dark,
            Self::Dark => Self::System,
        }
    }
}

#[derive(Copy, Clone, Debug)]
pub struct GroupAccent {
    pub fg: Color32,
    pub bg_soft: Color32,
    pub bg_hover: Color32,
    pub bg_active: Color32,
    pub border: Color32,
}

#[derive(Copy, Clone, Debug)]
pub struct Palette {
    pub dark_mode: bool,
    pub fonts: UiFonts,
    pub accent: Color32,
    pub accent_soft: Color32,
    pub group_file: GroupAccent,
    pub group_clipboard: GroupAccent,
    pub group_format: GroupAccent,
    pub group_structure: GroupAccent,
    pub group_data: GroupAccent,
    pub btn_bg: Color32,
    pub btn_hover: Color32,
    pub btn_pressed: Color32,
    pub btn_disabled_fg: Color32,
    pub close_hover_bg: Color32,
    pub title_bar_bg: Color32,
    pub ribbon_bg: Color32,
    pub ribbon_border: Color32,
    pub header_bg: Color32,
    pub grid_line: Color32,
    pub block_sep: Color32,
    pub band_even: Color32,
    pub band_odd: Color32,
    pub related_row_even: Color32,
    pub related_row_odd: Color32,
    pub collapsed_bg: Color32,
    pub subtotal_bg: Color32,
    pub grand_total_bg: Color32,
    pub selection_fill: Color32,
    pub invalid_bg: Color32,
    pub invalid_fg: Color32,
    pub text_primary: Color32,
    pub text_muted: Color32,
    pub text_accent: Color32,
    pub margin_bg: Color32,
    pub record_bar_bg: Color32,
    pub record_bar_corner_bg: Color32,
    pub record_bar_corner_tri: Color32,
    pub record_bar_active_bg: Color32,
    pub record_bar_selected_bg: Color32,
    pub record_bar_related_bg: Color32,
    pub record_bar_selected_border: Color32,
    pub tooltip_dark_bg: Color32,
    pub calculated_cell_bg: Color32,
    pub override_marker: Color32,
    pub formula_ref_colors: [Color32; 6],
}

impl Palette {
    #[must_use]
    pub fn from_dark_with_fonts(dark_mode: bool, fonts: UiFonts) -> Self {
        if dark_mode {
            Self {
                dark_mode: true,
                fonts,
                accent: Color32::from_rgb(46, 160, 96),
                accent_soft: Color32::from_rgb(28, 56, 40),
                group_file: GroupAccent {
                    fg: Color32::from_rgb(92, 210, 142),
                    bg_soft: Color32::from_rgb(28, 56, 40),
                    bg_hover: Color32::from_rgb(36, 68, 49),
                    bg_active: Color32::from_rgb(32, 74, 50),
                    border: Color32::from_rgb(56, 148, 94),
                },
                group_clipboard: GroupAccent {
                    fg: Color32::from_rgb(112, 180, 248),
                    bg_soft: Color32::from_rgb(30, 46, 68),
                    bg_hover: Color32::from_rgb(38, 56, 82),
                    bg_active: Color32::from_rgb(34, 62, 94),
                    border: Color32::from_rgb(76, 138, 212),
                },
                group_format: GroupAccent {
                    fg: Color32::from_rgb(79, 209, 197),
                    bg_soft: Color32::from_rgb(25, 54, 54),
                    bg_hover: Color32::from_rgb(33, 66, 66),
                    bg_active: Color32::from_rgb(28, 74, 74),
                    border: Color32::from_rgb(56, 152, 144),
                },
                group_structure: GroupAccent {
                    fg: Color32::from_rgb(183, 148, 244),
                    bg_soft: Color32::from_rgb(46, 36, 68),
                    bg_hover: Color32::from_rgb(58, 45, 84),
                    bg_active: Color32::from_rgb(64, 48, 96),
                    border: Color32::from_rgb(138, 108, 204),
                },
                group_data: GroupAccent {
                    fg: Color32::from_rgb(246, 173, 85),
                    bg_soft: Color32::from_rgb(62, 44, 24),
                    bg_hover: Color32::from_rgb(76, 54, 28),
                    bg_active: Color32::from_rgb(86, 58, 26),
                    border: Color32::from_rgb(192, 128, 52),
                },
                btn_bg: Color32::from_rgb(46, 49, 54),
                btn_hover: Color32::from_rgb(58, 62, 68),
                btn_pressed: Color32::from_rgb(38, 41, 46),
                btn_disabled_fg: Color32::from_rgb(104, 109, 117),
                close_hover_bg: Color32::from_rgb(196, 43, 28),
                title_bar_bg: Color32::from_rgb(24, 82, 51),
                ribbon_bg: Color32::from_rgb(36, 38, 41),
                ribbon_border: Color32::from_rgb(60, 64, 69),
                header_bg: Color32::from_rgb(43, 46, 50),
                grid_line: Color32::from_rgb(62, 66, 72),
                block_sep: Color32::from_rgb(100, 108, 118),
                band_even: Color32::from_rgb(28, 30, 33),
                band_odd: Color32::from_rgb(33, 37, 36),
                related_row_even: Color32::from_rgb(35, 45, 40),
                related_row_odd: Color32::from_rgb(40, 51, 45),
                collapsed_bg: Color32::from_rgb(40, 42, 46),
                subtotal_bg: Color32::from_rgb(32, 48, 39),
                grand_total_bg: Color32::from_rgb(27, 54, 39),
                selection_fill: Color32::from_rgba_unmultiplied(46, 160, 96, 42),
                invalid_bg: Color32::from_rgb(76, 32, 34),
                invalid_fg: Color32::from_rgb(255, 145, 145),
                text_primary: Color32::from_rgb(235, 237, 240),
                text_muted: Color32::from_rgb(160, 166, 174),
                text_accent: Color32::from_rgb(112, 214, 154),
                margin_bg: Color32::from_rgb(36, 38, 41),
                record_bar_bg: Color32::from_rgb(38, 40, 44),
                record_bar_corner_bg: Color32::from_rgb(46, 49, 54),
                record_bar_corner_tri: Color32::from_rgb(130, 136, 144),
                record_bar_active_bg: Color32::from_rgb(34, 72, 50),
                record_bar_selected_bg: Color32::from_rgb(30, 60, 43),
                record_bar_related_bg: Color32::from_rgb(35, 48, 42),
                record_bar_selected_border: Color32::from_rgb(62, 130, 88),
                tooltip_dark_bg: Color32::from_rgb(22, 24, 27),
                calculated_cell_bg: Color32::from_rgba_unmultiplied(120, 150, 190, 20),
                override_marker: Color32::from_rgb(245, 178, 66),
                formula_ref_colors: [
                    Color32::from_rgb(96, 178, 255),
                    Color32::from_rgb(244, 148, 108),
                    Color32::from_rgb(186, 138, 255),
                    Color32::from_rgb(92, 212, 146),
                    Color32::from_rgb(246, 194, 88),
                    Color32::from_rgb(240, 118, 168),
                ],
            }
        } else {
            Self {
                dark_mode: false,
                fonts,
                accent: Color32::from_rgb(33, 115, 70),
                accent_soft: Color32::from_rgb(230, 242, 235),
                group_file: GroupAccent {
                    fg: Color32::from_rgb(28, 108, 64),
                    bg_soft: Color32::from_rgb(230, 242, 235),
                    bg_hover: Color32::from_rgb(238, 247, 242),
                    bg_active: Color32::from_rgb(218, 237, 226),
                    border: Color32::from_rgb(33, 115, 70),
                },
                group_clipboard: GroupAccent {
                    fg: Color32::from_rgb(29, 92, 168),
                    bg_soft: Color32::from_rgb(232, 241, 252),
                    bg_hover: Color32::from_rgb(238, 245, 253),
                    bg_active: Color32::from_rgb(214, 231, 250),
                    border: Color32::from_rgb(46, 118, 204),
                },
                group_format: GroupAccent {
                    fg: Color32::from_rgb(15, 118, 110),
                    bg_soft: Color32::from_rgb(228, 246, 244),
                    bg_hover: Color32::from_rgb(236, 248, 247),
                    bg_active: Color32::from_rgb(210, 240, 236),
                    border: Color32::from_rgb(20, 140, 130),
                },
                group_structure: GroupAccent {
                    fg: Color32::from_rgb(102, 62, 178),
                    bg_soft: Color32::from_rgb(241, 236, 252),
                    bg_hover: Color32::from_rgb(245, 241, 253),
                    bg_active: Color32::from_rgb(228, 219, 249),
                    border: Color32::from_rgb(116, 76, 194),
                },
                group_data: GroupAccent {
                    fg: Color32::from_rgb(180, 83, 9),
                    bg_soft: Color32::from_rgb(254, 243, 227),
                    bg_hover: Color32::from_rgb(254, 247, 236),
                    bg_active: Color32::from_rgb(252, 232, 204),
                    border: Color32::from_rgb(204, 108, 24),
                },
                btn_bg: Color32::WHITE,
                btn_hover: Color32::from_rgb(248, 249, 250),
                btn_pressed: Color32::from_rgb(232, 234, 237),
                btn_disabled_fg: Color32::from_rgb(168, 166, 164),
                close_hover_bg: Color32::from_rgb(196, 43, 28),
                title_bar_bg: Color32::from_rgb(33, 115, 70),
                ribbon_bg: Color32::from_rgb(243, 242, 241),
                ribbon_border: Color32::from_rgb(210, 208, 206),
                header_bg: Color32::from_rgb(248, 249, 250),
                grid_line: Color32::from_rgb(225, 225, 225),
                block_sep: Color32::from_rgb(158, 164, 170),
                band_even: Color32::WHITE,
                band_odd: Color32::from_rgb(247, 250, 248),
                related_row_even: Color32::from_rgb(239, 247, 242),
                related_row_odd: Color32::from_rgb(233, 243, 237),
                collapsed_bg: Color32::from_rgb(239, 239, 239),
                subtotal_bg: Color32::from_rgb(243, 247, 244),
                grand_total_bg: Color32::from_rgb(230, 242, 235),
                selection_fill: Color32::from_rgba_unmultiplied(33, 115, 70, 30),
                invalid_bg: Color32::from_rgb(253, 231, 233),
                invalid_fg: Color32::from_rgb(164, 38, 44),
                text_primary: Color32::from_rgb(37, 36, 35),
                text_muted: Color32::from_rgb(96, 94, 92),
                text_accent: Color32::from_rgb(24, 92, 55),
                margin_bg: Color32::from_rgb(243, 242, 241),
                record_bar_bg: Color32::from_rgb(243, 242, 241),
                record_bar_corner_bg: Color32::from_rgb(233, 236, 239),
                record_bar_corner_tri: Color32::from_rgb(166, 166, 166),
                record_bar_active_bg: Color32::from_rgb(207, 229, 216),
                record_bar_selected_bg: Color32::from_rgb(220, 235, 226),
                record_bar_related_bg: Color32::from_rgb(233, 243, 237),
                record_bar_selected_border: Color32::from_rgb(156, 195, 171),
                tooltip_dark_bg: Color32::from_rgb(50, 49, 48),
                calculated_cell_bg: Color32::from_rgba_unmultiplied(40, 96, 160, 16),
                override_marker: Color32::from_rgb(208, 122, 18),
                formula_ref_colors: [
                    Color32::from_rgb(24, 100, 200),
                    Color32::from_rgb(196, 78, 32),
                    Color32::from_rgb(122, 56, 188),
                    Color32::from_rgb(26, 128, 72),
                    Color32::from_rgb(168, 110, 10),
                    Color32::from_rgb(180, 42, 102),
                ],
            }
        }
    }

    #[must_use]
    pub fn block_header_colors(&self, depth: usize) -> (Color32, Color32) {
        if self.dark_mode {
            match depth % 4 {
                1 => (
                    Color32::from_rgb(30, 56, 41),
                    Color32::from_rgb(122, 214, 158),
                ),
                2 => (
                    Color32::from_rgb(31, 47, 66),
                    Color32::from_rgb(132, 186, 242),
                ),
                3 => (
                    Color32::from_rgb(47, 39, 66),
                    Color32::from_rgb(184, 162, 238),
                ),
                _ => (
                    Color32::from_rgb(64, 46, 28),
                    Color32::from_rgb(240, 184, 118),
                ),
            }
        } else {
            match depth % 4 {
                1 => (
                    Color32::from_rgb(232, 243, 236),
                    Color32::from_rgb(24, 92, 55),
                ),
                2 => (
                    Color32::from_rgb(235, 242, 250),
                    Color32::from_rgb(30, 78, 121),
                ),
                3 => (
                    Color32::from_rgb(242, 238, 250),
                    Color32::from_rgb(75, 54, 124),
                ),
                _ => (
                    Color32::from_rgb(253, 243, 231),
                    Color32::from_rgb(138, 75, 8),
                ),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn related_row_colors_differ_subtly_from_bands_in_both_themes() {
        for dark in [false, true] {
            let pal = Palette::from_dark_with_fonts(dark, UiFonts::default());
            assert_ne!(pal.related_row_even, pal.band_even);
            assert_ne!(pal.related_row_odd, pal.band_odd);
            assert_ne!(pal.record_bar_related_bg, pal.record_bar_bg);
        }
    }
}
