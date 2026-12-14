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

//! Carregamento de tamanhos de fonte do ambiente do usuário com fallback legível (11 e 12 pt).
//!
//! Lê configurações do desktop (GTK, KDE, Xfce) para respeitar a escala do sistema
//! operacional antes de construir o primeiro frame em `egui`.

pub const DEFAULT_SMALL_PT: f32 = 11.0;
pub const DEFAULT_BODY_PT: f32 = 12.0;
pub const DEFAULT_MONO_PT: f32 = 12.0;
pub const MIN_FONT_PT: f32 = 10.0;
pub const MAX_FONT_PT: f32 = 20.0;

#[derive(Copy, Clone, Debug, PartialEq)]
pub struct UiFonts {
    pub small: f32,
    pub body: f32,
    pub monospace: f32,
    pub heading: f32,
    pub icon_large: f32,
}

impl Default for UiFonts {
    fn default() -> Self {
        Self::fallback()
    }
}

impl UiFonts {
    #[must_use]
    pub const fn fallback() -> Self {
        Self {
            small: DEFAULT_SMALL_PT,
            body: DEFAULT_BODY_PT,
            monospace: DEFAULT_MONO_PT,
            heading: 16.0,
            icon_large: 14.0,
        }
    }

    #[must_use]
    pub fn from_user_sizes(ui_pt: f32, mono_pt: Option<f32>) -> Self {
        let ui = if ui_pt.is_finite() {
            ui_pt.clamp(MIN_FONT_PT, MAX_FONT_PT)
        } else {
            DEFAULT_BODY_PT
        };
        let mono = mono_pt
            .filter(|v| v.is_finite() && *v > 0.0)
            .unwrap_or(ui)
            .clamp(MIN_FONT_PT, MAX_FONT_PT);
        Self {
            small: (ui - 1.0).max(MIN_FONT_PT),
            body: ui,
            monospace: mono,
            heading: (ui + 4.0).min(24.0),
            icon_large: (ui + 2.0).min(22.0),
        }
    }

    #[must_use]
    pub fn small_font(&self) -> egui::FontId {
        egui::FontId::proportional(self.small)
    }

    #[must_use]
    pub fn body_font(&self) -> egui::FontId {
        egui::FontId::proportional(self.body)
    }

    #[must_use]
    pub fn mono_font(&self) -> egui::FontId {
        egui::FontId::monospace(self.monospace)
    }

    pub fn apply_to_context(&self, ctx: &egui::Context) {
        ctx.all_styles_mut(|style| {
            style.text_styles.insert(
                egui::TextStyle::Small,
                egui::FontId::proportional(self.small),
            );
            style
                .text_styles
                .insert(egui::TextStyle::Body, egui::FontId::proportional(self.body));
            style.text_styles.insert(
                egui::TextStyle::Button,
                egui::FontId::proportional(self.body),
            );
            style.text_styles.insert(
                egui::TextStyle::Monospace,
                egui::FontId::monospace(self.monospace),
            );
            style.text_styles.insert(
                egui::TextStyle::Heading,
                egui::FontId::proportional(self.heading),
            );
        });
    }

    #[must_use]
    pub fn detect_from_environment() -> Self {
        #[cfg(test)]
        {
            Self::fallback()
        }
        #[cfg(not(test))]
        {
            if let Ok(raw) = std::env::var("NESTOR_FONT_SIZE") {
                if let Ok(pt) = raw.trim().parse::<f32>() {
                    if pt.is_finite() && pt > 0.0 {
                        return Self::from_user_sizes(pt, None);
                    }
                }
            }
            detect_platform_fonts()
        }
    }

    #[must_use]
    pub fn with_user_override(self, grid_pt: Option<f32>) -> Self {
        match grid_pt {
            Some(pt) if pt.is_finite() && pt > 0.0 => Self::from_user_sizes(pt, Some(pt)),
            _ => self,
        }
    }
}

