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

pub const MAX_SYSTEM_FONT_BYTES: usize = 20 * 1024 * 1024;
#[cfg(all(target_os = "linux", not(test)))]
const FONT_CMD_TIMEOUT_MS: u64 = 500;

/// Fonte proporcional do sistema validada apenas em memória nesta sessão (`[D11]`).
#[derive(Clone, Debug)]
pub struct ResolvedSystemFont {
    pub family: String,
    pub path: std::path::PathBuf,
    pub index: u32,
    pub bytes: std::sync::Arc<[u8]>,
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
    defs.families.insert(
        egui::FontFamily::Name(std::sync::Arc::from("liberation_sans_only")),
        vec!["liberation_sans".to_owned(), "liberation_mono".to_owned()],
    );
    defs
}

/// Constrói a cadeia de fontes da interface (`[D11]`):
/// - `Proportional`: `[system_ui (se presente), liberation_sans, liberation_mono, system_cjk_fallback?]`
/// - `Monospace`: `[liberation_mono, liberation_sans, system_cjk_fallback?]` (inalterada em relação à fonte embutida)
#[must_use]
pub fn build_font_definitions(
    system_ui: Option<&ResolvedSystemFont>,
    cjk_fallback: Option<&std::sync::Arc<[u8]>>,
) -> egui::FontDefinitions {
    let mut defs = build_embedded_font_definitions();
    if let Some(sf) = system_ui {
        let mut fd = egui::FontData::from_owned(sf.bytes.to_vec());
        fd.index = sf.index;
        defs.font_data
            .insert("system_ui".to_owned(), std::sync::Arc::new(fd));
        defs.families.insert(
            egui::FontFamily::Proportional,
            vec![
                "system_ui".to_owned(),
                "liberation_sans".to_owned(),
                "liberation_mono".to_owned(),
            ],
        );
    }
    if let Some(cjk) = cjk_fallback {
        let key = "system_cjk_fallback".to_owned();
        defs.font_data.insert(
            key.clone(),
            std::sync::Arc::new(egui::FontData::from_owned(cjk.to_vec())),
        );
        defs.families
            .entry(egui::FontFamily::Proportional)
            .or_default()
            .push(key.clone());
        defs.families
            .entry(egui::FontFamily::Monospace)
            .or_default()
            .push(key.clone());
        defs.families
            .entry(egui::FontFamily::Name(std::sync::Arc::from(
                "liberation_sans_only",
            )))
            .or_default()
            .push(key);
    }
    defs
}

/// Variante tipográfica para carregamento sob demanda de fontes por célula (`0.4.0`).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum FontVariant {
    Regular,
    Bold,
    Italic,
    BoldItalic,
}

impl FontVariant {
    #[must_use]
    pub const fn from_bold_italic(bold: bool, italic: bool) -> Self {
        match (bold, italic) {
            (false, false) => Self::Regular,
            (true, false) => Self::Bold,
            (false, true) => Self::Italic,
            (true, true) => Self::BoldItalic,
        }
    }

    #[must_use]
    pub const fn suffix(self) -> &'static str {
        match self {
            Self::Regular => "reg",
            Self::Bold => "bold",
            Self::Italic => "ital",
            Self::BoldItalic => "boldital",
        }
    }
}

pub type CellFontKey = (String, FontVariant);

/// Constrói `FontDefinitions` incluindo faces extras carregadas sob demanda para formatação de célula (`0.4.0`).
#[must_use]
pub fn build_font_definitions_with_extras(
    system_ui: Option<&ResolvedSystemFont>,
    cjk_fallback: Option<&std::sync::Arc<[u8]>>,
    extras: &std::collections::HashMap<CellFontKey, ResolvedSystemFont>,
) -> egui::FontDefinitions {
    let mut defs = build_font_definitions(system_ui, cjk_fallback);
    let has_cjk = cjk_fallback.is_some();
    for ((family, variant), face) in extras {
        let key = cell_font_family_key(family, *variant);
        let mut fd = egui::FontData::from_owned(face.bytes.to_vec());
        fd.index = face.index;
        defs.font_data.insert(key.clone(), std::sync::Arc::new(fd));
        let mut chain = vec![
            key.clone(),
            "liberation_sans".to_owned(),
            "liberation_mono".to_owned(),
        ];
        if has_cjk {
            chain.push("system_cjk_fallback".to_owned());
        }
        defs.families
            .insert(egui::FontFamily::Name(std::sync::Arc::from(key)), chain);
    }
    defs
}

#[must_use]
pub fn cell_font_family_key(family: &str, variant: FontVariant) -> String {
    format!("cell::{}::{}", family.trim(), variant.suffix())
}

/// Registro assíncrono e sob demanda de famílias e variantes de fontes do sistema usadas em células (`0.4.0`).
pub struct CellFontRegistry {
    pub available_families: Option<Vec<String>>,
    loading_families: Option<std::sync::mpsc::Receiver<Vec<String>>>,
    pub loaded_faces: std::collections::HashMap<CellFontKey, ResolvedSystemFont>,
    missing_faces: std::collections::HashSet<CellFontKey>,
    pending_faces: std::collections::HashSet<CellFontKey>,
    /// Famílias `FontFamily::Name(...)` efetivamente instaladas no `egui::Context` no passe atual.
    /// Evita retornar uma família enfileirada via `ctx.set_fonts(...)` antes do próximo `begin_pass()`.
    active_named_families: std::collections::HashMap<String, egui::FontFamily>,
    synced_pass: Option<u64>,
    face_tx: std::sync::mpsc::Sender<(CellFontKey, Option<ResolvedSystemFont>)>,
    face_rx: std::sync::mpsc::Receiver<(CellFontKey, Option<ResolvedSystemFont>)>,
}

impl Default for CellFontRegistry {
    fn default() -> Self {
        let (face_tx, face_rx) = std::sync::mpsc::channel();
        Self {
            available_families: None,
            loading_families: None,
            loaded_faces: std::collections::HashMap::new(),
            missing_faces: std::collections::HashSet::new(),
            pending_faces: std::collections::HashSet::new(),
            active_named_families: std::collections::HashMap::new(),
            synced_pass: None,
            face_tx,
            face_rx,
        }
    }
}

/// Consulta compacta de fonte para renderização de célula (`0.4.0`).
#[derive(Copy, Clone, Debug)]
pub struct CellFontQuery<'a> {
    pub family: Option<&'a str>,
    pub monospace: bool,
    pub bold: bool,
    pub italic: bool,
    pub system_ui_family: Option<&'a str>,
    pub allow_system_fonts: bool,
}

