#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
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

//! Ponto de entrada do aplicativo desktop (eframe com backend wgpu) e modo `--bench`.

mod about;
mod address_bar;
mod bench;
mod fonts;
mod gallery;
mod grid_widget;
mod icons;
mod menu;
mod popovers;
mod prefs;
mod ribbon;
mod state;
mod status_bar;
mod theme;

use crate::prefs::UserPrefs;
use crate::state::EditorApp;
use crate::theme::ThemeMode;
use nestor_i18n::Locale;

struct NestorApplication {
    app: EditorApp,
}

impl eframe::App for NestorApplication {
    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        visuals.panel_fill.to_normalized_gamma_f32()
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        ctx.input(|i| {
            if let Some(file) = i.raw.dropped_files.first() {
                if let Some(path) = &file.path {
                    self.app.open_path(path.clone());
                }
            }
        });
        let pref = match self.app.theme_mode {
            ThemeMode::System => egui::ThemePreference::System,
            ThemeMode::Light => egui::ThemePreference::Light,
            ThemeMode::Dark => egui::ThemePreference::Dark,
        };
        ctx.set_theme(pref);
        ctx.set_zoom_factor(self.app.ui_zoom);
        let pal = self.app.palette(ctx);

        // Atalhos exclusivos de zoom: Ctrl+0 e Ctrl+Roda do mouse
        let mut next_zoom: Option<f32> = None;
        ctx.input(|i| {
            let cmd = i.modifiers.command || i.modifiers.ctrl;
            if cmd && i.key_pressed(egui::Key::Num0) {
                next_zoom = Some(1.0);
            } else if cmd {
                let sy = i.raw_scroll_delta.y;
                if sy > 2.0 {
                    next_zoom = Some(self.app.ui_zoom + 0.1);
                } else if sy < -2.0 {
                    next_zoom = Some(self.app.ui_zoom - 0.1);
                }
            }
            if i.key_pressed(egui::Key::F1) {
                self.app.show_about = !self.app.show_about;
                self.app.about_subview = crate::state::AboutSubView::Main;
            }
        });
        if let Some(z) = next_zoom {
            self.app.set_ui_zoom(ctx, z);
        }

        if !self.app.native_decorations {
            handle_window_resize_handles(ctx);
        }

        let win_title = self.app.window_title_display();
        if win_title != self.app.last_window_title {
            self.app.last_window_title = win_title.clone();
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(win_title));
        }

        egui::TopBottomPanel::top("ribbon_panel")
            .frame(egui::Frame::new().fill(pal.ribbon_bg))
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ribbon::draw_title_bar(ui, &mut self.app, &pal);
                ribbon::draw_ribbon(ui, &mut self.app, &pal);
                address_bar::draw_address_bar(ui, &mut self.app, &pal);
            });

        egui::TopBottomPanel::bottom("status_panel")
            .frame(egui::Frame::new().fill(pal.ribbon_bg))
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                status_bar::draw_status_bar(ui, &mut self.app, &pal);
            });

        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(pal.band_even))
            .show(ctx, |ui| {
                grid_widget::draw_grid(ui, &mut self.app, &pal);
            });

        popovers::draw_popovers_and_dialogs(ctx, &mut self.app, &pal);
        about::draw_about_window(ctx, &mut self.app, &pal);
        gallery::draw_component_gallery(ctx, &mut self.app.show_dev_gallery, &pal);
    }
}

