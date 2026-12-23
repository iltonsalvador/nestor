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

/// Codifica o ícone `size x size` em PNG RGBA válido usando blocos DEFLATE sem compressão.
///
/// Usa apenas `std` para evitar dependências extras e gerar os mesmos pixels de `render_rgba`
/// para integração `hicolor` no Linux (Wayland/X11).
#[allow(dead_code)]
#[must_use]
pub fn encode_png_rgba(size: u32) -> Vec<u8> {
    let rgba = render_rgba(size);
    let w = size as usize;
    let row_bytes = 1 + w * 4;
    let mut scanlines = Vec::with_capacity(row_bytes * w);
    for y in 0..w {
        scanlines.push(0); // filtro None
        let start = y * w * 4;
        scanlines.extend_from_slice(&rgba[start..start + w * 4]);
    }

    // Stream zlib (RFC 1950) com blocos stored (RFC 1951).
    let mut zlib = Vec::with_capacity(scanlines.len() + 64);
    zlib.push(0x78);
    zlib.push(0x01);
    let mut offset = 0usize;
    while offset < scanlines.len() {
        let end = (offset + 65_535).min(scanlines.len());
        let block = &scanlines[offset..end];
        let is_last = end == scanlines.len();
        zlib.push(u8::from(is_last));
        let len = block.len() as u16;
        let nlen = !len;
        zlib.extend_from_slice(&len.to_le_bytes());
        zlib.extend_from_slice(&nlen.to_le_bytes());
        zlib.extend_from_slice(block);
        offset = end;
    }
    zlib.extend_from_slice(&adler32(&scanlines).to_be_bytes());

    let mut png = Vec::with_capacity(64 + zlib.len());
    png.extend_from_slice(&[137, 80, 78, 71, 13, 10, 26, 10]);

    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&size.to_be_bytes());
    ihdr.extend_from_slice(&size.to_be_bytes());
    ihdr.push(8); // bit depth
    ihdr.push(6); // color type RGBA
    ihdr.push(0); // compression
    ihdr.push(0); // filter
    ihdr.push(0); // interlace
    push_png_chunk(&mut png, b"IHDR", &ihdr);
    push_png_chunk(&mut png, b"IDAT", &zlib);
    push_png_chunk(&mut png, b"IEND", &[]);
    png
}

#[allow(dead_code)]
fn push_png_chunk(out: &mut Vec<u8>, tag: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(tag);
    out.extend_from_slice(data);
    let crc = crc32_png(tag, data);
    out.extend_from_slice(&crc.to_be_bytes());
}

