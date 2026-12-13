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

//! Galeria de componentes de menu/popovers para validação visual nos temas claro/escuro (R89).
//!
//! Ativada com `--dev-gallery` para inspecionar lado a lado a renderização de menus,
//! separadores e botões primários/secundários nos dois temas sem navegar por diálogos.

use crate::icons::Icon;
use crate::menu::{
    menu_footer_ok_cancel, menu_item, menu_section_label, menu_separator, menu_surface_frame,
    MenuItem,
};
use crate::theme::Palette;
use nestor_i18n::{fmt1, Translations};

pub fn draw_component_gallery(
    ctx: &egui::Context,
    open: &mut bool,
    t: &Translations,
    pal: &Palette,
) {
    if !*open {
        return;
    }
    egui::Window::new(&t.messages.gallery_title)
        .open(open)
        .default_width(640.0)
        .show(ctx, |ui| {
            let light_pal = Palette::from_dark_with_fonts(false, pal.fonts);
            let dark_pal = Palette::from_dark_with_fonts(true, pal.fonts);
            ui.columns(2, |cols| {
                cols[0].strong(&t.app.theme_light);
                render_sample_menu(&mut cols[0], t, &light_pal);
                cols[1].strong(&t.app.theme_dark);
                render_sample_menu(&mut cols[1], t, &dark_pal);
            });
        });
}

fn render_sample_menu(ui: &mut egui::Ui, t: &Translations, pal: &Palette) {
    menu_surface_frame(pal).show(ui, |ui| {
        ui.set_width(270.0);
        menu_section_label(ui, &t.filter.sec_sort, pal);
        let _ = menu_item(
            ui,
            MenuItem::new(&t.filter.sort_az)
                .icon(Icon::SortAZ)
                .checked(true),
            pal,
        );
        let _ = menu_item(ui, MenuItem::new(&t.filter.sort_za).icon(Icon::SortZA), pal);
        menu_separator(ui, pal);
        menu_section_label(ui, &t.context_menu.sec_structure, pal);
        let _ = menu_item(
            ui,
            MenuItem::new(&t.context_menu.copy_tsv)
                .icon(Icon::Copy)
                .shortcut("Ctrl+C"),
            pal,
        );
        let _ = menu_item(
            ui,
            MenuItem::new(&t.filter.condition_submenu)
                .icon(Icon::Filter)
                .submenu(true),
            pal,
        );
        let _ = menu_item(
            ui,
            MenuItem::new(&t.context_menu.insert_above)
                .icon(Icon::ArrowUp)
                .enabled(false)
                .disabled_tip(&t.context_menu.sorted_insert_hint),
            pal,
        );
        menu_separator(ui, pal);
        menu_section_label(ui, &t.context_menu.sec_danger, pal);
        let del_lbl = fmt1(&t.context_menu.delete_with_children, 3);
        let _ = menu_item(
            ui,
            MenuItem::new(&del_lbl)
                .icon(Icon::Trash)
                .shortcut("Ctrl+−")
                .destructive(true),
            pal,
        );
        menu_separator(ui, pal);
        let _ = menu_footer_ok_cancel(ui, &t.filter.cancel, &t.filter.ok, pal);
    });
}
