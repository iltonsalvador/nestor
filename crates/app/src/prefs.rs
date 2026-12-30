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

//! Preferências do usuário (`settings.json`) e estado local de sessão (`state.json`),
//! armazenados nos diretórios padrão do sistema operacional com gravação atômica.
//!
//! Separa preferências explícitas do usuário (`XDG_CONFIG_HOME` / `APPDATA`) do estado
//! local transitório da máquina (`XDG_STATE_HOME` / `LOCALAPPDATA`: geometria de janela,
//! último diretório de diálogo e arquivos recentes), migrando `prefs.json` legado
//! automaticamente (`docs/05-persistencia-e-intercambio.md`).

use crate::theme::ThemeMode;
use nestor_core::{builtin_dashboard_palettes, ColorRgba, DashboardPalette, DateFormat};
use nestor_i18n::Locale;
use nestor_layout::{clamp_collapsed_block_width, COLLAPSED_BLOCK_WIDTH};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const SETTINGS_VERSION: u32 = 1;
pub const STATE_VERSION: u32 = 1;
pub const MAX_RECENT_FILES: usize = 10;
pub const MAX_RECENT_FONTS: usize = 8;

pub const DEFAULT_WINDOW_WIDTH: f32 = 1360.0;
pub const DEFAULT_WINDOW_HEIGHT: f32 = 820.0;
pub const MIN_WINDOW_WIDTH: f32 = 860.0;
pub const MIN_WINDOW_HEIGHT: f32 = 520.0;

pub const MIN_UI_ZOOM: f32 = 0.8;
pub const MAX_UI_ZOOM: f32 = 1.5;
pub const MIN_GRID_FONT_SIZE: f32 = 9.0;
pub const MAX_GRID_FONT_SIZE: f32 = 24.0;

pub const DEFAULT_QUICK_TEXT_COLOR: ColorRgba = ColorRgba::new(196, 43, 28, 255);
pub const DEFAULT_QUICK_FILL_COLOR: ColorRgba = ColorRgba::new(255, 244, 206, 255);

/// Diretórios padrão do aplicativo no sistema operacional.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppPaths {
    pub config_dir: PathBuf,
    pub state_dir: PathBuf,
}

impl AppPaths {
    #[must_use]
    pub fn detect() -> Option<Self> {
        #[cfg(target_os = "windows")]
        {
            let appdata = std::env::var_os("APPDATA").filter(|v| !v.is_empty());
            let local = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty());
            resolve_windows_paths(
                appdata.as_deref().and_then(|s| s.to_str()),
                local.as_deref().and_then(|s| s.to_str()),
            )
        }
        #[cfg(target_os = "macos")]
        {
            let home = std::env::var_os("HOME").filter(|v| !v.is_empty());
            resolve_macos_paths(home.as_deref().and_then(|s| s.to_str()))
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            let xdg_cfg = std::env::var_os("XDG_CONFIG_HOME");
            let xdg_state = std::env::var_os("XDG_STATE_HOME");
            let home = std::env::var_os("HOME");
            resolve_unix_xdg_paths(
                xdg_cfg.as_deref().and_then(|s| s.to_str()),
                xdg_state.as_deref().and_then(|s| s.to_str()),
                home.as_deref().and_then(|s| s.to_str()),
            )
        }
    }

    #[must_use]
    pub fn settings_file(&self) -> PathBuf {
        self.config_dir.join("settings.json")
    }

    #[must_use]
    pub fn legacy_prefs_file(&self) -> PathBuf {
        self.config_dir.join("prefs.json")
    }

    #[must_use]
    pub fn state_file(&self) -> PathBuf {
        self.state_dir.join("state.json")
    }
}

#[cfg(any(test, all(unix, not(target_os = "macos"))))]
fn is_unix_absolute(path: &str) -> bool {
    path.starts_with('/')
}

