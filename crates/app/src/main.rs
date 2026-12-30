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
//!
//! Carrega `UserSettings` e `AppSessionState` antes de criar a janela para aplicar
//! idioma, geometria e decorações nativas desde o primeiro frame.

mod about;
mod address_bar;
mod app_icon;
mod bench;
mod charts;
mod clipboard;
mod excel_ui;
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
mod tab_bar;
mod theme;

use crate::prefs::{AppSessionState, UserSettings, MIN_WINDOW_HEIGHT, MIN_WINDOW_WIDTH};
use crate::state::EditorApp;
use crate::theme::ThemeMode;
use nestor_i18n::{fmt1, fmt2, fmt3, Locale};

#[must_use]
pub const fn resolve_initial_decorations(cli_flag: bool, saved_pref: bool) -> bool {
    cli_flag || saved_pref
}

struct NestorApplication {
    app: EditorApp,
    decorations_synced: bool,
    pending_state_save_at: Option<std::time::Instant>,
    last_theme_pref: Option<egui::ThemePreference>,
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
        self.app.poll_background_tasks();
        self.app.poll_dashboard_session(ctx);
        self.app.poll_system_font_task(ctx);
        if self.app.has_background_tasks() {
            ctx.request_repaint_after(std::time::Duration::from_millis(80));
        }
        if close_requested {
            self.app.prepare_clean_shutdown();
        }
        if close_requested
            || self
                .pending_state_save_at
                .is_some_and(|t| t.elapsed() >= std::time::Duration::from_millis(500))
        {
            self.app.save_session_state();
            self.pending_state_save_at = None;
        } else if let Some(t) = self.pending_state_save_at {
            let rem = std::time::Duration::from_millis(500).saturating_sub(t.elapsed());
            ctx.request_repaint_after(rem.max(std::time::Duration::from_millis(16)));
        }
        ctx.input(|i| {
            if let Some(file) = i.raw.dropped_files.first() {
                if let Some(path) = &file.path {
                    let ext = path
                        .extension()
                        .and_then(|s| s.to_str())
                        .map(|s| s.to_ascii_lowercase())
                        .unwrap_or_default();
                    match ext.as_str() {
                        "xlsx" | "xlsm" | "xls" | "ods" => {
                            self.app.open_excel_import_path(path.clone());
                        }
                        "csv" | "tsv" | "txt" => {
                            self.app.open_csv_import_path(path.clone());
                        }
                        "json" => {
                            self.app.open_json_import_path(path.clone());
                        }
                        _ => {
                            self.app.open_path(path.clone());
                        }
                    }
                }
            }
        });
        let pref = match self.app.theme_mode {
            ThemeMode::System => egui::ThemePreference::System,
            ThemeMode::Light => egui::ThemePreference::Light,
            ThemeMode::Dark => egui::ThemePreference::Dark,
        };
        if self.last_theme_pref != Some(pref) {
            self.last_theme_pref = Some(pref);
            ctx.set_theme(pref);
        }
        ctx.set_zoom_factor(self.app.ui_zoom);

        // Atalhos exclusivos de zoom (Ctrl+0, Ctrl+Roda) e alternância de abas (Ctrl+PageUp/PageDown — T19)
        let mut next_zoom: Option<f32> = None;
        let mut tab_nav: i8 = 0;
        let can_switch_tabs = !self.app.has_open_overlay() && self.app.tab_rename.is_none();
        ctx.input(|i| {
            let cmd = i.modifiers.command || i.modifiers.ctrl;
            if cmd && !i.modifiers.alt && !i.modifiers.shift && can_switch_tabs {
                if i.key_pressed(egui::Key::PageUp) {
                    tab_nav = -1;
                } else if i.key_pressed(egui::Key::PageDown) {
                    tab_nav = 1;
                }
            }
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
        if tab_nav < 0 {
            self.app.switch_to_prev_sheet();
        } else if tab_nav > 0 {
            self.app.switch_to_next_sheet();
        }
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

        render_app_panels(ctx, &mut self.app);
    }
}

pub(crate) fn render_app_panels(ctx: &egui::Context, app: &mut EditorApp) {
    let rev_before = app.doc_revision;
    let pal = app.palette(ctx);

    egui::TopBottomPanel::top("ribbon_panel")
        .frame(egui::Frame::new().fill(pal.ribbon_bg))
        .show(ctx, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            ribbon::draw_title_bar(ui, app, &pal);
            ribbon::draw_ribbon(ui, app, &pal);
            if app.active_sheet_kind().is_data() {
                address_bar::draw_address_bar(ui, app, &pal);
            }
        });

