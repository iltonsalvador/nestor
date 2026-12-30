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

//! Descoberta e lançamento de navegador do sistema para o editor de dashboard.
//!
//! - **Windows (`Auto`):** Edge do sistema em modo `--app` com perfil separado em `%LOCALAPPDATA%`,
//!   fallback para outros navegadores Chromium-based, depois navegador padrão (`ShellExecuteW`).
//! - **Linux (`Auto`):** Chromium → Chrome → Edge → Brave (nativo, Flatpak e Snap) em modo `--app`
//!   com perfil separado compatível com o empacotamento; sem eles, `xdg-open`.
//! - Jamais invoca shell (`sh -c` / `cmd /C`): sempre `Command::new(program).args(...)`.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use thiserror::Error;

/// Preferência do navegador para o editor de dashboard persistida em `settings.json`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum DashboardBrowserPref {
    /// Padrão recomendado: Edge no Windows; Chromium → Chrome → Edge → Brave → `xdg-open` no Linux.
    #[default]
    Auto,
    /// Força o navegador padrão do sistema operacional (`xdg-open` no Linux, `ShellExecuteW` no Windows).
    SystemDefault,
    /// Navegador específico escolhido da lista detectada (ex.: `"brave"`, `"firefox"`, `"flatpak:com.brave.Browser"`).
    Detected { id: String },
    /// Executável informado manualmente pelo usuário.
    Custom {
        path: PathBuf,
        #[serde(default = "default_true")]
        app_mode: bool,
    },
}

const fn default_true() -> bool {
    true
}

/// Família do navegador detectado.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrowserFamily {
    Chromium,
    Chrome,
    Edge,
    Brave,
    Firefox,
    Custom,
}

impl BrowserFamily {
    #[must_use]
    pub const fn supports_app_mode(self) -> bool {
        matches!(
            self,
            Self::Chromium | Self::Chrome | Self::Edge | Self::Brave
        )
    }
}

/// Forma de empacotamento/instalação do navegador (determina o diretório gravável do perfil isolado).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrowserPackaging {
    Native,
    Flatpak,
    Snap,
    SystemDefault,
}

/// Navegador detectado na máquina.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DetectedBrowser {
    pub id: String,
    pub display_name: String,
    pub family: BrowserFamily,
    pub packaging: BrowserPackaging,
    pub executable: PathBuf,
    pub flatpak_app_id: Option<String>,
    pub snap_name: Option<String>,
    pub supports_app_mode: bool,
}

/// Plano concreto de invocação de um navegador (separado do spawn para testes determinísticos).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaunchPlan {
    pub label: String,
    pub packaging: BrowserPackaging,
    pub uses_app_mode: bool,
    pub program: PathBuf,
    pub args: Vec<String>,
    pub profile_dir: Option<PathBuf>,
}

/// Resultado de uma tentativa bem-sucedida de disparo do navegador.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BrowserLaunchOutcome {
    pub launched_label: String,
    pub uses_app_mode: bool,
    pub used_fallback_default: bool,
}

#[derive(Debug, Error)]
pub enum BrowserLaunchError {
    #[error("nenhum navegador disponível conseguiu abrir o endereço ({detail})")]
    AllAttemptsFailed { detail: String },
}

/// Contexto de plataforma injetável para testes determinísticos de planejamento.
#[derive(Clone, Debug)]
pub struct PlatformEnv {
    pub is_windows: bool,
    pub is_macos: bool,
    pub wayland_session: bool,
    pub host_sandboxed: bool,
    pub home_dir: Option<PathBuf>,
    pub state_dir: PathBuf,
}

impl PlatformEnv {
    #[must_use]
    pub fn current(state_dir: PathBuf) -> Self {
        let wayland_session = std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty())
            || std::env::var("XDG_SESSION_TYPE").is_ok_and(|v| v.eq_ignore_ascii_case("wayland"));
        let host_sandboxed = Path::new("/.flatpak-info").exists()
            || std::env::var_os("SNAP").is_some_and(|v| !v.is_empty());
        let home_dir = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .filter(|v| !v.is_empty())
            .map(PathBuf::from);
        Self {
            is_windows: cfg!(target_os = "windows"),
            is_macos: cfg!(target_os = "macos"),
            wayland_session,
            host_sandboxed,
            home_dir,
            state_dir,
        }
    }
}