#[cfg(any(test, all(unix, not(target_os = "macos"))))]
fn resolve_unix_xdg_paths(
    xdg_config_home: Option<&str>,
    xdg_state_home: Option<&str>,
    home: Option<&str>,
) -> Option<AppPaths> {
    let home_path = home
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);

    let config_base = xdg_config_home
        .map(str::trim)
        .filter(|s| is_unix_absolute(s))
        .map(PathBuf::from)
        .or_else(|| home_path.as_ref().map(|h| h.join(".config")))?;

    let state_base = xdg_state_home
        .map(str::trim)
        .filter(|s| is_unix_absolute(s))
        .map(PathBuf::from)
        .or_else(|| home_path.as_ref().map(|h| h.join(".local").join("state")))?;

    Some(AppPaths {
        config_dir: config_base.join("nestor"),
        state_dir: state_base.join("nestor"),
    })
}

#[cfg(any(test, target_os = "windows"))]
#[allow(dead_code)]
fn resolve_windows_paths(appdata: Option<&str>, local_appdata: Option<&str>) -> Option<AppPaths> {
    let roaming = appdata
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);
    let local = local_appdata
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);

    let config_base = roaming.clone().or_else(|| local.clone())?;
    let state_base = local.or(roaming)?;
    Some(AppPaths {
        config_dir: config_base.join("nestor"),
        state_dir: state_base.join("nestor"),
    })
}

#[cfg(any(test, target_os = "macos"))]
#[allow(dead_code)]
fn resolve_macos_paths(home: Option<&str>) -> Option<AppPaths> {
    let home_path = home
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)?;
    let app_support = home_path
        .join("Library")
        .join("Application Support")
        .join("nestor");
    Some(AppPaths {
        config_dir: app_support.clone(),
        state_dir: app_support,
    })
}

/// Origem da fonte proporcional da interface (`system` padrão com fallback para `embedded`).
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FontSource {
    #[default]
    System,
    Embedded,
}

/// Preferências globais intencionais do usuário (`settings.json`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UserSettings {
    pub version: u32,
    pub theme_mode: String,
    pub locale: Option<String>,
    pub show_ribbon_hints: bool,
    pub ui_zoom: f32,
    pub grid_font_size: Option<f32>,
    pub grid_monospace: bool,
    pub font_source: FontSource,
    pub collapsed_block_width: f32,
    pub native_decorations: bool,
    pub number_locale_follow_system: bool,
    pub quick_text_color: ColorRgba,
    pub quick_fill_color: ColorRgba,
    pub quick_date_format: Option<DateFormat>,
    pub auto_backup_on_import: bool,
    pub backup_dir: Option<String>,
    pub dashboard_browser: nestor_dashboard::DashboardBrowserPref,
    /// Biblioteca pessoal de paletas de cores customizadas do usuário para dashboards (`D28A`).
    #[serde(default)]
    pub dashboard_palettes: Vec<DashboardPalette>,
}

/// Alias mantido para compatibilidade interna com o restante da camada `app`.
pub type UserPrefs = UserSettings;

impl Default for UserSettings {
    fn default() -> Self {
        Self {
            version: SETTINGS_VERSION,
            theme_mode: "system".to_string(),
            locale: None,
            show_ribbon_hints: true,
            ui_zoom: 1.0,
            grid_font_size: None,
            grid_monospace: false,
            font_source: FontSource::System,
            collapsed_block_width: COLLAPSED_BLOCK_WIDTH,
            native_decorations: false,
            number_locale_follow_system: false,
            quick_text_color: DEFAULT_QUICK_TEXT_COLOR,
            quick_fill_color: DEFAULT_QUICK_FILL_COLOR,
            quick_date_format: None,
            auto_backup_on_import: true,
            backup_dir: None,
            dashboard_browser: nestor_dashboard::DashboardBrowserPref::Auto,
            dashboard_palettes: Vec::new(),
        }
    }
}

impl UserSettings {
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

