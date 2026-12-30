// SPDX-License-Identifier: GPL-3.0-or-later
//! Importação de paletas de cores de temas do Microsoft Office (`.thmx`, `.docx`, `.pptx`) (§4A.3).
//!
//! Lê apenas o esquema de cores `<a:clrScheme>` dentro de `theme/theme1.xml` (ou equivalente em
//! `word/theme/` e `ppt/theme/`), com limite rígido de 512 KiB no XML descomprimido contra
//! bombas ZIP, mapeando `dk1`, `lt1`, `dk2`, `lt2` e `accent1`..`accent6` para `DashboardPalette`
//! (variantes clara e escura ajustada para contraste).

use std::io::{Cursor, Read};

use nestor_core::{DashboardPalette, PaletteScales, PaletteVariant};
use quick_xml::events::Event;
use quick_xml::Reader;

/// Limite máximo de bytes descomprimidos aceitos para o XML de tema (proteção contra ZIP bomb).
pub const MAX_THEME_XML_BYTES: u64 = 512 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OfficeThemeError {
    InvalidArchive(String),
    ThemeNotFound,
    XmlTooLarge,
    MalformedXml(String),
    NoColorsFound,
}

impl std::fmt::Display for OfficeThemeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidArchive(m) => write!(f, "Arquivo Office/ZIP inválido: {m}"),
            Self::ThemeNotFound => {
                write!(f, "Nenhum arquivo theme*.xml encontrado no pacote Office.")
            }
            Self::XmlTooLarge => write!(f, "XML de tema excede o limite seguro de 512 KiB."),
            Self::MalformedXml(m) => write!(f, "XML de tema inválido: {m}"),
            Self::NoColorsFound => {
                write!(
                    f,
                    "Esquema de cores <a:clrScheme> não contém cores válidas."
                )
            }
        }
    }
}

impl std::error::Error for OfficeThemeError {}

/// Extrai e converte o tema de cores de um arquivo `.thmx`, `.docx` ou `.pptx` em `DashboardPalette`.
pub fn import_office_theme_palette(
    zip_bytes: &[u8],
    fallback_name: Option<&str>,
) -> Result<DashboardPalette, OfficeThemeError> {
    let mut archive = zip::ZipArchive::new(Cursor::new(zip_bytes))
        .map_err(|e| OfficeThemeError::InvalidArchive(e.to_string()))?;

    let mut target_idx: Option<usize> = None;
    for i in 0..archive.len() {
        let entry = archive
            .by_index(i)
            .map_err(|e| OfficeThemeError::InvalidArchive(e.to_string()))?;
        let name = entry
            .name()
            .map_err(|e| OfficeThemeError::InvalidArchive(e.to_string()))?
            .to_ascii_lowercase();
        if name == "theme/theme/theme1.xml"
            || name == "theme/theme1.xml"
            || name == "word/theme/theme1.xml"
            || name == "ppt/theme/theme1.xml"
            || (name.ends_with(".xml") && name.contains("/theme/theme"))
        {
            target_idx = Some(i);
            break;
        }
    }
    let idx = target_idx.ok_or(OfficeThemeError::ThemeNotFound)?;
    let entry = archive
        .by_index(idx)
        .map_err(|e| OfficeThemeError::InvalidArchive(e.to_string()))?;
    if entry.size() > MAX_THEME_XML_BYTES {
        return Err(OfficeThemeError::XmlTooLarge);
    }

    let mut xml_buf = Vec::new();
    entry
        .take(MAX_THEME_XML_BYTES + 1)
        .read_to_end(&mut xml_buf)
        .map_err(|e| OfficeThemeError::InvalidArchive(e.to_string()))?;
    if xml_buf.len() as u64 > MAX_THEME_XML_BYTES {
        return Err(OfficeThemeError::XmlTooLarge);
    }

    parse_clr_scheme_xml(&xml_buf, fallback_name)
}

