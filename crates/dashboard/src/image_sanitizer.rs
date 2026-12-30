// SPDX-License-Identifier: GPL-3.0-or-later
//! Validação estrita por *magic bytes*, remoção determinística de metadados (EXIF/GPS/XMP/IPTC/texto)
//! e deduplicação por SHA-256 para imagens editoriais embutidas em dashboards (D37).
//!
//! Aceita exclusivamente **PNG**, **JPEG** e **WebP**; rejeita SVG, HTML, URLs e formatos
//! desconhecidos.

use nestor_core::DashboardImageAsset;

/// Limite máximo por imagem após sanitização (512 KiB, conforme D37).
pub const MAX_IMAGE_BYTES: usize = 512 * 1024;
/// Limite máximo acumulado de todas as imagens de um dashboard (2 MiB, conforme D37).
pub const MAX_TOTAL_ASSETS_BYTES: usize = 2 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImageSanitizeError {
    Empty,
    UnsupportedFormat,
    CorruptImage(&'static str),
    TooLarge { size: usize, max: usize },
}

impl std::fmt::Display for ImageSanitizeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Empty => write!(f, "Imagem vazia."),
            Self::UnsupportedFormat => {
                write!(f, "Formato não suportado. Use apenas PNG, JPEG ou WebP.")
            }
            Self::CorruptImage(msg) => write!(f, "Imagem inválida: {msg}"),
            Self::TooLarge { size, max } => {
                write!(f, "Imagem excede o limite ({size} B > {max} B).")
            }
        }
    }
}

impl std::error::Error for ImageSanitizeError {}

/// Valida magic bytes, remove metadados EXIF/GPS/XMP/texto e retorna `DashboardImageAsset` pronto
/// para deduplicação por SHA-256.
pub fn sanitize_and_encode_image(raw: &[u8]) -> Result<DashboardImageAsset, ImageSanitizeError> {
    if raw.is_empty() {
        return Err(ImageSanitizeError::Empty);
    }
    // Rejeita explicitamente SVG / XML / HTML mesmo com BOM ou espaços iniciais.
    let trimmed = raw
        .iter()
        .position(|&b| !b.is_ascii_whitespace())
        .map(|p| &raw[p..])
        .unwrap_or(raw);
    if trimmed.starts_with(b"<svg")
        || trimmed.starts_with(b"<?xml")
        || trimmed.starts_with(b"<!DOCTYPE")
        || trimmed.starts_with(b"<html")
    {
        return Err(ImageSanitizeError::UnsupportedFormat);
    }

    let (mime, cleaned) = if is_png(raw) {
        ("image/png", strip_png_metadata(raw)?)
    } else if is_jpeg(raw) {
        ("image/jpeg", strip_jpeg_metadata(raw)?)
    } else if is_webp(raw) {
        ("image/webp", strip_webp_metadata(raw)?)
    } else {
        return Err(ImageSanitizeError::UnsupportedFormat);
    };

    if cleaned.len() > MAX_IMAGE_BYTES {
        return Err(ImageSanitizeError::TooLarge {
            size: cleaned.len(),
            max: MAX_IMAGE_BYTES,
        });
    }

    let hash_hex = sha256_hex(&cleaned);
    let b64 = encode_base64(&cleaned);
    Ok(DashboardImageAsset {
        sha256: hash_hex,
        mime: mime.to_string(),
        data_base64: b64,
        size_bytes: cleaned.len(),
    })
}

fn is_png(b: &[u8]) -> bool {
    b.len() >= 8 && &b[..8] == b"\x89PNG\r\n\x1a\n"
}

fn is_jpeg(b: &[u8]) -> bool {
    b.len() >= 4 && b[0] == 0xFF && b[1] == 0xD8 && b[2] == 0xFF
}

fn is_webp(b: &[u8]) -> bool {
    b.len() >= 12 && &b[..4] == b"RIFF" && &b[8..12] == b"WEBP"
}

