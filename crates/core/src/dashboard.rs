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

//! Definição extensível de dashboard (v2, Onda 5) e sistema de paletas por função.
//!
//! Princípios:
//! - **Bindings declarativos (`WidgetFieldBinding`):** todas as referências a blocos e colunas
//!   usam UUIDs estáveis (`TypeId`, `FieldId`, `SheetId`), permitindo que projeção, validação de
//!   schema, remapeamento determinístico e exportação HTML funcionem sem fazer `match` por tipo
//!   de componente (`D26`).
//! - **Paletas por função (`DashboardPalette`):** componentes referenciam funções semânticas
//!   (`accent`, `positive`, `negative`, `neutral`, `series_0..7`, etc.) com variantes clara e
//!   escura; cor fixa só entra como exceção explícita (`D28A`).
//! - **Sem compatibilidade retroativa v1→v2:** `DASHBOARD_SCHEMA_VERSION = 2`. Dashboards antigos
//!   em `.eda` são descartados em memória com aviso ao usuário sem alterar o arquivo até salvar.

use crate::ids::{FieldId, SheetId, TypeId, WidgetId};
use crate::schema::{ScalarKind, Schema};
use crate::workbook::derive_cloned_uuid;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

pub const DASHBOARD_SCHEMA_VERSION: u32 = 2;
pub const DEFAULT_DASHBOARD_GRID_COLUMNS: u8 = 12;
pub const DEFAULT_BAR_MAX_ITEMS: u16 = 20;

pub const PALETTE_EXPORT_SCHEMA: &str = "nestor-dashboard-palette";
pub const PALETTE_EXPORT_VERSION: u32 = 1;
pub const MAX_PALETTE_NAME_LEN: usize = 80;
pub const MIN_SERIES_COLORS: usize = 2;
pub const MAX_SERIES_COLORS: usize = 12;

/// Tipos de widgets que dependem do motor gráfico Apache ECharts.
pub const ECHARTS_WIDGET_TYPES: &[&str] = &[
    "bar_chart",
    "cartesian",
    "pie_donut",
    "waterfall",
    "scatter",
    "treemap",
    "heatmap",
    "funnel",
    "gauge",
];

const fn default_grid_columns() -> u8 {
    DEFAULT_DASHBOARD_GRID_COLUMNS
}

fn default_widget_config() -> serde_json::Value {
    serde_json::Value::Object(serde_json::Map::new())
}

fn default_dashboard_palette() -> DashboardPalette {
    DashboardPalette::default_nestor()
}

/// Posição e dimensão de um bloco na grade do dashboard (12 colunas × linhas lógicas).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct GridRect {
    pub x: u8,
    pub y: u16,
    pub w: u8,
    pub h: u16,
}

impl GridRect {
    #[must_use]
    pub const fn new(x: u8, y: u16, w: u8, h: u16) -> Self {
        Self { x, y, w, h }
    }
}

/// Agregações suportadas nos componentes de visualização do dashboard (paridade 1:1 com `nestor_view::AggKind`).
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DashboardAggKind {
    Count,
    #[default]
    Sum,
    Avg,
    Min,
    Max,
    Distinct,
}

/// Função semântica de cor dentro de uma `DashboardPalette`.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColorRole {
    Background,
    Surface,
    Text,
    Accent,
    Positive,
    Negative,
    Neutral,
    Series0,
    Series1,
    Series2,
    Series3,
    Series4,
    Series5,
    Series6,
    Series7,
}

impl ColorRole {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Background => "background",
            Self::Surface => "surface",
            Self::Text => "text",
            Self::Accent => "accent",
            Self::Positive => "positive",
            Self::Negative => "negative",
            Self::Neutral => "neutral",
            Self::Series0 => "series_0",
            Self::Series1 => "series_1",
            Self::Series2 => "series_2",
            Self::Series3 => "series_3",
            Self::Series4 => "series_4",
            Self::Series5 => "series_5",
            Self::Series6 => "series_6",
            Self::Series7 => "series_7",
        }
    }
}

/// Referência de cor usada pelos componentes: função semântica por padrão ou cor fixa por exceção.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum ColorBinding {
    Role { role: ColorRole },
    Fixed { color: String },
}

impl ColorBinding {
    #[must_use]
    pub const fn role(role: ColorRole) -> Self {
        Self::Role { role }
    }

    #[must_use]
    pub fn fixed(hex: impl Into<String>) -> Self {
        Self::Fixed { color: hex.into() }
    }
}

/// Escalas contínuas de uma variante de paleta (mapa de calor, formatação condicional, etc.).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaletteScales {
    pub sequential: Vec<String>,
    pub diverging: [String; 3],
}

/// Conjunto completo de cores por função para uma variante (`light` ou `dark`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaletteVariant {
    pub background: String,
    pub surface: String,
    pub text: String,
    pub accent: String,
    pub positive: String,
    pub negative: String,
    pub neutral: String,
    pub series: Vec<String>,
    pub scales: PaletteScales,
}

impl PaletteVariant {
    #[must_use]
    pub fn resolve_role(&self, role: ColorRole) -> &str {
        match role {
            ColorRole::Background => &self.background,
            ColorRole::Surface => &self.surface,
            ColorRole::Text => &self.text,
            ColorRole::Accent => &self.accent,
            ColorRole::Positive => &self.positive,
            ColorRole::Negative => &self.negative,
            ColorRole::Neutral => &self.neutral,
            ColorRole::Series0 => self.series_at(0),
            ColorRole::Series1 => self.series_at(1),
            ColorRole::Series2 => self.series_at(2),
            ColorRole::Series3 => self.series_at(3),
            ColorRole::Series4 => self.series_at(4),
            ColorRole::Series5 => self.series_at(5),
            ColorRole::Series6 => self.series_at(6),
            ColorRole::Series7 => self.series_at(7),
        }
    }

    #[must_use]
    pub fn series_at(&self, idx: usize) -> &str {
        if self.series.is_empty() {
            &self.accent
        } else {
            &self.series[idx % self.series.len()]
        }
    }

    /// Valida e normaliza todas as cores hexadecimais (`#RRGGBB`) da variante.
    pub fn validate_and_normalize(&mut self) -> Result<(), String> {
        self.background = normalize_hex_color(&self.background)?;
        self.surface = normalize_hex_color(&self.surface)?;
        self.text = normalize_hex_color(&self.text)?;
        self.accent = normalize_hex_color(&self.accent)?;
        self.positive = normalize_hex_color(&self.positive)?;
        self.negative = normalize_hex_color(&self.negative)?;
        self.neutral = normalize_hex_color(&self.neutral)?;
        if self.series.len() < MIN_SERIES_COLORS || self.series.len() > MAX_SERIES_COLORS {
            return Err(format!(
                "a paleta precisa ter entre {MIN_SERIES_COLORS} e {MAX_SERIES_COLORS} cores de série"
            ));
        }
        for c in &mut self.series {
            *c = normalize_hex_color(c)?;
        }
        if self.scales.sequential.len() < 2 || self.scales.sequential.len() > 8 {
            return Err("a escala sequencial precisa ter entre 2 e 8 paradas".to_string());
        }
        for c in &mut self.scales.sequential {
            *c = normalize_hex_color(c)?;
        }
        for c in &mut self.scales.diverging {
            *c = normalize_hex_color(c)?;
        }
        Ok(())
    }
}

/// Paleta completa de tema do dashboard (variantes clara e escura).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DashboardPalette {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub builtin: bool,
    pub light: PaletteVariant,
    pub dark: PaletteVariant,
}

impl Default for DashboardPalette {
    fn default() -> Self {
        Self::default_nestor()
    }
}

impl DashboardPalette {
    #[must_use]
    pub fn default_nestor() -> Self {
        Self {
            id: "nestor-default".to_string(),
            name: "Nestor Padrão".to_string(),
            builtin: true,
            light: PaletteVariant {
                background: "#F3F5F8".to_string(),
                surface: "#FFFFFF".to_string(),
                text: "#1B2430".to_string(),
                accent: "#0072B2".to_string(),
                positive: "#007A59".to_string(),
                negative: "#C43E1C".to_string(),
                neutral: "#5C6773".to_string(),
                series: vec![
                    "#0072B2".to_string(),
                    "#D55E00".to_string(),
                    "#007A59".to_string(),
                    "#A6529A".to_string(),
                    "#9A6B00".to_string(),
                    "#2B7FA8".to_string(),
                    "#6B5B95".to_string(),
                    "#5C6773".to_string(),
                ],
                scales: PaletteScales {
                    sequential: vec![
                        "#E6F0F8".to_string(),
                        "#5B9BD5".to_string(),
                        "#0B4F7C".to_string(),
                    ],
                    diverging: [
                        "#0072B2".to_string(),
                        "#E2E8F0".to_string(),
                        "#D55E00".to_string(),
                    ],
                },
            },
            dark: PaletteVariant {
                background: "#14181F".to_string(),
                surface: "#1D232E".to_string(),
                text: "#EDF2F7".to_string(),
                accent: "#56B4E9".to_string(),
                positive: "#34C79B".to_string(),
                negative: "#F27D63".to_string(),
                neutral: "#9AA5B4".to_string(),
                series: vec![
                    "#56B4E9".to_string(),
                    "#E69F00".to_string(),
                    "#34C79B".to_string(),
                    "#E091C3".to_string(),
                    "#F0E442".to_string(),
                    "#7EA8F8".to_string(),
                    "#F27D63".to_string(),
                    "#9AA5B4".to_string(),
                ],
                scales: PaletteScales {
                    sequential: vec![
                        "#1E3448".to_string(),
                        "#3B82B6".to_string(),
                        "#9BD4F5".to_string(),
                    ],
                    diverging: [
                        "#56B4E9".to_string(),
                        "#2C3545".to_string(),
                        "#E69F00".to_string(),
                    ],
                },
            },
        }
    }