impl CellFontRegistry {
    /// Solicita listagem assíncrona das famílias instaladas no sistema (uma única vez, sem travar a UI).
    pub fn ensure_family_list(&mut self, ctx: &egui::Context) {
        if self.available_families.is_some() || self.loading_families.is_some() {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        self.loading_families = Some(rx);
        let ctx_clone = ctx.clone();
        if std::thread::Builder::new()
            .name("nestor-font-list".to_owned())
            .spawn(move || {
                let list = list_system_font_families();
                let _ = tx.send(list);
                ctx_clone.request_repaint();
            })
            .is_err()
        {
            self.loading_families = None;
            self.available_families = Some(Vec::new());
        }
    }

    /// Solicita carregamento assíncrono de uma face `(família, variante)` se ainda não carregada.
    pub fn request_face(&mut self, family: &str, variant: FontVariant, ctx: &egui::Context) {
        let trimmed = family.trim();
        if trimmed.is_empty()
            || trimmed.eq_ignore_ascii_case("Liberation Sans")
            || trimmed.eq_ignore_ascii_case("Liberation Mono")
            || trimmed.eq_ignore_ascii_case("Monospace")
        {
            return;
        }
        let key = (trimmed.to_owned(), variant);
        if self.loaded_faces.contains_key(&key)
            || self.missing_faces.contains(&key)
            || self.pending_faces.contains(&key)
        {
            return;
        }
        self.pending_faces.insert(key.clone());
        let tx = self.face_tx.clone();
        let ctx_clone = ctx.clone();
        let fam_owned = trimmed.to_owned();
        if std::thread::Builder::new()
            .name("nestor-cell-font".to_owned())
            .spawn(move || {
                let loaded = resolve_system_font_variant(&fam_owned, variant);
                let _ = tx.send((key, loaded));
                ctx_clone.request_repaint();
            })
            .is_err()
        {
            self.pending_faces.remove(&(trimmed.to_owned(), variant));
            self.missing_faces.insert((trimmed.to_owned(), variant));
        }
    }

    /// Recebe respostas concluídas das threads de fonte. Retorna `true` se novas faces foram instaladas.
    pub fn poll(&mut self) -> bool {
        if let Some(rx) = &self.loading_families {
            if let Ok(list) = rx.try_recv() {
                self.available_families = Some(list);
                self.loading_families = None;
            }
        }
        let mut changed = false;
        while let Ok((key, res)) = self.face_rx.try_recv() {
            self.pending_faces.remove(&key);
            if let Some(face) = res {
                self.loaded_faces.insert(key, face);
                changed = true;
            } else {
                self.missing_faces.insert(key);
            }
        }
        changed
    }

    /// Sincroniza as famílias nomeadas efetivamente ativas no passe atual do `egui`.
    ///
    /// `ctx.set_fonts(...)` só é aplicado no `begin_pass()` do passe seguinte; ler diretamente
    /// `ctx.fonts(|f| f.families())` impede que `resolve_for_cell` devolva um `FontFamily::Name`
    /// ainda não vinculado no atlas ativo (o que causaria panic em `epaint::Fonts::font`).
    pub fn sync_active_families(&mut self, ctx: &egui::Context) {
        self.active_named_families.clear();
        ctx.fonts(|f| {
            for fam in f.families() {
                if let egui::FontFamily::Name(name) = fam {
                    self.active_named_families
                        .insert(name.as_ref().to_owned(), egui::FontFamily::Name(name));
                }
            }
        });
        self.synced_pass = Some(ctx.cumulative_pass_nr());
    }

    #[must_use]
    fn active_cell_family(&self, family: &str, variant: FontVariant) -> Option<egui::FontFamily> {
        let key = cell_font_family_key(family, variant);
        self.active_named_families.get(&key).cloned()
    }

    /// Indica se uma família de fonte está disponível nesta máquina (`Some(true)` para embutidas
    /// ou encontradas no SO, `Some(false)` se não instalada, `None` enquanto a lista ainda carrega).
    #[must_use]
    pub fn is_family_installed(&self, family: &str) -> Option<bool> {
        let trimmed = family.trim();
        if trimmed.is_empty()
            || trimmed.eq_ignore_ascii_case("Liberation Sans")
            || trimmed.eq_ignore_ascii_case("Liberation Mono")
            || trimmed.eq_ignore_ascii_case("Monospace")
        {
            return Some(true);
        }
        if let Some(fams) = self.available_families.as_deref() {
            return Some(fams.iter().any(|f| f.eq_ignore_ascii_case(trimmed)));
        }
        if self
            .missing_faces
            .contains(&(trimmed.to_owned(), FontVariant::Regular))
        {
            return Some(false);
        }
        None
    }

    /// Devolve a família `egui` já ativa no atlas para pré-visualização sem custo extra de carga.
    #[must_use]
    pub fn loaded_regular_family(&self, family: &str) -> Option<egui::FontFamily> {
        let trimmed = family.trim();
        if trimmed.eq_ignore_ascii_case("Liberation Mono")
            || trimmed.eq_ignore_ascii_case("Monospace")
        {
            return Some(egui::FontFamily::Monospace);
        }
        if trimmed.eq_ignore_ascii_case("Liberation Sans") {
            return self
                .active_named_families
                .get("liberation_sans_only")
                .cloned()
                .or(Some(egui::FontFamily::Proportional));
        }
        self.active_cell_family(trimmed, FontVariant::Regular)
    }

    #[cfg(test)]
    pub(crate) fn inject_loaded_face_via_channel(
        &self,
        family: &str,
        variant: FontVariant,
        face: ResolvedSystemFont,
    ) {
        let _ = self
            .face_tx
            .send(((family.trim().to_owned(), variant), Some(face)));
    }

    /// Resolve a família `egui` efetiva e indica se ainda é necessário negrito sintético (`+0,55 px`)
    /// ou itálico sintético do `egui` (quando variante real Bold/Italic não está disponível).
    #[must_use]
    pub fn resolve_for_cell(
        &mut self,
        query: CellFontQuery<'_>,
        ctx: &egui::Context,
    ) -> (egui::FontFamily, bool, bool) {
        if self.synced_pass != Some(ctx.cumulative_pass_nr()) {
            self.sync_active_families(ctx);
        }
        let CellFontQuery {
            family,
            monospace,
            bold,
            italic,
            system_ui_family,
            allow_system_fonts,
        } = query;
        if let Some(raw_fam) = family {
            let fam = raw_fam.trim();
            if fam.eq_ignore_ascii_case("Liberation Mono") || fam.eq_ignore_ascii_case("Monospace")
            {
                return (egui::FontFamily::Monospace, bold, italic);
            }
            if fam.eq_ignore_ascii_case("Liberation Sans") {
                if let Some(bound) = self.active_named_families.get("liberation_sans_only") {
                    return (bound.clone(), bold, italic);
                }
                return (egui::FontFamily::Proportional, bold, italic);
            }
            if !fam.is_empty() && allow_system_fonts {
                let want = FontVariant::from_bold_italic(bold, italic);
                if let Some(bound) = self.active_cell_family(fam, want) {
                    return (bound, false, false);
                }
                let exact_key = (fam.to_owned(), want);
                if self.loaded_faces.contains_key(&exact_key) {
                    // Face já carregada; aguarda próximo begin_pass() para entrar em vigor no egui.
                    ctx.request_repaint();
                } else {
                    self.request_face(fam, want, ctx);
                }
                if want != FontVariant::Regular {
                    self.request_face(fam, FontVariant::Regular, ctx);
                }
                if bold && italic {
                    if let Some(bound) = self.active_cell_family(fam, FontVariant::Bold) {
                        return (bound, false, true);
                    }
                    if let Some(bound) = self.active_cell_family(fam, FontVariant::Italic) {
                        return (bound, true, false);
                    }
                }
                if let Some(bound) = self.active_cell_family(fam, FontVariant::Regular) {
                    return (bound, bold, italic);
                }
                if self
                    .loaded_faces
                    .contains_key(&(fam.to_owned(), FontVariant::Regular))
                {
                    ctx.request_repaint();
                }
            }
        }

        if monospace {
            return (egui::FontFamily::Monospace, bold, italic);
        }

        // Usa variantes reais Bold/Italic da fonte padrão do sistema quando disponível (`0.4.0`)
        if allow_system_fonts && (bold || italic) {
            if let Some(ui_fam) = system_ui_family {
                let want = FontVariant::from_bold_italic(bold, italic);
                if let Some(bound) = self.active_cell_family(ui_fam, want) {
                    return (bound, false, false);
                }
                let exact_key = (ui_fam.to_owned(), want);
                if self.loaded_faces.contains_key(&exact_key) {
                    ctx.request_repaint();
                } else {
                    self.request_face(ui_fam, want, ctx);
                }
            }
        }

        (egui::FontFamily::Proportional, bold, italic)
    }
}

/// Interpreta a saída de `fc-list : family` devolvendo famílias únicas e ordenadas.
#[cfg(any(target_os = "linux", test))]
#[must_use]
pub fn parse_fc_list_families(output: &str) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for line in output.lines() {
        for part in line.split(',') {
            let clean = part.trim();
            if clean.is_empty() {
                continue;
            }
            let key = clean.to_ascii_lowercase();
            if seen.insert(key) {
                out.push(clean.to_owned());
            }
        }
    }
    out.sort_by_key(|s| s.to_ascii_lowercase());
    out
}

