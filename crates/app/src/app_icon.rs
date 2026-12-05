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

// Rasterizador único do ícone do aplicativo Nestor e gerador de recurso `.res` Win32.
//
// Este módulo usa exclusivamente `std` para poder ser incluído tanto por `build.rs`
// (geração de `RT_ICON` / `RT_GROUP_ICON` em builds Windows) quanto pelo binário
// (`egui::IconData` da janela/barra de tarefas e textura da janela "Sobre").

/// Cores da marca Nestor em sRGB.
const BG_FILL: [u8; 3] = [0x21, 0x73, 0x46];
const BG_BORDER: [u8; 3] = [0x18, 0x57, 0x35];
const FG_WHITE: [u8; 3] = [0xFF, 0xFF, 0xFF];

/// Rasteriza o ícone quadrado `size x size` do Nestor em RGBA (4 bytes/pixel, ordem linear).
///
/// Usa superamostragem 4×4 por pixel para gerar bordas suaves em todos os tamanhos
/// (16 px até 256 px), mantendo exatamente o mesmo desenho vetorial em `.exe`,
/// barra de tarefas/Alt+Tab e janela "Sobre".
#[must_use]
pub fn render_rgba(size: u32) -> Vec<u8> {
    if size == 0 {
        return Vec::new();
    }
    let px_count = (size as usize) * (size as usize);
    let mut out = vec![0u8; px_count * 4];
    let inv_size = 1.0_f32 / (size as f32);
    const SUB: usize = 4;
    const SAMPLES: f32 = (SUB * SUB) as f32;
    let sub_step = 1.0_f32 / (SUB as f32);

    for py in 0..size {
        for px in 0..size {
            let mut sum_r = 0.0_f32;
            let mut sum_g = 0.0_f32;
            let mut sum_b = 0.0_f32;
            let mut sum_a = 0.0_f32;

            for sy in 0..SUB {
                let y = ((py as f32) + ((sy as f32) + 0.5) * sub_step) * inv_size;
                for sx in 0..SUB {
                    let x = ((px as f32) + ((sx as f32) + 0.5) * sub_step) * inv_size;
                    let [r, g, b, a] = sample_icon(x, y);
                    // Acumula com alpha pré-multiplicado para evitar halos nas bordas.
                    sum_r += r * a;
                    sum_g += g * a;
                    sum_b += b * a;
                    sum_a += a;
                }
            }

            let cov = sum_a / SAMPLES;
            let idx = ((py as usize) * (size as usize) + (px as usize)) * 4;
            if cov > 0.0 {
                let inv_a = 1.0_f32 / sum_a;
                out[idx] = to_u8(sum_r * inv_a);
                out[idx + 1] = to_u8(sum_g * inv_a);
                out[idx + 2] = to_u8(sum_b * inv_a);
                out[idx + 3] = to_u8(cov);
            }
        }
    }

    out
}