#[cfg(all(target_os = "linux", not(test)))]
fn detect_platform_fonts() -> UiFonts {
    let scale = read_gsettings("text-scaling-factor")
        .and_then(|s| s.trim().parse::<f32>().ok())
        .filter(|v| v.is_finite() && *v > 0.0)
        .map_or(1.0, |v| v.clamp(0.75, 2.0));

    let kde_text = read_kdeglobals_text();
    let (kde_ui, kde_mono) = kde_text
        .as_deref()
        .map(parse_kdeglobals_font_sizes)
        .unwrap_or((None, None));

    let ui_pt = read_gsettings("font-name")
        .and_then(|s| parse_pango_font_size(&s))
        .or(kde_ui)
        .or_else(read_gtk_font_size)
        .or_else(read_xfce_font_size);

    let mono_pt = read_gsettings("monospace-font-name")
        .and_then(|s| parse_pango_font_size(&s))
        .or(kde_mono);

    match ui_pt {
        Some(base_ui) => UiFonts::from_user_sizes(base_ui * scale, mono_pt.map(|m| m * scale)),
        None => UiFonts::fallback(),
    }
}

#[cfg(all(not(target_os = "linux"), not(test)))]
fn detect_platform_fonts() -> UiFonts {
    UiFonts::fallback()
}

const LIBERATION_SANS_TTF: &[u8] = include_bytes!("../assets/fonts/LiberationSans-Regular.ttf");
const LIBERATION_MONO_TTF: &[u8] = include_bytes!("../assets/fonts/LiberationMono-Regular.ttf");

/// Constrói as fontes embutidas compatíveis com GPLv3 (`Liberation Sans` e `Liberation Mono`,
/// SIL OFL 1.1) substituindo `epaint_default_fonts` (`[L01]`).
#[must_use]
pub fn build_embedded_font_definitions() -> egui::FontDefinitions {
    let mut defs = egui::FontDefinitions::empty();
    defs.font_data.insert(
        "liberation_sans".to_owned(),
        std::sync::Arc::new(egui::FontData::from_static(LIBERATION_SANS_TTF)),
    );
    defs.font_data.insert(
        "liberation_mono".to_owned(),
        std::sync::Arc::new(egui::FontData::from_static(LIBERATION_MONO_TTF)),
    );
    defs.families.insert(
        egui::FontFamily::Proportional,
        vec!["liberation_sans".to_owned(), "liberation_mono".to_owned()],
    );
    defs.families.insert(
        egui::FontFamily::Monospace,
        vec!["liberation_mono".to_owned(), "liberation_sans".to_owned()],
    );
    defs
}

/// Instala as fontes SIL OFL 1.1 embutidas no contexto do `egui`.
pub fn install_embedded_fonts(ctx: &egui::Context) {
    ctx.set_fonts(build_embedded_font_definitions());
}

/// Cria um `egui::Context` headless usando exclusivamente as fontes SIL OFL 1.1 embutidas,
/// sem carregar fontes do sistema operacional (`--bench` e testes determinísticos).
#[must_use]
pub fn new_embedded_only_egui_context(ui_fonts: &UiFonts) -> egui::Context {
    let ctx = egui::Context::default();
    install_embedded_fonts(&ctx);
    ui_fonts.apply_to_context(&ctx);
    ctx.options_mut(|o| {
        o.zoom_with_keyboard = false;
    });
    ctx
}

/// Instala uma fonte CJK do sistema operacional como fallback em `egui` para renderizar
/// corretamente caracteres de Chinês Simplificado (`zh-CN`) sem caixas vazias (`☐`).
///
/// Mantém as fontes Liberation embutidas na frente da cadeia para preservar métricas latinas.
pub fn install_cjk_fallback_font(ctx: &egui::Context) {
    let Some(bytes) = load_system_cjk_font_bytes() else {
        return;
    };
    let mut defs = build_embedded_font_definitions();
    let key = "system_cjk_fallback".to_owned();
    defs.font_data.insert(
        key.clone(),
        std::sync::Arc::new(egui::FontData::from_owned(bytes)),
    );
    defs.families
        .entry(egui::FontFamily::Proportional)
        .or_default()
        .push(key.clone());
    defs.families
        .entry(egui::FontFamily::Monospace)
        .or_default()
        .push(key);
    ctx.set_fonts(defs);
}