    #[must_use]
    pub fn corporate() -> Self {
        Self {
            id: "nestor-corporate".to_string(),
            name: "Corporativo".to_string(),
            builtin: true,
            light: PaletteVariant {
                background: "#F5F6F8".to_string(),
                surface: "#FFFFFF".to_string(),
                text: "#1E293B".to_string(),
                accent: "#1D4E89".to_string(),
                positive: "#1E7F5C".to_string(),
                negative: "#B91C1C".to_string(),
                neutral: "#64748B".to_string(),
                series: vec![
                    "#1D4E89".to_string(),
                    "#2E7D9B".to_string(),
                    "#9A6224".to_string(),
                    "#6B4E71".to_string(),
                    "#1E7F5C".to_string(),
                    "#9B3B48".to_string(),
                    "#475569".to_string(),
                    "#0F766E".to_string(),
                ],
                scales: PaletteScales {
                    sequential: vec![
                        "#EBF2F8".to_string(),
                        "#4A7FB5".to_string(),
                        "#143763".to_string(),
                    ],
                    diverging: [
                        "#1D4E89".to_string(),
                        "#E2E8F0".to_string(),
                        "#9A6224".to_string(),
                    ],
                },
            },
            dark: PaletteVariant {
                background: "#12161E".to_string(),
                surface: "#1B212C".to_string(),
                text: "#F1F5F9".to_string(),
                accent: "#60A5FA".to_string(),
                positive: "#34D399".to_string(),
                negative: "#F87171".to_string(),
                neutral: "#94A3B8".to_string(),
                series: vec![
                    "#60A5FA".to_string(),
                    "#38BDF8".to_string(),
                    "#EAB308".to_string(),
                    "#C084FC".to_string(),
                    "#34D399".to_string(),
                    "#FB7185".to_string(),
                    "#94A3B8".to_string(),
                    "#2DD4BF".to_string(),
                ],
                scales: PaletteScales {
                    sequential: vec![
                        "#1E2D42".to_string(),
                        "#3B72B0".to_string(),
                        "#93C5FD".to_string(),
                    ],
                    diverging: [
                        "#60A5FA".to_string(),
                        "#2A3342".to_string(),
                        "#EAB308".to_string(),
                    ],
                },
            },
        }
    }

    #[must_use]
    pub fn high_contrast() -> Self {
        Self {
            id: "nestor-high-contrast".to_string(),
            name: "Alto Contraste".to_string(),
            builtin: true,
            light: PaletteVariant {
                background: "#FFFFFF".to_string(),
                surface: "#FFFFFF".to_string(),
                text: "#000000".to_string(),
                accent: "#00449E".to_string(),
                positive: "#006633".to_string(),
                negative: "#A80000".to_string(),
                neutral: "#3B3B3B".to_string(),
                series: vec![
                    "#00449E".to_string(),
                    "#A80000".to_string(),
                    "#006633".to_string(),
                    "#6A0080".to_string(),
                    "#7A4F00".to_string(),
                    "#005A70".to_string(),
                    "#3B3B3B".to_string(),
                    "#8A1C54".to_string(),
                ],
                scales: PaletteScales {
                    sequential: vec![
                        "#D9E6F2".to_string(),
                        "#2B6CB0".to_string(),
                        "#002B5C".to_string(),
                    ],
                    diverging: [
                        "#00449E".to_string(),
                        "#D4D4D4".to_string(),
                        "#A80000".to_string(),
                    ],
                },
            },
            dark: PaletteVariant {
                background: "#000000".to_string(),
                surface: "#0B0E14".to_string(),
                text: "#FFFFFF".to_string(),
                accent: "#66C2FF".to_string(),
                positive: "#4ADE80".to_string(),
                negative: "#FF6B6B".to_string(),
                neutral: "#CBD5E1".to_string(),
                series: vec![
                    "#66C2FF".to_string(),
                    "#FFE047".to_string(),
                    "#4ADE80".to_string(),
                    "#F472B6".to_string(),
                    "#FF9F43".to_string(),
                    "#38E8E8".to_string(),
                    "#CBD5E1".to_string(),
                    "#C084FC".to_string(),
                ],
                scales: PaletteScales {
                    sequential: vec![
                        "#142A47".to_string(),
                        "#3898EC".to_string(),
                        "#B8E4FF".to_string(),
                    ],
                    diverging: [
                        "#66C2FF".to_string(),
                        "#262626".to_string(),
                        "#FFE047".to_string(),
                    ],
                },
            },
        }
    }

    pub fn validate_and_normalize(&mut self) -> Result<(), String> {
        let trimmed_id = self.id.trim().to_string();
        if trimmed_id.is_empty() || trimmed_id.len() > 80 {
            return Err("id de paleta inválido".to_string());
        }
        self.id = trimmed_id;
        let trimmed_name = self.name.trim().to_string();
        if trimmed_name.is_empty() || trimmed_name.chars().count() > MAX_PALETTE_NAME_LEN {
            return Err("nome de paleta inválido".to_string());
        }
        self.name = trimmed_name;
        self.light.validate_and_normalize()?;
        self.dark.validate_and_normalize()?;
        Ok(())
    }
}

/// Lista canônica das paletas embutidas no Nestor.
#[must_use]
pub fn builtin_dashboard_palettes() -> Vec<DashboardPalette> {
    vec![
        DashboardPalette::default_nestor(),
        DashboardPalette::corporate(),
        DashboardPalette::high_contrast(),
    ]
}

/// Envelope de importação/exportação JSON de uma paleta individual.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DashboardPaletteExport {
    pub schema: String,
    pub version: u32,
    pub palette: DashboardPalette,
}

impl DashboardPaletteExport {
    #[must_use]
    pub fn from_palette(mut palette: DashboardPalette) -> Self {
        palette.builtin = false;
        Self {
            schema: PALETTE_EXPORT_SCHEMA.to_string(),
            version: PALETTE_EXPORT_VERSION,
            palette,
        }
    }

    pub fn parse_json(raw: &str) -> Result<DashboardPalette, String> {
        let mut env: Self =
            serde_json::from_str(raw).map_err(|e| format!("JSON de paleta inválido: {e}"))?;
        if env.schema != PALETTE_EXPORT_SCHEMA {
            return Err(format!("esquema de paleta incompatível: {}", env.schema));
        }
        if env.version != PALETTE_EXPORT_VERSION {
            return Err(format!("versão de paleta incompatível: {}", env.version));
        }
        env.palette.builtin = false;
        env.palette.validate_and_normalize()?;
        Ok(env.palette)
    }
}

/// Aviso não bloqueante de contraste baixo (WCAG 2.1) detectado em uma paleta.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PaletteContrastWarning {
    /// `"light"` ou `"dark"`.
    pub variant: String,
    /// Papel verificado (ex.: `"text/surface"`, `"accent/surface"`, `"series_0/surface"`).
    pub pair: String,
    pub ratio: f64,
    pub min_recommended: f64,
}

/// Normaliza uma cor `#RGB` ou `#RRGGBB` para `#RRGGBB` maiúsculo.
pub fn normalize_hex_color(raw: &str) -> Result<String, String> {
    let s = raw.trim();
    let hex = s
        .strip_prefix('#')
        .ok_or_else(|| format!("cor hexadecimal inválida (esperado #RRGGBB): {raw}"))?;
    let expanded = if hex.len() == 3 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        let b = hex.as_bytes();
        format!(
            "{}{}{}{}{}{}",
            b[0] as char, b[0] as char, b[1] as char, b[1] as char, b[2] as char, b[2] as char
        )
    } else if hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        hex.to_string()
    } else {
        return Err(format!(
            "cor hexadecimal inválida (esperado #RRGGBB): {raw}"
        ));
    };
    Ok(format!("#{}", expanded.to_ascii_uppercase()))
}