/// Codifica um único tamanho de ícone como DIB Win32 (`BITMAPINFOHEADER` 40 bytes +
/// pixels BGRA bottom-up + máscara AND 1-bpp) pronto para uma entrada `RT_ICON`.
#[allow(dead_code)]
#[must_use]
pub fn encode_icon_dib(size: u32) -> Vec<u8> {
    let rgba = render_rgba(size);
    let w = size as usize;
    let xor_len = w * w * 4;
    let and_stride = w.div_ceil(32) * 4;
    let and_len = and_stride * w;
    let total_len = 40 + xor_len + and_len;

    let mut buf = Vec::with_capacity(total_len);
    // BITMAPINFOHEADER (40 bytes)
    buf.extend_from_slice(&40u32.to_le_bytes()); // biSize
    buf.extend_from_slice(&(size as i32).to_le_bytes()); // biWidth
    buf.extend_from_slice(&((size * 2) as i32).to_le_bytes()); // biHeight (XOR + AND)
    buf.extend_from_slice(&1u16.to_le_bytes()); // biPlanes
    buf.extend_from_slice(&32u16.to_le_bytes()); // biBitCount
    buf.extend_from_slice(&0u32.to_le_bytes()); // biCompression (BI_RGB)
    buf.extend_from_slice(&((xor_len + and_len) as u32).to_le_bytes()); // biSizeImage
    buf.extend_from_slice(&0i32.to_le_bytes()); // biXPelsPerMeter
    buf.extend_from_slice(&0i32.to_le_bytes()); // biYPelsPerMeter
    buf.extend_from_slice(&0u32.to_le_bytes()); // biClrUsed
    buf.extend_from_slice(&0u32.to_le_bytes()); // biClrImportant

    // Máscara XOR bottom-up em BGRA
    for y in (0..w).rev() {
        for x in 0..w {
            let idx = (y * w + x) * 4;
            let a = rgba[idx + 3];
            if a == 0 {
                buf.extend_from_slice(&[0, 0, 0, 0]);
            } else {
                buf.push(rgba[idx + 2]);
                buf.push(rgba[idx + 1]);
                buf.push(rgba[idx]);
                buf.push(a);
            }
        }
    }

    // Máscara AND 1-bpp bottom-up (bit 1 = transparente)
    for y in (0..w).rev() {
        let row_start = buf.len();
        buf.resize(row_start + and_stride, 0);
        for x in 0..w {
            let idx = (y * w + x) * 4;
            if rgba[idx + 3] < 128 {
                let byte_idx = row_start + (x / 8);
                let bit = 7 - (x % 8);
                buf[byte_idx] |= 1u8 << bit;
            }
        }
    }

    buf
}

/// Gera o arquivo binário `.res` Win32 contendo entradas `RT_ICON` (IDs 1..=N)
/// e um diretório `RT_GROUP_ICON` (ID 1) para os tamanhos informados.
#[allow(dead_code)]
#[must_use]
pub fn encode_win32_icon_res(sizes: &[u32]) -> Vec<u8> {
    let mut out = Vec::new();
    // Cabeçalho nulo obrigatório no início do arquivo `.res`.
    push_res_entry(&mut out, 0, 0, 0, 0, &[]);

    let mut group = Vec::with_capacity(6 + sizes.len() * 14);
    group.extend_from_slice(&0u16.to_le_bytes()); // idReserved
    group.extend_from_slice(&1u16.to_le_bytes()); // idType = 1 (ícone)
    group.extend_from_slice(&(sizes.len() as u16).to_le_bytes()); // idCount

    for (idx, &size) in sizes.iter().enumerate() {
        let icon_id = (idx + 1) as u16;
        let dib = encode_icon_dib(size);
        let dim = if size >= 256 { 0u8 } else { size as u8 };

        // RT_ICON = 3, LanguageId = 0x0409 (en-US), MemoryFlags = 0x1010 (MOVEABLE | PURE)
        push_res_entry(&mut out, 3, icon_id, 0x1010, 0x0409, &dib);

        // GRPICONDIRENTRY (14 bytes)
        group.push(dim); // bWidth
        group.push(dim); // bHeight
        group.push(0); // bColorCount
        group.push(0); // bReserved
        group.extend_from_slice(&1u16.to_le_bytes()); // wPlanes
        group.extend_from_slice(&32u16.to_le_bytes()); // wBitCount
        group.extend_from_slice(&(dib.len() as u32).to_le_bytes()); // dwBytesInRes
        group.extend_from_slice(&icon_id.to_le_bytes()); // nId
    }

    // RT_GROUP_ICON = 14, ID = 1, MemoryFlags = 0x1030 (MOVEABLE | PURE | DISCARDABLE)
    push_res_entry(&mut out, 14, 1, 0x1030, 0x0409, &group);
    out
}

