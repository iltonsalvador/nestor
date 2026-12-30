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

//! Script de build para embutir metadados da aplicação e licenças a partir de `Cargo.lock`.
//!
//! Também inclui `src/app_icon.rs` em builds `windows-msvc` para gerar o recurso
//! `.res` (`RT_ICON` / `RT_GROUP_ICON`) vinculado diretamente ao executável `nestor.exe`.

use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

#[allow(dead_code)]
mod app_icon {
    include!("src/app_icon.rs");
}

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap_or_default());
    let workspace_root = manifest_dir
        .parent()
        .and_then(|p| p.parent())
        .unwrap_or(&manifest_dir)
        .to_path_buf();
    let lock_path = workspace_root.join("Cargo.lock");
    println!("cargo:rerun-if-changed={}", lock_path.display());
    println!(
        "cargo:rerun-if-changed={}",
        manifest_dir.join("Cargo.toml").display()
    );
    println!(
        "cargo:rerun-if-changed={}",
        workspace_root.join("Cargo.toml").display()
    );
    println!(
        "cargo:rerun-if-changed={}",
        manifest_dir.join("assets").join("fonts").display()
    );
    let git_head = workspace_root.join(".git").join("HEAD");
    if git_head.exists() {
        println!("cargo:rerun-if-changed={}", git_head.display());
    }
    let app_icon_path = manifest_dir.join("src").join("app_icon.rs");
    println!("cargo:rerun-if-changed={}", app_icon_path.display());
    let vendor_manifest_path = workspace_root
        .join("crates")
        .join("dashboard")
        .join("assets")
        .join("vendor")
        .join("echarts.manifest.json");
    let third_party_notices_path = workspace_root.join("THIRD_PARTY_NOTICES");
    println!("cargo:rerun-if-changed={}", vendor_manifest_path.display());
    println!(
        "cargo:rerun-if-changed={}",
        third_party_notices_path.display()
    );

    let commit = git_short_commit(&workspace_root);
    let build_date = resolve_build_date();
    let crates = parse_cargo_lock_third_party(&lock_path);

    let registry_roots = collect_cargo_registry_roots();
    let mut enriched = Vec::with_capacity(crates.len());
    let mut notices = String::new();

    for (name, version) in crates {
        let (license, notice_text) =
            find_crate_license_and_notice(&registry_roots, &name, &version);
        enriched.push((name.clone(), version.clone(), license));
        if let Some(txt) = notice_text {
            notices.push_str("============================================================\n");
            notices.push_str(&format!("{name} v{version}\n"));
            notices.push_str("============================================================\n");
            notices.push_str(&txt);
            if !txt.ends_with('\n') {
                notices.push('\n');
            }
            notices.push('\n');
        }
    }

    if let Ok(manifest_txt) = fs::read_to_string(&vendor_manifest_path) {
        let ver = extract_json_string(&manifest_txt, "version").unwrap_or_else(|| "6.1.0".into());
        let lic =
            extract_json_string(&manifest_txt, "license").unwrap_or_else(|| "Apache-2.0".into());
        enriched.push(("apache-echarts (frontend)".to_string(), ver, Some(lic)));
    }
    if let Ok(extra_notices) = fs::read_to_string(&third_party_notices_path) {
        notices.push_str(&extra_notices);
        if !extra_notices.ends_with('\n') {
            notices.push('\n');
        }
    }

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let dest = out_dir.join("about_generated.rs");

    let mut code = String::new();
    code.push_str("#[allow(dead_code)]\n");
    code.push_str("pub enum CrateLicense {\n");
    code.push_str("    Spdx(&'static str),\n");
    code.push_str("    SeeRepo,\n");
    code.push_str("    SeeCargoToml,\n");
    code.push_str("}\n");
    code.push_str(&format!(
        "pub const BUILD_DATE: &str = {};\n",
        rust_str(&build_date)
    ));
    code.push_str(&format!(
        "pub const GIT_COMMIT: &str = {};\n",
        rust_str(&commit)
    ));
    code.push_str("pub const THIRD_PARTY_CRATES: &[(&str, &str, CrateLicense)] = &[\n");
    for (name, ver, lic) in &enriched {
        let lic_expr = match lic {
            Some(s) => format!("CrateLicense::Spdx({})", rust_str(s)),
            None if enriched_from_cache(&registry_roots, name, ver) => {
                "CrateLicense::SeeRepo".to_string()
            }
            None => "CrateLicense::SeeCargoToml".to_string(),
        };
        code.push_str(&format!(
            "    ({}, {}, {}),\n",
            rust_str(name),
            rust_str(ver),
            lic_expr
        ));
    }
    code.push_str("];\n");
    code.push_str(&format!(
        "pub const THIRD_PARTY_NOTICES: &str = {};\n",
        rust_str(&notices)
    ));

    fs::write(dest, code).expect("falha ao gravar about_generated.rs");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc")
    {
        let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR não definido"));
        let res_path = out_dir.join("nestor.res");
        let res_bytes = app_icon::encode_win32_icon_res(&[16, 24, 32, 48, 64, 256]);
        fs::write(&res_path, res_bytes).expect("falha ao gravar nestor.res");
        println!("cargo:rustc-link-arg-bin=nestor={}", res_path.display());
    }
}

fn rust_str(s: &str) -> String {
    serde_json_escape(s)
}

fn extract_json_string(json: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\"");
    let pos = json.find(&needle)?;
    let rest = &json[pos + needle.len()..];
    let colon = rest.find(':')?;
    let after = rest[colon + 1..].trim_start();
    let after = after.strip_prefix('"')?;
    let end = after.find('"')?;
    Some(after[..end].to_string())
}