/// Extrai nomes base de famílias a partir de entradas do Registro do Windows (`Fonts`).
#[cfg(any(target_os = "windows", test))]
#[must_use]
pub fn extract_windows_registry_families(entries: &[(String, String)]) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for (name, raw_file) in entries {
        let lf = raw_file.trim().to_ascii_lowercase();
        if !(lf.ends_with(".ttf")
            || lf.ends_with(".otf")
            || lf.ends_with(".ttc")
            || lf.ends_with(".otc"))
        {
            continue;
        }
        let mut clean = name
            .trim()
            .trim_end_matches("(TrueType)")
            .trim_end_matches("(OpenType)")
            .trim_end_matches("(All res)")
            .trim()
            .to_owned();
        for suf in [
            " Bold Italic",
            " Bold Oblique",
            " Bold",
            " Italic",
            " Oblique",
            " Regular",
            " Semibold",
            " Semilight",
            " Light",
            " Medium",
            " Black",
        ] {
            if let Some(stripped) = clean.strip_suffix(suf) {
                clean = stripped.trim().to_owned();
            }
        }
        if clean.is_empty() {
            continue;
        }
        let key = clean.to_ascii_lowercase();
        if seen.insert(key) {
            out.push(clean);
        }
    }
    out.sort_by_key(|s| s.to_ascii_lowercase());
    out
}

/// Resolve uma variante específica (`Regular`/`Bold`/`Italic`/`BoldItalic`) no registro do Windows.
#[cfg(any(target_os = "windows", test))]
#[must_use]
pub fn resolve_windows_registry_font_variant_match(
    family: &str,
    variant: FontVariant,
    entries: &[(String, String)],
    windir_fonts: &std::path::Path,
    local_fonts: Option<&std::path::Path>,
) -> Option<std::path::PathBuf> {
    if variant == FontVariant::Regular {
        return resolve_windows_registry_font_match(family, entries, windir_fonts, local_fonts);
    }
    let target = family.trim().to_ascii_lowercase();
    if target.is_empty() {
        return None;
    }
    let want_bold = matches!(variant, FontVariant::Bold | FontVariant::BoldItalic);
    let want_italic = matches!(variant, FontVariant::Italic | FontVariant::BoldItalic);
    let mut best_score = 0u8;
    let mut best_value: Option<&str> = None;

    for (name, raw_file) in entries {
        let lf = raw_file.trim().to_ascii_lowercase();
        if !(lf.ends_with(".ttf")
            || lf.ends_with(".otf")
            || lf.ends_with(".ttc")
            || lf.ends_with(".otc"))
        {
            continue;
        }
        let clean = name
            .trim()
            .trim_end_matches("(TrueType)")
            .trim_end_matches("(OpenType)")
            .trim_end_matches("(All res)")
            .trim()
            .to_ascii_lowercase();
        if !clean.starts_with(&target) {
            continue;
        }
        let has_bold = clean.contains("bold");
        let has_italic = clean.contains("italic") || clean.contains("oblique");
        if has_bold != want_bold || has_italic != want_italic {
            continue;
        }
        let score = if clean == format!("{target} bold italic")
            || clean == format!("{target} bold")
            || clean == format!("{target} italic")
        {
            3
        } else {
            2
        };
        if score > best_score {
            best_score = score;
            best_value = Some(raw_file.trim());
        }
    }

    let file_str = best_value?;
    let p = std::path::Path::new(file_str);
    if p.is_absolute() {
        Some(p.to_path_buf())
    } else if let Some(local) = local_fonts {
        let cand = local.join(p);
        if cand.is_file() {
            Some(cand)
        } else {
            Some(windir_fonts.join(p))
        }
    } else {
        Some(windir_fonts.join(p))
    }
}