    pub fn sanitize(&mut self) {
        if self.version == 0 {
            self.version = SETTINGS_VERSION;
        }
        self.ui_zoom = self.clamped_zoom();
        self.grid_font_size = self
            .grid_font_size
            .filter(|v| v.is_finite())
            .map(|v| v.clamp(MIN_GRID_FONT_SIZE, MAX_GRID_FONT_SIZE));
        self.collapsed_block_width = clamp_collapsed_block_width(self.collapsed_block_width);
        let builtin_ids: std::collections::HashSet<String> = builtin_dashboard_palettes()
            .into_iter()
            .map(|p| p.id)
            .collect();
        let mut seen = std::collections::HashSet::new();
        let mut cleaned = Vec::new();
        for mut pal in std::mem::take(&mut self.dashboard_palettes) {
            if pal.builtin || builtin_ids.contains(&pal.id) {
                continue;
            }
            pal.builtin = false;
            if pal.validate_and_normalize().is_ok() && seen.insert(pal.id.clone()) {
                cleaned.push(pal);
                if cleaned.len() >= 100 {
                    break;
                }
            }
        }
        self.dashboard_palettes = cleaned;
    }

    /// Retorna todas as paletas disponíveis (embutidas + biblioteca pessoal do usuário).
    #[must_use]
    pub fn all_dashboard_palettes(&self) -> Vec<DashboardPalette> {
        let mut out = builtin_dashboard_palettes();
        out.extend(self.dashboard_palettes.iter().cloned());
        out
    }

    #[must_use]
    pub fn load() -> Self {
        let Some(paths) = AppPaths::detect() else {
            return Self::default();
        };
        Self::load_from(&paths)
    }

    #[must_use]
    pub fn load_from(paths: &AppPaths) -> Self {
        let settings_path = paths.settings_file();
        if settings_path.exists() {
            let mut settings: Self = read_json_resilient(&settings_path).unwrap_or_default();
            settings.sanitize();
            return settings;
        }

        let legacy_path = paths.legacy_prefs_file();
        if legacy_path.exists() {
            let mut migrated: Self = read_json_resilient(&legacy_path).unwrap_or_default();
            migrated.sanitize();
            if write_json_atomic(&settings_path, &migrated).is_ok() {
                if let Err(err) = std::fs::remove_file(&legacy_path) {
                    tracing::warn!(
                        "Preferências migradas para {}, mas não foi possível remover {}: {err}",
                        settings_path.display(),
                        legacy_path.display()
                    );
                } else {
                    tracing::info!(
                        "Preferências legadas migradas de {} para {}",
                        legacy_path.display(),
                        settings_path.display()
                    );
                }
            }
            return migrated;
        }

        Self::default()
    }

    pub fn save(&self) {
        let Some(paths) = AppPaths::detect() else {
            return;
        };
        self.save_to(&paths);
    }

    pub fn save_to(&self, paths: &AppPaths) {
        let settings_path = paths.settings_file();
        if let Some(disk_ver) = disk_file_has_newer_version(&settings_path, SETTINGS_VERSION) {
            tracing::warn!(
                "Arquivo de configurações em {} possui versão mais recente ({disk_ver} > {}); preservando sem sobrescrever.",
                settings_path.display(),
                SETTINGS_VERSION
            );
            return;
        }
        let mut copy = self.clone();
        copy.sanitize();
        if let Err(err) = write_json_atomic(&settings_path, &copy) {
            tracing::warn!(
                "Falha ao salvar configurações em {}: {err}",
                settings_path.display()
            );
        }
    }
}

/// Geometria e estado da janela principal persistidos localmente.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowGeometry {
    pub width: f32,
    pub height: f32,
    pub pos_x: Option<f32>,
    pub pos_y: Option<f32>,
    pub maximized: bool,
}

impl Default for WindowGeometry {
    fn default() -> Self {
        Self {
            width: DEFAULT_WINDOW_WIDTH,
            height: DEFAULT_WINDOW_HEIGHT,
            pos_x: None,
            pos_y: None,
            maximized: false,
        }
    }
}