fn serde_json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{{{:04x}}}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn git_short_commit(root: &Path) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["rev-parse", "--short", "HEAD"])
        .output();
    if let Ok(o) = out {
        if o.status.success() {
            let s = String::from_utf8_lossy(&o.stdout).trim().to_string();
            if !s.is_empty() {
                return s;
            }
        }
    }
    "local".to_string()
}

fn resolve_build_date() -> String {
    println!("cargo:rerun-if-env-changed=SOURCE_DATE_EPOCH");
    let secs = env::var("SOURCE_DATE_EPOCH")
        .ok()
        .and_then(|v| v.trim().parse::<i64>().ok())
        .or_else(|| {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .ok()
                .map(|d| d.as_secs() as i64)
        });
    if let Some(secs) = secs {
        let days = secs.div_euclid(86_400);
        let (y, m, d) = civil_from_days(days);
        return format!("{y:04}-{m:02}-{d:02}");
    }
    "unknown".to_string()
}

/// Howard Hinnant's civil-from-days algorithm (UTC `YYYY-MM-DD`).
fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    let y = y + i64::from(m <= 2);
    (y, m, d)
}

fn parse_cargo_lock_third_party(lock_path: &Path) -> Vec<(String, String)> {
    let Ok(raw) = fs::read_to_string(lock_path) else {
        return Vec::new();
    };
    let mut pkgs: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut cur_name: Option<String> = None;
    let mut cur_ver: Option<String> = None;
    let mut cur_source: Option<String> = None;

    let flush = |pkgs: &mut BTreeMap<String, BTreeSet<String>>,
                 name: &mut Option<String>,
                 ver: &mut Option<String>,
                 source: &mut Option<String>| {
        if let (Some(n), Some(v)) = (name.take(), ver.take()) {
            let is_local_workspace = source.is_none() || n.starts_with("nestor");
            if !is_local_workspace {
                pkgs.entry(n).or_default().insert(v);
            }
        }
        *source = None;
    };

    for line in raw.lines() {
        let t = line.trim();
        if t == "[[package]]" {
            flush(&mut pkgs, &mut cur_name, &mut cur_ver, &mut cur_source);
        } else if let Some(val) = t.strip_prefix("name = ") {
            cur_name = Some(val.trim_matches('"').to_string());
        } else if let Some(val) = t.strip_prefix("version = ") {
            cur_ver = Some(val.trim_matches('"').to_string());
        } else if let Some(val) = t.strip_prefix("source = ") {
            cur_source = Some(val.trim_matches('"').to_string());
        }
    }
    flush(&mut pkgs, &mut cur_name, &mut cur_ver, &mut cur_source);

    let mut out = Vec::new();
    for (name, vers) in pkgs {
        for v in vers {
            out.push((name.clone(), v));
        }
    }
    out
}

fn collect_cargo_registry_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    let mut add_cargo_home = |base: PathBuf| {
        let reg = base.join("registry").join("src");
        if let Ok(rd) = fs::read_dir(reg) {
            for ent in rd.flatten() {
                let p = ent.path();
                if !roots.contains(&p) {
                    roots.push(p);
                }
            }
        }
    };
    if let Ok(ch) = env::var("CARGO_HOME") {
        add_cargo_home(PathBuf::from(ch));
    }
    for home_var in ["HOME", "USERPROFILE"] {
        if let Ok(home) = env::var(home_var) {
            add_cargo_home(PathBuf::from(home).join(".cargo"));
        }
    }
    roots
}

fn enriched_from_cache(roots: &[PathBuf], name: &str, version: &str) -> bool {
    let dir_name = format!("{name}-{version}");
    roots.iter().any(|r| r.join(&dir_name).is_dir())
}

fn find_crate_license_and_notice(
    roots: &[PathBuf],
    name: &str,
    version: &str,
) -> (Option<String>, Option<String>) {
    let dir_name = format!("{name}-{version}");
    for r in roots {
        let crate_dir = r.join(&dir_name);
        if !crate_dir.is_dir() {
            continue;
        }
        let manifest = crate_dir.join("Cargo.toml");
        let lic = fs::read_to_string(&manifest)
            .ok()
            .and_then(|txt| extract_toml_license(&txt));
        let mut notice = None;
        for cand in [
            "LICENSE",
            "LICENSE-MIT",
            "LICENSE-APACHE",
            "LICENSE.md",
            "LICENSE.txt",
            "COPYRIGHT",
        ] {
            let p = crate_dir.join(cand);
            if let Ok(body) = fs::read_to_string(&p) {
                let first_lines: String = body.lines().take(18).collect::<Vec<_>>().join("\n");
                if !first_lines.trim().is_empty() {
                    notice = Some(first_lines);
                    break;
                }
            }
        }
        return (lic, notice);
    }
    (None, None)
}

fn extract_toml_license(toml: &str) -> Option<String> {
    let mut in_package = false;
    for raw_line in toml.lines() {
        let t = raw_line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        if t.starts_with('[') {
            in_package = t.starts_with("[package]");
            continue;
        }
        if !in_package {
            continue;
        }
        let Some((key, rhs)) = t.split_once('=') else {
            continue;
        };
        if key.trim() != "license" {
            continue;
        }
        let val_part = rhs.trim();
        if let Some(quote) = val_part.chars().next().filter(|&c| c == '"' || c == '\'') {
            if let Some(end) = val_part[1..].find(quote) {
                let inner = val_part[1..1 + end].trim();
                if !inner.is_empty() {
                    return Some(inner.to_string());
                }
            }
        }
    }
    None
}