#[cfg(not(test))]
pub fn list_system_font_families() -> Vec<String> {
    #[cfg(target_os = "linux")]
    {
        run_command_with_timeout(
            "fc-list",
            &[":", "family"],
            std::time::Duration::from_millis(FONT_CMD_TIMEOUT_MS.saturating_mul(2)),
        )
        .map(|out| parse_fc_list_families(&out))
        .unwrap_or_default()
    }
    #[cfg(target_os = "windows")]
    {
        let mut entries = read_windows_registry_fonts(true);
        entries.extend(read_windows_registry_fonts(false));
        extract_windows_registry_families(&entries)
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        Vec::new()
    }
}

#[cfg(test)]
pub fn list_system_font_families() -> Vec<String> {
    Vec::new()
}

#[cfg(not(test))]
pub fn resolve_system_font_variant(
    family: &str,
    variant: FontVariant,
) -> Option<ResolvedSystemFont> {
    #[cfg(target_os = "linux")]
    {
        let weight = match variant {
            FontVariant::Bold | FontVariant::BoldItalic => "bold",
            FontVariant::Regular | FontVariant::Italic => "regular",
        };
        let slant = match variant {
            FontVariant::Italic | FontVariant::BoldItalic => "italic",
            FontVariant::Regular | FontVariant::Bold => "roman",
        };
        let query = format!("{family}:weight={weight}:slant={slant}");
        let (path, idx) = fc_match_font(&query)?;
        if variant != FontVariant::Regular {
            if let Some((reg_path, reg_idx)) =
                fc_match_font(&format!("{family}:weight=regular:slant=roman"))
            {
                if reg_path == path && reg_idx == idx {
                    // Sem variante real Bold/Italic instalada: sinaliza fallback sintético.
                    return None;
                }
            }
        }
        load_validated_system_font(family, &path, idx)
    }
    #[cfg(target_os = "windows")]
    {
        let mut entries = read_windows_registry_fonts(true);
        entries.extend(read_windows_registry_fonts(false));
        let windir = std::env::var_os("WINDIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::PathBuf::from(r"C:\Windows"));
        let windir_fonts = windir.join("Fonts");
        let local_fonts = std::env::var_os("LOCALAPPDATA")
            .map(|p| std::path::PathBuf::from(p).join(r"Microsoft\Windows\Fonts"));
        let path = resolve_windows_registry_font_variant_match(
            family,
            variant,
            &entries,
            &windir_fonts,
            local_fonts.as_deref(),
        )?;
        load_validated_system_font(family, &path, 0)
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        let _ = (family, variant);
        None
    }
}

#[cfg(test)]
pub fn resolve_system_font_variant(
    _family: &str,
    _variant: FontVariant,
) -> Option<ResolvedSystemFont> {
    None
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

#[must_use]
pub fn load_cjk_fallback_font_arc() -> Option<std::sync::Arc<[u8]>> {
    load_system_cjk_font_bytes().map(std::sync::Arc::from)
}

/// Inicia detecção não bloqueante da fonte padrão de interface do sistema operacional (`[D11]`).
pub fn spawn_system_font_detection(
    ctx: egui::Context,
) -> std::sync::mpsc::Receiver<Option<ResolvedSystemFont>> {
    let (tx, rx) = std::sync::mpsc::channel();
    if std::thread::Builder::new()
        .name("nestor-font-detect".to_owned())
        .spawn(move || {
            let resolved = detect_system_ui_font();
            let _ = tx.send(resolved);
            ctx.request_repaint();
        })
        .is_err()
    {
        tracing::debug!("falha ao iniciar thread de detecção de fonte do sistema");
    }
    rx
}

fn read_be_u16(bytes: &[u8], off: usize) -> Option<u16> {
    let slice = bytes.get(off..off.checked_add(2)?)?;
    Some(u16::from_be_bytes([slice[0], slice[1]]))
}

fn read_be_u32(bytes: &[u8], off: usize) -> Option<u32> {
    let slice = bytes.get(off..off.checked_add(4)?)?;
    Some(u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn validate_sfnt_face_at(bytes: &[u8], face_offset: usize) -> Result<(), &'static str> {
    let sfnt = bytes
        .get(face_offset..face_offset.checked_add(4).ok_or("overflow")?)
        .ok_or("cabeçalho SFNT truncado")?;
    let valid_magic = sfnt == [0x00, 0x01, 0x00, 0x00] || sfnt == b"true" || sfnt == b"OTTO";
    if !valid_magic {
        return Err("assinatura SFNT não suportada");
    }
    let num_tables = read_be_u16(bytes, face_offset + 4).ok_or("numTables ausente")? as usize;
    if num_tables == 0 || num_tables > 512 {
        return Err("quantidade de tabelas SFNT inválida");
    }
    let dir_start = face_offset + 12;
    let dir_end = dir_start
        .checked_add(num_tables * 16)
        .ok_or("diretório SFNT overflow")?;
    if dir_end > bytes.len() {
        return Err("diretório de tabelas SFNT fora dos limites");
    }

    let mut has_head = false;
    let mut has_hhea = false;
    let mut has_maxp = false;
    let mut has_cmap = false;
    for i in 0..num_tables {
        let entry = dir_start + i * 16;
        let tag = &bytes[entry..entry + 4];
        let tbl_off = read_be_u32(bytes, entry + 8).ok_or("offset inválido")? as usize;
        let tbl_len = read_be_u32(bytes, entry + 12).ok_or("tamanho inválido")? as usize;
        let end = tbl_off.checked_add(tbl_len).ok_or("tabela overflow")?;
        if end > bytes.len() {
            return Err("tabela SFNT aponta além do fim do arquivo");
        }
        match tag {
            b"head" => has_head = tbl_len >= 54,
            b"hhea" => has_hhea = tbl_len >= 36,
            b"maxp" => has_maxp = tbl_len >= 6,
            b"cmap" => has_cmap = tbl_len >= 4,
            _ => {}
        }
    }
    if !(has_head && has_hhea && has_maxp && has_cmap) {
        return Err("tabelas SFNT obrigatórias ausentes");
    }
    Ok(())
}

/// Valida formato (`ttf`/`otf`/`ttc`), tamanho (`<= 20 MiB`), índice em coleção e tabelas SFNT básicas.
pub(crate) fn validate_font_bytes_and_index(
    path: &std::path::Path,
    bytes: &[u8],
    index: u32,
) -> Result<(), &'static str> {
    if bytes.is_empty() {
        return Err("arquivo de fonte vazio");
    }
    if bytes.len() > MAX_SYSTEM_FONT_BYTES {
        return Err("arquivo de fonte excede limite de 20 MiB");
    }
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        let low = ext.to_ascii_lowercase();
        if low == "woff" || low == "woff2" {
            return Err("formato WOFF/WOFF2 não suportado");
        }
        if !matches!(low.as_str(), "ttf" | "otf" | "ttc" | "otc") {
            return Err("extensão de fonte não suportada");
        }
    }
    if bytes.starts_with(b"wOFF") || bytes.starts_with(b"wOF2") {
        return Err("assinatura WOFF/WOFF2 rejeitada");
    }
    if bytes.starts_with(b"ttcf") {
        if bytes.len() < 12 {
            return Err("cabeçalho TTC truncado");
        }
        let num_fonts = read_be_u32(bytes, 8).ok_or("numFonts TTC ausente")?;
        if num_fonts == 0 || index >= num_fonts {
            return Err("índice fora do intervalo da coleção TTC");
        }
        let off_entry = 12usize
            .checked_add((index as usize).saturating_mul(4))
            .ok_or("overflow no índice TTC")?;
        let face_off = read_be_u32(bytes, off_entry).ok_or("offset da face TTC ausente")? as usize;
        return validate_sfnt_face_at(bytes, face_off);
    }
    if index != 0 {
        return Err("índice > 0 inválido para fonte fora de coleção TTC");
    }
    validate_sfnt_face_at(bytes, 0)
}

pub(crate) fn load_validated_system_font(
    family: &str,
    path: &std::path::Path,
    index: u32,
) -> Option<ResolvedSystemFont> {
    let meta = match std::fs::metadata(path) {
        Ok(m) => m,
        Err(err) => {
            tracing::debug!(?path, %err, "caminho de fonte do sistema inacessível; usando fallback embutido");
            return None;
        }
    };
    if !meta.is_file() {
        tracing::debug!(?path, "caminho de fonte do sistema não é arquivo regular");
        return None;
    }
    if meta.len() == 0 || meta.len() > MAX_SYSTEM_FONT_BYTES as u64 {
        tracing::debug!(
            ?path,
            size_bytes = meta.len(),
            "arquivo de fonte fora do limite permitido (1..=20 MiB); usando fallback embutido"
        );
        return None;
    }
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(err) => {
            tracing::debug!(?path, %err, "falha ao ler fonte do sistema; usando fallback embutido");
            return None;
        }
    };
    if let Err(reason) = validate_font_bytes_and_index(path, &bytes, index) {
        tracing::debug!(
            ?path,
            index,
            reason,
            "fonte do sistema rejeitada na validação; usando fallback embutido"
        );
        return None;
    }
    Some(ResolvedSystemFont {
        family: family.to_owned(),
        path: path.to_path_buf(),
        index,
        bytes: std::sync::Arc::from(bytes),
    })
}