    egui::TopBottomPanel::bottom("status_panel")
        .frame(egui::Frame::new().fill(pal.ribbon_bg))
        .show(ctx, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            status_bar::draw_status_bar(ui, app, &pal);
        });

    egui::TopBottomPanel::bottom("tab_bar_panel")
        .exact_height(tab_bar::TAB_BAR_HEIGHT)
        .frame(egui::Frame::new().fill(pal.ribbon_bg))
        .show(ctx, |ui| {
            tab_bar::draw_tab_bar(ui, app, &pal);
        });

    popovers::draw_conditional_side_panel(ctx, app, &pal);
    charts::draw_charts_side_panel(ctx, app, &pal);

    egui::CentralPanel::default()
        .frame(egui::Frame::new().fill(pal.band_even))
        .show(ctx, |ui| match app.active_sheet_kind() {
            nestor_core::SheetKind::Data => grid_widget::draw_grid(ui, app, &pal),
            nestor_core::SheetKind::Dashboard | nestor_core::SheetKind::Custom(_) => {
                tab_bar::draw_non_data_sheet_canvas(ui, app, &pal);
            }
        });

    popovers::draw_popovers_and_dialogs(ctx, app, &pal);
    about::draw_about_window(ctx, app, &pal);
    let t = app.t();
    gallery::draw_component_gallery(ctx, &mut app.show_dev_gallery, t, &pal);

    if let Some(txt) = app.pending_os_clipboard_text.take() {
        ctx.copy_text(txt);
    }

    // Se qualquer edição, colagem, Undo/Redo ou ajuste de gráfico mutou o documento
    // durante este quadro (após a grade/Gantt já terem sido pintados), agenda um
    // único repaint imediato sem gerar quadros ociosos em repouso.
    if app.doc_revision != rev_before {
        ctx.request_repaint();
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

fn resolve_cli_locale(args: &[String]) -> Locale {
    let has_cli_lang = args
        .iter()
        .any(|a| a == "--lang" || a.starts_with("--lang="));
    if has_cli_lang {
        Locale::detect(args)
    } else {
        UserSettings::load()
            .parsed_locale()
            .unwrap_or_else(|| Locale::detect(args))
    }
}

fn main() -> eframe::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if let Some(pos) = args.iter().position(|a| a == "--export-icons") {
        let Some(out_dir) = args.get(pos + 1) else {
            eprintln!("uso: nestor --export-icons <diretorio>");
            std::process::exit(2);
        };
        if let Err(err) = app_icon::export_packaging_icons(std::path::Path::new(out_dir)) {
            eprintln!("erro ao exportar ícones: {err}");
            std::process::exit(1);
        }
        return Ok(());
    }
    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!(
            "{} {} - {}",
            env!("CARGO_PKG_NAME"),
            env!("CARGO_PKG_VERSION"),
            env!("CARGO_PKG_DESCRIPTION")
        );
        return Ok(());
    }
    let locale = resolve_cli_locale(&args);
    let t = locale.strings();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!(
            "{}",
            fmt3(
                &t.cli.usage,
                env!("CARGO_PKG_NAME"),
                env!("CARGO_PKG_VERSION"),
                env!("CARGO_PKG_DESCRIPTION"),
            )
        );
        return Ok(());
    }

    match parse_cli_import_args(&args, locale) {
        Ok(Some(cli_imp)) => {
            match run_headless_import_profile(
                &cli_imp.doc_path,
                &cli_imp.profile_name,
                &cli_imp.source_path,
                cli_imp.sheet_selector.as_deref(),
                locale,
            ) {
                Ok(msg) => {
                    println!("{msg}");
                    return Ok(());
                }
                Err(err) => {
                    eprintln!("{}", fmt1(&t.cli.error_prefix, &err));
                    std::process::exit(1);
                }
            }
        }
        Ok(None) => {}
        Err(err) => {
            eprintln!("{}", fmt1(&t.cli.error_prefix, &err));
            std::process::exit(2);
        }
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
    if let Some(pos) = args.iter().position(|a| a == "--bench-real-100k-mem") {
        let Some(path) = args.get(pos + 1) else {
            eprintln!("Uso: --bench-real-100k-mem <caminho.eda>");
            std::process::exit(2);
        };
        bench::run_real_world_100k_memory_isolated(std::path::Path::new(path));
        return Ok(());
    }
    let prefs = UserSettings::load();
    let session_state = AppSessionState::load();
    let show_dev_gallery = args.iter().any(|a| a == "--dev-gallery");
    let native_decorations_cli = args.iter().any(|a| a == "--native-decorations");
    let use_native_decorations =
        resolve_initial_decorations(native_decorations_cli, prefs.native_decorations);
    let mut initial_file = None;
    let mut skip_next = false;
    for a in args.iter().skip(1) {
        if skip_next {
            skip_next = false;
            continue;
        }
        if a == "--lang" || a == "--import-profile" || a == "--source" || a == "--sheet" {
            skip_next = true;
            continue;
        }
        if !a.starts_with('-') {
            initial_file = Some(std::path::PathBuf::from(a));
            break;
        }
    }

    // Em Wayland o compositor ignora `with_icon` e resolve o ícone por `app_id` via `.desktop` + `hicolor`.
    #[cfg(all(unix, not(target_os = "macos")))]
    app_icon::ensure_linux_desktop_integration();

    // `with_app_id` e `with_icon` garantem identificação consistente no Alt+Tab/barra de tarefas.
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
            let mut app = EditorApp::new_with_prefs(locale, prefs, session_state, native_override);
            app.show_dev_gallery = show_dev_gallery;
            if let Some(rs) = &cc.wgpu_render_state {
                let info = rs.adapter.get_info();
                app.gpu_backend_info = format!("wgpu ({:?} — {})", info.backend, info.name);
            }
            app.init_fonts_on_startup(&cc.egui_ctx);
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
                last_theme_pref: None,
            }))
        }),
    )
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct CliImportArgs {
    profile_name: String,
    source_path: std::path::PathBuf,
    doc_path: std::path::PathBuf,
    sheet_selector: Option<String>,
}