impl WindowGeometry {
    pub fn sanitize(&mut self) {
        self.width = if self.width.is_finite() {
            self.width.clamp(MIN_WINDOW_WIDTH, 7680.0)
        } else {
            DEFAULT_WINDOW_WIDTH
        };
        self.height = if self.height.is_finite() {
            self.height.clamp(MIN_WINDOW_HEIGHT, 4320.0)
        } else {
            DEFAULT_WINDOW_HEIGHT
        };
        self.pos_x = self
            .pos_x
            .filter(|v| v.is_finite() && (-16000.0..=16000.0).contains(v));
        self.pos_y = self
            .pos_y
            .filter(|v| v.is_finite() && (-16000.0..=16000.0).contains(v));
    }
}

/// Estado local efêmero de sessão da interface (`state.json`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSessionState {
    pub version: u32,
    pub window: WindowGeometry,
    pub last_dialog_dir: Option<PathBuf>,
    pub recent_files: Vec<PathBuf>,
    #[serde(default)]
    pub recent_fonts: Vec<String>,
}

impl Default for AppSessionState {
    fn default() -> Self {
        Self {
            version: STATE_VERSION,
            window: WindowGeometry::default(),
            last_dialog_dir: None,
            recent_files: Vec::new(),
            recent_fonts: Vec::new(),
        }
    }
}

impl AppSessionState {
    pub fn sanitize(&mut self) {
        if self.version == 0 {
            self.version = STATE_VERSION;
        }
        self.window.sanitize();
        let mut deduped = Vec::with_capacity(self.recent_files.len().min(MAX_RECENT_FILES));
        for path in &self.recent_files {
            if !path.as_os_str().is_empty() && !deduped.contains(path) {
                deduped.push(path.clone());
                if deduped.len() >= MAX_RECENT_FILES {
                    break;
                }
            }
        }
        self.recent_files = deduped;
        let mut deduped_fonts = Vec::with_capacity(self.recent_fonts.len().min(MAX_RECENT_FONTS));
        for fam in &self.recent_fonts {
            let trimmed = fam.trim();
            if !trimmed.is_empty()
                && !deduped_fonts
                    .iter()
                    .any(|f: &String| f.eq_ignore_ascii_case(trimmed))
            {
                deduped_fonts.push(trimmed.to_owned());
                if deduped_fonts.len() >= MAX_RECENT_FONTS {
                    break;
                }
            }
        }
        self.recent_fonts = deduped_fonts;
    }

    #[must_use]
    pub fn load() -> Self {
        let Some(paths) = AppPaths::detect() else {
            return Self::default();
        };
        Self::load_from(&paths)
    }

    #[must_use]
    pub fn load_from(paths: &AppPaths) -> Self {
        let state_path = paths.state_file();
        let Some(mut state) = read_json_resilient::<Self>(&state_path) else {
            return Self::default();
        };
        state.sanitize();
        state
    }

    pub fn save(&self) {
        let Some(paths) = AppPaths::detect() else {
            return;
        };
        self.save_to(&paths);
    }

    pub fn save_to(&self, paths: &AppPaths) {
        let state_path = paths.state_file();
        if let Some(disk_ver) = disk_file_has_newer_version(&state_path, STATE_VERSION) {
            tracing::warn!(
                "Arquivo de estado em {} possui versão mais recente ({disk_ver} > {}); preservando sem sobrescrever.",
                state_path.display(),
                STATE_VERSION
            );
            return;
        }
        let mut copy = self.clone();
        copy.sanitize();
        if let Err(err) = write_json_atomic(&state_path, &copy) {
            tracing::warn!("Falha ao salvar estado em {}: {err}", state_path.display());
        }
    }