fn parse_clr_scheme_xml(
    xml: &[u8],
    fallback_name: Option<&str>,
) -> Result<DashboardPalette, OfficeThemeError> {
    let mut reader = Reader::from_reader(xml);
    reader.config_mut().trim_text(true);
    let mut buf = Vec::new();

    let mut in_scheme = false;
    let mut scheme_name: Option<String> = None;
    let mut current_slot: Option<String> = None;
    let mut colors = std::collections::HashMap::<String, String>::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) | Ok(Event::Empty(ref e)) => {
                let local = local_name_ascii(e.local_name().as_ref());
                if local == "clrscheme" {
                    in_scheme = true;
                    for attr in e.attributes().flatten() {
                        if local_name_ascii(attr.key.local_name().as_ref()) == "name" {
                            let v: &str = attr.value.as_ref();
                            let t = v.trim();
                            if !t.is_empty() {
                                scheme_name = Some(t.to_string());
                            }
                        }
                    }
                } else if in_scheme {
                    if matches!(
                        local.as_str(),
                        "dk1"
                            | "lt1"
                            | "dk2"
                            | "lt2"
                            | "accent1"
                            | "accent2"
                            | "accent3"
                            | "accent4"
                            | "accent5"
                            | "accent6"
                    ) {
                        current_slot = Some(local);
                    } else if let Some(ref slot) = current_slot {
                        if local == "srgbclr" || local == "sysclr" {
                            let mut val_hex: Option<String> = None;
                            let mut last_clr: Option<String> = None;
                            for attr in e.attributes().flatten() {
                                let k = local_name_ascii(attr.key.local_name().as_ref());
                                let v: &str = attr.value.as_ref();
                                if k == "val" {
                                    val_hex = normalize_office_hex(v);
                                } else if k == "lastclr" {
                                    last_clr = normalize_office_hex(v);
                                }
                            }
                            if let Some(hex) = last_clr.or(val_hex) {
                                colors.entry(slot.clone()).or_insert(hex);
                            }
                        }
                    }
                }
            }
            Ok(Event::End(ref e)) => {
                let local = local_name_ascii(e.local_name().as_ref());
                if local == "clrscheme" {
                    in_scheme = false;
                    current_slot = None;
                } else if current_slot.as_deref() == Some(local.as_str()) {
                    current_slot = None;
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => return Err(OfficeThemeError::MalformedXml(e.to_string())),
            _ => {}
        }
        buf.clear();
    }

    let accents: Vec<String> = (1..=6)
        .filter_map(|i| colors.get(&format!("accent{i}")).cloned())
        .collect();
    if accents.is_empty() {
        return Err(OfficeThemeError::NoColorsFound);
    }

    let dk1 = colors
        .get("dk1")
        .cloned()
        .unwrap_or_else(|| "#1f2937".to_string());
    let lt1 = colors
        .get("lt1")
        .cloned()
        .unwrap_or_else(|| "#ffffff".to_string());
    let lt2 = colors
        .get("lt2")
        .cloned()
        .unwrap_or_else(|| "#f5f7fa".to_string());
    let dk2 = colors
        .get("dk2")
        .cloned()
        .unwrap_or_else(|| "#64748b".to_string());

    let primary = accents[0].clone();
    let light_series = accents.clone();
    let dark_series: Vec<String> = accents.iter().map(|hex| lift_for_dark_mode(hex)).collect();

    let name = scheme_name
        .or_else(|| fallback_name.map(str::to_string))
        .unwrap_or_else(|| "Office Theme".to_string());
    let slug: String = name
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let id = format!("office-{}", slug.trim_matches('-'));

    let pal = DashboardPalette {
        id: if id == "office-" {
            "office-theme".to_string()
        } else {
            id
        },
        name,
        builtin: false,
        light: PaletteVariant {
            background: lt2,
            surface: lt1,
            text: dk1,
            accent: primary.clone(),
            positive: "#16a34a".to_string(),
            negative: "#dc2626".to_string(),
            neutral: dk2.clone(),
            series: light_series,
            scales: PaletteScales {
                sequential: vec![
                    blend_hex(&primary, "#ffffff", 0.80),
                    blend_hex(&primary, "#ffffff", 0.40),
                    primary.clone(),
                ],
                diverging: [
                    "#dc2626".to_string(),
                    "#f8fafc".to_string(),
                    "#16a34a".to_string(),
                ],
            },
        },
        dark: PaletteVariant {
            background: "#0f172a".to_string(),
            surface: "#1e293b".to_string(),
            text: "#f1f5f9".to_string(),
            accent: lift_for_dark_mode(&primary),
            positive: "#4ade80".to_string(),
            negative: "#f87171".to_string(),
            neutral: "#94a3b8".to_string(),
            series: dark_series,
            scales: PaletteScales {
                sequential: vec![
                    "#1e293b".to_string(),
                    blend_hex(&lift_for_dark_mode(&primary), "#1e293b", 0.35),
                    lift_for_dark_mode(&primary),
                ],
                diverging: [
                    "#f87171".to_string(),
                    "#1e293b".to_string(),
                    "#4ade80".to_string(),
                ],
            },
        },
    };
    Ok(pal)
}