fn parse_hex_rgb(hex: &str) -> Option<(u8, u8, u8)> {
    let norm = normalize_hex_color(hex).ok()?;
    let h = &norm[1..];
    let r = u8::from_str_radix(&h[0..2], 16).ok()?;
    let g = u8::from_str_radix(&h[2..4], 16).ok()?;
    let b = u8::from_str_radix(&h[4..6], 16).ok()?;
    Some((r, g, b))
}

fn relative_luminance(rgb: (u8, u8, u8)) -> f64 {
    fn channel(c: u8) -> f64 {
        let s = f64::from(c) / 255.0;
        if s <= 0.03928 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    }
    0.2126 * channel(rgb.0) + 0.7152 * channel(rgb.1) + 0.0722 * channel(rgb.2)
}

/// Calcula a razão de contraste WCAG 2.1 entre duas cores `#RRGGBB` (`1.0..=21.0`).
#[must_use]
pub fn wcag_contrast_ratio(fg: &str, bg: &str) -> Option<f64> {
    let l1 = relative_luminance(parse_hex_rgb(fg)?);
    let l2 = relative_luminance(parse_hex_rgb(bg)?);
    let (hi, lo) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
    Some((hi + 0.05) / (lo + 0.05))
}

/// Verifica todos os pares críticos de contraste em ambas as variantes da paleta (nunca bloqueia).
#[must_use]
pub fn check_palette_contrast(palette: &DashboardPalette) -> Vec<PaletteContrastWarning> {
    let mut warnings = Vec::new();
    for (variant_name, v) in [("light", &palette.light), ("dark", &palette.dark)] {
        let mut check = |pair: String, fg: &str, bg: &str, min_rec: f64| {
            if let Some(ratio) = wcag_contrast_ratio(fg, bg) {
                if ratio < min_rec {
                    warnings.push(PaletteContrastWarning {
                        variant: variant_name.to_string(),
                        pair,
                        ratio: (ratio * 100.0).round() / 100.0,
                        min_recommended: min_rec,
                    });
                }
            }
        };
        check("text/surface".to_string(), &v.text, &v.surface, 4.5);
        check("text/background".to_string(), &v.text, &v.background, 4.5);
        check("accent/surface".to_string(), &v.accent, &v.surface, 3.0);
        check("positive/surface".to_string(), &v.positive, &v.surface, 3.0);
        check("negative/surface".to_string(), &v.negative, &v.surface, 3.0);
        check("neutral/surface".to_string(), &v.neutral, &v.surface, 3.0);
        for (idx, color) in v.series.iter().enumerate() {
            check(format!("series_{idx}/surface"), color, &v.surface, 3.0);
        }
    }
    warnings
}

fn deserialize_scalar_kinds_flexible<'de, D>(deserializer: D) -> Result<Vec<ScalarKind>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw: Vec<String> = Vec::deserialize(deserializer)?;
    let mut out = Vec::with_capacity(raw.len());
    for s in raw {
        let sk = match s.trim().to_ascii_lowercase().as_str() {
            "text" => ScalarKind::Text,
            "number" => ScalarKind::Number,
            "date" => ScalarKind::Date,
            "boolean" | "bool" => ScalarKind::Boolean,
            other => {
                return Err(serde::de::Error::unknown_variant(
                    other,
                    &["Text", "Number", "Date", "Boolean"],
                ));
            }
        };
        out.push(sk);
    }
    Ok(out)
}

/// Vínculo declarativo de dados entre um widget e um bloco/campo do Nestor (`D26`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WidgetFieldBinding {
    /// Papel semântico do vínculo no widget (ex.: `"value"`, `"category"`, `"table_block"`, `"table_field"`, `"task"`, `"start_date"`, `"end_date"`, `"progress"`).
    pub slot: String,
    /// Aba de origem (`None` = aba proprietária do dashboard; usado em multi-abas futuras).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sheet_id: Option<SheetId>,
    pub type_id: TypeId,
    /// `None` permitido quando o vínculo referencia apenas o bloco (ex.: `COUNT(*)` ou bloco de tabela).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field_id: Option<FieldId>,
    /// Tipos escalares aceitos para validação genérica quando `field_id` está preenchido (vazio = qualquer escalar).
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "deserialize_scalar_kinds_flexible"
    )]
    pub accepted_kinds: Vec<ScalarKind>,
    /// Opções auxiliares do vínculo (ex.: `{"default_expanded": true}` em `table_block`), sem UUIDs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<serde_json::Value>,
}

impl WidgetFieldBinding {
    #[must_use]
    pub fn block(slot: impl Into<String>, type_id: TypeId) -> Self {
        Self {
            slot: slot.into(),
            sheet_id: None,
            type_id,
            field_id: None,
            accepted_kinds: Vec::new(),
            options: None,
        }
    }

    #[must_use]
    pub fn field(
        slot: impl Into<String>,
        type_id: TypeId,
        field_id: FieldId,
        accepted_kinds: Vec<ScalarKind>,
    ) -> Self {
        Self {
            slot: slot.into(),
            sheet_id: None,
            type_id,
            field_id: Some(field_id),
            accepted_kinds,
            options: None,
        }
    }

    #[must_use]
    pub fn with_sheet(mut self, sheet_id: SheetId) -> Self {
        self.sheet_id = Some(sheet_id);
        self
    }

    #[must_use]
    pub fn with_options(mut self, options: serde_json::Value) -> Self {
        self.options = Some(options);
        self
    }
}

/// Um bloco visual extensível na grade do dashboard (`D26`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DashboardWidget {
    pub id: WidgetId,
    pub widget_type: String,
    #[serde(default)]
    pub title: Option<String>,
    /// Página a que pertence o componente (D38; `None` = primeira página).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page_id: Option<String>,
    pub layout: GridRect,
    #[serde(default)]
    pub bindings: Vec<WidgetFieldBinding>,
    #[serde(default = "default_widget_config")]
    pub config: serde_json::Value,
}

impl DashboardWidget {
    #[must_use]
    pub fn needs_echarts(&self) -> bool {
        if self.widget_type == "gauge_bullet" {
            return self
                .config
                .get("variant")
                .and_then(|v| v.as_str())
                .is_some_and(|v| v == "gauge");
        }
        ECHARTS_WIDGET_TYPES.contains(&self.widget_type.as_str())
    }

    /// Vincula todos os `bindings` deste widget a uma aba de dados específica (para `SheetKind::Dashboard`).
    #[must_use]
    pub fn with_sheet(mut self, sheet_id: SheetId) -> Self {
        for b in &mut self.bindings {
            b.sheet_id = Some(sheet_id);
        }
        self
    }

    /// Retorna o primeiro `sheet_id` explícito dos bindings do widget, se houver.
    #[must_use]
    pub fn source_sheet_id(&self) -> Option<SheetId> {
        self.bindings.iter().find_map(|b| b.sheet_id)
    }

    /// Construtor ergonômico para um widget `kpi` (cor vinculada por função `accent`).
    #[must_use]
    pub fn kpi(
        id: WidgetId,
        title: Option<String>,
        layout: GridRect,
        type_id: TypeId,
        field_id: Option<FieldId>,
        agg: DashboardAggKind,
    ) -> Self {
        let mut accepted = Vec::new();
        if matches!(agg, DashboardAggKind::Sum | DashboardAggKind::Avg) {
            accepted.push(ScalarKind::Number);
        }
        let binding = match field_id {
            Some(fid) => WidgetFieldBinding::field("value", type_id, fid, accepted),
            None => WidgetFieldBinding::block("value", type_id),
        };
        Self {
            id,
            widget_type: "kpi".to_string(),
            title,
            page_id: None,
            layout,
            bindings: vec![binding],
            config: serde_json::json!({
                "agg": agg,
                "accent_color": ColorBinding::role(ColorRole::Accent),
                "subtitle": null,
            }),
        }
    }

    /// Construtor ergonômico para um widget `bar_chart` (renderizado via ECharts com cor por função).
    #[must_use]
    pub fn bar_chart(
        id: WidgetId,
        title: Option<String>,
        layout: GridRect,
        type_id: TypeId,
        category_field_id: FieldId,
        value_field_id: Option<FieldId>,
        agg: DashboardAggKind,
    ) -> Self {
        let mut bindings = vec![WidgetFieldBinding::field(
            "category",
            type_id,
            category_field_id,
            Vec::new(),
        )];
        if let Some(vfid) = value_field_id {
            let accepted = if matches!(agg, DashboardAggKind::Sum | DashboardAggKind::Avg) {
                vec![ScalarKind::Number]
            } else {
                Vec::new()
            };
            bindings.push(WidgetFieldBinding::field("value", type_id, vfid, accepted));
        }
        Self {
            id,
            widget_type: "bar_chart".to_string(),
            title,
            page_id: None,
            layout,
            bindings,
            config: serde_json::json!({
                "agg": agg,
                "orientation": "vertical",
                "sort": "value_desc",
                "max_bars": DEFAULT_BAR_MAX_ITEMS,
                "group_others": true,
                "show_values": true,
                "color": ColorBinding::role(ColorRole::Series0),
            }),
        }
    }

