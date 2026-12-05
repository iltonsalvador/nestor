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
mod app_icon;
mod bench;
mod fonts;
mod formula_ui;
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

use crate::prefs::{AppSessionState, UserSettings, MIN_WINDOW_HEIGHT, MIN_WINDOW_WIDTH};
use crate::state::EditorApp;
use crate::theme::ThemeMode;
use nestor_i18n::Locale;

#[must_use]
pub const fn resolve_initial_decorations(cli_flag: bool, saved_pref: bool) -> bool {
    cli_flag || saved_pref
}

struct NestorApplication {
    app: EditorApp,
    decorations_synced: bool,
    pending_state_save_at: Option<std::time::Instant>,
}

impl eframe::App for NestorApplication {
    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        visuals.panel_fill.to_normalized_gamma_f32()
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if !self.decorations_synced {
            self.decorations_synced = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Decorations(
                self.app.native_decorations,
            ));
        }

        let (inner_rect, outer_rect, maximized, minimized, close_requested) = ctx.input(|i| {
            let vp = i.viewport();
            (
                vp.inner_rect,
                vp.outer_rect,
                vp.maximized,
                vp.minimized,
                vp.close_requested(),
            )
        });
        if minimized != Some(true) {
            let mut geom_changed = false;
            let is_max = maximized.unwrap_or(self.app.session_state.window.maximized);
            if let Some(m) = maximized {
                if m != self.app.session_state.window.maximized {
                    self.app.session_state.window.maximized = m;
                    geom_changed = true;
                }
            }
            if !is_max {
                if let Some(ir) = inner_rect {
                    let w = ir.width();
                    let h = ir.height();
                    if w >= 400.0
                        && h >= 300.0
                        && ((w - self.app.session_state.window.width).abs() >= 1.0
                            || (h - self.app.session_state.window.height).abs() >= 1.0)
                    {
                        self.app.session_state.window.width = w;
                        self.app.session_state.window.height = h;
                        geom_changed = true;
                    }
                }
                if let Some(or) = outer_rect {
                    let px = or.min.x;
                    let py = or.min.y;
                    if px.is_finite()
                        && py.is_finite()
                        && (self
                            .app
                            .session_state
                            .window
                            .pos_x
                            .is_none_or(|old| (px - old).abs() >= 1.0)
                            || self
                                .app
                                .session_state
                                .window
                                .pos_y
                                .is_none_or(|old| (py - old).abs() >= 1.0))
                    {
                        self.app.session_state.window.pos_x = Some(px);
                        self.app.session_state.window.pos_y = Some(py);
                        geom_changed = true;
                    }
                }
            }
            if geom_changed {
                self.pending_state_save_at = Some(std::time::Instant::now());
            }
        }
        if close_requested
            || self
                .pending_state_save_at
                .is_some_and(|t| t.elapsed() >= std::time::Duration::from_millis(500))
        {
            self.app.save_session_state();
            self.pending_state_save_at = None;
        }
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
            if i.key_pressed(egui::Key::F1) && self.app.formula_edit.is_none() {
                let addr_focused = ctx.memory(|m| m.has_focus(egui::Id::new("address_bar_input")));
                if !addr_focused {
                    self.app.toggle_about();
                }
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
    let prefs = UserSettings::load();
    let session_state = AppSessionState::load();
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
    let use_native_decorations =
        resolve_initial_decorations(native_decorations_cli, prefs.native_decorations);
    let initial_file = args
        .iter()
        .skip(1)
        .find(|a| !a.starts_with('-'))
        .map(std::path::PathBuf::from);

    let mut viewport_builder = egui::ViewportBuilder::default()
        .with_title("nestor")
        .with_app_id("nestor")
        .with_icon(std::sync::Arc::new(egui::IconData {
            rgba: app_icon::render_rgba(64),
            width: 64,
            height: 64,
        }))
        .with_decorations(use_native_decorations)
        .with_inner_size([session_state.window.width, session_state.window.height])
        .with_min_inner_size([MIN_WINDOW_WIDTH, MIN_WINDOW_HEIGHT])
        .with_maximized(session_state.window.maximized);
    if let (Some(px), Some(py)) = (session_state.window.pos_x, session_state.window.pos_y) {
        viewport_builder = viewport_builder.with_position([px, py]);
    }

    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Wgpu,
        viewport: viewport_builder,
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
            let mut app = EditorApp::new_with_prefs(
                start_with_demo,
                locale,
                prefs,
                session_state,
                native_override,
            );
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
            cc.egui_ctx
                .send_viewport_cmd(egui::ViewportCommand::Decorations(app.native_decorations));
            if let Some(path) = initial_file {
                app.open_path(path);
            }
            Ok(Box::new(NestorApplication {
                app,
                decorations_synced: false,
                pending_state_save_at: None,
            }))
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initial_decorations_matches_saved_setting_and_cli_override() {
        assert!(!resolve_initial_decorations(false, false));
        assert!(resolve_initial_decorations(false, true));
        assert!(resolve_initial_decorations(true, false));
        assert!(resolve_initial_decorations(true, true));
    }
}