/// Detecta navegadores instalados na máquina em ordem determinística.
#[must_use]
pub fn detect_available_browsers() -> Vec<DetectedBrowser> {
    #[cfg(target_os = "windows")]
    {
        detect_windows_browsers()
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        detect_linux_browsers()
    }
    #[cfg(target_os = "macos")]
    {
        Vec::new()
    }
}

/// Constrói a lista ordenada de planos de lançamento (primário + fallbacks) sem executar nada.
#[must_use]
pub fn build_launch_plans(
    pref: &DashboardBrowserPref,
    url: &str,
    detected: &[DetectedBrowser],
    env: &PlatformEnv,
) -> Vec<LaunchPlan> {
    let mut plans = Vec::new();

    if env.host_sandboxed && !env.is_windows && !env.is_macos {
        // Se o próprio Nestor rodar dentro de Flatpak/Snap, o portal XDG (`xdg-open`) é a via segura.
        plans.push(system_default_plan(url, env));
        return plans;
    }

    match pref {
        DashboardBrowserPref::Auto => {
            let ordered_families: &[BrowserFamily] = if env.is_windows {
                &[
                    BrowserFamily::Edge,
                    BrowserFamily::Chrome,
                    BrowserFamily::Brave,
                    BrowserFamily::Chromium,
                ]
            } else {
                // Linux: Chromium → Chrome → Edge → Brave
                &[
                    BrowserFamily::Chromium,
                    BrowserFamily::Chrome,
                    BrowserFamily::Edge,
                    BrowserFamily::Brave,
                ]
            };
            for &fam in ordered_families {
                for b in detected.iter().filter(|b| b.family == fam) {
                    plans.push(plan_for_detected(b, url, env));
                }
            }
            plans.push(system_default_plan(url, env));
        }
        DashboardBrowserPref::SystemDefault => {
            plans.push(system_default_plan(url, env));
        }
        DashboardBrowserPref::Detected { id } => {
            if let Some(b) = detected.iter().find(|b| b.id == *id) {
                plans.push(plan_for_detected(b, url, env));
            }
            plans.push(system_default_plan(url, env));
        }
        DashboardBrowserPref::Custom { path, app_mode } => {
            if !path.as_os_str().is_empty() {
                plans.push(plan_for_custom(path, *app_mode, url, env));
            }
            plans.push(system_default_plan(url, env));
        }
    }

    plans
}

/// Executa a sequência de lançamento planejada até a primeira tentativa bem-sucedida.
pub fn launch_dashboard_browser(
    pref: &DashboardBrowserPref,
    url: &str,
    state_dir: &Path,
) -> Result<BrowserLaunchOutcome, BrowserLaunchError> {
    let env = PlatformEnv::current(state_dir.to_path_buf());
    let detected = detect_available_browsers();
    let plans = build_launch_plans(pref, url, &detected, &env);
    let mut errors = Vec::new();

    for plan in plans {
        if let Some(profile_dir) = &plan.profile_dir {
            if let Err(err) = std::fs::create_dir_all(profile_dir) {
                tracing::warn!(
                    path = %profile_dir.display(),
                    "falha ao criar diretório de perfil do dashboard: {err}"
                );
                errors.push(format!("{} (perfil): {err}", plan.label));
                continue;
            }
        }

        let res = if plan.packaging == BrowserPackaging::SystemDefault && env.is_windows {
            open_system_default_browser(url)
        } else {
            spawn_detached(&plan.program, &plan.args)
        };

        match res {
            Ok(()) => {
                tracing::info!(
                    browser = %plan.label,
                    app_mode = plan.uses_app_mode,
                    packaging = ?plan.packaging,
                    "navegador do dashboard disparado"
                );
                return Ok(BrowserLaunchOutcome {
                    launched_label: plan.label,
                    uses_app_mode: plan.uses_app_mode,
                    used_fallback_default: plan.packaging == BrowserPackaging::SystemDefault,
                });
            }
            Err(err) => {
                tracing::warn!(browser = %plan.label, "falha ao lançar navegador: {err}");
                errors.push(format!("{}: {err}", plan.label));
            }
        }
    }

    Err(BrowserLaunchError::AllAttemptsFailed {
        detail: if errors.is_empty() {
            "nenhum navegador encontrado".to_string()
        } else {
            errors.join("; ")
        },
    })
}