    /// Construtor ergonômico para um widget `nested_table`.
    #[must_use]
    pub fn nested_table(
        id: WidgetId,
        title: Option<String>,
        layout: GridRect,
        root_type_id: TypeId,
        blocks: Vec<(TypeId, Vec<FieldId>, bool)>,
        show_totals: bool,
    ) -> Self {
        let mut bindings = vec![WidgetFieldBinding::block("root_block", root_type_id)];
        for (tid, fids, default_expanded) in blocks {
            bindings.push(
                WidgetFieldBinding::block("table_block", tid)
                    .with_options(serde_json::json!({ "default_expanded": default_expanded })),
            );
            for fid in fids {
                bindings.push(WidgetFieldBinding::field(
                    "table_field",
                    tid,
                    fid,
                    Vec::new(),
                ));
            }
        }
        Self {
            id,
            widget_type: "nested_table".to_string(),
            title,
            page_id: None,
            layout,
            bindings,
            config: serde_json::json!({
                "show_totals": show_totals,
            }),
        }
    }

    /// Construtor ergonômico para um widget `gantt` (cores por função `positive`/`neutral`/`negative`).
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub fn gantt(
        id: WidgetId,
        title: Option<String>,
        layout: GridRect,
        type_id: TypeId,
        task_field_id: Option<FieldId>,
        start_field_id: FieldId,
        end_field_id: FieldId,
        progress_field_id: Option<FieldId>,
        group_by_parent: bool,
    ) -> Self {
        let mut bindings = Vec::new();
        if let Some(tfid) = task_field_id {
            bindings.push(WidgetFieldBinding::field("task", type_id, tfid, Vec::new()));
        }
        bindings.push(WidgetFieldBinding::field(
            "start_date",
            type_id,
            start_field_id,
            vec![ScalarKind::Date, ScalarKind::Number],
        ));
        bindings.push(WidgetFieldBinding::field(
            "end_date",
            type_id,
            end_field_id,
            vec![ScalarKind::Date, ScalarKind::Number],
        ));
        if let Some(pfid) = progress_field_id {
            bindings.push(WidgetFieldBinding::field(
                "progress",
                type_id,
                pfid,
                vec![ScalarKind::Number],
            ));
        }
        Self {
            id,
            widget_type: "gantt".to_string(),
            title,
            page_id: None,
            layout,
            bindings,
            config: serde_json::json!({
                "group_by_parent": group_by_parent,
                "done_color": ColorBinding::role(ColorRole::Positive),
                "remaining_color": ColorBinding::role(ColorRole::Neutral),
                "zero_color": ColorBinding::role(ColorRole::Accent),
            }),
        }
    }

    /// Construtor ergonômico para o motor cartesiano unificado (Onda 6: Linha, Área, Barras
    /// Agrupadas/Empilhadas/100%, Combinado, Pareto e Curva S).
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub fn cartesian(
        id: WidgetId,
        title: Option<String>,
        layout: GridRect,
        preset: &str,
        type_id: TypeId,
        category_field_id: FieldId,
        series_field_id: Option<FieldId>,
        value_fields: Vec<(Option<FieldId>, DashboardAggKind, &str, u8)>,
    ) -> Self {
        let mut bindings = vec![WidgetFieldBinding::field(
            "category",
            type_id,
            category_field_id,
            Vec::new(),
        )];
        if let Some(sfid) = series_field_id {
            bindings.push(WidgetFieldBinding::field(
                "series",
                type_id,
                sfid,
                Vec::new(),
            ));
        }
        for (idx, (vfid_opt, agg, chart_type, y_axis)) in value_fields.into_iter().enumerate() {
            let accepted = if matches!(agg, DashboardAggKind::Sum | DashboardAggKind::Avg) {
                vec![ScalarKind::Number]
            } else {
                Vec::new()
            };
            let opts = serde_json::json!({
                "agg": agg,
                "chart_type": chart_type,
                "y_axis": y_axis,
                "series_idx": idx,
            });
            let b = match vfid_opt {
                Some(vfid) => {
                    WidgetFieldBinding::field("value", type_id, vfid, accepted).with_options(opts)
                }
                None => WidgetFieldBinding::block("value", type_id).with_options(opts),
            };
            bindings.push(b);
        }
        Self {
            id,
            widget_type: "cartesian".to_string(),
            title,
            page_id: None,
            layout,
            bindings,
            config: serde_json::json!({
                "preset": preset,
                "date_granularity": "none",
                "missing_date_policy": "gap",
                "show_values": true,
                "show_legend": true,
                "orientation": "vertical",
                "max_categories": DEFAULT_BAR_MAX_ITEMS,
                "group_others": true,
                "sort": "auto",
                "target_line": null,
                "s_curve_cutoff_actual": true,
            }),
        }
    }

    /// Construtor ergonômico para filtro de lista (`filter_list`, Onda 7, D35).
    #[must_use]
    pub fn filter_list(
        id: WidgetId,
        title: Option<String>,
        layout: GridRect,
        type_id: TypeId,
        field_id: FieldId,
    ) -> Self {
        Self {
            id,
            widget_type: "filter_list".to_string(),
            title,
            page_id: None,
            layout,
            bindings: vec![WidgetFieldBinding::field(
                "field",
                type_id,
                field_id,
                Vec::new(),
            )],
            config: serde_json::json!({
                "scope": "page",
                "date_granularity": "none",
                "initial_values": [],
            }),
        }
    }

    /// Construtor ergonômico para filtro de intervalo de datas (`filter_date`, Onda 7, D35).
    #[must_use]
    pub fn filter_date(
        id: WidgetId,
        title: Option<String>,
        layout: GridRect,
        type_id: TypeId,
        field_id: FieldId,
    ) -> Self {
        Self {
            id,
            widget_type: "filter_date".to_string(),
            title,
            page_id: None,
            layout,
            bindings: vec![WidgetFieldBinding::field(
                "field",
                type_id,
                field_id,
                vec![ScalarKind::Date],
            )],
            config: serde_json::json!({
                "scope": "page",
                "initial_start": "",
                "initial_end": "",
            }),
        }
    }

    /// Construtor ergonômico para filtro de faixa numérica (`filter_range`, Onda 7, D35).
    #[must_use]
    pub fn filter_range(
        id: WidgetId,
        title: Option<String>,
        layout: GridRect,
        type_id: TypeId,
        field_id: FieldId,
    ) -> Self {
        Self {
            id,
            widget_type: "filter_range".to_string(),
            title,
            page_id: None,
            layout,
            bindings: vec![WidgetFieldBinding::field(
                "field",
                type_id,
                field_id,
                vec![ScalarKind::Number],
            )],
            config: serde_json::json!({
                "scope": "page",
                "initial_min": null,
                "initial_max": null,
            }),
        }
    }

    /// Construtor ergonômico para gráfico de Pizza ou Rosca (`pie_donut`, Onda 8, D31).
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub fn pie_donut(
        id: WidgetId,
        title: Option<String>,
        layout: GridRect,
        type_id: TypeId,
        category_field_id: FieldId,
        value_field_id: Option<FieldId>,
        agg: DashboardAggKind,
        is_donut: bool,
    ) -> Self {
        let mut bindings = vec![WidgetFieldBinding::field(
            "category",
            type_id,
            category_field_id,
            Vec::new(),
        )];
        if let Some(vfid) = value_field_id {
            let accepted = if matches!(agg, DashboardAggKind::Sum | DashboardAggKind::Avg) {
                vec![ScalarKind::Number]
            } else {
                Vec::new()
            };
            bindings.push(WidgetFieldBinding::field("value", type_id, vfid, accepted));
        }
        Self {
            id,
            widget_type: "pie_donut".to_string(),
            title,
            page_id: None,
            layout,
            bindings,
            config: serde_json::json!({
                "agg": agg,
                "inner_radius": if is_donut { 50 } else { 0 },
                "max_slices": 6,
                "group_others": true,
                "show_legend": true,
                "show_values": true,
            }),
        }
    }

    /// Construtor ergonômico para gráfico de Cascata (`waterfall`, Onda 8, D31).
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub fn waterfall(
        id: WidgetId,
        title: Option<String>,
        layout: GridRect,
        type_id: TypeId,
        category_field_id: FieldId,
        value_field_id: FieldId,
        agg: DashboardAggKind,
    ) -> Self {
        Self {
            id,
            widget_type: "waterfall".to_string(),
            title,
            page_id: None,
            layout,
            bindings: vec![
                WidgetFieldBinding::field("category", type_id, category_field_id, Vec::new()),
                WidgetFieldBinding::field(
                    "value",
                    type_id,
                    value_field_id,
                    vec![ScalarKind::Number],
                ),
            ],
            config: serde_json::json!({
                "agg": agg,
                "show_total": true,
                "show_values": true,
                "max_categories": 20,
            }),
        }
    }