fn load_system_cjk_font_bytes() -> Option<Vec<u8>> {
    #[cfg(target_os = "linux")]
    const CANDIDATES: &[&str] = &[
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/google-noto-cjk/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/truetype/noto/NotoSansSC-Regular.ttf",
        "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc",
        "/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc",
        "/usr/share/fonts/truetype/droid/DroidSansFallbackFull.ttf",
    ];
    #[cfg(target_os = "windows")]
    const CANDIDATES: &[&str] = &[
        r"C:\Windows\Fonts\msyh.ttc",
        r"C:\Windows\Fonts\msyh.ttf",
        r"C:\Windows\Fonts\simhei.ttf",
        r"C:\Windows\Fonts\simsun.ttc",
    ];
    #[cfg(target_os = "macos")]
    const CANDIDATES: &[&str] = &[
        "/System/Library/Fonts/PingFang.ttc",
        "/System/Library/Fonts/STHeiti Light.ttc",
        "/System/Library/Fonts/Hiragino Sans GB.ttc",
    ];
    #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
    const CANDIDATES: &[&str] = &[];

    for path in CANDIDATES {
        if let Ok(bytes) = std::fs::read(path) {
            if !bytes.is_empty() {
                return Some(bytes);
            }
        }
    }
    None
}

#[cfg(all(target_os = "linux", not(test)))]
fn read_gsettings(key: &str) -> Option<String> {
    let out = std::process::Command::new("gsettings")
        .args(["get", "org.gnome.desktop.interface", key])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8(out.stdout).ok()?;
    let trimmed = text.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

#[cfg(all(target_os = "linux", not(test)))]
fn xdg_config_dir() -> Option<std::path::PathBuf> {
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
        let trimmed = xdg.trim();
        if !trimmed.is_empty() {
            return Some(std::path::PathBuf::from(trimmed));
        }
    }
    std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".config"))
}

#[cfg(all(target_os = "linux", not(test)))]
fn read_kdeglobals_text() -> Option<String> {
    let cfg = xdg_config_dir()?;
    std::fs::read_to_string(cfg.join("kdeglobals")).ok()
}

#[cfg(all(target_os = "linux", not(test)))]
fn read_gtk_font_size() -> Option<f32> {
    let cfg = xdg_config_dir()?;
    for sub in ["gtk-4.0/settings.ini", "gtk-3.0/settings.ini"] {
        if let Ok(text) = std::fs::read_to_string(cfg.join(sub)) {
            if let Some(sz) = parse_gtk_settings_font_size(&text) {
                return Some(sz);
            }
        }
    }
    None
}

#[cfg(all(target_os = "linux", not(test)))]
fn read_xfce_font_size() -> Option<f32> {
    let cfg = xdg_config_dir()?;
    let path = cfg.join("xfce4/xfconf/xfce-perchannel-xml/xsettings.xml");
    let text = std::fs::read_to_string(path).ok()?;
    parse_xfce_xsettings_font_size(&text)
}

#[cfg(any(target_os = "linux", test))]
#[must_use]
pub fn parse_pango_font_size(raw: &str) -> Option<f32> {
    let trimmed = raw.trim().trim_matches(|c| c == '\'' || c == '"').trim();
    let last = trimmed.split_whitespace().last()?;
    let size = last.parse::<f32>().ok()?;
    if size.is_finite() && size > 0.0 {
        Some(size)
    } else {
        None
    }
}

#[cfg(any(target_os = "linux", test))]
#[must_use]
pub fn parse_kdeglobals_font_sizes(content: &str) -> (Option<f32>, Option<f32>) {
    let mut in_general = false;
    let mut ui_size = None;
    let mut mono_size = None;

    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            in_general = &line[1..line.len() - 1] == "General";
            continue;
        }
        if !in_general {
            continue;
        }
        if let Some((key, val)) = line.split_once('=') {
            let key = key.trim();
            if key == "font" && ui_size.is_none() {
                ui_size = parse_kde_font_entry(val);
            } else if key == "fixed" && mono_size.is_none() {
                mono_size = parse_kde_font_entry(val);
            }
        }
    }

    (ui_size, mono_size)
}

#[cfg(any(target_os = "linux", test))]
fn parse_kde_font_entry(val: &str) -> Option<f32> {
    let pt_token = val.split(',').nth(1)?.trim();
    let size = pt_token.parse::<f32>().ok()?;
    if size.is_finite() && size > 0.0 {
        Some(size)
    } else {
        None
    }
}

#[cfg(any(target_os = "linux", test))]
#[must_use]
pub fn parse_gtk_settings_font_size(content: &str) -> Option<f32> {
    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if let Some((key, val)) = line.split_once('=') {
            if key.trim() == "gtk-font-name" {
                if let Some(size) = parse_pango_font_size(val) {
                    return Some(size);
                }
            }
        }
    }
    None
}

