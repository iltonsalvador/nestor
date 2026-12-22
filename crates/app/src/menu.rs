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

//! Componente unificado de menus e popovers (padrão visual R71–R78).
//!
//! Garante altura fixa de linha, coluna reservada de ícone e posicionamento dentro
//! da janela (`clamp_menu_pos`) em todos os menus contextuais e popovers (`docs/02-interface-e-interacao.md`).

use crate::icons::{draw_icon, Icon};
use crate::theme::Palette;
use egui::{
    vec2, Align, Align2, Color32, CornerRadius, FontId, Margin, Pos2, Rect, Sense, Stroke,
    StrokeKind,
};

pub const MENU_ITEM_HEIGHT: f32 = 29.0;
pub const MENU_ICON_COL_WIDTH: f32 = 22.0;

#[derive(Clone, Debug)]
pub struct MenuItem<'a> {
    pub icon: Option<Icon>,
    pub label: &'a str,
    pub right_text: Option<&'a str>,
    pub enabled: bool,
    pub disabled_tip: Option<&'a str>,
    pub checked: bool,
    pub destructive: bool,
    pub has_submenu: bool,
    pub label_font: Option<egui::FontFamily>,
}

impl<'a> MenuItem<'a> {
    #[must_use]
    pub const fn new(label: &'a str) -> Self {
        Self {
            icon: None,
            label,
            right_text: None,
            enabled: true,
            disabled_tip: None,
            checked: false,
            destructive: false,
            has_submenu: false,
            label_font: None,
        }
    }

    #[must_use]
    pub fn font_family(mut self, family: egui::FontFamily) -> Self {
        self.label_font = Some(family);
        self
    }

    #[must_use]
    pub const fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    #[must_use]
    pub const fn shortcut(mut self, right: &'a str) -> Self {
        self.right_text = Some(right);
        self
    }

    #[must_use]
    pub const fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    #[must_use]
    pub const fn disabled_tip(mut self, tip: &'a str) -> Self {
        self.disabled_tip = Some(tip);
        self
    }

    #[must_use]
    pub const fn checked(mut self, checked: bool) -> Self {
        self.checked = checked;
        self
    }

    #[must_use]
    pub const fn destructive(mut self, destructive: bool) -> Self {
        self.destructive = destructive;
        self
    }

    #[must_use]
    pub const fn submenu(mut self, has_submenu: bool) -> Self {
        self.has_submenu = has_submenu;
        self
    }
}

/// Estado de navegação por teclado (↑ ↓ Enter Esc + typeahead) de uma instância de menu.
#[derive(Clone, Debug, Default)]
pub struct MenuNavState {
    pub focused_index: Option<usize>,
    pub item_counter: usize,
    pub item_labels: Vec<String>,
    pub move_delta: isize,
    pub activate_focused: bool,
    pub typeahead_char: Option<char>,
}

impl MenuNavState {
    pub fn begin_frame(&mut self, ctx: &egui::Context) {
        self.item_counter = 0;
        self.item_labels.clear();
        self.move_delta = 0;
        self.activate_focused = false;
        self.typeahead_char = None;

        ctx.input(|i| {
            if i.key_pressed(egui::Key::ArrowDown) {
                self.move_delta = 1;
            } else if i.key_pressed(egui::Key::ArrowUp) {
                self.move_delta = -1;
            } else if i.key_pressed(egui::Key::Enter) {
                self.activate_focused = true;
            }
            for ev in &i.events {
                if let egui::Event::Text(t) = ev {
                    if let Some(ch) = t.chars().next() {
                        if ch.is_alphabetic() {
                            self.typeahead_char = Some(ch.to_ascii_lowercase());
                        }
                    }
                }
            }
        });
    }

    pub fn end_frame(&mut self) {
        let count = self.item_labels.len();
        if count == 0 {
            self.focused_index = None;
            return;
        }
        if self.move_delta != 0 {
            let next = match self.focused_index {
                Some(idx) => ((idx as isize + self.move_delta).rem_euclid(count as isize)) as usize,
                None if self.move_delta > 0 => 0,
                None => count - 1,
            };
            self.focused_index = Some(next);
        } else if let Some(ch) = self.typeahead_char {
            let start = self.focused_index.map(|x| x + 1).unwrap_or(0);
            for offset in 0..count {
                let idx = (start + offset) % count;
                if self.item_labels[idx]
                    .trim_start()
                    .to_ascii_lowercase()
                    .starts_with(ch)
                {
                    self.focused_index = Some(idx);
                    break;
                }
            }
        }
    }
}