/// Abre a URL diretamente no navegador padrão do sistema operacional (sem invocar shell).
pub fn open_system_default_browser(url: &str) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        open_url_windows_shell_execute(url)
    }
    #[cfg(target_os = "macos")]
    {
        spawn_detached(Path::new("open"), &[url.to_string()])
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        spawn_detached(Path::new("xdg-open"), &[url.to_string()])
    }
}

fn spawn_detached(program: &Path, args: &[String]) -> Result<(), String> {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    cmd.spawn()
        .map(|_| ())
        .map_err(|e| format!("{} ({e})", program.display()))
}

fn profile_dir_for_browser(browser: &DetectedBrowser, env: &PlatformEnv) -> Option<PathBuf> {
    if !browser.supports_app_mode {
        return None;
    }
    match browser.packaging {
        BrowserPackaging::Native => Some(
            env.state_dir
                .join("dashboard-profile")
                .join(sanitize_profile_slug(&browser.id)),
        ),
        BrowserPackaging::Flatpak => {
            let app_id = browser.flatpak_app_id.as_deref()?;
            let home = env.home_dir.as_ref()?;
            Some(
                home.join(".var")
                    .join("app")
                    .join(app_id)
                    .join("data")
                    .join("nestor-dashboard-profile"),
            )
        }
        BrowserPackaging::Snap => {
            let snap_name = browser.snap_name.as_deref()?;
            let home = env.home_dir.as_ref()?;
            Some(
                home.join("snap")
                    .join(snap_name)
                    .join("common")
                    .join("nestor-dashboard-profile"),
            )
        }
        BrowserPackaging::SystemDefault => None,
    }
}

fn chromium_app_args(url: &str, profile_dir: Option<&Path>, env: &PlatformEnv) -> Vec<String> {
    let mut args = vec![format!("--app={url}")];
    if let Some(dir) = profile_dir {
        args.push(format!("--user-data-dir={}", dir.to_string_lossy()));
    }
    args.push("--no-first-run".to_string());
    args.push("--no-default-browser-check".to_string());
    args.push("--disable-sync".to_string());
    args.push("--disable-extensions".to_string());
    if !env.is_windows && !env.is_macos {
        // Evita prompt de KWallet / gnome-keyring em perfil isolado efêmero no Linux.
        args.push("--password-store=basic".to_string());
        if env.wayland_session {
            args.push("--ozone-platform-hint=auto".to_string());
        }
    }
    args
}

fn plan_for_detected(browser: &DetectedBrowser, url: &str, env: &PlatformEnv) -> LaunchPlan {
    let profile_dir = profile_dir_for_browser(browser, env);
    let mut args = Vec::new();
    let program = if browser.packaging == BrowserPackaging::Flatpak {
        if let Some(app_id) = &browser.flatpak_app_id {
            args.push("run".to_string());
            args.push(app_id.clone());
        }
        browser.executable.clone()
    } else {
        browser.executable.clone()
    };

    if browser.supports_app_mode {
        args.extend(chromium_app_args(url, profile_dir.as_deref(), env));
    } else if browser.family == BrowserFamily::Firefox {
        args.push("--new-window".to_string());
        args.push(url.to_string());
    } else {
        args.push(url.to_string());
    }

    LaunchPlan {
        label: browser.display_name.clone(),
        packaging: browser.packaging,
        uses_app_mode: browser.supports_app_mode,
        program,
        args,
        profile_dir,
    }
}