    pub fn record_recent_file(&mut self, path: &Path) {
        let normalized = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        self.recent_files.retain(|p| p != &normalized && p != path);
        self.recent_files.insert(0, normalized.clone());
        self.recent_files.truncate(MAX_RECENT_FILES);
        self.record_dialog_path(&normalized);
    }

    pub fn remove_recent_file(&mut self, path: &Path) {
        let canon = std::fs::canonicalize(path).ok();
        self.recent_files
            .retain(|p| p != path && canon.as_ref().is_none_or(|c| p != c));
    }

    pub fn clear_recent_files(&mut self) {
        self.recent_files.clear();
    }

    pub fn record_recent_font(&mut self, family: &str) {
        let trimmed = family.trim();
        if trimmed.is_empty() {
            return;
        }
        self.recent_fonts
            .retain(|f| !f.eq_ignore_ascii_case(trimmed));
        self.recent_fonts.insert(0, trimmed.to_owned());
        self.recent_fonts.truncate(MAX_RECENT_FONTS);
    }

    pub fn record_dialog_path(&mut self, path: &Path) {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            self.last_dialog_dir = Some(parent.to_path_buf());
        }
    }

    #[must_use]
    pub fn effective_dialog_dir(&self) -> Option<PathBuf> {
        self.last_dialog_dir
            .as_ref()
            .filter(|d| d.is_dir())
            .cloned()
    }
}

fn read_json_resilient<T>(path: &Path) -> Option<T>
where
    T: for<'de> Deserialize<'de> + Default,
{
    if !path.exists() {
        return None;
    }
    let raw = match std::fs::read_to_string(path) {
        Ok(s) => s,
        Err(err) => {
            tracing::warn!("Falha ao ler {}: {err}", path.display());
            return Some(T::default());
        }
    };
    match serde_json::from_str::<T>(&raw) {
        Ok(parsed) => Some(parsed),
        Err(err) => {
            tracing::warn!(
                "JSON inválido em {} ({err}); preservando backup .corrupt.bak e restaurando padrão.",
                path.display()
            );
            if let Some(name) = path.file_name() {
                let mut bak_name = name.to_os_string();
                bak_name.push(".corrupt.bak");
                let bak_path = path.with_file_name(bak_name);
                let _ = nestor_core::atomic_fs::replace_file_atomic(path, &bak_path);
            }
            Some(T::default())
        }
    }
}

fn write_json_atomic<T: Serialize>(path: &Path, value: &T) -> std::io::Result<()> {
    let Some(parent) = path.parent() else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "caminho sem diretório pai",
        ));
    };
    ensure_private_dir(parent)?;

    let mut json = serde_json::to_string_pretty(value)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
    json.push('\n');

    nestor_core::atomic_fs::write_bytes_atomic(path, json.as_bytes(), true)
}

fn disk_file_has_newer_version(path: &Path, current_version: u32) -> Option<u64> {
    let raw = std::fs::read_to_string(path).ok()?;
    let val: serde_json::Value = serde_json::from_str(&raw).ok()?;
    let disk_ver = val.get("version")?.as_u64()?;
    (disk_ver > u64::from(current_version)).then_some(disk_ver)
}

