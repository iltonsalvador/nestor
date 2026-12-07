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

pub fn draw_component_gallery(ctx: &egui::Context, open: &mut bool, pal: &Palette) {
    if !*open {
        return;
    }
    egui::Window::new("Galeria de Componentes (Dev — R89)")
        .open(open)
        .default_width(640.0)
        .show(ctx, |ui| {
            let light_pal = Palette::from_dark_with_fonts(false, pal.fonts);
            let dark_pal = Palette::from_dark_with_fonts(true, pal.fonts);
            ui.columns(2, |cols| {
                cols[0].strong("Tema Claro");
                render_sample_menu(&mut cols[0], &light_pal);
                cols[1].strong("Tema Escuro");
                render_sample_menu(&mut cols[1], &dark_pal);
            });
        });
}

fn render_sample_menu(ui: &mut egui::Ui, pal: &Palette) {
    menu_surface_frame(pal).show(ui, |ui| {
        ui.set_width(270.0);
        menu_section_label(ui, "Ordenar", pal);
        let _ = menu_item(
            ui,
            MenuItem::new("Ordenar de A a Z")
                .icon(Icon::SortAZ)
                .checked(true),
            pal,
        );
        let _ = menu_item(
            ui,
            MenuItem::new("Ordenar de Z a A").icon(Icon::SortZA),
            pal,
        );
        menu_separator(ui, pal);
        menu_section_label(ui, "Estrutura", pal);
        let _ = menu_item(
            ui,
            MenuItem::new("Copiar (TSV)")
                .icon(Icon::Copy)
                .shortcut("Ctrl+C"),
            pal,
        );
        let _ = menu_item(
            ui,
            MenuItem::new("Filtro por condição")
                .icon(Icon::Filter)
                .submenu(true),
            pal,
        );
        let _ = menu_item(
            ui,
            MenuItem::new("Inserir acima")
                .icon(Icon::ArrowUp)
                .enabled(false)
                .disabled_tip("Com ordenação ativa: só no fim ou filho"),
            pal,
        );
        menu_separator(ui, pal);
        menu_section_label(ui, "Perigo", pal);
        let _ = menu_item(
            ui,
            MenuItem::new("Excluir (com 3 filho(s))")
                .icon(Icon::Trash)
                .shortcut("Ctrl+−")
                .destructive(true),
            pal,
        );
        menu_separator(ui, pal);
        let _ = menu_footer_ok_cancel(ui, "Cancelar", "OK", pal);
    });
}