#[allow(dead_code)]
fn crc32_png(tag: &[u8; 4], data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in tag.iter().chain(data.iter()) {
        crc ^= u32::from(b);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

#[allow(dead_code)]
fn adler32(data: &[u8]) -> u32 {
    const MOD: u32 = 65_521;
    let mut s1 = 1u32;
    let mut s2 = 0u32;
    for &b in data {
        s1 = (s1 + u32::from(b)) % MOD;
        s2 = (s2 + s1) % MOD;
    }
    (s2 << 16) | s1
}

/// Garante no Linux (especialmente Wayland) que `app_id = "nestor"` tenha ícones
/// `hicolor` e entrada `nestor.desktop` apontando para o mesmo ícone rasterizado.
///
/// Em Wayland o compositor ignora `ViewportBuilder::with_icon` e resolve o ícone da
/// barra de tarefas / Alt+Tab pelo `app_id` via arquivos `.desktop` + tema `hicolor`.
/// Codifica um arquivo `.ico` Win32 padrão (ICONDIR + ICONDIRENTRY + DIBs) para instaladores.
#[allow(dead_code)]
#[must_use]
pub fn encode_win32_ico(sizes: &[u32]) -> Vec<u8> {
    let dibs: Vec<(u32, Vec<u8>)> = sizes
        .iter()
        .copied()
        .map(|sz| (sz, encode_icon_dib(sz)))
        .collect();
    let count = dibs.len() as u16;
    let header_len = 6 + dibs.len() * 16;
    let total_len = header_len + dibs.iter().map(|(_, d)| d.len()).sum::<usize>();

    let mut out = Vec::with_capacity(total_len);
    out.extend_from_slice(&0u16.to_le_bytes()); // idReserved
    out.extend_from_slice(&1u16.to_le_bytes()); // idType = 1 (ICON)
    out.extend_from_slice(&count.to_le_bytes());

    let mut offset = header_len as u32;
    for (sz, dib) in &dibs {
        let dim = if *sz >= 256 { 0u8 } else { *sz as u8 };
        out.push(dim); // bWidth
        out.push(dim); // bHeight
        out.push(0); // bColorCount
        out.push(0); // bReserved
        out.extend_from_slice(&1u16.to_le_bytes()); // wPlanes
        out.extend_from_slice(&32u16.to_le_bytes()); // wBitCount
        out.extend_from_slice(&(dib.len() as u32).to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
        offset += dib.len() as u32;
    }
    for (_, dib) in dibs {
        out.extend_from_slice(&dib);
    }
    out
}

/// Exporta os ícones oficiais de empacotamento (`nestor-48.png`, `nestor-128.png`,
/// `nestor-256.png` e `nestor.ico`) para `out_dir`.
#[allow(dead_code)]
pub fn export_packaging_icons(out_dir: &std::path::Path) -> std::io::Result<()> {
    std::fs::create_dir_all(out_dir)?;
    for sz in [48u32, 128, 256] {
        write_atomic(out_dir, &format!("nestor-{sz}.png"), &encode_png_rgba(sz))?;
    }
    write_atomic(
        out_dir,
        "nestor.ico",
        &encode_win32_ico(&[16, 24, 32, 48, 64, 256]),
    )?;
    Ok(())
}

fn write_atomic(out_dir: &std::path::Path, file_name: &str, data: &[u8]) -> std::io::Result<()> {
    let target = out_dir.join(file_name);
    let temp = out_dir.join(format!(".{file_name}.{}.tmp", std::process::id()));
    std::fs::write(&temp, data)?;
    if target.exists() {
        std::fs::remove_file(&target)?;
    }
    match std::fs::rename(&temp, &target) {
        Ok(()) => Ok(()),
        Err(err) => {
            let _ = std::fs::remove_file(&temp);
            Err(err)
        }
    }
}

#[cfg(all(unix, not(target_os = "macos"), not(debug_assertions)))]
fn is_system_installed_linux_binary() -> bool {
    std::env::current_exe()
        .ok()
        .is_some_and(|p| p == std::path::Path::new("/usr/bin/nestor"))
        && std::path::Path::new("/usr/share/applications/nestor.desktop").exists()
}

#[cfg(all(unix, not(target_os = "macos")))]
#[allow(dead_code)]
pub fn ensure_linux_desktop_integration() {
    #[cfg(not(debug_assertions))]
    {
        if is_system_installed_linux_binary() {
            return;
        }
        let Some(data_dir) = resolve_xdg_data_dir() else {
            return;
        };
        let desktop_dir = data_dir.join("applications");
        let desktop_file = desktop_dir.join("nestor.desktop");
        let exe_str = std::env::current_exe()
            .ok()
            .and_then(|p| p.into_os_string().into_string().ok())
            .unwrap_or_else(|| "nestor".to_string());
        let escaped_exe = exe_str.replace('"', "\\\"");
        let desired_desktop = format!(
            "[Desktop Entry]\n\
             Type=Application\n\
             Name=Nestor\n\
             Comment=Nested Data Editor\n\
             Exec=\"{escaped_exe}\" %f\n\
             Icon=nestor\n\
             Terminal=false\n\
             Categories=Office;Utility;\n\
             StartupWMClass=nestor\n\
             X-Nestor-Managed=true\n\
             # nestor-icon-v1\n"
        );

        let icons_ok = [32u32, 48, 64, 128, 256].iter().all(|&sz| {
            data_dir
                .join("icons")
                .join("hicolor")
                .join(format!("{sz}x{sz}"))
                .join("apps")
                .join("nestor.png")
                .exists()
        });
        let existing_desktop = std::fs::read_to_string(&desktop_file).ok();
        let needs_icon_write = !icons_ok
            || existing_desktop
                .as_deref()
                .is_none_or(|s| !s.contains("# nestor-icon-v1"));

        if needs_icon_write {
            for sz in [32u32, 48, 64, 128, 256] {
                let dir = data_dir
                    .join("icons")
                    .join("hicolor")
                    .join(format!("{sz}x{sz}"))
                    .join("apps");
                if std::fs::create_dir_all(&dir).is_ok() {
                    let _ = std::fs::write(dir.join("nestor.png"), encode_png_rgba(sz));
                }
            }
            // Atualiza mtime de `hicolor` criando/removendo marcador temporário para invalidar cache do desktop.
            let hicolor_dir = data_dir.join("icons").join("hicolor");
            let touch_tmp = hicolor_dir.join(".nestor_refresh");
            if std::fs::write(&touch_tmp, b"").is_ok() {
                let _ = std::fs::remove_file(&touch_tmp);
            }
        }

        let should_write_desktop = match existing_desktop.as_deref() {
            None => true,
            Some(content) => {
                content.contains("X-Nestor-Managed=true") && content != desired_desktop
            }
        };
        if should_write_desktop && std::fs::create_dir_all(&desktop_dir).is_ok() {
            let _ = std::fs::write(&desktop_file, desired_desktop);
        }
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
#[allow(dead_code)]
fn resolve_xdg_data_dir() -> Option<std::path::PathBuf> {
    if let Some(xdg) = std::env::var_os("XDG_DATA_HOME") {
        let p = std::path::PathBuf::from(xdg);
        if p.is_absolute() {
            return Some(p);
        }
    }
    let home = std::env::var_os("HOME")?;
    let home_path = std::path::PathBuf::from(home);
    if home_path.as_os_str().is_empty() {
        return None;
    }
    Some(home_path.join(".local").join("share"))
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

    #[test]
    fn encode_png_rgba_valid_chunks_and_dimensions() {
        let png = encode_png_rgba(64);
        assert_eq!(&png[0..8], &[137, 80, 78, 71, 13, 10, 26, 10]);
        assert_eq!(&png[12..16], b"IHDR");
        let w = u32::from_be_bytes(png[16..20].try_into().unwrap());
        let h = u32::from_be_bytes(png[20..24].try_into().unwrap());
        assert_eq!((w, h), (64, 64));
        assert_eq!(png[24], 8); // bit depth
        assert_eq!(png[25], 6); // RGBA
        assert!(png.ends_with(b"IEND\xAE\x42\x60\x82"));
    }

    #[test]
    fn encode_win32_ico_valid_header_and_entries() {
        let sizes = [16, 32, 48, 256];
        let ico = encode_win32_ico(&sizes);
        assert_eq!(&ico[0..2], &0u16.to_le_bytes()); // reserved
        assert_eq!(&ico[2..4], &1u16.to_le_bytes()); // ICON type
        assert_eq!(u16::from_le_bytes([ico[4], ico[5]]) as usize, sizes.len());
        // Última entrada (256px) usa 0 em largura/altura conforme especificação ICO.
        let last_entry = 6 + (sizes.len() - 1) * 16;
        assert_eq!(ico[last_entry], 0);
        assert_eq!(ico[last_entry + 1], 0);
    }

    #[test]
    fn export_packaging_icons_creates_all_files() {
        let out_dir =
            std::env::temp_dir().join(format!("nestor-icon-export-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&out_dir);

        export_packaging_icons(&out_dir).unwrap();

        for file_name in [
            "nestor-48.png",
            "nestor-128.png",
            "nestor-256.png",
            "nestor.ico",
        ] {
            let path = out_dir.join(file_name);
            assert!(path.is_file(), "missing exported file: {}", path.display());
            assert!(std::fs::metadata(&path).unwrap().len() > 0);
        }

        std::fs::remove_dir_all(out_dir).unwrap();
    }
}