fn parse_cli_import_args(args: &[String], locale: Locale) -> Result<Option<CliImportArgs>, String> {
    let t = locale.strings();
    let mut profile: Option<String> = None;
    let mut source: Option<std::path::PathBuf> = None;
    let mut doc: Option<std::path::PathBuf> = None;
    let mut sheet_selector: Option<String> = None;
    let mut i = 1;
    while i < args.len() {
        let a = &args[i];
        if a == "--import-profile" {
            i += 1;
            let val = args
                .get(i)
                .ok_or_else(|| t.cli.missing_import_profile.clone())?;
            profile = Some(val.clone());
        } else if let Some(val) = a.strip_prefix("--import-profile=") {
            profile = Some(val.to_string());
        } else if a == "--source" {
            i += 1;
            let val = args.get(i).ok_or_else(|| t.cli.missing_source.clone())?;
            source = Some(std::path::PathBuf::from(val));
        } else if let Some(val) = a.strip_prefix("--source=") {
            source = Some(std::path::PathBuf::from(val));
        } else if a == "--sheet" {
            i += 1;
            let val = args
                .get(i)
                .ok_or_else(|| "faltou o argumento de --sheet".to_string())?;
            sheet_selector = Some(val.clone());
        } else if let Some(val) = a.strip_prefix("--sheet=") {
            sheet_selector = Some(val.to_string());
        } else if a == "--lang" {
            i += 1;
        } else if !a.starts_with('-') && doc.is_none() {
            doc = Some(std::path::PathBuf::from(a));
        }
        i += 1;
    }

    match (profile, source, doc) {
        (None, None, _) => Ok(None),
        (Some(_), None, _) => Err(t.cli.profile_requires_source.clone()),
        (None, Some(_), _) => Err(t.cli.source_requires_profile.clone()),
        (Some(_), Some(_), None) => Err(t.cli.profile_requires_doc.clone()),
        (Some(profile_name), Some(source_path), Some(doc_path)) => Ok(Some(CliImportArgs {
            profile_name,
            source_path,
            doc_path,
            sheet_selector,
        })),
    }
}