/// Mantém apenas chunks essenciais de imagem PNG (`IHDR`, `PLTE`, `tRNS`, `IDAT`, `IEND`),
/// descartando `eXIf`, `tEXt`, `iTXt`, `zTXt`, `tIME`, `pHYs`, etc.
fn strip_png_metadata(raw: &[u8]) -> Result<Vec<u8>, ImageSanitizeError> {
    let mut out = Vec::with_capacity(raw.len());
    out.extend_from_slice(&raw[..8]);
    let mut pos = 8usize;
    let mut saw_ihdr = false;
    let mut saw_iend = false;

    while pos + 12 <= raw.len() {
        let len = u32::from_be_bytes([raw[pos], raw[pos + 1], raw[pos + 2], raw[pos + 3]]) as usize;
        let ctype = &raw[pos + 4..pos + 8];
        let total = 12usize
            .checked_add(len)
            .ok_or(ImageSanitizeError::CorruptImage("chunk PNG overflow"))?;
        if pos + total > raw.len() {
            return Err(ImageSanitizeError::CorruptImage("chunk PNG truncado"));
        }
        let keep = matches!(ctype, b"IHDR" | b"PLTE" | b"tRNS" | b"IDAT" | b"IEND");
        if ctype == b"IHDR" {
            saw_ihdr = true;
        }
        if keep {
            out.extend_from_slice(&raw[pos..pos + total]);
        }
        pos += total;
        if ctype == b"IEND" {
            saw_iend = true;
            break;
        }
    }
    if !saw_ihdr || !saw_iend {
        return Err(ImageSanitizeError::CorruptImage(
            "PNG sem IHDR ou IEND válido",
        ));
    }
    Ok(out)
}

/// Remove todos os segmentos `APP1`..`APP15` (`0xFFE1..=0xFFEF` — EXIF, GPS, XMP, IPTC, ICC)
/// e `COM` (`0xFFFE`) de arquivos JPEG, mantendo SOI, APP0/JFIF, tabelas e fluxo SOS→EOI.
fn strip_jpeg_metadata(raw: &[u8]) -> Result<Vec<u8>, ImageSanitizeError> {
    let mut out = Vec::with_capacity(raw.len());
    out.extend_from_slice(&[0xFF, 0xD8]);
    let mut pos = 2usize;
    let mut saw_sos = false;

    while pos < raw.len() {
        if raw[pos] != 0xFF {
            return Err(ImageSanitizeError::CorruptImage("marcador JPEG esperado"));
        }
        while pos < raw.len() && raw[pos] == 0xFF {
            pos += 1;
        }
        if pos >= raw.len() {
            break;
        }
        let marker = raw[pos];
        pos += 1;

        // EOI
        if marker == 0xD9 {
            out.extend_from_slice(&[0xFF, 0xD9]);
            break;
        }
        // Standalone markers (RST0..RST7, TEM)
        if (0xD0..=0xD7).contains(&marker) || marker == 0x01 {
            out.extend_from_slice(&[0xFF, marker]);
            continue;
        }
        if pos + 2 > raw.len() {
            return Err(ImageSanitizeError::CorruptImage("segmento JPEG truncado"));
        }
        let seg_len = u16::from_be_bytes([raw[pos], raw[pos + 1]]) as usize;
        if seg_len < 2 || pos + seg_len > raw.len() {
            return Err(ImageSanitizeError::CorruptImage(
                "tamanho de segmento JPEG inválido",
            ));
        }

        // SOS (0xDA): copia cabeçalho SOS e todo o fluxo de entropia até o fim (EOI).
        if marker == 0xDA {
            saw_sos = true;
            out.extend_from_slice(&[0xFF, marker]);
            out.extend_from_slice(&raw[pos..]);
            break;
        }

        // Remove APP1..APP15 (EXIF/XMP/IPTC/GPS) e COM (comentários).
        let is_meta = (0xE1..=0xEF).contains(&marker) || marker == 0xFE;
        if !is_meta {
            out.extend_from_slice(&[0xFF, marker]);
            out.extend_from_slice(&raw[pos..pos + seg_len]);
        }
        pos += seg_len;
    }

    if !saw_sos {
        return Err(ImageSanitizeError::CorruptImage(
            "JPEG sem segmento de imagem (SOS)",
        ));
    }
    Ok(out)
}