    /// Construtor ergonômico para gráfico de Dispersão / Bolhas (`scatter`, Onda 8, D31).
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub fn scatter(
        id: WidgetId,
        title: Option<String>,
        layout: GridRect,
        type_id: TypeId,
        x_field_id: FieldId,
        y_field_id: FieldId,
        size_field_id: Option<FieldId>,
        color_field_id: Option<FieldId>,
    ) -> Self {
        let mut bindings = vec![
            WidgetFieldBinding::field("x", type_id, x_field_id, vec![ScalarKind::Number]),
            WidgetFieldBinding::field("y", type_id, y_field_id, vec![ScalarKind::Number]),
        ];
        if let Some(sfid) = size_field_id {
            bindings.push(WidgetFieldBinding::field(
                "size",
                type_id,
                sfid,
                vec![ScalarKind::Number],
            ));
        }
        if let Some(cfid) = color_field_id {
            bindings.push(WidgetFieldBinding::field(
                "color",
                type_id,
                cfid,
                Vec::new(),
            ));
        }
        Self {
            id,
            widget_type: "scatter".to_string(),
            title,
            page_id: None,
            layout,
            bindings,
            config: serde_json::json!({
                "use_abs_size": false,
                "show_legend": true,
            }),
        }
    }

    /// Construtor ergonômico para Bullet (SVG leve, 0 B ECharts) ou Medidor/Gauge (`gauge_bullet`, Onda 8, D31).
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub fn gauge_bullet(
        id: WidgetId,
        title: Option<String>,
        layout: GridRect,
        type_id: TypeId,
        value_field_id: Option<FieldId>,
        agg: DashboardAggKind,
        variant: &str,
        target_value: Option<f64>,
    ) -> Self {
        let b = match value_field_id {
            Some(fid) => {
                let accepted = if matches!(agg, DashboardAggKind::Sum | DashboardAggKind::Avg) {
                    vec![ScalarKind::Number]
                } else {
                    Vec::new()
                };
                WidgetFieldBinding::field("value", type_id, fid, accepted)
            }
            None => WidgetFieldBinding::block("value", type_id),
        };
        Self {
            id,
            widget_type: "gauge_bullet".to_string(),
            title,
            page_id: None,
            layout,
            bindings: vec![b],
            config: serde_json::json!({
                "agg": agg,
                "variant": variant,
                "target_value": target_value,
                "min_value": 0,
                "max_value": null,
                "higher_is_better": true,
            }),
        }
    }

    /// Construtor ergonômico para Tabela Dinâmica (`pivot_table`, Onda 9, D34 — 0 B ECharts).
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub fn pivot_table(
        id: WidgetId,
        title: Option<String>,
        layout: GridRect,
        type_id: TypeId,
        row_dim_fields: Vec<FieldId>,
        col_dim_field: Option<FieldId>,
        value_fields: Vec<(Option<FieldId>, DashboardAggKind)>,
    ) -> Self {
        let mut bindings = Vec::new();
        for rfid in row_dim_fields {
            bindings.push(WidgetFieldBinding::field(
                "row_dim",
                type_id,
                rfid,
                Vec::new(),
            ));
        }
        if let Some(cfid) = col_dim_field {
            bindings.push(WidgetFieldBinding::field(
                "col_dim",
                type_id,
                cfid,
                Vec::new(),
            ));
        }
        for (vfid_opt, agg) in value_fields {
            let accepted = if matches!(agg, DashboardAggKind::Sum | DashboardAggKind::Avg) {
                vec![ScalarKind::Number]
            } else {
                Vec::new()
            };
            let opts = serde_json::json!({ "agg": agg });
            let b = match vfid_opt {
                Some(vfid) => {
                    WidgetFieldBinding::field("value", type_id, vfid, accepted).with_options(opts)
                }
                None => WidgetFieldBinding::block("value", type_id).with_options(opts),
            };
            bindings.push(b);
        }
        Self {
            id,
            widget_type: "pivot_table".to_string(),
            title,
            page_id: None,
            layout,
            bindings,
            config: serde_json::json!({
                "max_cols": 40,
                "show_row_totals": true,
                "show_col_totals": true,
                "conditional_rules": [],
            }),
        }
    }

    /// Construtor ergonômico para Treemap (`treemap`, Onda 9, D32).
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub fn treemap(
        id: WidgetId,
        title: Option<String>,
        layout: GridRect,
        type_id: TypeId,
        category_field_id: FieldId,
        sub_category_field_id: Option<FieldId>,
        value_field_id: Option<FieldId>,
        agg: DashboardAggKind,
    ) -> Self {
        let mut bindings = vec![WidgetFieldBinding::field(
            "category",
            type_id,
            category_field_id,
            Vec::new(),
        )];
        if let Some(sfid) = sub_category_field_id {
            bindings.push(WidgetFieldBinding::field(
                "sub_category",
                type_id,
                sfid,
                Vec::new(),
            ));
        }
        if let Some(vfid) = value_field_id {
            let accepted = if matches!(agg, DashboardAggKind::Sum | DashboardAggKind::Avg) {
                vec![ScalarKind::Number]
            } else {
                Vec::new()
            };
            bindings.push(WidgetFieldBinding::field("value", type_id, vfid, accepted));
        }
        Self {
            id,
            widget_type: "treemap".to_string(),
            title,
            page_id: None,
            layout,
            bindings,
            config: serde_json::json!({
                "agg": agg,
                "max_items": 40,
                "group_others": true,
            }),
        }
    }

    /// Construtor ergonômico para Mapa de Calor (`heatmap`, Onda 9, D32).
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub fn heatmap(
        id: WidgetId,
        title: Option<String>,
        layout: GridRect,
        type_id: TypeId,
        x_field_id: FieldId,
        y_field_id: FieldId,
        value_field_id: Option<FieldId>,
        agg: DashboardAggKind,
    ) -> Self {
        let mut bindings = vec![
            WidgetFieldBinding::field("x", type_id, x_field_id, Vec::new()),
            WidgetFieldBinding::field("y", type_id, y_field_id, Vec::new()),
        ];
        if let Some(vfid) = value_field_id {
            let accepted = if matches!(agg, DashboardAggKind::Sum | DashboardAggKind::Avg) {
                vec![ScalarKind::Number]
            } else {
                Vec::new()
            };
            bindings.push(WidgetFieldBinding::field("value", type_id, vfid, accepted));
        }
        Self {
            id,
            widget_type: "heatmap".to_string(),
            title,
            page_id: None,
            layout,
            bindings,
            config: serde_json::json!({
                "agg": agg,
                "max_x": 30,
                "max_y": 30,
                "scale": "sequential",
                "date_granularity": "month",
            }),
        }
    }

    /// Construtor ergonômico para Funil (`funnel`, Onda 9, D32).
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub fn funnel(
        id: WidgetId,
        title: Option<String>,
        layout: GridRect,
        type_id: TypeId,
        category_field_id: FieldId,
        value_field_id: Option<FieldId>,
        agg: DashboardAggKind,
    ) -> Self {
        let mut bindings = vec![WidgetFieldBinding::field(
            "category",
            type_id,
            category_field_id,
            Vec::new(),
        )];
        if let Some(vfid) = value_field_id {
            let accepted = if matches!(agg, DashboardAggKind::Sum | DashboardAggKind::Avg) {
                vec![ScalarKind::Number]
            } else {
                Vec::new()
            };
            bindings.push(WidgetFieldBinding::field("value", type_id, vfid, accepted));
        }
        Self {
            id,
            widget_type: "funnel".to_string(),
            title,
            page_id: None,
            layout,
            bindings,
            config: serde_json::json!({
                "agg": agg,
                "sort": "value_desc",
                "show_values": true,
            }),
        }
    }
    /// Vincula este widget a uma página específica (D38).
    #[must_use]
    pub fn with_page(mut self, page_id: impl Into<String>) -> Self {
        self.page_id = Some(page_id.into());
        self
    }

    /// Construtor ergonômico para bloco editorial de título (`editorial_title`, Onda 10, D37 — 0 B ECharts).
    #[must_use]
    pub fn editorial_title(
        id: WidgetId,
        layout: GridRect,
        heading: impl Into<String>,
        subtitle: Option<String>,
    ) -> Self {
        Self {
            id,
            widget_type: "editorial_title".to_string(),
            title: None,
            page_id: None,
            layout,
            bindings: Vec::new(),
            config: serde_json::json!({
                "text": heading.into(),
                "subtitle": subtitle.unwrap_or_default(),
                "level": "h1",
                "align": "left",
            }),
        }
    }

    /// Construtor ergonômico para bloco editorial de texto (`editorial_text`, Onda 10, D37 — 0 B ECharts).
    #[must_use]
    pub fn editorial_text(
        id: WidgetId,
        title: Option<String>,
        layout: GridRect,
        body: impl Into<String>,
    ) -> Self {
        Self {
            id,
            widget_type: "editorial_text".to_string(),
            title,
            page_id: None,
            layout,
            bindings: Vec::new(),
            config: serde_json::json!({
                "text": body.into(),
                "align": "left",
            }),
        }
    }