/// Executa um perfil salvo de importação em lote sem interface gráfica (`I99`, `T32`).
fn run_headless_import_profile(
    doc_path: &std::path::Path,
    profile_name: &str,
    source_path: &std::path::Path,
    sheet_selector: Option<&str>,
    locale: Locale,
) -> Result<String, String> {
    use nestor_core::{Operation, UndoHistory};
    use nestor_import_export::{
        build_append_import_plan, build_append_mappings, build_merge_column_configs,
        build_merge_import_plan, import_profile_json, inspect_excel_sources,
        make_import_history_entry, preview_excel_sheet_dirty, suggest_merge_keys, AppendImportSpec,
        FormulaImportPolicy, InsertPosition, MergeDuplicateDocPolicy, MergeDuplicateSheetPolicy,
        MergeExistingPolicy, MergeKeyColumn, MergeMissingPolicy, MergeNewPolicy, MergeSourceSpec,
        OrphanPolicy,
    };
    use nestor_store::{DocumentLock, SqliteStore, Store};
    use std::sync::atomic::AtomicBool;

    let t = locale.strings();
    let is_en = !locale.uses_decimal_comma();
    let _doc_lock = DocumentLock::acquire(doc_path).map_err(|e| e.to_string())?;
    let store = SqliteStore::new();
    let (mut wb, views) = store.load(doc_path).map_err(|e| e.to_string())?;
    let prof_rec = wb
        .import_profiles
        .iter()
        .find(|p| p.name.eq_ignore_ascii_case(profile_name))
        .cloned()
        .ok_or_else(|| fmt2(&t.cli.profile_not_found, profile_name, doc_path.display()))?;
    let cfg = import_profile_json(&prof_rec.config_json).map_err(|e| e.to_string())?;

    // Resolução da aba destino (`T32`): --sheet > prof_rec.sheet_id > cfg.target_sheet_uuid/name > ativa
    let target_sheet_id = if let Some(sel) = sheet_selector {
        let trimmed = sel.trim();
        wb.sheets
            .iter()
            .find(|s| {
                s.meta.name.eq_ignore_ascii_case(trimmed)
                    || s.meta.id.0.to_string().eq_ignore_ascii_case(trimmed)
            })
            .map(|s| s.meta.id)
            .ok_or_else(|| format!("aba '{trimmed}' não encontrada em {}", doc_path.display()))?
    } else {
        prof_rec
            .sheet_id
            .filter(|sid| wb.sheet(*sid).is_some())
            .or_else(|| {
                cfg.target_sheet_uuid.as_deref().and_then(|u| {
                    wb.sheets
                        .iter()
                        .find(|s| s.meta.id.0.to_string().eq_ignore_ascii_case(u))
                        .map(|s| s.meta.id)
                })
            })
            .or_else(|| {
                cfg.target_sheet_name.as_deref().and_then(|n| {
                    wb.sheets
                        .iter()
                        .find(|s| s.meta.name.eq_ignore_ascii_case(n))
                        .map(|s| s.meta.id)
                })
            })
            .unwrap_or(wb.active_sheet_id)
    };
    let target_sheet_name = wb
        .sheet(target_sheet_id)
        .or_else(|| wb.sheets.first())
        .map(|s| s.meta.name.clone())
        .unwrap_or_default();
    let psrc = cfg
        .sources
        .first()
        .ok_or_else(|| t.cli.profile_no_source.clone())?;

    let sources = inspect_excel_sources(source_path).map_err(|e| e.to_string())?;
    let src_info = sources
        .iter()
        .find(|s| {
            if psrc.source_kind == "table" {
                s.source.table_name.as_deref() == psrc.table_name.as_deref()
            } else {
                s.source.sheet_name == psrc.sheet_name
            }
        })
        .or_else(|| sources.first())
        .ok_or_else(|| t.cli.no_readable_sheet.clone())?;

    let sheet_idx = wb.sheet_index(target_sheet_id).unwrap_or(0);
    let doc = &mut wb
        .sheets
        .get_mut(sheet_idx)
        .ok_or_else(|| t.cli.target_block_missing.clone())?
        .doc;

    let target_td = doc
        .schema
        .types
        .values()
        .find(|td| td.name.eq_ignore_ascii_case(&psrc.target_block_name))
        .ok_or_else(|| fmt1(&t.cli.target_block_missing, &psrc.target_block_name))?;
    let target_type = target_td.id;
    let target_block_name = target_td.name.clone();

    let dirty_res = preview_excel_sheet_dirty(
        source_path,
        &src_info.source.sheet_name,
        psrc.has_header,
        psrc.header_row_1based,
        &t.schema_defaults.fallback_column_prefix,
        &cfg.dirty_options,
    )
    .map_err(|e| e.to_string())?;
    let prev = dirty_res
        .preview
        .ok_or_else(|| t.cli.preview_failed.clone())?;

    let cancel = AtomicBool::new(false);
    let mut history = UndoHistory::new();
    let (summary, mut hist_entry) =
        if cfg.mode.eq_ignore_ascii_case("merge") || cfg.mode.eq_ignore_ascii_case("mesclar") {
            let mut merge_cols = build_merge_column_configs(doc, target_type, &prev.columns, None);
            for mc in &mut merge_cols {
                if let Some(pc) = psrc
                    .columns
                    .iter()
                    .find(|c| c.source_name.eq_ignore_ascii_case(&mc.source_name))
                {
                    mc.include = pc.include;
                    mc.allow_update = pc.allow_update;
                    if pc.replace_formula {
                        mc.formula_policy = FormulaImportPolicy::ReplaceWithValue;
                    }
                } else {
                    // Segurança (`I119`): colunas novas desconhecidas ficam desmarcadas.
                    mc.include = false;
                }
            }
            let mut keys: Vec<MergeKeyColumn> = psrc
                .merge_key_cols
                .iter()
                .filter_map(|knm| {
                    merge_cols
                        .iter()
                        .find(|mc| mc.source_name.eq_ignore_ascii_case(knm))
                        .map(|mc| MergeKeyColumn {
                            source_index: mc.source_index,
                            target_field: match mc.action {
                                nestor_import_export::AppendColumnAction::MapToExisting(fid) => {
                                    Some(fid)
                                }
                                _ => None,
                            },
                        })
                })
                .collect();
            if keys.is_empty() {
                keys = suggest_merge_keys(doc, target_type, &prev.columns);
            }
            if keys.is_empty() {
                return Err(t.cli.merge_no_key.clone());
            }
            let spec = MergeSourceSpec {
                source: src_info.source.clone(),
                has_header: psrc.has_header,
                header_row_1based: psrc.header_row_1based,
                target_type,
                parent_source_idx: None,
                link_source_col_idx: None,
                parent_link_target_field: None,
                orphan_policy: OrphanPolicy::Ignore,
                match_keys: keys,
                case_insensitive_keys: true,
                existing_policy: MergeExistingPolicy::OverwriteNonEmpty,
                new_policy: MergeNewPolicy::Create,
                // Salvaguarda (`I122`): execução em lote nunca exclui registros automaticamente.
                missing_policy: MergeMissingPolicy::Keep,
                dup_sheet_policy: MergeDuplicateSheetPolicy::UseFirst,
                dup_doc_policy: MergeDuplicateDocPolicy::UpdateFirst,
                replace_all_formulas: cfg.replace_all_formulas,
                columns: merge_cols,
            };
            let outcome = build_merge_import_plan(
                doc,
                source_path,
                &[spec],
                cfg.error_policy,
                &t.ribbon.currency_symbol,
                is_en,
                &|_, _| {},
                &cancel,
            )
            .map_err(|e| e.to_string())?;
            if !outcome.operations.is_empty() {
                history
                    .apply(
                        doc,
                        Operation::Batch(outcome.operations),
                        &t.cli.op_cli_merge,
                    )
                    .map_err(|e| e.to_string())?;
            }
            let entry = make_import_history_entry(
                source_path,
                "cli-mesclar",
                vec![target_block_name],
                outcome.inserted,
                outcome.updated,
                outcome.deleted,
                outcome.ignored,
                outcome.error_count,
                Some(prof_rec.name),
                None,
            );
            let msg = fmt3(
                &t.cli.merged_summary,
                profile_name,
                outcome.inserted,
                outcome.updated,
            )
            .replace("{3}", &outcome.error_count.to_string());
            (msg, entry)
        } else {
            let mut mappings = build_append_mappings(doc, target_type, &prev.columns);
            for m in &mut mappings {
                if let Some(pc) = psrc
                    .columns
                    .iter()
                    .find(|c| c.source_name.eq_ignore_ascii_case(&m.source_name))
                {
                    m.include = pc.include;
                    if pc.replace_formula {
                        m.formula_policy = FormulaImportPolicy::ReplaceWithValue;
                    }
                } else {
                    m.include = false;
                }
            }
            let spec = AppendImportSpec {
                sheet_name: src_info.source.sheet_name.clone(),
                has_header: psrc.has_header,
                header_row_1based: psrc.header_row_1based,
                target_type,
                parent_id: None,
                position: InsertPosition::EndOfBlock,
                replace_all_formulas: cfg.replace_all_formulas,
                currency_symbol: t.ribbon.currency_symbol.clone(),
                is_en,
                columns: mappings,
            };
            let outcome = build_append_import_plan(doc, source_path, &spec, &|_, _| {}, &cancel)
                .map_err(|e| e.to_string())?;
            let inserted = outcome.inserted_record_ids.len();
            if !outcome.operations.is_empty() {
                history
                    .apply(
                        doc,
                        Operation::Batch(outcome.operations),
                        &t.cli.op_cli_append,
                    )
                    .map_err(|e| e.to_string())?;
            }
            let entry = make_import_history_entry(
                source_path,
                "cli-incrementar",
                vec![target_block_name],
                inserted,
                0,
                0,
                0,
                outcome.error_cell_count,
                Some(prof_rec.name),
                None,
            );
            (fmt2(&t.cli.appended_summary, profile_name, inserted), entry)
        };

    hist_entry.sheet_id = Some(target_sheet_id);
    hist_entry.sheet_name = Some(target_sheet_name);
    wb.import_history.insert(0, hist_entry);

    store
        .save(doc_path, &wb, &views)
        .map_err(|e| e.to_string())?;
    Ok(summary)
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

    #[test]
    fn cli_import_profile_parses_and_executes_roundtrip() {
        let parsed = parse_cli_import_args(
            &[
                "nestor".into(),
                "--import-profile".into(),
                "Atualizar".into(),
                "--source".into(),
                "dados.xlsx".into(),
                "doc.eda".into(),
            ],
            Locale::En,
        )
        .unwrap()
        .unwrap();
        assert_eq!(parsed.profile_name, "Atualizar");
        assert_eq!(parsed.source_path, std::path::PathBuf::from("dados.xlsx"));
        assert_eq!(parsed.doc_path, std::path::PathBuf::from("doc.eda"));
        assert!(
            parse_cli_import_args(&["nestor".into(), "doc.eda".into()], Locale::En)
                .unwrap()
                .is_none()
        );
        assert!(parse_cli_import_args(
            &[
                "nestor".into(),
                "--import-profile".into(),
                "Atualizar".into(),
            ],
            Locale::En
        )
        .is_err());

        // Execução ponta a ponta com .eda + .xlsx + perfil de mesclagem
        use nestor_core::synthetic::build_demo_document;
        use nestor_core::ImportProfileRecord;
        use nestor_import_export::{
            build_export_reimport_profile, export_document_to_xlsx, ExcelExportOptions,
            ParentKeyFallback,
        };
        use nestor_store::{SqliteStore, Store};
        use nestor_view::ViewState;

        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let doc_path = std::env::temp_dir().join(format!("nestor_cli_{ts}.eda"));
        let xl_path = std::env::temp_dir().join(format!("nestor_cli_{ts}.xlsx"));

        let (doc, _) = build_demo_document();
        let export_opts = ExcelExportOptions {
            export_uid_for_all_blocks: true,
            parent_key_fallback: ParentKeyFallback::Uid,
            ..ExcelExportOptions::default()
        };
        let exp_res = export_document_to_xlsx(
            &doc,
            &ViewState::new(),
            None,
            &xl_path,
            &export_opts,
            &|_, _| {},
            &std::sync::atomic::AtomicBool::new(false),
        )
        .unwrap();

        let cfg = build_export_reimport_profile(&doc, &exp_res.exported_blocks, false);
        let root_name = doc
            .schema
            .type_def(doc.schema.root_type)
            .unwrap()
            .name
            .clone();
        let mut wb = nestor_core::Workbook::from_single_document(doc, "Pedidos");
        wb.import_profiles.push(ImportProfileRecord {
            id: "prof-cli".into(),
            name: "ReimportCli".into(),
            kind: "importacao".into(),
            sheet_id: Some(wb.active_sheet_id),
            target_block: root_name,
            created_at: "unix:1".into(),
            updated_at: "unix:1".into(),
            format_version: 1,
            config_json: serde_json::to_string(&cfg).unwrap(),
        });
        let mut views = std::collections::HashMap::new();
        views.insert(wb.active_sheet_id, ViewState::new());
        SqliteStore::new().save(&doc_path, &wb, &views).unwrap();

        let msg = run_headless_import_profile(&doc_path, "reimportcli", &xl_path, None, Locale::En)
            .unwrap();
        assert!(msg.contains("Merged via profile"));

        let (reloaded, _) = SqliteStore::new().load(&doc_path).unwrap();
        assert_eq!(reloaded.import_history.len(), 1);
        assert_eq!(reloaded.import_history[0].mode, "cli-mesclar");

        // Com trava ativa em doc_path, CLI deve falhar respeitando o DocumentLock
        let held_lock = nestor_store::DocumentLock::acquire(&doc_path).unwrap();
        let locked_res =
            run_headless_import_profile(&doc_path, "reimportcli", &xl_path, None, Locale::En);
        assert!(
            locked_res.is_err(),
            "CLI deveria respeitar DocumentLock ativo"
        );
        held_lock.release();

        // T32: CLI --sheet seleciona aba específica preservando as demais intactas
        let parsed = parse_cli_import_args(
            &[
                "nestor".into(),
                "--import-profile".into(),
                "reimportcli".into(),
                "--source".into(),
                xl_path.display().to_string(),
                "--sheet".into(),
                "Pedidos".into(),
                doc_path.display().to_string(),
            ],
            Locale::PtBr,
        )
        .unwrap()
        .unwrap();
        assert_eq!(parsed.sheet_selector.as_deref(), Some("Pedidos"));
        let err_missing = run_headless_import_profile(
            &doc_path,
            "reimportcli",
            &xl_path,
            Some("AbaInexistente"),
            Locale::PtBr,
        );
        assert!(err_missing.is_err());

        let _ = std::fs::remove_file(doc_path);
        let _ = std::fs::remove_file(xl_path);
    }

    #[test]
    fn headless_ui_renders_full_font_and_conditional_formatting_with_auto_row_height() {
        use nestor_core::{
            CellAddress, ColorRgba, ColorScaleStop, ConditionalFormatRule, ConditionalRuleKind,
            DataBarFill, Decimal, Format, HighlightCondition, IconSetStyle, TextScript,
            ThresholdValue, UnderlineStyle,
        };
        use nestor_view::Selection;

        let (doc, ids) = nestor_core::synthetic::build_demo_document();
        let mut app = EditorApp::new_headless_bench(Locale::PtBr);
        app.document = std::sync::Arc::new(doc);
        app.view = nestor_view::ViewState::new();
        app.view_cache = nestor_view::ViewCache::build(&app.document, &app.view);
        app.layout = nestor_layout::LayoutEngine::build(&app.document, &app.view, &app.view_cache);

        let base_height = app.layout.total_height();
        let root0 = app.document.root_records[0];
        let target = CellAddress::new(root0, ids.ped_cliente);
        app.view.selection = Some(Selection::Cell(target));
        app.active_target = Some(nestor_layout::GridTarget::Cell(target));

        // Aplica formatação completa de fonte (24 pt, duplo sublinhado, tachado, sobrescrito)
        app.apply_format_to_selection(|f| {
            f.font_family = Some("Liberation Mono".into());
            f.font_size = Some(Format::font_size_from_pt(24.0));
            f.bold = Some(true);
            f.italic = Some(true);
            f.underline = Some(UnderlineStyle::Double);
            f.strikethrough = Some(true);
            f.script = Some(TextScript::Superscript);
            f.foreground = Some(ColorRgba::new(15, 76, 129, 255));
            f.background = Some(ColorRgba::new(255, 245, 200, 255));
        });
        assert!(
            app.layout.total_height() >= base_height,
            "altura total deveria acomodar fonte 24pt sem encolher"
        );

        // Adiciona regras condicionais variadas (Highlight, ColorScale, DataBar, Semáforo)
        app.add_conditional_rule(
            ConditionalFormatRule::new(
                ids.item_unit,
                ConditionalRuleKind::ColorScale {
                    min: ColorScaleStop {
                        value: ThresholdValue::AutoMin,
                        color: ColorRgba::new(248, 105, 107, 255),
                    },
                    mid: Some(ColorScaleStop {
                        value: ThresholdValue::Percentile(Decimal::from_i64(50)),
                        color: ColorRgba::new(255, 235, 132, 255),
                    }),
                    max: ColorScaleStop {
                        value: ThresholdValue::AutoMax,
                        color: ColorRgba::new(99, 190, 123, 255),
                    },
                },
            ),
            "cf scale",
        );
        app.add_conditional_rule(
            ConditionalFormatRule::new(
                ids.item_qtde,
                ConditionalRuleKind::DataBar {
                    min: ThresholdValue::AutoMin,
                    max: ThresholdValue::AutoMax,
                    fill: DataBarFill::Gradient,
                    color: ColorRgba::new(99, 142, 198, 255),
                    negative_color: Some(ColorRgba::new(220, 68, 68, 255)),
                    border_color: None,
                    show_value: true,
                },
            ),
            "cf bar",
        );
        app.add_conditional_rule(
            ConditionalFormatRule::new(
                ids.item_qtde,
                ConditionalRuleKind::IconSet {
                    style: IconSetStyle::TrafficLights3,
                    thresholds: IconSetStyle::TrafficLights3.default_thresholds(),
                    reverse_order: false,
                    show_icon_only: false,
                },
            ),
            "cf icon",
        );
        app.add_conditional_rule(
            ConditionalFormatRule::new(
                ids.ped_cliente,
                ConditionalRuleKind::Highlight {
                    condition: HighlightCondition::IsNotBlank,
                    style: Format {
                        bold: Some(true),
                        ..Format::default()
                    },
                },
            ),
            "cf hl",
        );
        app.open_cf_panel(Some(ids.item_unit));

        let ctx = crate::fonts::new_embedded_only_egui_context(&app.fonts);
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 760.0),
            )),
            ..Default::default()
        };
        let _ = ctx.run(input.clone(), |c| {
            render_app_panels(c, &mut app);
        });
        let _ = ctx.run(input, |c| {
            render_app_panels(c, &mut app);
        });

        // Undo restaura estado sem panic
        app.undo();
        assert_eq!(app.document.schema.conditional_formats.len(), 3);
    }
}