/// Remove chunks `EXIF` e `XMP ` de containers RIFF/WebP, atualizando o tamanho RIFF e flags `VP8X`.
fn strip_webp_metadata(raw: &[u8]) -> Result<Vec<u8>, ImageSanitizeError> {
    let mut payload = Vec::with_capacity(raw.len());
    payload.extend_from_slice(b"WEBP");
    let mut pos = 12usize;
    let mut saw_image_chunk = false;

    while pos + 8 <= raw.len() {
        let fourcc = &raw[pos..pos + 4];
        let clen =
            u32::from_le_bytes([raw[pos + 4], raw[pos + 5], raw[pos + 6], raw[pos + 7]]) as usize;
        let padded = clen + (clen & 1);
        if pos + 8 + padded > raw.len() {
            return Err(ImageSanitizeError::CorruptImage("chunk WebP truncado"));
        }
        if matches!(fourcc, b"VP8 " | b"VP8L" | b"ANMF") {
            saw_image_chunk = true;
        }
        if fourcc != b"EXIF" && fourcc != b"XMP " {
            let chunk_start = payload.len();
            payload.extend_from_slice(&raw[pos..pos + 8 + padded]);
            // Limpa os bits de EXIF (bit 3) e XMP (bit 2) em VP8X se presente.
            if fourcc == b"VP8X" && clen >= 1 {
                payload[chunk_start + 8] &= !(0b0000_1100);
            }
        }
        pos += 8 + padded;
    }

    if !saw_image_chunk {
        return Err(ImageSanitizeError::CorruptImage(
            "WebP sem chunk de imagem válido",
        ));
    }

    let riff_size = u32::try_from(payload.len())
        .map_err(|_| ImageSanitizeError::CorruptImage("WebP excede u32"))?;
    let mut out = Vec::with_capacity(8 + payload.len());
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_size.to_le_bytes());
    out.extend_from_slice(&payload);
    Ok(out)
}

/// SHA-256 padrão (FIPS 180-4) em Rust puro para deduplicação sem dependências adicionais.
pub fn sha256_hex(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let bit_len = (data.len() as u64) * 8;
    let mut msg = data.to_vec();
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in msg.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for (i, word) in w.iter_mut().take(16).enumerate() {
            *word = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }

    let mut hex = String::with_capacity(64);
    for word in h {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{word:08x}");
    }
    hex
}

fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    let mut i = 0;
    while i < input.len() {
        let b0 = input[i] as u32;
        let b1 = if i + 1 < input.len() {
            input[i + 1] as u32
        } else {
            0
        };
        let b2 = if i + 2 < input.len() {
            input[i + 2] as u32
        } else {
            0
        };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        out.push(if i + 1 < input.len() {
            TABLE[((triple >> 6) & 0x3F) as usize] as char
        } else {
            '='
        });
        out.push(if i + 2 < input.len() {
            TABLE[(triple & 0x3F) as usize] as char
        } else {
            '='
        });
        i += 3;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_png_chunk(ctype: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut c = Vec::new();
        c.extend_from_slice(&(data.len() as u32).to_be_bytes());
        c.extend_from_slice(ctype);
        c.extend_from_slice(data);
        c.extend_from_slice(&[0, 0, 0, 0]); // CRC placeholder for structural test
        c
    }

    #[test]
    fn rejects_svg_and_unknown_formats() {
        assert_eq!(
            sanitize_and_encode_image(
                b"<svg xmlns='http://www.w3.org/2000/svg'><script>alert(1)</script></svg>"
            ),
            Err(ImageSanitizeError::UnsupportedFormat)
        );
        assert_eq!(
            sanitize_and_encode_image(b"https://evil.example/logo.png"),
            Err(ImageSanitizeError::UnsupportedFormat)
        );
        assert_eq!(
            sanitize_and_encode_image(b""),
            Err(ImageSanitizeError::Empty)
        );
    }

    #[test]
    fn strips_png_exif_and_text_chunks_and_dedups_by_sha256() {
        let mut png = Vec::new();
        png.extend_from_slice(b"\x89PNG\r\n\x1a\n");
        png.extend_from_slice(&mk_png_chunk(b"IHDR", &[0; 13]));
        png.extend_from_slice(&mk_png_chunk(b"eXIf", b"GPS_SECRET_COORD"));
        png.extend_from_slice(&mk_png_chunk(b"tEXt", b"Author\0ConfidentialUser"));
        png.extend_from_slice(&mk_png_chunk(b"IDAT", b"\x78\x9c\x03\x00\x00\x00\x00\x01"));
        png.extend_from_slice(&mk_png_chunk(b"IEND", b""));

        let asset1 = sanitize_and_encode_image(&png).unwrap();
        assert_eq!(asset1.mime, "image/png");
        assert!(asset1.size_bytes < png.len());

        // Outro PNG igual mas com EXIF diferente deve gerar o MESMO sha256!
        let mut png2 = Vec::new();
        png2.extend_from_slice(b"\x89PNG\r\n\x1a\n");
        png2.extend_from_slice(&mk_png_chunk(b"IHDR", &[0; 13]));
        png2.extend_from_slice(&mk_png_chunk(b"eXIf", b"OTHER_EXIF_DATA_123456"));
        png2.extend_from_slice(&mk_png_chunk(b"IDAT", b"\x78\x9c\x03\x00\x00\x00\x00\x01"));
        png2.extend_from_slice(&mk_png_chunk(b"IEND", b""));
        let asset2 = sanitize_and_encode_image(&png2).unwrap();
        assert_eq!(asset1.sha256, asset2.sha256);
    }

    #[test]
    fn strips_jpeg_exif_app1_and_com_segments() {
        let mut jpg = vec![0xFF, 0xD8];
        // APP1 (EXIF/GPS)
        let exif = b"Exif\0\0GPS_LAT_LON_SECRET";
        jpg.extend_from_slice(&[0xFF, 0xE1]);
        jpg.extend_from_slice(&((exif.len() + 2) as u16).to_be_bytes());
        jpg.extend_from_slice(exif);
        // COM
        let com = b"CameraModelSecret";
        jpg.extend_from_slice(&[0xFF, 0xFE]);
        jpg.extend_from_slice(&((com.len() + 2) as u16).to_be_bytes());
        jpg.extend_from_slice(com);
        // SOS + entropy + EOI
        jpg.extend_from_slice(&[0xFF, 0xDA, 0x00, 0x04, 0x01, 0x02, 0xAA, 0xBB, 0xFF, 0xD9]);

        let cleaned = strip_jpeg_metadata(&jpg).unwrap();
        assert!(!cleaned.windows(10).any(|w| w == b"GPS_LAT_LO"));
        assert!(!cleaned.windows(10).any(|w| w == b"CameraMode"));
        assert_eq!(sanitize_and_encode_image(&jpg).unwrap().mime, "image/jpeg");
    }

    #[test]
    fn enforces_512kib_limit_and_sha256_known_vector() {
        // NIST SHA-256("abc")
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        let mut big = Vec::new();
        big.extend_from_slice(b"\x89PNG\r\n\x1a\n");
        big.extend_from_slice(&mk_png_chunk(b"IHDR", &[0; 13]));
        big.extend_from_slice(&mk_png_chunk(b"IDAT", &vec![0xAB; MAX_IMAGE_BYTES + 128]));
        big.extend_from_slice(&mk_png_chunk(b"IEND", b""));
        assert!(matches!(
            sanitize_and_encode_image(&big),
            Err(ImageSanitizeError::TooLarge { .. })
        ));
    }
}