/// Extrai apenas o nome da família de uma string Pango/GTK (`'Cantarell Bold 11'` -> `"Cantarell"`).
#[cfg(any(target_os = "linux", test))]
#[must_use]
pub fn parse_pango_font_family(raw: &str) -> Option<String> {
    let mut s = raw
        .trim()
        .trim_matches(|c| c == '\'' || c == '"')
        .trim()
        .to_owned();
    if let Some((before_comma, _)) = s.split_once(',') {
        s = before_comma.trim().to_owned();
    }
    let mut parts: Vec<&str> = s.split_whitespace().collect();
    if parts
        .last()
        .is_some_and(|tok| tok.parse::<f32>().is_ok_and(|v| v.is_finite() && v > 0.0))
    {
        parts.pop();
    }
    while parts.len() > 1 {
        let last = parts.last().copied().unwrap_or("");
        if is_pango_style_token(last) {
            parts.pop();
        } else {
            break;
        }
    }
    let fam = parts.join(" ");
    let trimmed = fam.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

#[cfg(any(target_os = "linux", test))]
fn is_pango_style_token(tok: &str) -> bool {
    matches!(
        tok.to_ascii_lowercase().as_str(),
        "thin"
            | "ultralight"
            | "extralight"
            | "light"
            | "book"
            | "regular"
            | "normal"
            | "medium"
            | "semibold"
            | "demibold"
            | "bold"
            | "ultrabold"
            | "extrabold"
            | "heavy"
            | "black"
            | "italic"
            | "oblique"
            | "condensed"
            | "semicondensed"
            | "expanded"
    )
}

/// Extrai a família de `[General]` `font=...` do `kdeglobals`.
#[cfg(any(target_os = "linux", test))]
#[must_use]
pub fn parse_kdeglobals_font_family(content: &str) -> Option<String> {
    let mut in_general = false;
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
            if key.trim() == "font" {
                let fam = val.split(',').next()?.trim();
                if !fam.is_empty() {
                    return Some(fam.to_owned());
                }
            }
        }
    }
    None
}

/// Extrai a família da chave `gtk-font-name=` em `settings.ini`.
#[cfg(any(target_os = "linux", test))]
#[must_use]
pub fn parse_gtk_settings_font_family(content: &str) -> Option<String> {
    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if let Some((key, val)) = line.split_once('=') {
            if key.trim() == "gtk-font-name" {
                return parse_pango_font_family(val);
            }
        }
    }
    None
}

/// Extrai a família de `FontName` do `xsettings.xml` (Xfce).
#[cfg(any(target_os = "linux", test))]
#[must_use]
pub fn parse_xfce_xsettings_font_family(content: &str) -> Option<String> {
    for raw_line in content.lines() {
        let line = raw_line.trim();
        if !line.contains("name=\"FontName\"") && !line.contains("name='FontName'") {
            continue;
        }
        for attr in ["value=\"", "value='"] {
            if let Some(rest) = line.split(attr).nth(1) {
                let quote = attr.chars().last()?;
                if let Some((val, _)) = rest.split_once(quote) {
                    return parse_pango_font_family(val);
                }
            }
        }
    }
    None
}

/// Interpreta saída `fc-match --format=%{file}\n%{index}\n` -> `(PathBuf, u32)`.
#[cfg(any(target_os = "linux", test))]
#[must_use]
pub fn parse_fc_match_output(output: &str) -> Option<(std::path::PathBuf, u32)> {
    let mut lines = output.lines().map(str::trim).filter(|l| !l.is_empty());
    let file = lines.next()?;
    let idx = lines
        .next()
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or(0);
    Some((std::path::PathBuf::from(file), idx))
}