fn local_name_ascii(raw: &str) -> String {
    raw.to_ascii_lowercase()
}

fn normalize_office_hex(s: &str) -> Option<String> {
    let clean = s.trim().trim_start_matches('#');
    if clean.len() == 6 && clean.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some(format!("#{}", clean.to_ascii_lowercase()))
    } else {
        None
    }
}

fn parse_rgb(hex: &str) -> (u8, u8, u8) {
    let h = hex.trim_start_matches('#');
    if h.len() != 6 {
        return (37, 99, 235);
    }
    let r = u8::from_str_radix(&h[0..2], 16).unwrap_or(37);
    let g = u8::from_str_radix(&h[2..4], 16).unwrap_or(99);
    let b = u8::from_str_radix(&h[4..6], 16).unwrap_or(235);
    (r, g, b)
}

fn blend_hex(a: &str, b: &str, t: f32) -> String {
    let (ar, ag, ab) = parse_rgb(a);
    let (br, bg, bb) = parse_rgb(b);
    let mix = |x: u8, y: u8| ((x as f32) * (1.0 - t) + (y as f32) * t).round() as u8;
    format!("#{:02x}{:02x}{:02x}", mix(ar, br), mix(ag, bg), mix(ab, bb))
}

fn lift_for_dark_mode(hex: &str) -> String {
    let (r, g, b) = parse_rgb(hex);
    let lum =
        0.2126 * (r as f32 / 255.0) + 0.7152 * (g as f32 / 255.0) + 0.0722 * (b as f32 / 255.0);
    if lum < 0.35 {
        blend_hex(hex, "#ffffff", 0.38)
    } else {
        hex.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn build_zip_with(path: &str, xml: &str) -> Vec<u8> {
        let mut cursor = Cursor::new(Vec::new());
        {
            let mut zw = zip::ZipWriter::new(&mut cursor);
            let opts = zip::write::SimpleFileOptions::default();
            zw.start_file(path, opts).unwrap();
            zw.write_all(xml.as_bytes()).unwrap();
            zw.finish().unwrap();
        }
        cursor.into_inner()
    }

    const SAMPLE_THEME_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" name="Corporativo Azul">
  <a:themeElements>
    <a:clrScheme name="Corporativo Azul">
      <a:dk1><a:sysClr val="windowText" lastClr="111827"/></a:dk1>
      <a:lt1><a:sysClr val="window" lastClr="FFFFFF"/></a:lt1>
      <a:dk2><a:srgbClr val="475569"/></a:dk2>
      <a:lt2><a:srgbClr val="F1F5F9"/></a:lt2>
      <a:accent1><a:srgbClr val="0F4C81"/></a:accent1>
      <a:accent2><a:srgbClr val="D97706"/></a:accent2>
      <a:accent3><a:srgbClr val="059669"/></a:accent3>
      <a:accent4><a:srgbClr val="7C3AED"/></a:accent4>
      <a:accent5><a:srgbClr val="DC2626"/></a:accent5>
      <a:accent6><a:srgbClr val="0891B2"/></a:accent6>
    </a:clrScheme>
  </a:themeElements>
</a:theme>"#;

    #[test]
    fn imports_thmx_docx_and_pptx_color_schemes() {
        for path in [
            "theme/theme/theme1.xml",
            "word/theme/theme1.xml",
            "ppt/theme/theme1.xml",
        ] {
            let bytes = build_zip_with(path, SAMPLE_THEME_XML);
            let pal = import_office_theme_palette(&bytes, None).unwrap();
            assert_eq!(pal.name, "Corporativo Azul");
            assert_eq!(pal.light.accent, "#0f4c81");
            assert_eq!(pal.light.series.len(), 6);
            assert_eq!(pal.light.series[1], "#d97706");
            assert_eq!(pal.dark.series.len(), 6);
            assert!(!pal.builtin);
        }
    }

    #[test]
    fn rejects_invalid_zip_and_missing_theme() {
        assert!(matches!(
            import_office_theme_palette(b"not a zip", None),
            Err(OfficeThemeError::InvalidArchive(_))
        ));
        let empty = build_zip_with("word/document.xml", "<w:document/>");
        assert_eq!(
            import_office_theme_palette(&empty, None),
            Err(OfficeThemeError::ThemeNotFound)
        );
    }
}