fn plan_for_custom(path: &Path, app_mode: bool, url: &str, env: &PlatformEnv) -> LaunchPlan {
    let is_snap = path.to_string_lossy().contains("/snap/");
    let profile_dir = if app_mode {
        if is_snap {
            let snap_name = path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("browser");
            env.home_dir.as_ref().map(|h| {
                h.join("snap")
                    .join(snap_name)
                    .join("common")
                    .join("nestor-dashboard-profile")
            })
        } else {
            Some(env.state_dir.join("dashboard-profile").join("custom"))
        }
    } else {
        None
    };

    let args = if app_mode {
        chromium_app_args(url, profile_dir.as_deref(), env)
    } else {
        vec![url.to_string()]
    };

    let label = path
        .file_name()
        .and_then(|s| s.to_str())
        .map(str::to_string)
        .unwrap_or_else(|| path.display().to_string());

    LaunchPlan {
        label,
        packaging: if is_snap {
            BrowserPackaging::Snap
        } else {
            BrowserPackaging::Native
        },
        uses_app_mode: app_mode,
        program: path.to_path_buf(),
        args,
        profile_dir,
    }
}

fn system_default_plan(url: &str, env: &PlatformEnv) -> LaunchPlan {
    let (program, args, label) = if env.is_windows {
        (
            PathBuf::from("ShellExecuteW"),
            vec![url.to_string()],
            "Navegador padrão (Windows)".to_string(),
        )
    } else if env.is_macos {
        (
            PathBuf::from("open"),
            vec![url.to_string()],
            "Navegador padrão (macOS)".to_string(),
        )
    } else {
        (
            PathBuf::from("xdg-open"),
            vec![url.to_string()],
            "Navegador padrão (xdg-open)".to_string(),
        )
    };
    LaunchPlan {
        label,
        packaging: BrowserPackaging::SystemDefault,
        uses_app_mode: false,
        program,
        args,
        profile_dir: None,
    }
}

fn sanitize_profile_slug(raw: &str) -> String {
    let slug: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    if slug.is_empty() {
        "browser".to_string()
    } else {
        slug
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
fn find_in_path(binary: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let cand = dir.join(binary);
        if is_executable_file(&cand) {
            return Some(cand);
        }
    }
    None
}

#[cfg(all(unix, not(target_os = "macos")))]
fn is_executable_file(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path)
        .map(|m| m.is_file() && (m.permissions().mode() & 0o111) != 0)
        .unwrap_or(false)
}

#[cfg(all(unix, not(target_os = "macos")))]
fn is_snap_binary(path: &Path) -> bool {
    if path.starts_with("/snap/") {
        return true;
    }
    std::fs::canonicalize(path)
        .map(|canon| canon.starts_with("/snap/") || canon.to_string_lossy().contains("/snapd/"))
        .unwrap_or(false)
}

#[cfg(all(unix, not(target_os = "macos")))]
fn detect_installed_flatpak_apps() -> std::collections::HashSet<String> {
    let mut apps = std::collections::HashSet::new();
    let Some(flatpak_bin) = find_in_path("flatpak") else {
        return apps;
    };
    // Verifica primeiro diretórios de exports (custo zero sem subprocesso) e complementa se necessário.
    let mut export_dirs = vec![PathBuf::from("/var/lib/flatpak/exports/bin")];
    if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
        export_dirs.push(
            PathBuf::from(home)
                .join(".local")
                .join("share")
                .join("flatpak")
                .join("exports")
                .join("bin"),
        );
    }
    let mut found_dir = false;
    for dir in export_dirs {
        if let Ok(entries) = std::fs::read_dir(&dir) {
            found_dir = true;
            for entry in entries.flatten() {
                if let Some(name) = entry.file_name().to_str() {
                    apps.insert(name.to_string());
                }
            }
        }
    }
    if !found_dir {
        if let Ok(out) = Command::new(flatpak_bin)
            .args(["list", "--app", "--columns=application"])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
        {
            if out.status.success() {
                for line in String::from_utf8_lossy(&out.stdout).lines() {
                    let trimmed = line.trim();
                    if !trimmed.is_empty() {
                        apps.insert(trimmed.to_string());
                    }
                }
            }
        }
    }
    apps
}