/// Resolve um arquivo de fonte a partir das entradas do registro do Windows sem varrer `%WINDIR%\Fonts`.
#[cfg(any(target_os = "windows", test))]
#[must_use]
pub fn resolve_windows_registry_font_match(
    family: &str,
    entries: &[(String, String)],
    windir_fonts: &std::path::Path,
    local_fonts: Option<&std::path::Path>,
) -> Option<std::path::PathBuf> {
    let target = family.trim().to_ascii_lowercase();
    if target.is_empty() {
        return None;
    }
    let mut best_score = 0u8;
    let mut best_value: Option<&str> = None;

    for (name, raw_file) in entries {
        let lower_file = raw_file.trim().to_ascii_lowercase();
        if !(lower_file.ends_with(".ttf")
            || lower_file.ends_with(".otf")
            || lower_file.ends_with(".ttc")
            || lower_file.ends_with(".otc"))
        {
            continue;
        }
        let clean_name = name
            .trim()
            .trim_end_matches("(TrueType)")
            .trim_end_matches("(OpenType)")
            .trim_end_matches("(All res)")
            .trim()
            .to_ascii_lowercase();
        let score = if clean_name == target {
            4
        } else if clean_name == format!("{target} regular") {
            3
        } else if clean_name.starts_with(&target)
            && !clean_name.contains("bold")
            && !clean_name.contains("italic")
            && !clean_name.contains("light")
        {
            2
        } else if clean_name.starts_with(&target) {
            1
        } else {
            0
        };
        if score > best_score {
            best_score = score;
            best_value = Some(raw_file.trim());
            if score == 4 {
                break;
            }
        }
    }

    let file_str = best_value?;
    let p = std::path::Path::new(file_str);
    if p.is_absolute() {
        Some(p.to_path_buf())
    } else if let Some(local) = local_fonts {
        let candidate = local.join(p);
        if candidate.is_file() {
            Some(candidate)
        } else {
            Some(windir_fonts.join(p))
        }
    } else {
        Some(windir_fonts.join(p))
    }
}

#[cfg(not(test))]
fn detect_system_ui_font() -> Option<ResolvedSystemFont> {
    #[cfg(target_os = "linux")]
    {
        detect_linux_system_ui_font()
    }
    #[cfg(target_os = "windows")]
    {
        detect_windows_system_ui_font()
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        None
    }
}

#[cfg(test)]
fn detect_system_ui_font() -> Option<ResolvedSystemFont> {
    None
}

#[cfg(all(target_os = "linux", not(test)))]
fn run_command_with_timeout(
    program: &str,
    args: &[&str],
    timeout: std::time::Duration,
) -> Option<String> {
    use std::io::Read;
    use std::process::{Command, Stdio};

    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let deadline = std::time::Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    return None;
                }
                let mut buf = Vec::new();
                if let Some(mut out) = child.stdout.take() {
                    let _ = out.read_to_end(&mut buf);
                }
                return String::from_utf8(buf).ok();
            }
            Ok(None) => {
                if std::time::Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    tracing::debug!(program, "comando de fonte excedeu timeout; abortado");
                    return None;
                }
                std::thread::sleep(std::time::Duration::from_millis(8));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

#[cfg(all(target_os = "linux", not(test)))]
fn fc_match_font(query: &str) -> Option<(std::path::PathBuf, u32)> {
    let out = run_command_with_timeout(
        "fc-match",
        &["--format=%{file}\\n%{index}\\n", query],
        std::time::Duration::from_millis(FONT_CMD_TIMEOUT_MS),
    )?;
    parse_fc_match_output(&out)
}

#[cfg(all(target_os = "linux", not(test)))]
fn detect_linux_system_ui_font() -> Option<ResolvedSystemFont> {
    let env_family = read_gsettings("font-name")
        .and_then(|s| parse_pango_font_family(&s))
        .or_else(|| read_kdeglobals_text().and_then(|t| parse_kdeglobals_font_family(&t)))
        .or_else(read_gtk_font_family)
        .or_else(read_xfce_font_family);

    if let Some(fam) = &env_family {
        if let Some((path, index)) = fc_match_font(fam) {
            if let Some(resolved) = load_validated_system_font(fam, &path, index) {
                return Some(resolved);
            }
        }
    }

    if let Some((path, index)) = fc_match_font("sans") {
        let fam = env_family.as_deref().unwrap_or("sans");
        if let Some(resolved) = load_validated_system_font(fam, &path, index) {
            return Some(resolved);
        }
    }

    // Fallback direto sem `fc-match` e sem varrer toda a árvore `/usr/share/fonts`.
    let mut direct_candidates = vec![
        std::path::PathBuf::from("/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf"),
        std::path::PathBuf::from("/usr/share/fonts/TTF/DejaVuSans.ttf"),
        std::path::PathBuf::from("/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf"),
        std::path::PathBuf::from("/usr/share/fonts/noto/NotoSans-Regular.ttf"),
        std::path::PathBuf::from("/usr/share/fonts/cantarell/Cantarell-Regular.otf"),
        std::path::PathBuf::from("/usr/share/fonts/opentype/cantarell/Cantarell-Regular.otf"),
    ];
    if let Some(home) = std::env::var_os("HOME") {
        let user_fonts = std::path::PathBuf::from(home).join(".local/share/fonts");
        direct_candidates.push(user_fonts.join("NotoSans-Regular.ttf"));
        direct_candidates.push(user_fonts.join("DejaVuSans.ttf"));
    }
    for cand in direct_candidates {
        if cand.is_file() {
            if let Some(resolved) = load_validated_system_font("sans", &cand, 0) {
                return Some(resolved);
            }
        }
    }
    None
}

#[cfg(all(target_os = "windows", not(test)))]
fn detect_windows_system_ui_font() -> Option<ResolvedSystemFont> {
    let family = query_windows_ui_font_family()?;
    let mut entries = read_windows_registry_fonts(true);
    entries.extend(read_windows_registry_fonts(false));
    let windir = std::env::var_os("WINDIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from(r"C:\Windows"));
    let windir_fonts = windir.join("Fonts");
    let local_fonts = std::env::var_os("LOCALAPPDATA")
        .map(|p| std::path::PathBuf::from(p).join(r"Microsoft\Windows\Fonts"));
    let path = resolve_windows_registry_font_match(
        &family,
        &entries,
        &windir_fonts,
        local_fonts.as_deref(),
    )?;
    load_validated_system_font(&family, &path, 0)
}

#[cfg(all(target_os = "windows", not(test)))]
fn query_windows_ui_font_family() -> Option<String> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SystemParametersInfoW, NONCLIENTMETRICSW, SPI_GETNONCLIENTMETRICS,
    };

    // SAFETY: `NONCLIENTMETRICSW` é inicializada com `cbSize` válido para a estrutura atual
    // e preenchida por `SystemParametersInfoW` apenas com dados POD retornados pelo Win32.
    unsafe {
        let mut ncm: NONCLIENTMETRICSW = std::mem::zeroed();
        let cb_size = std::mem::size_of::<NONCLIENTMETRICSW>() as u32;
        ncm.cbSize = cb_size;
        let ok = SystemParametersInfoW(
            SPI_GETNONCLIENTMETRICS,
            cb_size,
            std::ptr::addr_of_mut!(ncm).cast(),
            0,
        );
        if ok == 0 {
            return None;
        }
        let end = ncm
            .lfMessageFont
            .lfFaceName
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(ncm.lfMessageFont.lfFaceName.len());
        let name = String::from_utf16_lossy(&ncm.lfMessageFont.lfFaceName[..end]);
        let trimmed = name.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_owned())
        }
    }
}