fn ensure_private_dir(dir: &Path) -> std::io::Result<()> {
    let existed = dir.exists();
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    if !existed {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    }
    #[cfg(not(unix))]
    let _ = existed;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use nestor_layout::{COLLAPSED_BLOCK_MAX_WIDTH, COLLAPSED_BLOCK_MIN_WIDTH};
    use std::sync::atomic::{AtomicU64, Ordering};

    fn unique_test_dir(tag: &str) -> PathBuf {
        static SEQ: AtomicU64 = AtomicU64::new(1);
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "nestor_prefs_test_{tag}_{}_{id}",
            std::process::id()
        ))
    }

    #[test]
    fn prefs_roundtrip_and_clamping() {
        let mut p = UserSettings {
            version: SETTINGS_VERSION,
            theme_mode: "dark".into(),
            locale: Some("pt-BR".into()),
            show_ribbon_hints: false,
            ui_zoom: 1.8,
            grid_font_size: Some(13.0),
            grid_monospace: true,
            collapsed_block_width: 52.0,
            native_decorations: true,
            number_locale_follow_system: true,
            quick_text_color: ColorRgba::new(10, 20, 30, 255),
            quick_fill_color: ColorRgba::new(240, 241, 242, 255),
            quick_date_format: Some(DateFormat::Iso),
            ..UserSettings::default()
        };
        assert_eq!(p.parsed_theme_mode(), ThemeMode::Dark);
        assert_eq!(p.parsed_locale(), Some(Locale::PtBr));
        assert_eq!(p.clamped_zoom(), MAX_UI_ZOOM);

        p.ui_zoom = 1.2;
        let json = serde_json::to_string(&p).unwrap();
        let restored: UserSettings = serde_json::from_str(&json).unwrap();
        assert_eq!(restored, p);

        let mut too_small = UserSettings {
            collapsed_block_width: 10.0,
            ..UserSettings::default()
        };
        too_small.sanitize();
        assert_eq!(too_small.collapsed_block_width, COLLAPSED_BLOCK_MIN_WIDTH);

        let mut too_big = UserSettings {
            collapsed_block_width: 200.0,
            ..UserSettings::default()
        };
        too_big.sanitize();
        assert_eq!(too_big.collapsed_block_width, COLLAPSED_BLOCK_MAX_WIDTH);
    }

    #[test]
    fn prefs_and_state_preserve_future_version_and_avoid_overwriting_newer_disk_file() {
        let root = unique_test_dir("future_ver");
        let paths = AppPaths {
            config_dir: root.join("config"),
            state_dir: root.join("state"),
        };
        std::fs::create_dir_all(&paths.config_dir).unwrap();
        std::fs::create_dir_all(&paths.state_dir).unwrap();

        let future_settings = r#"{"version": 99, "theme_mode": "dark", "future_flag": true}"#;
        let future_state = r#"{"version": 99, "maximized": true}"#;
        std::fs::write(paths.settings_file(), future_settings).unwrap();
        std::fs::write(paths.state_file(), future_state).unwrap();

        let loaded_s = UserSettings::load_from(&paths);
        assert_eq!(loaded_s.version, 99);
        let loaded_st = AppSessionState::load_from(&paths);
        assert_eq!(loaded_st.version, 99);

        UserSettings::default().save_to(&paths);
        AppSessionState::default().save_to(&paths);

        let disk_s = std::fs::read_to_string(paths.settings_file()).unwrap();
        let disk_st = std::fs::read_to_string(paths.state_file()).unwrap();
        assert!(disk_s.contains("\"version\": 99"));
        assert!(disk_st.contains("\"version\": 99"));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn prefs_partial_json_uses_defaults() {
        let p: UserSettings = serde_json::from_str(r#"{"theme_mode":"light"}"#).unwrap();
        assert_eq!(p.parsed_theme_mode(), ThemeMode::Light);
        assert!(p.show_ribbon_hints);
        assert_eq!(p.ui_zoom, 1.0);
        assert!(!p.native_decorations);
        assert!(!p.grid_monospace);
        assert_eq!(p.grid_font_size, None);
        assert_eq!(p.collapsed_block_width, COLLAPSED_BLOCK_WIDTH);
        assert_eq!(p.quick_text_color, DEFAULT_QUICK_TEXT_COLOR);
        assert_eq!(p.quick_fill_color, DEFAULT_QUICK_FILL_COLOR);
        assert_eq!(p.quick_date_format, None);
    }

    #[test]
    fn xdg_path_resolution_respects_absolute_env_and_rejects_relative() {
        let resolved = resolve_unix_xdg_paths(
            Some("/custom/cfg"),
            Some("/custom/state"),
            Some("/home/alice"),
        )
        .unwrap();
        assert_eq!(
            resolved.config_dir,
            PathBuf::from("/custom/cfg").join("nestor")
        );
        assert_eq!(
            resolved.state_dir,
            PathBuf::from("/custom/state").join("nestor")
        );

        let fallback = resolve_unix_xdg_paths(
            Some("relative/cfg"),
            Some("relative/state"),
            Some("/home/alice"),
        )
        .unwrap();
        assert_eq!(
            fallback.config_dir,
            PathBuf::from("/home/alice").join(".config").join("nestor")
        );
        assert_eq!(
            fallback.state_dir,
            PathBuf::from("/home/alice")
                .join(".local")
                .join("state")
                .join("nestor")
        );

        let win = resolve_windows_paths(
            Some(r"C:\Users\Alice\AppData\Roaming"),
            Some(r"C:\Users\Alice\AppData\Local"),
        )
        .unwrap();
        assert_eq!(
            win.config_dir,
            PathBuf::from(r"C:\Users\Alice\AppData\Roaming").join("nestor")
        );
        assert_eq!(
            win.state_dir,
            PathBuf::from(r"C:\Users\Alice\AppData\Local").join("nestor")
        );

        let mac = resolve_macos_paths(Some("/Users/alice")).unwrap();
        assert_eq!(
            mac.config_dir,
            PathBuf::from("/Users/alice")
                .join("Library")
                .join("Application Support")
                .join("nestor")
        );
        assert_eq!(mac.config_dir, mac.state_dir);
    }

    #[test]
    fn settings_atomic_save_load_and_legacy_prefs_migration() {
        let root = unique_test_dir("migrate");
        let paths = AppPaths {
            config_dir: root.join("config"),
            state_dir: root.join("state"),
        };
        std::fs::create_dir_all(&paths.config_dir).unwrap();
        std::fs::write(
            paths.legacy_prefs_file(),
            r#"{
                "theme_mode": "dark",
                "locale": "en",
                "show_ribbon_hints": false,
                "ui_zoom": 1.25,
                "native_decorations": false
            }"#,
        )
        .unwrap();

        let loaded = UserSettings::load_from(&paths);
        assert_eq!(loaded.version, SETTINGS_VERSION);
        assert_eq!(loaded.parsed_theme_mode(), ThemeMode::Dark);
        assert_eq!(loaded.parsed_locale(), Some(Locale::En));
        assert!(!loaded.show_ribbon_hints);
        assert!((loaded.ui_zoom - 1.25).abs() < f32::EPSILON);
        assert!(!loaded.native_decorations);

        assert!(paths.settings_file().exists());
        assert!(!paths.legacy_prefs_file().exists());

        let reloaded = UserSettings::load_from(&paths);
        assert_eq!(reloaded, loaded);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn corrupted_settings_creates_backup_and_returns_defaults() {
        let root = unique_test_dir("corrupt");
        let paths = AppPaths {
            config_dir: root.join("config"),
            state_dir: root.join("state"),
        };
        std::fs::create_dir_all(&paths.config_dir).unwrap();
        std::fs::write(paths.settings_file(), "{ broken json !!!").unwrap();

        let loaded = UserSettings::load_from(&paths);
        assert_eq!(loaded, UserSettings::default());
        assert!(!paths.settings_file().exists());
        assert!(paths.config_dir.join("settings.json.corrupt.bak").exists());

        // Segunda corrupção substitui o `.corrupt.bak` já existente sem falhar
        std::fs::write(paths.settings_file(), "{ broken twice !!!").unwrap();
        let loaded2 = UserSettings::load_from(&paths);
        assert_eq!(loaded2, UserSettings::default());
        assert_eq!(
            std::fs::read_to_string(paths.config_dir.join("settings.json.corrupt.bak")).unwrap(),
            "{ broken twice !!!"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn session_state_window_geometry_sanitization_recent_files_and_dialog_dir() {
        let root = unique_test_dir("state");
        let paths = AppPaths {
            config_dir: root.join("config"),
            state_dir: root.join("state"),
        };
        std::fs::create_dir_all(&root).unwrap();

        let mut st = AppSessionState {
            window: WindowGeometry {
                width: 300.0,
                height: 200.0,
                pos_x: Some(f32::NAN),
                pos_y: Some(120.0),
                maximized: true,
            },
            ..Default::default()
        };
        for idx in 0..12 {
            let p = root.join(format!("doc_{idx}.eda"));
            st.record_recent_file(&p);
        }
        st.save_to(&paths);

        let loaded = AppSessionState::load_from(&paths);
        assert_eq!(loaded.version, STATE_VERSION);
        assert_eq!(loaded.window.width, MIN_WINDOW_WIDTH);
        assert_eq!(loaded.window.height, MIN_WINDOW_HEIGHT);
        assert_eq!(loaded.window.pos_x, None);
        assert_eq!(loaded.window.pos_y, Some(120.0));
        assert!(loaded.window.maximized);
        assert_eq!(loaded.recent_files.len(), MAX_RECENT_FILES);
        assert_eq!(loaded.last_dialog_dir, Some(root.clone()));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn concurrent_write_json_atomic_does_not_collide_or_corrupt() {
        let root = unique_test_dir("concurrent");
        std::fs::create_dir_all(&root).unwrap();
        let target = root.join("settings.json");

        let handles: Vec<_> = (0..6)
            .map(|t| {
                let target_c = target.clone();
                std::thread::spawn(move || {
                    for iter in 0..25 {
                        let cfg = UserSettings {
                            ui_zoom: 1.0 + ((t * 25 + iter) as f32) * 0.001,
                            ..Default::default()
                        };
                        write_json_atomic(&target_c, &cfg).expect("concurrent atomic write ok");
                    }
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
        let raw = std::fs::read_to_string(&target).unwrap();
        let _: UserSettings = serde_json::from_str(&raw).expect("valid final json");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn font_source_pref_roundtrip_and_default_d11() {
        let def = UserSettings::default();
        assert_eq!(def.font_source, FontSource::System);

        // JSON legado sem `font_source` deve usar `system` por padrão.
        let legacy: UserSettings = serde_json::from_str(r#"{"version":1}"#).unwrap();
        assert_eq!(legacy.font_source, FontSource::System);

        let emb = UserSettings {
            font_source: FontSource::Embedded,
            ..Default::default()
        };
        let encoded = serde_json::to_string(&emb).unwrap();
        assert!(encoded.contains(r#""font_source":"embedded""#));
        let decoded: UserSettings = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded.font_source, FontSource::Embedded);
    }

    #[test]
    fn dashboard_palettes_settings_roundtrip_and_sanitize() {
        let root = unique_test_dir("palettes");
        let paths = AppPaths {
            config_dir: root.join("cfg"),
            state_dir: root.join("state"),
        };
        let mut custom = DashboardPalette::corporate();
        custom.id = "custom-team".into();
        custom.name = "Equipe Azul".into();
        custom.builtin = false;

        let mut cfg = UserSettings {
            dashboard_palettes: vec![
                DashboardPalette::default_nestor(), // embutida deve ser ignorada ao sanitizar
                custom.clone(),
                custom.clone(), // duplicada deve ser removida
            ],
            ..Default::default()
        };
        cfg.sanitize();
        assert_eq!(cfg.dashboard_palettes.len(), 1);
        assert_eq!(cfg.dashboard_palettes[0].id, "custom-team");

        cfg.save_to(&paths);
        let loaded = UserSettings::load_from(&paths);
        assert_eq!(loaded.dashboard_palettes, vec![custom]);
        let all = loaded.all_dashboard_palettes();
        assert_eq!(all.len(), builtin_dashboard_palettes().len() + 1);
        assert!(all.iter().any(|p| p.id == "custom-team"));

        let _ = std::fs::remove_dir_all(&root);
    }
}