fn handle_window_resize_handles(ctx: &egui::Context) {
    let is_maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
    if is_maximized {
        return;
    }
    let screen = ctx.screen_rect();
    let Some(pos) = ctx.input(|i| i.pointer.hover_pos()) else {
        return;
    };
    let margin = 5.0_f32;
    let left = pos.x - screen.left() <= margin;
    let right = screen.right() - pos.x <= margin;
    let top = pos.y - screen.top() <= margin;
    let bottom = screen.bottom() - pos.y <= margin;

    let dir_and_cursor = match (left, right, top, bottom) {
        (true, _, true, _) => Some((
            egui::ResizeDirection::NorthWest,
            egui::CursorIcon::ResizeNwSe,
        )),
        (_, true, true, _) => Some((
            egui::ResizeDirection::NorthEast,
            egui::CursorIcon::ResizeNeSw,
        )),
        (true, _, _, true) => Some((
            egui::ResizeDirection::SouthWest,
            egui::CursorIcon::ResizeNeSw,
        )),
        (_, true, _, true) => Some((
            egui::ResizeDirection::SouthEast,
            egui::CursorIcon::ResizeNwSe,
        )),
        (true, _, _, _) => Some((
            egui::ResizeDirection::West,
            egui::CursorIcon::ResizeHorizontal,
        )),
        (_, true, _, _) => Some((
            egui::ResizeDirection::East,
            egui::CursorIcon::ResizeHorizontal,
        )),
        (_, _, true, _) => Some((
            egui::ResizeDirection::North,
            egui::CursorIcon::ResizeVertical,
        )),
        (_, _, _, true) => Some((
            egui::ResizeDirection::South,
            egui::CursorIcon::ResizeVertical,
        )),
        _ => None,
    };

    if let Some((dir, cursor)) = dir_and_cursor {
        ctx.set_cursor_icon(cursor);
        if ctx.input(|i| i.pointer.primary_pressed()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::BeginResize(dir));
        }
    }
}

fn main() -> eframe::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!(
            "{} {} - {}",
            env!("CARGO_PKG_NAME"),
            env!("CARGO_PKG_VERSION"),
            env!("CARGO_PKG_DESCRIPTION")
        );
        return Ok(());
    }
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!(
            "{} {} - {}\nUsage: nestor [--demo] [--bench] [--lang <pt-BR|en>] [--native-decorations]",
            env!("CARGO_PKG_NAME"),
            env!("CARGO_PKG_VERSION"),
            env!("CARGO_PKG_DESCRIPTION")
        );
        return Ok(());
    }

    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    if args.iter().any(|a| a == "--bench") {
        bench::run_benchmarks();
        return Ok(());
    }
    let prefs = UserPrefs::load();
    let start_with_demo = args.iter().any(|a| a == "--demo");
    let show_dev_gallery = args.iter().any(|a| a == "--dev-gallery");
    let has_cli_lang = args
        .iter()
        .any(|a| a == "--lang" || a.starts_with("--lang="));
    let locale = if has_cli_lang {
        Locale::detect(&args)
    } else {
        prefs
            .parsed_locale()
            .unwrap_or_else(|| Locale::detect(&args))
    };
    let native_decorations_cli = args.iter().any(|a| a == "--native-decorations");
    let use_native_decorations = native_decorations_cli || prefs.native_decorations;
    let initial_file = args
        .iter()
        .skip(1)
        .find(|a| !a.starts_with('-'))
        .map(std::path::PathBuf::from);

    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Wgpu,
        viewport: egui::ViewportBuilder::default()
            .with_title("nestor")
            .with_app_id("nestor")
            .with_decorations(!use_native_decorations)
            .with_inner_size([1360.0, 820.0])
            .with_min_inner_size([860.0, 520.0]),
        ..Default::default()
    };

    let native_override = if native_decorations_cli {
        Some(true)
    } else {
        None
    };

    eframe::run_native(
        "nestor",
        options,
        Box::new(move |cc| {
            let mut app =
                EditorApp::new_with_prefs(start_with_demo, locale, prefs, native_override);
            app.show_dev_gallery = show_dev_gallery;
            if let Some(rs) = &cc.wgpu_render_state {
                let info = rs.adapter.get_info();
                app.gpu_backend_info = format!("wgpu ({:?} — {})", info.backend, info.name);
            }
            app.fonts.apply_to_context(&cc.egui_ctx);
            cc.egui_ctx.options_mut(|o| {
                o.zoom_with_keyboard = false;
            });
            cc.egui_ctx.set_zoom_factor(app.ui_zoom);
            if let Some(path) = initial_file {
                app.open_path(path);
            }
            Ok(Box::new(NestorApplication { app }))
        }),
    )
}