    /// Construtor ergonômico para bloco separador (`editorial_divider`, Onda 10, D37 — 0 B ECharts).
    #[must_use]
    pub fn editorial_divider(id: WidgetId, layout: GridRect, label: Option<String>) -> Self {
        Self {
            id,
            widget_type: "editorial_divider".to_string(),
            title: None,
            page_id: None,
            layout,
            bindings: Vec::new(),
            config: serde_json::json!({
                "label": label.unwrap_or_default(),
            }),
        }
    }

    /// Construtor ergonômico para bloco de imagem/logotipo (`editorial_image`, Onda 10, D37 — 0 B ECharts).
    #[must_use]
    pub fn editorial_image(
        id: WidgetId,
        title: Option<String>,
        layout: GridRect,
        asset_sha256: Option<String>,
        alt: impl Into<String>,
    ) -> Self {
        Self {
            id,
            widget_type: "editorial_image".to_string(),
            title,
            page_id: None,
            layout,
            bindings: Vec::new(),
            config: serde_json::json!({
                "asset_sha256": asset_sha256.unwrap_or_default(),
                "alt": alt.into(),
                "object_fit": "contain",
            }),
        }
    }
}

/// Página de um dashboard com múltiplas páginas (D38).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DashboardPage {
    pub id: String,
    pub name: String,
}

/// Imagem editorial sanitizada e deduplicada por SHA-256 (D37).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DashboardImageAsset {
    pub sha256: String,
    pub mime: String,
    pub data_base64: String,
    pub size_bytes: usize,
}

/// Vínculo explícito entre campos de duas abas de dados em um dashboard multi-abas (`D41`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DashboardSheetLink {
    pub id: String,
    pub from_sheet_id: SheetId,
    pub from_type_id: TypeId,
    pub from_field_id: FieldId,
    pub to_sheet_id: SheetId,
    pub to_type_id: TypeId,
    pub to_field_id: FieldId,
}

/// Definição completa do dashboard v2 vinculado a uma aba (`DASHBOARD_SCHEMA_VERSION = 2`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DashboardDef {
    pub version: u32,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default = "default_grid_columns")]
    pub grid_columns: u8,
    /// `false` (padrão, P4) inclui todos os registros da aba; `true` respeita o filtro da grade.
    #[serde(default)]
    pub respect_sheet_filter: bool,
    /// Cópia completa da paleta ativa salva no `.eda` e embutida (somente ela) no HTML exportado.
    #[serde(default = "default_dashboard_palette")]
    pub palette: DashboardPalette,
    /// Páginas do dashboard (vazio = página única implícita).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pages: Vec<DashboardPage>,
    /// Imagens editoriais deduplicadas por SHA-256 (somente PNG/JPEG/WebP sem EXIF).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub assets: Vec<DashboardImageAsset>,
    /// Vínculos explícitos entre abas para propagação opcional de filtros (`D41`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sheet_links: Vec<DashboardSheetLink>,
    #[serde(default)]
    pub widgets: Vec<DashboardWidget>,
}

impl Default for DashboardDef {
    fn default() -> Self {
        Self::new_empty()
    }
}