#[allow(dead_code)]
fn push_res_entry(
    out: &mut Vec<u8>,
    type_id: u16,
    name_id: u16,
    mem_flags: u16,
    lang_id: u16,
    data: &[u8],
) {
    // Cabeçalho fixo de 32 bytes quando TYPE e NAME são ordinais numéricos (0xFFFF, u16).
    out.extend_from_slice(&(data.len() as u32).to_le_bytes()); // DataSize
    out.extend_from_slice(&32u32.to_le_bytes()); // HeaderSize
    out.extend_from_slice(&0xFFFFu16.to_le_bytes()); // TYPE ordinal marker
    out.extend_from_slice(&type_id.to_le_bytes());
    out.extend_from_slice(&0xFFFFu16.to_le_bytes()); // NAME ordinal marker
    out.extend_from_slice(&name_id.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // DataVersion
    out.extend_from_slice(&mem_flags.to_le_bytes()); // MemoryFlags
    out.extend_from_slice(&lang_id.to_le_bytes()); // LanguageId
    out.extend_from_slice(&0u32.to_le_bytes()); // Version
    out.extend_from_slice(&0u32.to_le_bytes()); // Characteristics
    out.extend_from_slice(data);
    while !out.len().is_multiple_of(4) {
        out.push(0);
    }
}

#[inline]
fn to_u8(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// Avalia o vetor do ícone Nestor no ponto normalizado `(x, y)` ∈ `[0, 1]^2`.
fn sample_icon(x: f32, y: f32) -> [f32; 4] {
    // Selo externo arredondado com pequena margem para antialiasing limpo.
    let outer_sd = sd_rounded_box(x - 0.5, y - 0.5, 0.47, 0.47, 0.185);
    if outer_sd > 0.0 {
        return [0.0, 0.0, 0.0, 0.0];
    }

    // Cor base do selo (borda escura nos últimos ~0.028 do contorno, preenchimento verde Nestor).
    let mut rgb = if outer_sd > -0.028 {
        norm_rgb(BG_BORDER)
    } else {
        norm_rgb(BG_FILL)
    };

    // Grade mestre-detalhe estilizada em branco (espessura e proporções do `about`).
    let in_min = 0.172_f32;
    let in_max = 0.828_f32;
    let in_size = in_max - in_min;
    let inner_sd = sd_rounded_box(x - 0.5, y - 0.5, in_size * 0.5, in_size * 0.5, 0.062);

    // Moldura retangular arredondada da grade.
    let on_frame = inner_sd.abs() <= 0.017;

    // Divisória horizontal (cabeçalho) e vertical (bloco esquerdo/direito).
    let div_y = in_min + in_size * 0.34;
    let col_x = in_min + in_size * 0.42;
    let sub_y = div_y + in_size * 0.32;

    let on_header_line = x >= in_min && x <= in_max && (y - div_y).abs() <= 0.015;
    let on_col_line = y >= in_min && y <= in_max && (x - col_x).abs() <= 0.014;
    let on_sub_line = x >= col_x && x <= in_max && (y - sub_y).abs() <= 0.012;

    // Letra "N" geométrica centrada no quadrante mestre (inferior esquerdo).
    let n_x0 = 0.246_f32;
    let n_x1 = 0.372_f32;
    let n_y0 = 0.515_f32;
    let n_y1 = 0.703_f32;
    let n_radius = 0.017_f32;
    let on_n = dist_segment(x, y, n_x0, n_y1, n_x0, n_y0) <= n_radius
        || dist_segment(x, y, n_x0, n_y0, n_x1, n_y1) <= n_radius
        || dist_segment(x, y, n_x1, n_y1, n_x1, n_y0) <= n_radius;

    let fg = norm_rgb(FG_WHITE);
    if on_frame || on_header_line || on_col_line || on_n {
        rgb = fg;
    } else if on_sub_line {
        // Sublinha aninhada com alpha 200/255 (~0.784) sobre o fundo verde.
        rgb = blend_rgb(rgb, fg, 200.0 / 255.0);
    }

    [rgb[0], rgb[1], rgb[2], 1.0]
}

#[inline]
fn norm_rgb(c: [u8; 3]) -> [f32; 3] {
    [
        f32::from(c[0]) / 255.0,
        f32::from(c[1]) / 255.0,
        f32::from(c[2]) / 255.0,
    ]
}

#[inline]
fn blend_rgb(dst: [f32; 3], src: [f32; 3], alpha: f32) -> [f32; 3] {
    let inv = 1.0 - alpha;
    [
        dst[0] * inv + src[0] * alpha,
        dst[1] * inv + src[1] * alpha,
        dst[2] * inv + src[2] * alpha,
    ]
}

/// Distância assinada a uma caixa centrada na origem com meias-dimensões `(bx, by)` e raio `r`.
#[inline]
fn sd_rounded_box(px: f32, py: f32, bx: f32, by: f32, r: f32) -> f32 {
    let qx = px.abs() - bx + r;
    let qy = py.abs() - by + r;
    let out_x = qx.max(0.0);
    let out_y = qy.max(0.0);
    (out_x * out_x + out_y * out_y).sqrt() + qx.max(qy).min(0.0) - r
}

/// Distância euclidiana do ponto `(px, py)` ao segmento `(ax, ay)-(bx, by)`.
#[inline]
fn dist_segment(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let pax = px - ax;
    let pay = py - ay;
    let bax = bx - ax;
    let bay = by - ay;
    let denom = bax * bax + bay * bay;
    let h = if denom > 0.0 {
        ((pax * bax + pay * bay) / denom).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let dx = pax - bax * h;
    let dy = pay - bay * h;
    (dx * dx + dy * dy).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_rgba_corners_transparent_and_center_opaque() {
        let size = 64u32;
        let rgba = render_rgba(size);
        assert_eq!(rgba.len(), (size as usize) * (size as usize) * 4);

        // Canto superior esquerdo (0, 0) fora do raio arredondado -> transparente.
        assert_eq!(rgba[3], 0);
        // Centro (32, 32) -> totalmente opaco.
        let center = ((32 * size + 32) as usize) * 4;
        assert_eq!(rgba[center + 3], 255);
    }

    #[test]
    fn encode_win32_icon_res_valid_header_and_alignment() {
        let sizes = [16, 32, 48, 256];
        let res = encode_win32_icon_res(&sizes);

        // Tamanho total alinhado a 4 bytes.
        assert_eq!(res.len() % 4, 0);
        // Cabeçalho nulo inicial (32 bytes): DataSize=0, HeaderSize=32, TYPE=0, NAME=0.
        assert_eq!(&res[0..4], &0u32.to_le_bytes());
        assert_eq!(&res[4..8], &32u32.to_le_bytes());
        assert_eq!(&res[8..16], &[0xFF, 0xFF, 0, 0, 0xFF, 0xFF, 0, 0]);

        // Caminha pelas entradas `.res`: espera 4 RT_ICON + 1 RT_GROUP_ICON.
        let mut offset = 0usize;
        let mut rt_icon_count = 0usize;
        let mut rt_group_count = 0usize;
        while offset < res.len() {
            assert!(offset + 32 <= res.len());
            let data_size =
                u32::from_le_bytes(res[offset..offset + 4].try_into().unwrap()) as usize;
            let header_size =
                u32::from_le_bytes(res[offset + 4..offset + 8].try_into().unwrap()) as usize;
            assert_eq!(header_size, 32);
            let type_id = u16::from_le_bytes(res[offset + 10..offset + 12].try_into().unwrap());
            let name_id = u16::from_le_bytes(res[offset + 14..offset + 16].try_into().unwrap());
            if type_id == 3 {
                rt_icon_count += 1;
                assert_eq!(name_id as usize, rt_icon_count);
            } else if type_id == 14 {
                rt_group_count += 1;
                assert_eq!(name_id, 1);
                let data_start = offset + 32;
                let count =
                    u16::from_le_bytes(res[data_start + 4..data_start + 6].try_into().unwrap());
                assert_eq!(count as usize, sizes.len());
                // Verifica largura 0 para 256 no último item do diretório.
                let last_entry = data_start + 6 + (sizes.len() - 1) * 14;
                assert_eq!(res[last_entry], 0);
                assert_eq!(res[last_entry + 1], 0);
            }
            offset += header_size + data_size;
            while !offset.is_multiple_of(4) {
                offset += 1;
            }
        }
        assert_eq!(rt_icon_count, sizes.len());
        assert_eq!(rt_group_count, 1);
        assert_eq!(offset, res.len());
    }
}