#[cfg(all(unix, not(target_os = "macos")))]
fn detect_linux_browsers() -> Vec<DetectedBrowser> {
    struct LinuxSpec {
        id: &'static str,
        display_name: &'static str,
        family: BrowserFamily,
        bins: &'static [&'static str],
        flatpak_id: Option<&'static str>,
        snap_name: Option<&'static str>,
    }

    const SPECS: &[LinuxSpec] = &[
        LinuxSpec {
            id: "chromium",
            display_name: "Chromium",
            family: BrowserFamily::Chromium,
            bins: &["chromium", "chromium-browser"],
            flatpak_id: Some("org.chromium.Chromium"),
            snap_name: Some("chromium"),
        },
        LinuxSpec {
            id: "chrome",
            display_name: "Google Chrome",
            family: BrowserFamily::Chrome,
            bins: &["google-chrome", "google-chrome-stable"],
            flatpak_id: Some("com.google.Chrome"),
            snap_name: None,
        },
        LinuxSpec {
            id: "edge",
            display_name: "Microsoft Edge",
            family: BrowserFamily::Edge,
            bins: &["microsoft-edge", "microsoft-edge-stable"],
            flatpak_id: Some("com.microsoft.Edge"),
            snap_name: None,
        },
        LinuxSpec {
            id: "brave",
            display_name: "Brave",
            family: BrowserFamily::Brave,
            bins: &["brave", "brave-browser", "brave-browser-stable"],
            flatpak_id: Some("com.brave.Browser"),
            snap_name: Some("brave"),
        },
        LinuxSpec {
            id: "firefox",
            display_name: "Firefox",
            family: BrowserFamily::Firefox,
            bins: &["firefox"],
            flatpak_id: Some("org.mozilla.firefox"),
            snap_name: Some("firefox"),
        },
    ];

    let mut out = Vec::new();
    let flatpak_bin = find_in_path("flatpak");
    let flatpak_apps = if flatpak_bin.is_some() {
        detect_installed_flatpak_apps()
    } else {
        std::collections::HashSet::new()
    };

    for spec in SPECS {
        let mut found_native_or_snap = false;
        for &bin in spec.bins {
            if let Some(path) = find_in_path(bin) {
                let is_snap = is_snap_binary(&path);
                let packaging = if is_snap {
                    BrowserPackaging::Snap
                } else {
                    BrowserPackaging::Native
                };
                let id = if is_snap {
                    format!("snap:{}", spec.id)
                } else {
                    spec.id.to_string()
                };
                let display_name = if is_snap {
                    format!("{} (Snap)", spec.display_name)
                } else {
                    spec.display_name.to_string()
                };
                out.push(DetectedBrowser {
                    id,
                    display_name,
                    family: spec.family,
                    packaging,
                    executable: path,
                    flatpak_app_id: None,
                    snap_name: is_snap.then(|| spec.snap_name.unwrap_or(spec.id).to_string()),
                    supports_app_mode: spec.family.supports_app_mode(),
                });
                found_native_or_snap = true;
                break;
            }
        }

        if let (Some(fp_bin), Some(app_id)) = (&flatpak_bin, spec.flatpak_id) {
            if flatpak_apps.contains(app_id) {
                out.push(DetectedBrowser {
                    id: format!("flatpak:{app_id}"),
                    display_name: format!("{} (Flatpak)", spec.display_name),
                    family: spec.family,
                    packaging: BrowserPackaging::Flatpak,
                    executable: fp_bin.clone(),
                    flatpak_app_id: Some(app_id.to_string()),
                    snap_name: None,
                    supports_app_mode: spec.family.supports_app_mode(),
                });
            }
        }

        if !found_native_or_snap {
            if let Some(snap_name) = spec.snap_name {
                let snap_path = PathBuf::from("/snap/bin").join(snap_name);
                if is_executable_file(&snap_path) {
                    out.push(DetectedBrowser {
                        id: format!("snap:{snap_name}"),
                        display_name: format!("{} (Snap)", spec.display_name),
                        family: spec.family,
                        packaging: BrowserPackaging::Snap,
                        executable: snap_path,
                        flatpak_app_id: None,
                        snap_name: Some(snap_name.to_string()),
                        supports_app_mode: spec.family.supports_app_mode(),
                    });
                }
            }
        }
    }

    out
}