/// Problema detectado ao validar um `DashboardDef` contra o `Schema` atual (sem apagar widgets).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DashboardIssueKind {
    MissingSheet {
        sheet_id: SheetId,
    },
    MissingBlock {
        type_id: TypeId,
    },
    MissingField {
        type_id: TypeId,
        field_id: FieldId,
    },
    IncompatibleFieldKind {
        type_id: TypeId,
        field_id: FieldId,
        found: ScalarKind,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DashboardSchemaIssue {
    pub widget_id: WidgetId,
    pub kind: DashboardIssueKind,
}

impl DashboardDef {
    #[must_use]
    pub fn new_empty() -> Self {
        Self {
            version: DASHBOARD_SCHEMA_VERSION,
            title: None,
            grid_columns: DEFAULT_DASHBOARD_GRID_COLUMNS,
            respect_sheet_filter: false,
            palette: DashboardPalette::default_nestor(),
            pages: Vec::new(),
            assets: Vec::new(),
            sheet_links: Vec::new(),
            widgets: Vec::new(),
        }
    }

    /// Retorna uma cópia contendo apenas os `assets` efetivamente referenciados por widgets
    /// `editorial_image` (garante que imagens excluídas não vazem no HTML exportado).
    #[must_use]
    pub fn prune_unused_assets(&self) -> Self {
        let used: HashSet<&str> = self
            .widgets
            .iter()
            .filter(|w| w.widget_type == "editorial_image")
            .filter_map(|w| w.config.get("asset_sha256").and_then(|v| v.as_str()))
            .filter(|s| !s.is_empty())
            .collect();
        let mut copy = self.clone();
        copy.assets.retain(|a| used.contains(a.sha256.as_str()));
        copy
    }

    /// Indica se o dashboard possui ao menos um componente que exige Apache ECharts (`D27`).
    #[must_use]
    pub fn requires_echarts(&self) -> bool {
        self.widgets.iter().any(DashboardWidget::needs_echarts)
    }

    /// Conjunto de todos os blocos (`TypeId`) referenciados diretamente pelos bindings dos widgets.
    #[must_use]
    pub fn referenced_types(&self) -> HashSet<TypeId> {
        let mut out = HashSet::new();
        for w in &self.widgets {
            for b in &w.bindings {
                out.insert(b.type_id);
            }
        }
        out
    }

    /// Conjunto de todos os campos escalares (`FieldId`) efetivamente escolhidos nos bindings dos widgets.
    #[must_use]
    pub fn referenced_fields(&self) -> HashSet<FieldId> {
        let mut out = HashSet::new();
        for w in &self.widgets {
            for b in &w.bindings {
                if let Some(fid) = b.field_id {
                    out.insert(fid);
                }
            }
        }
        out
    }

    /// Lista ordenada e sem duplicatas das abas de origem explicitamente referenciadas (`b.sheet_id = Some(...)`),
    /// usada em abas `SheetKind::Dashboard` para carregar e projetar apenas as abas usadas.
    #[must_use]
    pub fn explicit_referenced_sheets(&self) -> Vec<SheetId> {
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for w in &self.widgets {
            for b in &w.bindings {
                if let Some(sid) = b.sheet_id {
                    if seen.insert(sid) {
                        out.push(sid);
                    }
                }
            }
        }
        for lk in &self.sheet_links {
            if seen.insert(lk.from_sheet_id) {
                out.push(lk.from_sheet_id);
            }
            if seen.insert(lk.to_sheet_id) {
                out.push(lk.to_sheet_id);
            }
        }
        out.sort_by_key(|s| s.0);
        out
    }

    /// Conjunto de `TypeId` referenciados por bindings e vínculos (`sheet_links`) pertencentes à aba `target_sheet`.
    #[must_use]
    pub fn referenced_types_for_sheet(
        &self,
        target_sheet: SheetId,
        default_sheet: SheetId,
    ) -> HashSet<TypeId> {
        let mut out = HashSet::new();
        for w in &self.widgets {
            for b in &w.bindings {
                if b.sheet_id.unwrap_or(default_sheet) == target_sheet {
                    out.insert(b.type_id);
                }
            }
        }
        for lk in &self.sheet_links {
            if lk.from_sheet_id == target_sheet {
                out.insert(lk.from_type_id);
            }
            if lk.to_sheet_id == target_sheet {
                out.insert(lk.to_type_id);
            }
        }
        out
    }

    /// Conjunto de `FieldId` referenciados por bindings e vínculos (`sheet_links`) pertencentes à aba `target_sheet`.
    #[must_use]
    pub fn referenced_fields_for_sheet(
        &self,
        target_sheet: SheetId,
        default_sheet: SheetId,
    ) -> HashSet<FieldId> {
        let mut out = HashSet::new();
        for w in &self.widgets {
            for b in &w.bindings {
                if b.sheet_id.unwrap_or(default_sheet) == target_sheet {
                    if let Some(fid) = b.field_id {
                        out.insert(fid);
                    }
                }
            }
        }
        for lk in &self.sheet_links {
            if lk.from_sheet_id == target_sheet {
                out.insert(lk.from_field_id);
            }
            if lk.to_sheet_id == target_sheet {
                out.insert(lk.to_field_id);
            }
        }
        out
    }

    /// Retorna `(widget_id, título_opcional, widget_type)` de todos os widgets vinculados à aba `sheet_id`.
    #[must_use]
    pub fn widgets_referencing_sheet(
        &self,
        sheet_id: SheetId,
    ) -> Vec<(WidgetId, Option<String>, String)> {
        let mut out = Vec::new();
        for w in &self.widgets {
            if w.bindings.iter().any(|b| b.sheet_id == Some(sheet_id)) {
                out.push((w.id, w.title.clone(), w.widget_type.clone()));
            }
        }
        out
    }

    /// Re-vincula todos os bindings que apontam para `from_sheet` para apontar para `to_sheet`,
    /// tentando casar blocos e campos por nome (case-insensitive) quando os schemas forem compatíveis.
    /// Retorna quantos widgets foram atualizados.
    pub fn rebind_sheet(
        &mut self,
        from_sheet: SheetId,
        to_sheet: SheetId,
        from_schema: Option<&Schema>,
        to_schema: &Schema,
    ) -> usize {
        let mut updated_widgets = 0usize;
        for w in &mut self.widgets {
            let mut touched = false;
            for b in &mut w.bindings {
                if b.sheet_id != Some(from_sheet) {
                    continue;
                }
                touched = true;
                b.sheet_id = Some(to_sheet);

                let old_type_name = from_schema
                    .and_then(|s| s.type_def(b.type_id))
                    .map(|td| td.name.to_lowercase());
                let matched_tid = old_type_name
                    .as_deref()
                    .and_then(|old_name| {
                        to_schema.preorder_types().into_iter().find_map(|(tid, _)| {
                            let td = to_schema.type_def(tid)?;
                            (td.name.to_lowercase() == old_name).then_some(tid)
                        })
                    })
                    .unwrap_or(to_schema.root_type);

                let old_field_name = b.field_id.and_then(|fid| {
                    from_schema
                        .and_then(|s| s.type_def(b.type_id))
                        .and_then(|td| td.field(fid))
                        .map(|f| f.name.to_lowercase())
                });
                b.type_id = matched_tid;
                if let Some(old_fn) = old_field_name {
                    if let Some(td_new) = to_schema.type_def(matched_tid) {
                        if let Some(matched_f) = td_new.scalar_fields().find(|f| {
                            f.name.to_lowercase() == old_fn
                                && (b.accepted_kinds.is_empty()
                                    || f.scalar_kind()
                                        .is_some_and(|sk| b.accepted_kinds.contains(&sk)))
                        }) {
                            b.field_id = Some(matched_f.id);
                        }
                    }
                }
            }
            if touched {
                updated_widgets += 1;
            }
        }
        updated_widgets
    }

    /// Valida todos os `bindings` do dashboard contra múltiplos schemas por aba (para `SheetKind::Dashboard`).
    #[must_use]
    pub fn validate_against_schemas(
        &self,
        default_sheet_id: SheetId,
        schemas: &HashMap<SheetId, &Schema>,
    ) -> Vec<DashboardSchemaIssue> {
        let mut issues = Vec::new();
        for w in &self.widgets {
            let mut reported_missing_sheets: HashSet<SheetId> = HashSet::new();
            let mut reported_missing_blocks: HashSet<(SheetId, TypeId)> = HashSet::new();
            let mut reported_missing_fields: HashSet<(SheetId, TypeId, FieldId)> = HashSet::new();
            for b in &w.bindings {
                let sid = b.sheet_id.unwrap_or(default_sheet_id);
                let Some(schema) = schemas.get(&sid) else {
                    if reported_missing_sheets.insert(sid) {
                        issues.push(DashboardSchemaIssue {
                            widget_id: w.id,
                            kind: DashboardIssueKind::MissingSheet { sheet_id: sid },
                        });
                    }
                    continue;
                };
                let Some(td) = schema.type_def(b.type_id) else {
                    if reported_missing_blocks.insert((sid, b.type_id)) {
                        issues.push(DashboardSchemaIssue {
                            widget_id: w.id,
                            kind: DashboardIssueKind::MissingBlock { type_id: b.type_id },
                        });
                    }
                    continue;
                };
                if let Some(fid) = b.field_id {
                    let Some(fdef) = td.field(fid) else {
                        if reported_missing_fields.insert((sid, b.type_id, fid)) {
                            issues.push(DashboardSchemaIssue {
                                widget_id: w.id,
                                kind: DashboardIssueKind::MissingField {
                                    type_id: b.type_id,
                                    field_id: fid,
                                },
                            });
                        }
                        continue;
                    };
                    let Some(sk) = fdef.scalar_kind() else {
                        if reported_missing_fields.insert((sid, b.type_id, fid)) {
                            issues.push(DashboardSchemaIssue {
                                widget_id: w.id,
                                kind: DashboardIssueKind::MissingField {
                                    type_id: b.type_id,
                                    field_id: fid,
                                },
                            });
                        }
                        continue;
                    };
                    if !b.accepted_kinds.is_empty() && !b.accepted_kinds.contains(&sk) {
                        issues.push(DashboardSchemaIssue {
                            widget_id: w.id,
                            kind: DashboardIssueKind::IncompatibleFieldKind {
                                type_id: b.type_id,
                                field_id: fid,
                                found: sk,
                            },
                        });
                    }
                }
            }
        }
        issues
    }

    /// Remapeia deterministicamente `WidgetId`, `TypeId` e `FieldId` para duplicação de aba
    /// (`clone_sheet_deterministic`), operando genericamente sobre `bindings` sem `match` por widget.
    #[must_use]
    pub fn remap_ids_deterministic(
        &self,
        id_seed: [u8; 16],
        type_map: &HashMap<TypeId, TypeId>,
        field_map: &HashMap<FieldId, FieldId>,
    ) -> Self {
        const TAG_WIDGET: u8 = 7;
        let map_t = |tid: TypeId| type_map.get(&tid).copied().unwrap_or(tid);
        let map_f = |fid: FieldId| field_map.get(&fid).copied().unwrap_or(fid);

        let widgets = self
            .widgets
            .iter()
            .map(|w| {
                let new_id = WidgetId::from_uuid(derive_cloned_uuid(id_seed, TAG_WIDGET, w.id.0));
                let bindings = w
                    .bindings
                    .iter()
                    .map(|b| WidgetFieldBinding {
                        slot: b.slot.clone(),
                        sheet_id: b.sheet_id,
                        type_id: map_t(b.type_id),
                        field_id: b.field_id.map(map_f),
                        accepted_kinds: b.accepted_kinds.clone(),
                        options: b.options.clone(),
                    })
                    .collect();
                DashboardWidget {
                    id: new_id,
                    widget_type: w.widget_type.clone(),
                    title: w.title.clone(),
                    page_id: None,
                    layout: w.layout,
                    bindings,
                    config: w.config.clone(),
                }
            })
            .collect();

        Self {
            version: self.version,
            title: self.title.clone(),
            grid_columns: self.grid_columns,
            respect_sheet_filter: self.respect_sheet_filter,
            palette: self.palette.clone(),
            pages: self.pages.clone(),
            assets: self.assets.clone(),
            sheet_links: self.sheet_links.clone(),
            widgets,
        }
    }

    /// Valida todos os `bindings` do dashboard contra o `Schema` atual (sem `match` por tipo de widget).
    #[must_use]
    pub fn validate_against_schema(&self, schema: &Schema) -> Vec<DashboardSchemaIssue> {
        let mut issues = Vec::new();
        for w in &self.widgets {
            let mut reported_missing_blocks: HashSet<TypeId> = HashSet::new();
            let mut reported_missing_fields: HashSet<(TypeId, FieldId)> = HashSet::new();
            for b in &w.bindings {
                let Some(td) = schema.type_def(b.type_id) else {
                    if reported_missing_blocks.insert(b.type_id) {
                        issues.push(DashboardSchemaIssue {
                            widget_id: w.id,
                            kind: DashboardIssueKind::MissingBlock { type_id: b.type_id },
                        });
                    }
                    continue;
                };
                if let Some(fid) = b.field_id {
                    let Some(fdef) = td.field(fid) else {
                        if reported_missing_fields.insert((b.type_id, fid)) {
                            issues.push(DashboardSchemaIssue {
                                widget_id: w.id,
                                kind: DashboardIssueKind::MissingField {
                                    type_id: b.type_id,
                                    field_id: fid,
                                },
                            });
                        }
                        continue;
                    };
                    let Some(sk) = fdef.scalar_kind() else {
                        if reported_missing_fields.insert((b.type_id, fid)) {
                            issues.push(DashboardSchemaIssue {
                                widget_id: w.id,
                                kind: DashboardIssueKind::MissingField {
                                    type_id: b.type_id,
                                    field_id: fid,
                                },
                            });
                        }
                        continue;
                    };
                    if !b.accepted_kinds.is_empty() && !b.accepted_kinds.contains(&sk) {
                        issues.push(DashboardSchemaIssue {
                            widget_id: w.id,
                            kind: DashboardIssueKind::IncompatibleFieldKind {
                                type_id: b.type_id,
                                field_id: fid,
                                found: sk,
                            },
                        });
                    }
                }
            }
        }
        issues
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::{FieldDef, TypeDef};

    fn make_schema() -> (Schema, TypeId, FieldId, FieldId, TypeId, FieldId) {
        let f_item_qtd = FieldDef::scalar("Quantidade", ScalarKind::Number);
        let f_item_qtd_id = f_item_qtd.id;
        let child = TypeDef::new("Item", vec![f_item_qtd]);
        let child_id = child.id;

        let f_nome = FieldDef::scalar("Cliente", ScalarKind::Text);
        let f_nome_id = f_nome.id;
        let f_valor = FieldDef::scalar("Valor", ScalarKind::Number);
        let f_valor_id = f_valor.id;
        let f_itens = FieldDef::list("Itens", child_id);
        let root = TypeDef::new("Pedido", vec![f_nome, f_valor, f_itens]);
        let root_id = root.id;

        let schema =
            Schema::from_types(root_id, HashMap::from([(root_id, root), (child_id, child)]));
        (
            schema,
            root_id,
            f_nome_id,
            f_valor_id,
            child_id,
            f_item_qtd_id,
        )
    }

    #[test]
    fn builtin_palettes_have_zero_wcag_contrast_warnings() {
        for pal in builtin_dashboard_palettes() {
            let mut cloned = pal.clone();
            assert!(
                cloned.validate_and_normalize().is_ok(),
                "paleta embutida {} falhou validação",
                pal.id
            );
            let warnings = check_palette_contrast(&pal);
            assert!(
                warnings.is_empty(),
                "paleta embutida {} gerou avisos de contraste: {warnings:?}",
                pal.id
            );
        }
    }

    #[test]
    fn low_contrast_palette_warns_without_blocking_validation() {
        let mut pal = DashboardPalette::default_nestor();
        pal.id = "custom-low".to_string();
        pal.name = "Baixo Contraste".to_string();
        pal.builtin = false;
        pal.light.text = "#CCCCCC".to_string(); // muito claro em fundo #FFFFFF
        assert!(pal.validate_and_normalize().is_ok());
        let warnings = check_palette_contrast(&pal);
        assert!(
            warnings
                .iter()
                .any(|w| w.variant == "light" && w.pair == "text/surface"),
            "esperava aviso para text/surface em light, obtido: {warnings:?}"
        );
    }

    #[test]
    fn palette_json_export_import_roundtrip_and_rejects_bad_hex() {
        let mut pal = DashboardPalette::corporate();
        pal.id = "minha-paleta".to_string();
        pal.name = "Minha Paleta".to_string();
        pal.builtin = false;
        let exp = DashboardPaletteExport::from_palette(pal.clone());
        let json = serde_json::to_string_pretty(&exp).unwrap();
        let imported = DashboardPaletteExport::parse_json(&json).unwrap();
        assert_eq!(imported, pal);
        assert!(!imported.builtin);

        let bad_json = json.replace("#1D4E89", "rgb(1,2,3)");
        assert!(DashboardPaletteExport::parse_json(&bad_json).is_err());
    }

    #[test]
    fn dashboard_v2_generic_bindings_validate_remap_and_unknown_widget_roundtrip() {
        let (mut schema, root_id, f_nome, f_valor, child_id, f_item_qtd) = make_schema();
        let mut dash = DashboardDef::new_empty();
        assert!(!dash.requires_echarts());

        let kpi_id = WidgetId::new();
        dash.widgets.push(DashboardWidget::kpi(
            kpi_id,
            Some("Total".into()),
            GridRect::new(0, 0, 4, 2),
            root_id,
            Some(f_valor),
            DashboardAggKind::Sum,
        ));
        dash.widgets.push(DashboardWidget::nested_table(
            WidgetId::new(),
            Some("Tabela".into()),
            GridRect::new(0, 2, 12, 6),
            root_id,
            vec![
                (root_id, vec![f_nome], true),
                (child_id, vec![f_item_qtd], false),
            ],
            true,
        ));
        // Widget futuro desconhecido com binding genérico funciona sem tocar em nenhum match!
        let custom_id = WidgetId::new();
        dash.widgets.push(DashboardWidget {
            id: custom_id,
            widget_type: "future_sankey".to_string(),
            title: Some("Futuro".into()),
            page_id: None,
            layout: GridRect::new(4, 0, 8, 2),
            bindings: vec![WidgetFieldBinding::field(
                "weight",
                child_id,
                f_item_qtd,
                vec![ScalarKind::Number],
            )],
            config: serde_json::json!({ "custom_flag": 42 }),
        });

        assert!(!dash.requires_echarts());
        assert_eq!(dash.referenced_types(), HashSet::from([root_id, child_id]));
        assert_eq!(
            dash.referenced_fields(),
            HashSet::from([f_nome, f_valor, f_item_qtd])
        );
        assert!(dash.validate_against_schema(&schema).is_empty());

        // Roundtrip preserva widget desconhecido intacto
        let json = serde_json::to_string(&dash).unwrap();
        let parsed: DashboardDef = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, dash);

        // Adicionar bar_chart ativa requires_echarts()
        dash.widgets.push(DashboardWidget::bar_chart(
            WidgetId::new(),
            Some("Por cliente".into()),
            GridRect::new(0, 8, 6, 4),
            root_id,
            f_nome,
            Some(f_valor),
            DashboardAggKind::Sum,
        ));
        assert!(dash.requires_echarts());

        // Remover campo detectado sem apagar widget
        schema
            .type_def_mut(root_id)
            .unwrap()
            .fields
            .retain(|f| f.id != f_valor);
        let issues = dash.validate_against_schema(&schema);
        assert!(issues.iter().any(|i| {
            i.widget_id == kpi_id
                && matches!(
                    i.kind,
                    DashboardIssueKind::MissingField { field_id, .. } if field_id == f_valor
                )
        }));

        // Remapeamento determinístico remapeia inclusive o widget futuro desconhecido
        let new_root = TypeId::new();
        let new_child = TypeId::new();
        let new_val = FieldId::new();
        let new_qtd = FieldId::new();
        let tmap = HashMap::from([(root_id, new_root), (child_id, new_child)]);
        let fmap = HashMap::from([(f_valor, new_val), (f_item_qtd, new_qtd)]);
        let cloned_a = dash.remap_ids_deterministic([42u8; 16], &tmap, &fmap);
        let cloned_b = dash.remap_ids_deterministic([42u8; 16], &tmap, &fmap);
        assert_eq!(cloned_a, cloned_b);
        assert_ne!(cloned_a.widgets[0].id, kpi_id);
        assert_eq!(cloned_a.widgets[2].bindings[0].type_id, new_child);
        assert_eq!(cloned_a.widgets[2].bindings[0].field_id, Some(new_qtd));
    }

    #[test]
    fn multi_sheet_validation_rebind_and_widgets_referencing_sheet() {
        let (schema_a, root_a, _nome_a, valor_a, _, _) = make_schema();
        let (schema_b, root_b, _nome_b, valor_b, _, _) = make_schema();
        let s_a = SheetId::new();
        let s_b = SheetId::new();
        let s_dash = SheetId::new();

        let w_a = WidgetId::from_u128(10);
        let w_b = WidgetId::from_u128(20);
        let mut dash = DashboardDef {
            title: Some("Multi".into()),
            widgets: vec![
                DashboardWidget::kpi(
                    w_a,
                    Some("KPI A".into()),
                    GridRect::new(0, 0, 6, 2),
                    root_a,
                    Some(valor_a),
                    DashboardAggKind::Sum,
                )
                .with_sheet(s_a),
                DashboardWidget::kpi(
                    w_b,
                    Some("KPI B".into()),
                    GridRect::new(6, 0, 6, 2),
                    root_b,
                    Some(valor_b),
                    DashboardAggKind::Sum,
                )
                .with_sheet(s_b),
            ],
            ..DashboardDef::new_empty()
        };

        assert_eq!(dash.explicit_referenced_sheets().len(), 2);
        assert_eq!(dash.widgets_referencing_sheet(s_a).len(), 1);
        assert_eq!(dash.widgets_referencing_sheet(s_a)[0].0, w_a);

        // Com ambos os schemas presentes -> 0 problemas
        let both = HashMap::from([(s_a, &schema_a), (s_b, &schema_b)]);
        assert!(dash.validate_against_schemas(s_dash, &both).is_empty());

        // Sem schema_a -> MissingSheet em w_a (sem afetar w_b)
        let only_b = HashMap::from([(s_b, &schema_b)]);
        let issues = dash.validate_against_schemas(s_dash, &only_b);
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].widget_id, w_a);
        assert!(matches!(
            issues[0].kind,
            DashboardIssueKind::MissingSheet { sheet_id } if sheet_id == s_a
        ));

        // Re-vincular s_a -> s_b casa bloco "Pedido" e campo "Valor" por nome e zera problemas!
        let rebound = dash.rebind_sheet(s_a, s_b, Some(&schema_a), &schema_b);
        assert_eq!(rebound, 1);
        assert!(dash.validate_against_schemas(s_dash, &only_b).is_empty());
        assert_eq!(dash.widgets[0].bindings[0].sheet_id, Some(s_b));
        assert_eq!(dash.widgets[0].bindings[0].type_id, root_b);
        assert_eq!(dash.widgets[0].bindings[0].field_id, Some(valor_b));
    }
}
