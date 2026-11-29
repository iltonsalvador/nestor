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

mod address_bar;
mod bench;
mod fonts;
mod grid_widget;
mod popovers;
mod ribbon;
mod state;
mod status_bar;
mod theme;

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
        let pal = self.app.palette(ctx);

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
            "{} {} - {}\nUsage: nestor [--demo] [--bench] [--lang <pt-BR|en>]",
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
    let start_with_demo = args.iter().any(|a| a == "--demo");
    let locale = Locale::detect(&args);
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
            .with_inner_size([1360.0, 820.0])
            .with_min_inner_size([860.0, 520.0]),
        ..Default::default()
    };

    eframe::run_native(
        "nestor",
        options,
        Box::new(move |cc| {
            let mut app = EditorApp::new(start_with_demo, locale);
            app.fonts.apply_to_context(&cc.egui_ctx);
            if let Some(path) = initial_file {
                app.open_path(path);
            }
            Ok(Box::new(NestorApplication { app }))
        }),
    )
}