/// Frame padronizado da superfície de menus, dropdowns e diálogos informativos (R75).
pub fn menu_surface_frame(pal: &Palette) -> egui::Frame {
    let shadow_alpha = if pal.dark_mode { 115 } else { 42 };
    egui::Frame::new()
        .fill(pal.band_even)
        .stroke(Stroke::new(1.0_f32, pal.ribbon_border))
        .corner_radius(CornerRadius::same(7))
        .shadow(egui::Shadow {
            offset: [0, 4],
            blur: 14,
            spread: 0,
            color: Color32::from_black_alpha(shadow_alpha),
        })
        .inner_margin(Margin::symmetric(5, 6))
}

#[must_use]
pub fn clamp_menu_pos(ctx: &egui::Context, pos: Pos2, width: f32, height: f32) -> Pos2 {
    let screen = ctx.screen_rect();
    egui::pos2(
        pos.x.clamp(8.0, (screen.right() - width - 8.0).max(8.0)),
        pos.y.clamp(8.0, (screen.bottom() - height - 8.0).max(8.0)),
    )
}

pub fn menu_section_label(ui: &mut egui::Ui, label: &str, pal: &Palette) {
    let w = ui.available_width().max(80.0);
    let (rect, _) = ui.allocate_exact_size(vec2(w, 20.0), Sense::hover());
    ui.painter().text(
        egui::pos2(rect.left() + MENU_ICON_COL_WIDTH + 6.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional((pal.fonts.small - 0.5).max(9.5)),
        pal.text_muted,
    );
}

pub fn menu_separator(ui: &mut egui::Ui, pal: &Palette) {
    let w = ui.available_width().max(60.0);
    let (rect, _) = ui.allocate_exact_size(vec2(w, 7.0), Sense::hover());
    let y = rect.center().y;
    ui.painter().line_segment(
        [
            egui::pos2(rect.left() + 6.0, y),
            egui::pos2(rect.right() - 6.0, y),
        ],
        Stroke::new(1.0_f32, pal.grid_line),
    );
}

/// Desenha item padrão de menu; retorna `(Response, foi_ativado)`.
pub fn menu_item(ui: &mut egui::Ui, spec: MenuItem<'_>, pal: &Palette) -> (egui::Response, bool) {
    menu_item_nav(ui, spec, pal, None)
}

/// Desenha item padrão integrado a `MenuNavState`; retorna `(Response, foi_ativado)`.
pub fn menu_item_nav(
    ui: &mut egui::Ui,
    spec: MenuItem<'_>,
    pal: &Palette,
    mut nav: Option<&mut MenuNavState>,
) -> (egui::Response, bool) {
    let idx = if let Some(n) = nav.as_mut() {
        let i = n.item_counter;
        n.item_counter += 1;
        n.item_labels.push(spec.label.to_string());
        Some(i)
    } else {
        None
    };

    let w = ui.available_width().max(120.0);
    let sense = if spec.enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(vec2(w, MENU_ITEM_HEIGHT), sense);

    let kb_focused = match (&nav, idx) {
        (Some(n), Some(i)) => n.focused_index == Some(i),
        _ => false,
    };

    let hovered = spec.enabled && (resp.hovered() || kb_focused);
    if hovered {
        let fill = if spec.destructive {
            Color32::from_rgba_unmultiplied(
                pal.invalid_fg.r(),
                pal.invalid_fg.g(),
                pal.invalid_fg.b(),
                28,
            )
        } else {
            pal.btn_hover
        };
        ui.painter().rect_filled(rect, CornerRadius::same(5), fill);
        if kb_focused {
            ui.painter().rect_stroke(
                rect,
                CornerRadius::same(5),
                Stroke::new(1.0_f32, pal.accent),
                StrokeKind::Inside,
            );
        }
    } else if spec.checked && spec.enabled {
        ui.painter().rect_filled(
            rect,
            CornerRadius::same(5),
            Color32::from_rgba_unmultiplied(pal.accent.r(), pal.accent.g(), pal.accent.b(), 22),
        );
    }

    let fg = if !spec.enabled {
        pal.btn_disabled_fg
    } else if spec.destructive {
        pal.invalid_fg
    } else if spec.checked {
        pal.text_accent
    } else {
        pal.text_primary
    };

    // Coluna fixa do ícone à esquerda (22 px)
    let icon_area = Rect::from_min_size(
        egui::pos2(rect.left() + 4.0, rect.top()),
        vec2(MENU_ICON_COL_WIDTH, MENU_ITEM_HEIGHT),
    );
    let icon_rect = Rect::from_center_size(icon_area.center(), vec2(15.0, 15.0));
    if let Some(ic) = spec.icon {
        draw_icon(ui.painter(), icon_rect, ic, fg);
    } else if spec.checked {
        draw_icon(ui.painter(), icon_rect, Icon::Check, fg);
    }

    // Marca de checagem extra à direita caso tenha ícone E esteja marcado (sem submenu)
    let mut right_cursor = rect.right() - 8.0;
    if spec.has_submenu {
        let chev_r = Rect::from_center_size(
            egui::pos2(right_cursor - 5.0, rect.center().y),
            vec2(11.0, 11.0),
        );
        draw_icon(ui.painter(), chev_r, Icon::ChevronRight, fg);
        right_cursor -= 16.0;
    } else if spec.checked && spec.icon.is_some() {
        let chk_r = Rect::from_center_size(
            egui::pos2(right_cursor - 6.0, rect.center().y),
            vec2(12.0, 12.0),
        );
        draw_icon(ui.painter(), chk_r, Icon::Check, pal.text_accent);
        right_cursor -= 18.0;
    }

    // Atalho ou prévia à direita em cinza
    if let Some(rt) = spec.right_text {
        let gal = ui.fonts(|f| {
            f.layout_no_wrap(
                rt.to_string(),
                FontId::proportional(pal.fonts.small),
                pal.text_muted,
            )
        });
        let tw = gal.size().x;
        let tx = (right_cursor - tw).max(icon_area.right() + 30.0);
        ui.painter().galley(
            egui::pos2(tx, rect.center().y - gal.size().y * 0.5),
            gal,
            pal.text_muted,
        );
        right_cursor = tx - 8.0;
    }

    // Rótulo principal truncado caso ultrapasse right_cursor
    let text_left = icon_area.right() + 4.0;
    let max_label_w = (right_cursor - text_left).max(20.0);
    let clip = Rect::from_min_max(
        egui::pos2(text_left, rect.top()),
        egui::pos2(text_left + max_label_w, rect.bottom()),
    );
    let label_font = spec.label_font.map_or_else(
        || FontId::proportional(pal.fonts.body),
        |fam| FontId::new(pal.fonts.body, fam),
    );
    ui.painter().with_clip_rect(clip).text(
        egui::pos2(text_left, rect.center().y),
        Align2::LEFT_CENTER,
        spec.label,
        label_font,
        fg,
    );

    let kb_activated =
        spec.enabled && kb_focused && nav.as_ref().is_some_and(|n| n.activate_focused);
    let activated = spec.enabled && (resp.clicked() || kb_activated);

    if !spec.enabled {
        if let Some(tip) = spec.disabled_tip {
            resp.clone().on_hover_text(tip);
        }
    }

    (resp, activated)
}

/// Linha de botão primário verde ou secundário padronizado para rodapés de popover.
pub fn primary_green_button(ui: &mut egui::Ui, label: &str, pal: &Palette) -> egui::Response {
    let btn = egui::Button::new(egui::RichText::new(label).color(Color32::WHITE).strong())
        .fill(pal.accent)
        .stroke(Stroke::new(1.0_f32, pal.title_bar_bg))
        .corner_radius(CornerRadius::same(5))
        .min_size(vec2(72.0, 26.0));
    ui.add(btn)
}

pub fn secondary_button(ui: &mut egui::Ui, label: &str, pal: &Palette) -> egui::Response {
    let btn = egui::Button::new(egui::RichText::new(label).color(pal.text_primary))
        .fill(pal.btn_bg)
        .stroke(Stroke::new(1.0_f32, pal.ribbon_border))
        .corner_radius(CornerRadius::same(5))
        .min_size(vec2(72.0, 26.0));
    ui.add(btn)
}

/// Helper para layout horizontal alinhado à direita de botões de rodapé com mesmo tamanho.
pub fn menu_footer_ok_cancel(
    ui: &mut egui::Ui,
    cancel_label: &str,
    ok_label: &str,
    pal: &Palette,
) -> (bool, bool) {
    let mut ok = false;
    let mut cancel = false;
    ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
        if primary_green_button(ui, ok_label, pal).clicked() {
            ok = true;
        }
        if secondary_button(ui, cancel_label, pal).clicked() {
            cancel = true;
        }
    });
    (cancel, ok)
}