#[cfg(target_os = "windows")]
fn find_windows_app_path(exe_name: &str) -> Option<PathBuf> {
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE,
        KEY_READ, REG_EXPAND_SZ, REG_SZ,
    };

    let subkey: Vec<u16> =
        format!("SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\App Paths\\{exe_name}\0")
            .encode_utf16()
            .collect();

    for root in [HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER] {
        let mut hkey: HKEY = std::ptr::null_mut();
        // SAFETY: `subkey` is NUL-terminated UTF-16 and `hkey` is closed if open succeeds.
        let status = unsafe { RegOpenKeyExW(root, subkey.as_ptr(), 0, KEY_READ, &mut hkey) };
        if status != 0 {
            continue;
        }
        let mut kind: u32 = 0;
        let mut buf_bytes: u32 = 0;
        // SAFETY: Querying required buffer size for default value (NULL name).
        let q1 = unsafe {
            RegQueryValueExW(
                hkey,
                std::ptr::null(),
                std::ptr::null(),
                &mut kind,
                std::ptr::null_mut(),
                &mut buf_bytes,
            )
        };
        if q1 == 0 && (kind == REG_SZ || kind == REG_EXPAND_SZ) && buf_bytes >= 2 {
            let mut wide = vec![0u16; (buf_bytes as usize).div_ceil(2)];
            let q2 = unsafe {
                RegQueryValueExW(
                    hkey,
                    std::ptr::null(),
                    std::ptr::null(),
                    &mut kind,
                    wide.as_mut_ptr().cast::<u8>(),
                    &mut buf_bytes,
                )
            };
            unsafe { RegCloseKey(hkey) };
            if q2 == 0 {
                let len = wide.iter().position(|&c| c == 0).unwrap_or(wide.len());
                let raw = String::from_utf16_lossy(&wide[..len]);
                let cleaned = raw.trim().trim_matches('"');
                let p = PathBuf::from(cleaned);
                if p.is_file() {
                    return Some(p);
                }
            }
        } else {
            unsafe { RegCloseKey(hkey) };
        }
    }
    None
}