#[cfg(all(target_os = "windows", not(test)))]
fn read_windows_registry_fonts(current_user: bool) -> Vec<(String, String)> {
    use windows_sys::Win32::Foundation::{ERROR_NO_MORE_ITEMS, ERROR_SUCCESS};
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegEnumValueW, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE,
        KEY_READ, REG_EXPAND_SZ, REG_SZ,
    };

    struct RegKeyGuard(HKEY);
    impl Drop for RegKeyGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: `self.0` foi aberto com `RegOpenKeyExW` nesta função e é fechado uma única vez.
                unsafe {
                    let _ = RegCloseKey(self.0);
                }
            }
        }
    }

    let root = if current_user {
        HKEY_CURRENT_USER
    } else {
        HKEY_LOCAL_MACHINE
    };
    let subkey: Vec<u16> = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Fonts"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut hkey: HKEY = std::ptr::null_mut();
    // SAFETY: `subkey` termina em NUL e `hkey` recebe o identificador de chave somente leitura.
    let status = unsafe { RegOpenKeyExW(root, subkey.as_ptr(), 0, KEY_READ, &mut hkey) };
    if status != ERROR_SUCCESS {
        return Vec::new();
    }
    let _guard = RegKeyGuard(hkey);
    let mut out = Vec::new();
    let mut idx = 0u32;
    loop {
        let mut name_buf = [0u16; 260];
        let mut name_len = name_buf.len() as u32;
        let mut data_buf = [0u8; 1024];
        let mut data_len = data_buf.len() as u32;
        let mut val_type = 0u32;
        // SAFETY: buffers com tamanhos explícitos informados via `name_len` e `data_len`.
        let st = unsafe {
            RegEnumValueW(
                hkey,
                idx,
                name_buf.as_mut_ptr(),
                &mut name_len,
                std::ptr::null(),
                &mut val_type,
                data_buf.as_mut_ptr(),
                &mut data_len,
            )
        };
        if st == ERROR_NO_MORE_ITEMS {
            break;
        }
        idx += 1;
        if st != ERROR_SUCCESS || (val_type != REG_SZ && val_type != REG_EXPAND_SZ) {
            continue;
        }
        let name = String::from_utf16_lossy(&name_buf[..name_len as usize]);
        let byte_len = (data_len as usize).min(data_buf.len()) & !1;
        let u16_len = byte_len / 2;
        let mut u16_vals = Vec::with_capacity(u16_len);
        for &[lo, hi] in data_buf[..byte_len].as_chunks::<2>().0 {
            let w = u16::from_le_bytes([lo, hi]);
            if w == 0 {
                break;
            }
            u16_vals.push(w);
        }
        let value = String::from_utf16_lossy(&u16_vals);
        if !name.trim().is_empty() && !value.trim().is_empty() {
            out.push((name, value));
        }
    }
    out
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
    let text = run_command_with_timeout(
        "gsettings",
        &["get", "org.gnome.desktop.interface", key],
        std::time::Duration::from_millis(FONT_CMD_TIMEOUT_MS),
    )?;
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
fn read_gtk_font_family() -> Option<String> {
    let cfg = xdg_config_dir()?;
    for sub in ["gtk-4.0/settings.ini", "gtk-3.0/settings.ini"] {
        if let Ok(text) = std::fs::read_to_string(cfg.join(sub)) {
            if let Some(fam) = parse_gtk_settings_font_family(&text) {
                return Some(fam);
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

#[cfg(all(target_os = "linux", not(test)))]
fn read_xfce_font_family() -> Option<String> {
    let cfg = xdg_config_dir()?;
    let path = cfg.join("xfce4/xfconf/xfce-perchannel-xml/xsettings.xml");
    let text = std::fs::read_to_string(path).ok()?;
    parse_xfce_xsettings_font_family(&text)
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

    fn build_synthetic_ttc(sfnt_a: &[u8], sfnt_b: &[u8]) -> Vec<u8> {
        let header_len = 20usize;
        let off_a = header_len;
        let off_b = header_len + sfnt_a.len();
        let mut out = Vec::with_capacity(off_b + sfnt_b.len());
        out.extend_from_slice(b"ttcf");
        out.extend_from_slice(&0x0001_0000u32.to_be_bytes());
        out.extend_from_slice(&2u32.to_be_bytes());
        out.extend_from_slice(&(off_a as u32).to_be_bytes());
        out.extend_from_slice(&(off_b as u32).to_be_bytes());
        for (base_off, face) in [(off_a, sfnt_a), (off_b, sfnt_b)] {
            let start = out.len();
            out.extend_from_slice(face);
            let num_tables = u16::from_be_bytes([face[4], face[5]]) as usize;
            for i in 0..num_tables {
                let off_pos = start + 12 + i * 16 + 8;
                let rel_off = u32::from_be_bytes([
                    out[off_pos],
                    out[off_pos + 1],
                    out[off_pos + 2],
                    out[off_pos + 3],
                ]);
                let abs_off = rel_off.saturating_add(base_off as u32);
                out[off_pos..off_pos + 4].copy_from_slice(&abs_off.to_be_bytes());
            }
        }
        out
    }

    #[test]
    fn system_font_parsers_handle_linux_and_windows_formats_d11() {
        assert_eq!(
            parse_pango_font_family("'Cantarell Bold Italic 11'"),
            Some("Cantarell".to_owned())
        );
        assert_eq!(
            parse_pango_font_family("\"Noto Sans SemiBold 12\""),
            Some("Noto Sans".to_owned())
        );
        assert_eq!(parse_pango_font_family("Inter"), Some("Inter".to_owned()));
        assert_eq!(parse_pango_font_family("''"), None);

        let kde = "[General]\nfont=Noto Sans,10,-1,5,400,0,0,0,0,0\n";
        assert_eq!(
            parse_kdeglobals_font_family(kde),
            Some("Noto Sans".to_owned())
        );

        let gtk = "[Settings]\ngtk-font-name=Ubuntu Condensed 11\n";
        assert_eq!(
            parse_gtk_settings_font_family(gtk),
            Some("Ubuntu".to_owned())
        );

        let xfce = r#"<property name="FontName" type="string" value="Liberation Sans 10"/>"#;
        assert_eq!(
            parse_xfce_xsettings_font_family(xfce),
            Some("Liberation Sans".to_owned())
        );

        assert_eq!(
            parse_fc_match_output("/usr/share/fonts/noto/NotoSans-Regular.ttc\n2\n"),
            Some((
                std::path::PathBuf::from("/usr/share/fonts/noto/NotoSans-Regular.ttc"),
                2
            ))
        );
        assert_eq!(parse_fc_match_output(""), None);

        let entries = vec![
            (
                "Segoe UI Bold (TrueType)".to_owned(),
                "segoeuib.ttf".to_owned(),
            ),
            ("Segoe UI (TrueType)".to_owned(), "segoeui.ttf".to_owned()),
            ("Segoe UI Web".to_owned(), "segoeui.woff2".to_owned()),
        ];
        let matched = resolve_windows_registry_font_match(
            "Segoe UI",
            &entries,
            std::path::Path::new("/win/Fonts"),
            None,
        );
        assert_eq!(
            matched,
            Some(std::path::PathBuf::from("/win/Fonts").join("segoeui.ttf"))
        );
    }

    #[test]
    fn validates_font_formats_sizes_corrupt_bytes_and_ttc_indices_d11() {
        let dir = std::env::temp_dir().join(format!("nestor_font_val_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        // 1) Caminho inexistente cai para None.
        assert!(load_validated_system_font("Test", &dir.join("missing.ttf"), 0).is_none());

        // 2) Arquivo corrompido cai para None.
        let corrupt = dir.join("corrupt.ttf");
        std::fs::write(&corrupt, b"not a font at all").unwrap();
        assert!(load_validated_system_font("Test", &corrupt, 0).is_none());

        // 3) WOFF / WOFF2 rejeitados por extensão e assinatura.
        let woff = dir.join("web.woff");
        std::fs::write(&woff, LIBERATION_SANS_TTF).unwrap();
        assert!(load_validated_system_font("Test", &woff, 0).is_none());
        assert!(
            validate_font_bytes_and_index(std::path::Path::new("x.ttf"), b"wOFF00001234", 0)
                .is_err()
        );

        // 4) Limite > 20 MiB rejeitado antes de consumir memória excessiva.
        let huge = vec![0u8; MAX_SYSTEM_FONT_BYTES + 1];
        assert!(validate_font_bytes_and_index(std::path::Path::new("big.ttf"), &huge, 0).is_err());

        // 5) TTF válido com índice 0 aceito, índice > 0 rejeitado.
        let ttf = dir.join("valid.ttf");
        std::fs::write(&ttf, LIBERATION_SANS_TTF).unwrap();
        assert!(load_validated_system_font("Valid", &ttf, 0).is_some());
        assert!(load_validated_system_font("Valid", &ttf, 1).is_none());

        // 6) TTC sintético: índices 0 e 1 válidos; índice 2 fora do intervalo rejeitado.
        let ttc = dir.join("pair.ttc");
        let ttc_bytes = build_synthetic_ttc(LIBERATION_SANS_TTF, LIBERATION_MONO_TTF);
        std::fs::write(&ttc, &ttc_bytes).unwrap();
        let f0 = load_validated_system_font("Pair", &ttc, 0).expect("TTC índice 0 válido");
        let f1 = load_validated_system_font("Pair", &ttc, 1).expect("TTC índice 1 válido");
        assert_eq!(f0.index, 0);
        assert_eq!(f1.index, 1);
        assert!(load_validated_system_font("Pair", &ttc, 2).is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn font_fallback_chain_preserves_embedded_icons_and_monospace_d11() {
        let ttc_bytes = build_synthetic_ttc(LIBERATION_SANS_TTF, LIBERATION_MONO_TTF);
        let resolved = ResolvedSystemFont {
            family: "SimSystemUI".to_owned(),
            path: std::path::PathBuf::from("sim.ttc"),
            index: 1,
            bytes: std::sync::Arc::from(ttc_bytes),
        };
        let defs = build_font_definitions(Some(&resolved), None);
        assert_eq!(defs.font_data["system_ui"].index, 1);
        assert_eq!(
            defs.families[&egui::FontFamily::Proportional],
            vec![
                "system_ui".to_owned(),
                "liberation_sans".to_owned(),
                "liberation_mono".to_owned(),
            ]
        );
        assert_eq!(
            defs.families[&egui::FontFamily::Monospace],
            vec!["liberation_mono".to_owned(), "liberation_sans".to_owned()]
        );

        // Verifica que os glifos usados na faixa de botões e grade continuam sendo resolvidos no egui.
        let ctx = egui::Context::default();
        ctx.set_fonts(defs);
        UiFonts::fallback().apply_to_context(&ctx);
        let _ = ctx.run(egui::RawInput::default(), |c| {
            c.fonts(|f| {
                let fid = egui::FontId::proportional(12.0);
                for ch in ['A', 'ç', 'Σ', '▾', '×', '−', '+', '…', '←', '→'] {
                    assert!(
                        f.glyph_width(&fid, ch) > 0.0,
                        "glifo '{ch}' perdeu cobertura após carregar fonte do sistema"
                    );
                }
            });
        });
    }

    #[test]
    fn cell_font_list_parsers_and_variant_matching_work() {
        let linux_fams = parse_fc_list_families("Noto Sans,Noto Sans UI\nDejaVu Sans\nnoto sans\n");
        assert_eq!(linux_fams, vec!["DejaVu Sans", "Noto Sans", "Noto Sans UI"]);

        let win_entries = vec![
            ("Segoe UI (TrueType)".to_owned(), "segoeui.ttf".to_owned()),
            (
                "Segoe UI Bold (TrueType)".to_owned(),
                "segoeuib.ttf".to_owned(),
            ),
            (
                "Segoe UI Italic (TrueType)".to_owned(),
                "segoeuii.ttf".to_owned(),
            ),
            (
                "Segoe UI Bold Italic (TrueType)".to_owned(),
                "segoeuiz.ttf".to_owned(),
            ),
            ("Legacy.woff".to_owned(), "bad.woff".to_owned()),
        ];
        let win_fams = extract_windows_registry_families(&win_entries);
        assert_eq!(win_fams, vec!["Segoe UI"]);

        let windir = std::path::Path::new("C:/Windows/Fonts");
        assert_eq!(
            resolve_windows_registry_font_variant_match(
                "Segoe UI",
                FontVariant::Bold,
                &win_entries,
                windir,
                None
            ),
            Some(windir.join("segoeuib.ttf"))
        );
        assert_eq!(
            resolve_windows_registry_font_variant_match(
                "Segoe UI",
                FontVariant::BoldItalic,
                &win_entries,
                windir,
                None
            ),
            Some(windir.join("segoeuiz.ttf"))
        );
    }
}
