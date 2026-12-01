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

//! Preferências globais locais do usuário (tema, idioma, dicas, zoom, fonte da grade e janela).

use crate::theme::ThemeMode;
use nestor_i18n::Locale;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub const MIN_UI_ZOOM: f32 = 0.8;
pub const MAX_UI_ZOOM: f32 = 1.5;
pub const MIN_GRID_FONT_SIZE: f32 = 9.0;
pub const MAX_GRID_FONT_SIZE: f32 = 24.0;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UserPrefs {
    pub theme_mode: String,
    pub locale: Option<String>,
    pub show_ribbon_hints: bool,
    pub ui_zoom: f32,
    pub grid_font_size: Option<f32>,
    pub grid_monospace: bool,
    pub native_decorations: bool,
    pub number_locale_follow_system: bool,
}

impl Default for UserPrefs {
    fn default() -> Self {
        Self {
            theme_mode: "system".to_string(),
            locale: None,
            show_ribbon_hints: true,
            ui_zoom: 1.0,
            grid_font_size: None,
            grid_monospace: false,
            native_decorations: false,
            number_locale_follow_system: false,
        }
    }
}

impl UserPrefs {
    #[must_use]
    pub fn parsed_theme_mode(&self) -> ThemeMode {
        match self.theme_mode.trim().to_ascii_lowercase().as_str() {
            "light" | "claro" => ThemeMode::Light,
            "dark" | "escuro" => ThemeMode::Dark,
            _ => ThemeMode::System,
        }
    }

    pub fn set_theme_mode(&mut self, mode: ThemeMode) {
        self.theme_mode = match mode {
            ThemeMode::System => "system",
            ThemeMode::Light => "light",
            ThemeMode::Dark => "dark",
        }
        .to_string();
    }

    #[must_use]
    pub fn parsed_locale(&self) -> Option<Locale> {
        self.locale.as_deref().and_then(Locale::from_tag)
    }

    pub fn set_locale(&mut self, locale: Locale) {
        self.locale = Some(locale.code().to_string());
    }

    #[must_use]
    pub fn clamped_zoom(&self) -> f32 {
        if self.ui_zoom.is_finite() {
            self.ui_zoom.clamp(MIN_UI_ZOOM, MAX_UI_ZOOM)
        } else {
            1.0
        }
    }

    #[must_use]
    pub fn load() -> Self {
        let Some(path) = prefs_file_path() else {
            return Self::default();
        };
        let Ok(raw) = std::fs::read_to_string(&path) else {
            return Self::default();
        };
        let mut prefs: Self = serde_json::from_str(&raw).unwrap_or_default();
        prefs.ui_zoom = prefs.clamped_zoom();
        prefs
    }

    pub fn save(&self) {
        let Some(path) = prefs_file_path() else {
            return;
        };
        if let Some(parent) = path.parent() {
            if let Err(err) = std::fs::create_dir_all(parent) {
                tracing::warn!("Falha ao criar diretório de preferências: {err}");
                return;
            }
        }
        match serde_json::to_string_pretty(self) {
            Ok(json) => {
                if let Err(err) = std::fs::write(&path, json) {
                    tracing::warn!("Falha ao salvar preferências em {}: {err}", path.display());
                }
            }
            Err(err) => tracing::warn!("Falha ao serializar preferências: {err}"),
        }
    }
}

#[must_use]
pub fn prefs_file_path() -> Option<PathBuf> {
    config_base_dir().map(|d| d.join("nestor").join("prefs.json"))
}

#[cfg(target_os = "windows")]
fn config_base_dir() -> Option<PathBuf> {
    std::env::var_os("APPDATA")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

#[cfg(not(target_os = "windows"))]
fn config_base_dir() -> Option<PathBuf> {
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
        let trimmed = xdg.trim();
        if !trimmed.is_empty() {
            return Some(PathBuf::from(trimmed));
        }
    }
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(|h| PathBuf::from(h).join(".config"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefs_roundtrip_and_clamping() {
        let mut p = UserPrefs {
            theme_mode: "dark".into(),
            locale: Some("pt-BR".into()),
            show_ribbon_hints: false,
            ui_zoom: 1.8,
            grid_font_size: Some(13.0),
            grid_monospace: true,
            native_decorations: true,
            number_locale_follow_system: true,
        };
        assert_eq!(p.parsed_theme_mode(), ThemeMode::Dark);
        assert_eq!(p.parsed_locale(), Some(Locale::PtBr));
        assert_eq!(p.clamped_zoom(), MAX_UI_ZOOM);

        p.ui_zoom = 1.2;
        let json = serde_json::to_string(&p).unwrap();
        let restored: UserPrefs = serde_json::from_str(&json).unwrap();
        assert_eq!(restored, p);
    }

    #[test]
    fn prefs_partial_json_uses_defaults() {
        let p: UserPrefs = serde_json::from_str(r#"{"theme_mode":"light"}"#).unwrap();
        assert_eq!(p.parsed_theme_mode(), ThemeMode::Light);
        assert!(p.show_ribbon_hints);
        assert_eq!(p.ui_zoom, 1.0);
        assert!(!p.native_decorations);
        assert!(!p.grid_monospace);
        assert_eq!(p.grid_font_size, None);
    }
}