#[cfg(target_os = "windows")]
fn find_windows_browser(exe_name: &str, relative_candidates: &[&str]) -> Option<PathBuf> {
    if let Some(p) = find_windows_app_path(exe_name) {
        return Some(p);
    }
    let bases = [
        std::env::var_os("ProgramFiles(x86)"),
        std::env::var_os("ProgramFiles"),
        std::env::var_os("LOCALAPPDATA"),
    ];
    for base in bases.into_iter().flatten() {
        let base_path = PathBuf::from(base);
        for rel in relative_candidates {
            let cand = base_path.join(rel);
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let cand = dir.join(exe_name);
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    None
}

#[cfg(target_os = "windows")]
fn detect_windows_browsers() -> Vec<DetectedBrowser> {
    let mut out = Vec::new();
    let specs: &[(&str, &str, BrowserFamily, &str, &[&str])] = &[
        (
            "edge",
            "Microsoft Edge",
            BrowserFamily::Edge,
            "msedge.exe",
            &["Microsoft\\Edge\\Application\\msedge.exe"],
        ),
        (
            "chrome",
            "Google Chrome",
            BrowserFamily::Chrome,
            "chrome.exe",
            &["Google\\Chrome\\Application\\chrome.exe"],
        ),
        (
            "brave",
            "Brave",
            BrowserFamily::Brave,
            "brave.exe",
            &["BraveSoftware\\Brave-Browser\\Application\\brave.exe"],
        ),
        (
            "firefox",
            "Firefox",
            BrowserFamily::Firefox,
            "firefox.exe",
            &["Mozilla Firefox\\firefox.exe"],
        ),
    ];

    for &(id, name, family, exe, rels) in specs {
        if let Some(path) = find_windows_browser(exe, rels) {
            out.push(DetectedBrowser {
                id: id.to_string(),
                display_name: name.to_string(),
                family,
                packaging: BrowserPackaging::Native,
                executable: path,
                flatpak_app_id: None,
                snap_name: None,
                supports_app_mode: family.supports_app_mode(),
            });
        }
    }
    out
}

#[cfg(target_os = "windows")]
fn open_url_windows_shell_execute(url: &str) -> Result<(), String> {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    let verb: Vec<u16> = "open\0".encode_utf16().collect();
    let file: Vec<u16> = format!("{url}\0").encode_utf16().collect();
    // SAFETY: NUL-terminated UTF-16 strings passed to Win32 ShellExecuteW.
    let res = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    } as isize;
    if res > 32 {
        Ok(())
    } else {
        Err(format!("ShellExecuteW falhou (código {res})"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn linux_env(wayland: bool, sandboxed: bool) -> PlatformEnv {
        PlatformEnv {
            is_windows: false,
            is_macos: false,
            wayland_session: wayland,
            host_sandboxed: sandboxed,
            home_dir: Some(PathBuf::from("/home/tester")),
            state_dir: PathBuf::from("/home/tester/.local/state/nestor"),
        }
    }

    fn windows_env() -> PlatformEnv {
        PlatformEnv {
            is_windows: true,
            is_macos: false,
            wayland_session: false,
            host_sandboxed: false,
            home_dir: Some(PathBuf::from("C:\\Users\\tester")),
            state_dir: PathBuf::from("C:\\Users\\tester\\AppData\\Local\\nestor"),
        }
    }

    #[test]
    fn linux_auto_prefers_chromium_chrome_edge_brave_then_xdg_open() {
        let detected = vec![
            DetectedBrowser {
                id: "firefox".into(),
                display_name: "Firefox".into(),
                family: BrowserFamily::Firefox,
                packaging: BrowserPackaging::Native,
                executable: PathBuf::from("/usr/bin/firefox"),
                flatpak_app_id: None,
                snap_name: None,
                supports_app_mode: false,
            },
            DetectedBrowser {
                id: "brave".into(),
                display_name: "Brave".into(),
                family: BrowserFamily::Brave,
                packaging: BrowserPackaging::Native,
                executable: PathBuf::from("/usr/bin/brave"),
                flatpak_app_id: None,
                snap_name: None,
                supports_app_mode: true,
            },
            DetectedBrowser {
                id: "chromium".into(),
                display_name: "Chromium".into(),
                family: BrowserFamily::Chromium,
                packaging: BrowserPackaging::Native,
                executable: PathBuf::from("/usr/bin/chromium"),
                flatpak_app_id: None,
                snap_name: None,
                supports_app_mode: true,
            },
        ];

        let plans = build_launch_plans(
            &DashboardBrowserPref::Auto,
            "http://127.0.0.1:43210/#bootstrap=abc",
            &detected,
            &linux_env(true, false),
        );
        assert_eq!(plans.len(), 3);
        assert_eq!(plans[0].label, "Chromium");
        assert!(plans[0].uses_app_mode);
        assert!(plans[0]
            .args
            .contains(&"--app=http://127.0.0.1:43210/#bootstrap=abc".to_string()));
        assert!(plans[0]
            .args
            .contains(&"--password-store=basic".to_string()));
        assert!(plans[0]
            .args
            .contains(&"--ozone-platform-hint=auto".to_string()));
        assert_eq!(plans[1].label, "Brave");
        assert_eq!(plans[2].program, PathBuf::from("xdg-open"));
    }

    #[test]
    fn linux_without_chromium_family_falls_back_directly_to_xdg_open() {
        let detected = vec![DetectedBrowser {
            id: "firefox".into(),
            display_name: "Firefox".into(),
            family: BrowserFamily::Firefox,
            packaging: BrowserPackaging::Native,
            executable: PathBuf::from("/usr/bin/firefox"),
            flatpak_app_id: None,
            snap_name: None,
            supports_app_mode: false,
        }];
        let plans = build_launch_plans(
            &DashboardBrowserPref::Auto,
            "http://127.0.0.1:43210/#bootstrap=abc",
            &detected,
            &linux_env(true, false),
        );
        assert_eq!(plans.len(), 1);
        assert_eq!(plans[0].program, PathBuf::from("xdg-open"));
        assert!(!plans[0].uses_app_mode);
    }

    #[test]
    fn flatpak_and_snap_use_sandbox_writable_profile_dirs() {
        let detected = vec![
            DetectedBrowser {
                id: "flatpak:com.brave.Browser".into(),
                display_name: "Brave (Flatpak)".into(),
                family: BrowserFamily::Brave,
                packaging: BrowserPackaging::Flatpak,
                executable: PathBuf::from("/usr/bin/flatpak"),
                flatpak_app_id: Some("com.brave.Browser".into()),
                snap_name: None,
                supports_app_mode: true,
            },
            DetectedBrowser {
                id: "snap:chromium".into(),
                display_name: "Chromium (Snap)".into(),
                family: BrowserFamily::Chromium,
                packaging: BrowserPackaging::Snap,
                executable: PathBuf::from("/snap/bin/chromium"),
                flatpak_app_id: None,
                snap_name: Some("chromium".into()),
                supports_app_mode: true,
            },
        ];

        let plans = build_launch_plans(
            &DashboardBrowserPref::Auto,
            "http://127.0.0.1:50000/#bootstrap=xyz",
            &detected,
            &linux_env(false, false),
        );
        // Chromium vem antes de Brave na prioridade Linux.
        assert_eq!(
            plans[0].profile_dir,
            Some(PathBuf::from(
                "/home/tester/snap/chromium/common/nestor-dashboard-profile"
            ))
        );
        assert_eq!(
            plans[1].profile_dir,
            Some(PathBuf::from(
                "/home/tester/.var/app/com.brave.Browser/data/nestor-dashboard-profile"
            ))
        );
        assert_eq!(plans[1].args[0], "run");
        assert_eq!(plans[1].args[1], "com.brave.Browser");
    }

    #[test]
    fn windows_auto_prefers_edge_in_app_mode_with_isolated_profile() {
        let detected = vec![
            DetectedBrowser {
                id: "chrome".into(),
                display_name: "Google Chrome".into(),
                family: BrowserFamily::Chrome,
                packaging: BrowserPackaging::Native,
                executable: PathBuf::from(
                    "C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe",
                ),
                flatpak_app_id: None,
                snap_name: None,
                supports_app_mode: true,
            },
            DetectedBrowser {
                id: "edge".into(),
                display_name: "Microsoft Edge".into(),
                family: BrowserFamily::Edge,
                packaging: BrowserPackaging::Native,
                executable: PathBuf::from(
                    "C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe",
                ),
                flatpak_app_id: None,
                snap_name: None,
                supports_app_mode: true,
            },
        ];

        let plans = build_launch_plans(
            &DashboardBrowserPref::Auto,
            "http://127.0.0.1:51234/#bootstrap=tok",
            &detected,
            &windows_env(),
        );
        assert_eq!(plans[0].label, "Microsoft Edge");
        assert!(plans[0].uses_app_mode);
        assert!(plans[0]
            .args
            .iter()
            .any(|a| a.starts_with("--user-data-dir=") && a.contains("dashboard-profile")));
        assert!(!plans[0]
            .args
            .contains(&"--password-store=basic".to_string()));
        assert_eq!(plans[1].label, "Google Chrome");
        assert_eq!(plans[2].packaging, BrowserPackaging::SystemDefault);
    }

    #[test]
    fn browser_pref_roundtrips_json_and_defaults_to_auto() {
        let empty_json = "{}";
        #[derive(Deserialize)]
        struct Wrapper {
            #[serde(default)]
            dashboard_browser: DashboardBrowserPref,
        }
        let w: Wrapper = serde_json::from_str(empty_json).unwrap();
        assert_eq!(w.dashboard_browser, DashboardBrowserPref::Auto);

        let custom = DashboardBrowserPref::Custom {
            path: PathBuf::from("/usr/bin/brave"),
            app_mode: true,
        };
        let s = serde_json::to_string(&custom).unwrap();
        let parsed: DashboardBrowserPref = serde_json::from_str(&s).unwrap();
        assert_eq!(parsed, custom);
    }
}
