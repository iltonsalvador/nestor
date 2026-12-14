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

//! Janela "Sobre" informativa no padrão visual dos popovers (R90–R97).
//!
//! Reutiliza a textura rasterizada de `app_icon::render_rgba(128)` para exibir o mesmo
//! ícone da barra de tarefas e do executável Windows, além dos metadados gerados em `build.rs`.

use crate::icons::{draw_icon, Icon};
use crate::menu::{menu_surface_frame, primary_green_button, secondary_button};
use crate::state::{AboutSubView, EditorApp};
use crate::theme::Palette;
use egui::{vec2, Align, Align2, Color32, CornerRadius, Stroke};
use nestor_i18n::fmt1;
use nestor_store::FORMAT_VERSION;

include!(concat!(env!("OUT_DIR"), "/about_generated.rs"));

const FULL_LICENSE_TEXT: &str = include_str!("../../../LICENSE");
pub(crate) const LIBERATION_FONTS_OFL_LICENSE: &str =
    include_str!("../assets/fonts/LICENSE-OFL.txt");

pub fn draw_about_window(ctx: &egui::Context, app: &mut EditorApp, pal: &Palette) {
    if !app.show_about {
        return;
    }

    let just_opened = std::mem::take(&mut app.about_just_opened);
    if !just_opened
        && ctx.input(|i| i.key_pressed(egui::Key::Escape) || i.key_pressed(egui::Key::Enter))
    {
        app.show_about = false;
        app.about_subview = AboutSubView::Main;
        return;
    }

    let t = app.t();
    let pkg_version = env!("CARGO_PKG_VERSION");
    let pkg_repo = env!("CARGO_PKG_REPOSITORY");
    let pkg_license = env!("CARGO_PKG_LICENSE");
    let os_info = format!("{} ({})", std::env::consts::OS, std::env::consts::ARCH);

    let area = egui::Area::new(egui::Id::new("nestor_about_popover"))
        .order(egui::Order::Foreground)
        .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
        .show(ctx, |ui| {
            menu_surface_frame(pal).show(ui, |ui| {
                ui.set_width(500.0);
                ui.spacing_mut().item_spacing.y = 8.0;

                match app.about_subview {
                    AboutSubView::LicenseText | AboutSubView::ThirdPartyNotices => {
                        let is_gpl = matches!(app.about_subview, AboutSubView::LicenseText);
                        ui.horizontal(|ui| {
                            if secondary_button(ui, &t.dialogs.about_back_btn, pal).clicked() {
                                app.about_subview = AboutSubView::Main;
                            }
                            ui.strong(if is_gpl {
                                pkg_license
                            } else {
                                t.dialogs.about_third_party_btn.as_str()
                            });
                        });
                        ui.separator();
                        let combined_notices;
                        let text = if is_gpl {
                            FULL_LICENSE_TEXT
                        } else {
                            combined_notices = format!(
                                "{THIRD_PARTY_NOTICES}\n============================================================\nLiberation Fonts (LiberationSans-Regular, LiberationMono-Regular) — SIL OFL 1.1\n============================================================\n{LIBERATION_FONTS_OFL_LICENSE}"
                            );
                            combined_notices.as_str()
                        };
                        egui::ScrollArea::vertical()
                            .max_height(360.0)
                            .show(ui, |ui| {
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(text).size(pal.fonts.small).monospace(),
                                    )
                                    .wrap(),
                                );
                            });
                        ui.separator();
                        ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                            if primary_green_button(ui, &t.dialogs.close_btn, pal).clicked() {
                                app.show_about = false;
                                app.about_subview = AboutSubView::Main;
                            }
                        });
                    }
                    AboutSubView::Main => {
                        // Cabeçalho: ícone 64px, Nestor capitalizado, subtítulo, selo versão (R90)
                        ui.horizontal(|ui| {
                            let logo_tex = app.about_logo_texture.get_or_insert_with(|| {
                                let size = 128usize;
                                let rgba = crate::app_icon::render_rgba(size as u32);
                                let img =
                                    egui::ColorImage::from_rgba_unmultiplied([size, size], &rgba);
                                ctx.load_texture(
                                    "nestor_about_logo",
                                    img,
                                    egui::TextureOptions::LINEAR,
                                )
                            });
                            ui.image((logo_tex.id(), vec2(64.0, 64.0)));
                            ui.add_space(6.0);
                            ui.vertical(|ui| {
                                ui.horizontal(|ui| {
                                    ui.label(
                                        egui::RichText::new("Nestor")
                                            .size(pal.fonts.heading + 4.0)
                                            .strong()
                                            .color(pal.text_primary),
                                    );
                                    egui::Frame::new()
                                        .fill(Color32::from_rgba_unmultiplied(
                                            pal.accent.r(),
                                            pal.accent.g(),
                                            pal.accent.b(),
                                            35,
                                        ))
                                        .stroke(Stroke::new(1.0_f32, pal.accent))
                                        .corner_radius(CornerRadius::same(10))
                                        .inner_margin(egui::Margin::symmetric(8, 2))
                                        .show(ui, |ui| {
                                            ui.label(
                                                egui::RichText::new(format!("v{pkg_version}"))
                                                    .size(pal.fonts.small)
                                                    .strong()
                                                    .color(pal.text_accent),
                                            );
                                        });
                                });
                                ui.label(
                                    egui::RichText::new(&t.app.display_title)
                                        .size(pal.fonts.body)
                                        .color(pal.text_muted),
                                );
                            });
                        });

                        ui.separator();

                        // Seção Sobre (R91)
                        section_caption(ui, &t.dialogs.about_tab_about, pal);
                        ui.label(&t.dialogs.about_subtitle);

                        // Licença + Código-fonte (R92)
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.set_width(210.0);
                                section_caption(ui, &t.dialogs.about_tab_license, pal);
                                if ui
                                    .link(egui::RichText::new(pkg_license).size(pal.fonts.body))
                                    .clicked()
                                {
                                    app.about_subview = AboutSubView::LicenseText;
                                }
                            });
                            ui.vertical(|ui| {
                                section_caption(ui, &t.dialogs.about_tab_repo, pal);
                                ui.horizontal(|ui| {
                                    let resp = ui.add(
                                        egui::Button::new(
                                            egui::RichText::new(pkg_repo)
                                                .size(pal.fonts.small)
                                                .color(pal.text_accent),
                                        )
                                        .frame(false),
                                    );
                                    let (ic_r, _) = ui.allocate_exact_size(
                                        vec2(13.0, 13.0),
                                        egui::Sense::hover(),
                                    );
                                    draw_icon(
                                        ui.painter(),
                                        ic_r,
                                        Icon::ExternalLink,
                                        pal.text_accent,
                                    );
                                    if resp.clicked() {
                                        ctx.open_url(egui::OpenUrl::new_tab(pkg_repo));
                                    }
                                    if ui.small_button(&t.dialogs.about_copy_link).clicked() {
                                        ctx.copy_text(pkg_repo.to_string());
                                        app.about_copied_flash = Some(std::time::Instant::now());
                                    }
                                });
                            });
                        });

                        // Bibliotecas (R93)
                        section_caption(ui, &t.dialogs.about_tab_libs, pal);
                        egui::Frame::new()
                            .fill(pal.band_odd)
                            .stroke(Stroke::new(1.0_f32, pal.ribbon_border))
                            .corner_radius(CornerRadius::same(5))
                            .inner_margin(egui::Margin::symmetric(8, 6))
                            .show(ui, |ui| {
                                egui::ScrollArea::vertical()
                                    .max_height(130.0)
                                    .show(ui, |ui| {
                                        for (name, ver, lic) in THIRD_PARTY_CRATES {
                                            ui.horizontal(|ui| {
                                                ui.label(
                                                    egui::RichText::new(*name)
                                                        .size(pal.fonts.small)
                                                        .strong(),
                                                );
                                                ui.label(
                                                    egui::RichText::new(format!("v{ver}"))
                                                        .size(pal.fonts.small)
                                                        .color(pal.text_muted),
                                                );
                                                ui.with_layout(
                                                    egui::Layout::right_to_left(Align::Center),
                                                    |ui| {
                                                        let lic_str = match lic {
                                                            CrateLicense::Spdx(s) => *s,
                                                            CrateLicense::SeeRepo => {
                                                                t.dialogs.about_see_repo.as_str()
                                                            }
                                                            CrateLicense::SeeCargoToml => t
                                                                .dialogs
                                                                .about_see_cargo_toml
                                                                .as_str(),
                                                        };
                                                        ui.label(
                                                            egui::RichText::new(lic_str)
                                                                .size(pal.fonts.small)
                                                                .color(pal.text_muted),
                                                        );
                                                    },
                                                );
                                            });
                                        }
                                    });
                            });

                        // Bloco Sistema recolhido por padrão (R94)
                        egui::CollapsingHeader::new(
                            egui::RichText::new(&t.dialogs.about_tab_system)
                                .size(pal.fonts.small)
                                .color(pal.text_muted),
                        )
                        .default_open(false)
                        .show(ui, |ui| {
                            ui.label(
                                egui::RichText::new(fmt1(
                                    &t.dialogs.about_system_version,
                                    pkg_version,
                                ))
                                .size(pal.fonts.small),
                            );
                            ui.label(
                                egui::RichText::new(fmt1(
                                    &t.dialogs.about_system_commit,
                                    GIT_COMMIT,
                                ))
                                .size(pal.fonts.small),
                            );
                            ui.label(
                                egui::RichText::new(fmt1(&t.dialogs.about_system_date, BUILD_DATE))
                                    .size(pal.fonts.small),
                            );
                            ui.label(
                                egui::RichText::new(fmt1(&t.dialogs.about_system_os, &os_info))
                                    .size(pal.fonts.small),
                            );
                            ui.label(
                                egui::RichText::new(fmt1(
                                    &t.dialogs.about_system_gpu,
                                    &app.gpu_backend_info,
                                ))
                                .size(pal.fonts.small),
                            );
                            ui.label(
                                egui::RichText::new(fmt1(
                                    &t.dialogs.about_system_format,
                                    FORMAT_VERSION,
                                ))
                                .size(pal.fonts.small),
                            );
                        });

                        if let Some(ts) = app.about_copied_flash {
                            let elapsed = ts.elapsed().as_secs_f32();
                            if elapsed < 2.5 {
                                ctx.request_repaint_after(std::time::Duration::from_secs_f32(
                                    (2.5 - elapsed).max(0.01),
                                ));
                                ui.label(
                                    egui::RichText::new(&t.dialogs.about_copied_msg)
                                        .size(pal.fonts.small)
                                        .color(pal.text_accent),
                                );
                            } else {
                                app.about_copied_flash = None;
                            }
                        }

                        ui.separator();

                        // Rodapé: Fechar primário verde à direita, Copiar informações e Licenças secundários (R95)
                        ui.horizontal(|ui| {
                            if secondary_button(ui, &t.dialogs.about_copy_info, pal).clicked() {
                                let report = [
                                    fmt1(&t.dialogs.about_system_version, pkg_version),
                                    fmt1(&t.dialogs.about_system_commit, GIT_COMMIT),
                                    fmt1(&t.dialogs.about_system_date, BUILD_DATE),
                                    fmt1(&t.dialogs.about_system_os, &os_info),
                                    fmt1(&t.dialogs.about_system_gpu, &app.gpu_backend_info),
                                    fmt1(&t.dialogs.about_system_format, FORMAT_VERSION),
                                ]
                                .join("\n");
                                ctx.copy_text(report);
                                app.about_copied_flash = Some(std::time::Instant::now());
                            }
                            if secondary_button(ui, &t.dialogs.about_third_party_btn, pal).clicked()
                            {
                                app.about_subview = AboutSubView::ThirdPartyNotices;
                            }
                            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                                if primary_green_button(ui, &t.dialogs.close_btn, pal).clicked() {
                                    app.show_about = false;
                                    app.about_subview = AboutSubView::Main;
                                }
                            });
                        });
                    }
                }
            });
        });

    if !just_opened {
        let clicked_outside = ctx.input(|i| i.pointer.any_click())
            && !area.response.rect.contains(ctx.input(|i| {
                i.pointer
                    .interact_pos()
                    .or_else(|| i.pointer.hover_pos())
                    .unwrap_or(egui::Pos2::ZERO)
            }));
        if clicked_outside {
            app.show_about = false;
            app.about_subview = AboutSubView::Main;
            app.suppress_grid_click_until_release = true;
        }
    }
}

fn section_caption(ui: &mut egui::Ui, label: &str, pal: &Palette) {
    ui.label(
        egui::RichText::new(label)
            .size(pal.fonts.small)
            .color(pal.text_muted),
    );
}