#[cfg(any(target_os = "linux", test))]
#[must_use]
pub fn parse_xfce_xsettings_font_size(content: &str) -> Option<f32> {
    for raw_line in content.lines() {
        let line = raw_line.trim();
        if !line.contains("name=\"FontName\"") && !line.contains("name='FontName'") {
            continue;
        }
        for attr in ["value=\"", "value='"] {
            if let Some(rest) = line.split(attr).nth(1) {
                let quote = attr.chars().last()?;
                if let Some((val, _)) = rest.split_once(quote) {
                    if let Some(size) = parse_pango_font_size(val) {
                        return Some(size);
                    }
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fallback_uses_11_and_12_pt() {
        let f = UiFonts::fallback();
        assert_eq!(f.small, 11.0);
        assert_eq!(f.body, 12.0);
        assert_eq!(f.monospace, 12.0);
        assert_eq!(f.heading, 16.0);
        assert_eq!(f.icon_large, 14.0);
    }

    #[test]
    fn from_user_sizes_scales_and_clamps() {
        let f = UiFonts::from_user_sizes(13.5, Some(14.0));
        assert_eq!(f.body, 13.5);
        assert_eq!(f.small, 12.5);
        assert_eq!(f.monospace, 14.0);
        assert_eq!(f.heading, 17.5);
        assert_eq!(f.icon_large, 15.5);

        let low = UiFonts::from_user_sizes(6.0, Some(7.0));
        assert_eq!(low.body, MIN_FONT_PT);
        assert_eq!(low.small, MIN_FONT_PT);
        assert_eq!(low.monospace, MIN_FONT_PT);

        let high = UiFonts::from_user_sizes(32.0, Some(30.0));
        assert_eq!(high.body, MAX_FONT_PT);
        assert_eq!(high.small, MAX_FONT_PT - 1.0);
        assert_eq!(high.monospace, MAX_FONT_PT);
    }

    #[test]
    fn parses_pango_font_names() {
        assert_eq!(parse_pango_font_size("'Cantarell 11'"), Some(11.0));
        assert_eq!(
            parse_pango_font_size("\"Noto Sans Medium 12.5\""),
            Some(12.5)
        );
        assert_eq!(parse_pango_font_size("JetBrains Mono 10"), Some(10.0));
        assert_eq!(parse_pango_font_size("'Sans'"), None);
    }

    #[test]
    fn parses_kdeglobals_general_section() {
        let sample = r#"
[Icons]
Theme=breeze

[General]
fixed=Hack,10,-1,5,400,0,0,0,0,0,0,0,0,0,0,1
font=Noto Sans,11,-1,5,400,0,0,0,0,0,0,0,0,0,0,1
"#;
        assert_eq!(
            parse_kdeglobals_font_sizes(sample),
            (Some(11.0), Some(10.0))
        );
    }

    #[test]
    fn parses_gtk_settings_ini() {
        let sample = "[Settings]\ngtk-application-prefer-dark-theme=0\ngtk-font-name=Ubuntu 11\n";
        assert_eq!(parse_gtk_settings_font_size(sample), Some(11.0));
    }

    #[test]
    fn parses_xfce_xsettings_xml() {
        let sample = r#"
<channel name="xsettings" version="1.0">
  <property name="Gtk" type="empty">
    <property name="FontName" type="string" value="Sans 12"/>
  </property>
</channel>
"#;
        assert_eq!(parse_xfce_xsettings_font_size(sample), Some(12.0));
    }

    #[test]
    fn embedded_fonts_register_proportional_and_monospace_without_default_fonts_l01() {
        let defs = build_embedded_font_definitions();
        assert!(defs.font_data.contains_key("liberation_sans"));
        assert!(defs.font_data.contains_key("liberation_mono"));
        let prop = defs
            .families
            .get(&egui::FontFamily::Proportional)
            .expect("Proportional family");
        let mono = defs
            .families
            .get(&egui::FontFamily::Monospace)
            .expect("Monospace family");
        assert!(prop.iter().any(|k| k == "liberation_sans"));
        assert!(mono.iter().any(|k| k == "liberation_mono"));
    }
}
