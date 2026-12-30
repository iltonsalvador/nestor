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

//! Exportação de dashboard como arquivo `.html` único, autônomo, offline e somente leitura.
//!
//! Princípios:
//! - Embute **literalmente** o mesmo `VIEWER_CSS` e `VIEWER_JS` (licença MIT) servidos pelo editor;
//!   nenhuma linha de `editor.js` ou `editor.css` entra no arquivo exportado.
//! - Embute o snapshot colunar comprimido em `gzip` (Base64) e descomprime nativamente no
//!   navegador via `DecompressionStream('gzip')`.
//! - Inclui preflight detalhado com widgets degradados, tamanho estimado e aviso explícito quando
//!   registros ocultos pelo filtro da grade serão incluídos (`Ajuste 5`).
//! - Gravação atômica via `nestor_core::atomic_fs`.

use crate::projection::{CompressedSnapshot, ProjectedSheetFields, ProjectedSnapshot};
use crate::{ECHARTS_BUNDLE_GZ, VIEWER_CSS, VIEWER_JS};
use nestor_core::atomic_fs::{create_unique_temp_file, replace_file_atomic};
use nestor_core::{DashboardDef, DashboardSchemaIssue, Document, Schema, SheetId};
use nestor_i18n::Locale;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::Write;
use std::path::Path;

pub const LARGE_HTML_BYTES_THRESHOLD: usize = 5 * 1024 * 1024;
pub const LARGE_RECORDS_THRESHOLD: usize = 50_000;

/// Detalhamento estimado em bytes de cada parte do HTML exportado (DEF-16 / §6.1).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreflightSizeBreakdown {
    pub viewer_bytes: usize,
    pub echarts_bytes: usize,
    pub images_bytes: usize,
    pub data_bytes: usize,
}

/// Diagnóstico pré-exportação exibido ao usuário antes de gravar o arquivo `.html`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DashboardExportPreflight {
    pub issues: Vec<DashboardSchemaIssue>,
    pub total_rows: usize,
    pub respect_sheet_filter: bool,
    /// Quantidade de registros ocultos pelo filtro ativo da aba que SERÃO incluídos no HTML
    /// porque `respect_sheet_filter == false` (Ajuste 5).
    pub hidden_records_included: usize,
    pub estimated_html_bytes: usize,
    pub requires_echarts: bool,
    pub large_file_warning: bool,
    pub large_records_warning: bool,
    /// Nomes das abas de dados incluídas no arquivo HTML exportado (Parte 3).
    #[serde(default)]
    pub included_sheets: Vec<String>,
    /// Campos efetivamente incluídos por aba no payload projetado (DEF-16 / D24).
    #[serde(default)]
    pub included_fields: Vec<ProjectedSheetFields>,
    /// Estimativa detalhada de tamanho por componente do arquivo HTML (DEF-16 / §6.1).
    #[serde(default)]
    pub size_breakdown: PreflightSizeBreakdown,
}

/// Opções para geração do arquivo `.html` autônomo.
#[derive(Clone, Debug, Default)]
pub struct HtmlExportOptions {
    pub dark_mode_default: bool,
    pub title_override: Option<String>,
}

/// Calcula o diagnóstico de preflight antes da exportação HTML (aba de dados única).
#[must_use]
pub fn compute_export_preflight(
    doc: &Document,
    dashboard: &DashboardDef,
    compressed: &CompressedSnapshot,
) -> DashboardExportPreflight {
    let issues = dashboard.validate_against_schema(&doc.schema);
    build_preflight_from_issues(issues, dashboard, compressed)
}

/// Calcula o diagnóstico de preflight para uma aba `SheetKind::Dashboard` multi-abas.
#[must_use]
pub fn compute_multi_sheet_export_preflight(
    owner_sheet_id: SheetId,
    schemas: &HashMap<SheetId, &Schema>,
    dashboard: &DashboardDef,
    compressed: &CompressedSnapshot,
) -> DashboardExportPreflight {
    let issues = dashboard.validate_against_schemas(owner_sheet_id, schemas);
    build_preflight_from_issues(issues, dashboard, compressed)
}

fn build_preflight_from_issues(
    issues: Vec<DashboardSchemaIssue>,
    dashboard: &DashboardDef,
    compressed: &CompressedSnapshot,
) -> DashboardExportPreflight {
    let base64_len = compressed.gzip_bytes.len().div_ceil(3) * 4;
    let requires_echarts = dashboard.requires_echarts();
    let echarts_len = if requires_echarts {
        ECHARTS_BUNDLE_GZ.len().div_ceil(3) * 4
    } else {
        0
    };
    let pruned = dashboard.prune_unused_assets();
    let images_bytes: usize = pruned.assets.iter().map(|a| a.data_base64.len()).sum();
    let viewer_bytes = VIEWER_CSS.len() + VIEWER_JS.len();
    let estimated_html_bytes = viewer_bytes + echarts_len + images_bytes + base64_len + 4 * 1024;
    DashboardExportPreflight {
        issues,
        total_rows: compressed.total_rows,
        respect_sheet_filter: dashboard.respect_sheet_filter,
        hidden_records_included: compressed.hidden_records_included,
        estimated_html_bytes,
        requires_echarts,
        large_file_warning: estimated_html_bytes > LARGE_HTML_BYTES_THRESHOLD,
        large_records_warning: compressed.total_rows > LARGE_RECORDS_THRESHOLD,
        included_sheets: compressed.included_sheets.clone(),
        included_fields: compressed.sheet_fields.clone(),
        size_breakdown: PreflightSizeBreakdown {
            viewer_bytes,
            echarts_bytes: echarts_len,
            images_bytes,
            data_bytes: base64_len,
        },
    }
}

/// Codifica bytes em Base64 padrão RFC 4648 sem dependências externas.
#[must_use]
pub fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    let (chunks, rem) = input.as_chunks::<3>();
    for chunk in chunks {
        let n = ((chunk[0] as u32) << 16) | ((chunk[1] as u32) << 8) | (chunk[2] as u32);
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 6) & 0x3f) as usize] as char);
        out.push(TABLE[(n & 0x3f) as usize] as char);
    }
    match rem.len() {
        1 => {
            let n = (rem[0] as u32) << 16;
            out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
            out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
            out.push('=');
            out.push('=');
        }
        2 => {
            let n = ((rem[0] as u32) << 16) | ((rem[1] as u32) << 8);
            out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
            out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
            out.push(TABLE[((n >> 6) & 0x3f) as usize] as char);
            out.push('=');
        }
        _ => {}
    }
    out
}

/// Decodifica Base64 padrão RFC 4648 (usado em testes de privacidade para inspecionar o payload).
pub fn base64_decode(input: &str) -> Result<Vec<u8>, &'static str> {
    fn val(b: u8) -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let clean: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if !clean.len().is_multiple_of(4) {
        return Err("tamanho base64 inválido");
    }
    let mut out = Vec::with_capacity((clean.len() / 4) * 3);
    for chunk in clean.as_chunks::<4>().0 {
        let a = val(chunk[0]).ok_or("caractere base64 inválido")?;
        let b = val(chunk[1]).ok_or("caractere base64 inválido")?;
        out.push((a << 2) | (b >> 4));
        if chunk[2] != b'=' {
            let c = val(chunk[2]).ok_or("caractere base64 inválido")?;
            out.push((b << 4) | (c >> 2));
            if chunk[3] != b'=' {
                let d = val(chunk[3]).ok_or("caractere base64 inválido")?;
                out.push((c << 6) | d);
            }
        }
    }
    Ok(out)
}

fn escape_html_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

/// Escapa `</script` e `<!--` dentro de blocos `<script>` inline para impedir quebra de tag HTML.
fn escape_inline_script_json(raw_json: &str) -> String {
    raw_json
        .replace('<', "\\u003c")
        .replace('>', "\\u003e")
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029")
}

/// Constrói o arquivo HTML único, autônomo e somente leitura usando o mesmo `VIEWER_CSS` e
/// `VIEWER_JS` (MIT) do editor.
pub fn build_standalone_html(
    dashboard: &DashboardDef,
    snapshot: &ProjectedSnapshot,
    compressed: &CompressedSnapshot,
    opts: &HtmlExportOptions,
) -> Result<String, std::io::Error> {
    let pruned_dash = dashboard.prune_unused_assets();
    let def_json = serde_json::to_string(&pruned_dash)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let safe_def_json = escape_inline_script_json(&def_json);
    let data_b64 = base64_encode(&compressed.gzip_bytes);

    let loc = Locale::from_tag(&snapshot.locale).unwrap_or(Locale::En);
    let w = &loc.strings().dashboard.web;
    let viewer_i18n_pairs: [(&str, &str); 43] = [
        ("theme_toggle", &w.theme_toggle),
        ("filter_hint", &w.filter_hint),
        ("filtered_by", &w.filtered_by),
        ("clear_filter_level", &w.clear_filter_level),
        ("clear_all_filters", &w.clear_all_filters),
        ("empty_dashboard_readonly", &w.empty_dashboard_readonly),
        ("loading_data", &w.loading_data),
        ("waiting_block_data", &w.waiting_block_data),
        ("select_category_field", &w.select_category_field),
        ("configure_gantt_dates", &w.configure_gantt_dates),
        ("no_records_in_filter", &w.no_records_in_filter),
        ("no_valid_dates", &w.no_valid_dates),
        ("unknown_component", &w.unknown_component),
        ("badge_missing_block", &w.badge_missing_block),
        ("badge_missing_field", &w.badge_missing_field),
        ("badge_incompatible_kind", &w.badge_incompatible_kind),
        ("issue_missing_block", &w.issue_missing_block),
        ("issue_missing_field", &w.issue_missing_field),
        ("issue_incompatible_kind", &w.issue_incompatible_kind),
        ("issue_generic", &w.issue_generic),
        ("default_kpi", &w.default_kpi),
        ("default_bar", &w.default_bar),
        ("default_table", &w.default_table),
        ("default_gantt", &w.default_gantt),
        ("records_short", &w.records_short),
        ("total_with_count", &w.total_with_count),
        ("expand", &w.expand),
        ("collapse", &w.collapse),
        ("empty_value", &w.empty_value),
        ("others_label", &w.others_label),
        ("task_fallback", &w.task_fallback),
        ("gantt_inverted_dates", &w.gantt_inverted_dates),
        ("gantt_progress", &w.gantt_progress),
        ("err_no_decompression", &w.err_no_decompression),
        ("err_load_exported", &w.err_load_exported),
        ("resize_hint", &w.resize_hint),
        ("formula_errors_ignored", &w.formula_errors_ignored),
        ("filter_criterion_default", &w.filter_criterion_default),
        ("filter_criterion_children", &w.filter_criterion_children),
        (
            "prop_filter_by_selected_children_tip",
            &w.prop_filter_by_selected_children_tip,
        ),
        ("multi_sheet_filter_notice", &w.multi_sheet_filter_notice),
        ("source_sheet_prefix", &w.source_sheet_prefix),
        ("badge_missing_sheet", &w.badge_missing_sheet),
    ];
    let mut viewer_i18n_map = serde_json::Map::with_capacity(viewer_i18n_pairs.len() + 1);
    for (k, v) in viewer_i18n_pairs {
        viewer_i18n_map.insert(k.to_string(), serde_json::Value::String(v.to_string()));
    }
    viewer_i18n_map.insert(
        "issue_missing_sheet".to_string(),
        serde_json::Value::String(w.issue_missing_sheet.clone()),
    );
    for (k, v) in &w.catalog {
        viewer_i18n_map.insert(k.clone(), serde_json::Value::String(v.clone()));
    }
    let viewer_i18n = serde_json::Value::Object(viewer_i18n_map);
    let safe_i18n_json = escape_inline_script_json(&viewer_i18n.to_string());

    let title = opts
        .title_override
        .as_deref()
        .or(dashboard.title.as_deref())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(&snapshot.sheet_name);
    let safe_title = escape_html_text(title);
    let safe_lang = escape_html_text(&snapshot.locale);
    let theme_attr = if opts.dark_mode_default {
        "dark"
    } else {
        "light"
    };

    let include_echarts = dashboard.requires_echarts();
    let echarts_b64 = if include_echarts {
        base64_encode(ECHARTS_BUNDLE_GZ)
    } else {
        String::new()
    };

    let mut html = String::with_capacity(
        VIEWER_CSS.len()
            + VIEWER_JS.len()
            + echarts_b64.len()
            + safe_def_json.len()
            + safe_i18n_json.len()
            + data_b64.len()
            + 2048,
    );
    html.push_str("<!DOCTYPE html>\n<html lang=\"");
    html.push_str(&safe_lang);
    html.push_str("\" data-theme=\"");
    html.push_str(theme_attr);
    html.push_str("\">\n<head>\n<meta charset=\"utf-8\">\n");
    html.push_str("<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n");
    html.push_str("<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; img-src data:;\">\n");
    html.push_str("<title>");
    html.push_str(&safe_title);
    html.push_str("</title>\n<style>\n");
    html.push_str(VIEWER_CSS);
    html.push_str("\n</style>\n</head>\n<body class=\"ndv-standalone\">\n");
    html.push_str("<div id=\"nestor-dashboard-root\" class=\"ndv-root\"></div>\n");
    html.push_str("<script type=\"application/json\" id=\"nestor-dashboard-def\">");
    html.push_str(&safe_def_json);
    html.push_str("</script>\n");
    html.push_str("<script type=\"application/json\" id=\"nestor-dashboard-i18n\">");
    html.push_str(&safe_i18n_json);
    html.push_str("</script>\n");
    html.push_str("<script type=\"application/octet-stream\" id=\"nestor-data\">");
    html.push_str(&data_b64);
    html.push_str("</script>\n");
    if include_echarts {
        html.push_str("<!-- Apache ECharts (Apache-2.0) — bundled gzip+base64 offline -->\n");
        html.push_str(
            "<script type=\"application/octet-stream\" id=\"nestor-chart-bundle\" data-vendor=\"nestor-echarts-vendor\">",
        );
        html.push_str(&echarts_b64);
        html.push_str("</script>\n");
    }
    html.push_str("<script>\n");
    html.push_str(VIEWER_JS);
    html.push_str(
        "\n(function(){if(window.NestorDashboardViewer&&typeof window.NestorDashboardViewer.bootStandalone==='function'){window.NestorDashboardViewer.bootStandalone();}})();\n",
    );
    html.push_str("</script>\n</body>\n</html>\n");
    Ok(html)
}

/// Grava o arquivo HTML autônomo de forma atômica (`temp` + `sync_all` + `replace_file_atomic`).
pub fn export_standalone_html_atomic(
    path: &Path,
    dashboard: &DashboardDef,
    snapshot: &ProjectedSnapshot,
    compressed: &CompressedSnapshot,
    opts: &HtmlExportOptions,
) -> Result<usize, std::io::Error> {
    let html = build_standalone_html(dashboard, snapshot, compressed, opts)?;
    let bytes = html.as_bytes();
    let (tmp_path, mut tmp_file) = create_unique_temp_file(path, false)?;
    let write_res = (|| -> Result<(), std::io::Error> {
        tmp_file.write_all(bytes)?;
        tmp_file.sync_all()?;
        Ok(())
    })();
    drop(tmp_file);
    if let Err(err) = write_res {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(err);
    }
    if let Err(err) = replace_file_atomic(&tmp_path, path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(err);
    }
    Ok(bytes.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::projection::{
        decode_snapshot_gzip, encode_snapshot_gzip, project_dashboard_data,
        DashboardProjectionOptions,
    };
    use nestor_core::synthetic::build_demo_document;
    use nestor_core::{
        DashboardAggKind, DashboardPalette, DashboardWidget, FieldDef, GridRect, Operation,
        ScalarKind, SchemaOp, SheetId, UndoHistory, Value, WidgetId,
    };
    use nestor_format::NumberLocale;
    use nestor_i18n::Locale;
    use nestor_view::{ColumnFilter, FilterCondition, FilterOp, ViewCache, ViewState};

    fn extract_between<'a>(haystack: &'a str, start_marker: &str, end_marker: &str) -> &'a str {
        let start = haystack
            .find(start_marker)
            .expect("marcador inicial ausente")
            + start_marker.len();
        let rest = &haystack[start..];
        let end = rest.find(end_marker).expect("marcador final ausente");
        &rest[..end]
    }

    #[test]
    fn base64_roundtrips_arbitrary_lengths() {
        for len in [0usize, 1, 2, 3, 4, 15, 64, 255] {
            let data: Vec<u8> = (0..len).map(|i| ((i * 37 + 11) % 256) as u8).collect();
            let enc = base64_encode(&data);
            let dec = base64_decode(&enc).unwrap();
            assert_eq!(dec, data);
        }
    }

    #[test]
    fn standalone_html_minimal_export_enforces_privacy_and_reports_hidden_filtered_records() {
        let (mut doc, ids) = build_demo_document();
        let mut hist = UndoHistory::new();

        // Campo sensível não escolhido no dashboard.
        let cpf_field = FieldDef::scalar("SEGREDO_CPF_CONFIDENCIAL", ScalarKind::Text);
        let cpf_id = cpf_field.id;
        hist.apply(
            &mut doc,
            Operation::Schema(SchemaOp::AddField {
                type_id: ids.root_type,
                field: cpf_field,
                index: 1,
            }),
            "Add secret field",
        )
        .unwrap();
        for (idx, &rid) in doc.root_records.clone().iter().enumerate() {
            doc.record_mut(rid)
                .unwrap()
                .set_scalar(cpf_id, Value::Text(format!("SEGREDO_CPF_999_{idx}")));
        }

        // Filtro ativo na grade ocultando parte dos registros.
        let Value::Text(first_client) = doc
            .record(doc.root_records[0])
            .unwrap()
            .get_scalar(ids.ped_cliente)
            .clone()
        else {
            panic!("esperado texto");
        };
        let mut view = ViewState::new();
        view.filters.insert(
            ids.ped_cliente,
            ColumnFilter {
                condition: Some(FilterCondition {
                    op: FilterOp::Eq,
                    operand: first_client,
                }),
                ..ColumnFilter::default()
            },
        );
        let vc = ViewCache::build(&doc, &view);

        // Dashboard mínimo (Indicador KPI + Tabela Aninhada) sem o campo sensível e sem ECharts.
        let mut active_pal = DashboardPalette::corporate();
        active_pal.id = "pal-ativa-export".into();
        active_pal.name = "Paleta Ativa Relatorio".into();
        active_pal.builtin = false;

        let dash = DashboardDef {
            title: Some("Resumo Comercial".into()),
            respect_sheet_filter: false,
            palette: active_pal,
            widgets: vec![
                DashboardWidget::kpi(
                    WidgetId::from_u128(1),
                    Some("Total Qtde".into()),
                    GridRect::new(0, 0, 4, 2),
                    ids.item_type,
                    Some(ids.item_qtde),
                    DashboardAggKind::Sum,
                ),
                DashboardWidget::nested_table(
                    WidgetId::from_u128(2),
                    Some("Pedidos e Itens".into()),
                    GridRect::new(0, 2, 12, 6),
                    ids.root_type,
                    vec![
                        (ids.root_type, vec![ids.ped_cliente], true),
                        (ids.item_type, vec![ids.item_prod, ids.item_qtde], true),
                    ],
                    true,
                ),
            ],
            ..DashboardDef::new_empty()
        };

        let opts = DashboardProjectionOptions {
            sheet_id: SheetId::new(),
            sheet_name: "Pedidos".into(),
            doc_title: "Comercial".into(),
            data_revision: 7,
            locale: Locale::PtBr,
            number_locale: NumberLocale::PT_BR,
        };
        let snap = project_dashboard_data(&doc, &dash, Some(&vc), &opts);
        let compressed = encode_snapshot_gzip(&snap, false).unwrap();

        // Preflight deve avisar explicitamente que registros ocultos pelo filtro serão incluídos (Ajuste 5)
        // e confirmar que ECharts NÃO é embutido quando não há widgets ECharts (D27).
        let preflight = compute_export_preflight(&doc, &dash, &compressed);
        assert!(preflight.issues.is_empty());
        assert!(!preflight.respect_sheet_filter);
        assert!(!preflight.requires_echarts);
        assert!(preflight.hidden_records_included > 0);

        let html = build_standalone_html(&dash, &snap, &compressed, &HtmlExportOptions::default())
            .unwrap();
        assert!(
            !html.contains("nestor-echarts-vendor"),
            "dashboard sem widgets ECharts não deve embutir ECharts"
        );
        assert!(
            html.contains("Paleta Ativa Relatorio"),
            "paleta usada deve estar embutida no HTML"
        );
        // Apenas a paleta usada entra em #nestor-dashboard-def; nenhuma outra paleta do usuário ou embutida vaza.
        let def_block = extract_between(
            &html,
            "<script type=\"application/json\" id=\"nestor-dashboard-def\">",
            "</script>",
        );
        assert!(def_block.contains("Paleta Ativa Relatorio"));
        assert!(!def_block.contains("nestor-default"));
        assert!(!html.contains("PALETA_SECRETA_USUARIO"));
        assert!(!html.contains("Alto Contraste"));

        // 1. HTML bruto não contém campo sensível, nem código do editor, nem recursos externos.
        for forbidden in [
            "SEGREDO_CPF_CONFIDENCIAL",
            "SEGREDO_CPF_999",
            "nestor_dash_session_token",
            "/api/auth/exchange",
            "src=\"http",
            "href=\"http",
        ] {
            assert!(
                !html.contains(forbidden),
                "conteúdo proibido encontrado no HTML exportado: '{forbidden}'"
            );
        }
        assert!(html.contains("SPDX-License-Identifier: MIT"));

        // 2. Descomprime o payload Base64+gzip embutido no HTML e valida privacidade inclusive no string_pool.
        let b64 = extract_between(
            &html,
            "<script type=\"application/octet-stream\" id=\"nestor-data\">",
            "</script>",
        );
        let gz_bytes = base64_decode(b64).unwrap();
        let (json_text, decoded_snap) = decode_snapshot_gzip(&gz_bytes).unwrap();
        assert!(!json_text.contains("SEGREDO_CPF_CONFIDENCIAL"));
        assert!(!json_text.contains("SEGREDO_CPF_999"));
        assert!(!json_text.contains(&cpf_id.0.to_string()));
        assert!(!decoded_snap
            .string_pool
            .iter()
            .any(|s| s.contains("SEGREDO_CPF")));

        // 3. Exportação atômica em disco grava exatamente o mesmo conteúdo.
        let ns = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let out_path = std::env::temp_dir().join(format!("nestor_export_test_{ns}.html"));
        let written = export_standalone_html_atomic(
            &out_path,
            &dash,
            &snap,
            &compressed,
            &HtmlExportOptions::default(),
        )
        .unwrap();
        let on_disk = std::fs::read_to_string(&out_path).unwrap();
        assert_eq!(written, on_disk.len());
        assert_eq!(on_disk, html);
        let _ = std::fs::remove_file(&out_path);
    }

    #[test]
    fn standalone_html_embeds_localized_viewer_strings_for_all_5_locales() {
        let (doc, ids) = build_demo_document();
        let dash = DashboardDef {
            widgets: vec![DashboardWidget::kpi(
                WidgetId::from_u128(1),
                None,
                GridRect::new(0, 0, 4, 2),
                ids.item_type,
                Some(ids.item_qtde),
                DashboardAggKind::Sum,
            )],
            ..DashboardDef::new_empty()
        };

        for &loc in Locale::all() {
            let opts = DashboardProjectionOptions {
                sheet_id: SheetId::new(),
                sheet_name: "Data".into(),
                doc_title: "Doc".into(),
                data_revision: 1,
                locale: loc,
                number_locale: NumberLocale::from_locale(loc),
            };
            let snap = project_dashboard_data(&doc, &dash, None, &opts);
            let compressed = encode_snapshot_gzip(&snap, false).unwrap();
            let html =
                build_standalone_html(&dash, &snap, &compressed, &HtmlExportOptions::default())
                    .unwrap();
            let expected = &loc.strings().dashboard.web;
            assert!(html.contains(&format!("lang=\"{}\"", loc.code())));
            assert!(
                html.contains(&expected.theme_toggle),
                "HTML em {} deve embutir theme_toggle traduzido",
                loc.code()
            );
            assert!(
                html.contains(&expected.clear_all_filters),
                "HTML em {} deve embutir clear_all_filters traduzido",
                loc.code()
            );
            // Garante que textos exclusivos do editor (modal de exportação) NÃO entram no HTML exportado.
            assert!(
                !html.contains("export_modal_confirm"),
                "HTML exportado não deve embutir strings exclusivas do editor"
            );
        }
    }

    #[test]
    fn standalone_html_includes_echarts_conditionally_when_bar_chart_is_present() {
        let (doc, ids) = build_demo_document();
        let dash = DashboardDef {
            widgets: vec![DashboardWidget::bar_chart(
                WidgetId::from_u128(99),
                Some("Por Cliente".into()),
                GridRect::new(0, 0, 6, 4),
                ids.root_type,
                ids.ped_cliente,
                None,
                DashboardAggKind::Count,
            )],
            ..DashboardDef::new_empty()
        };
        let opts = DashboardProjectionOptions {
            sheet_id: SheetId::new(),
            sheet_name: "Pedidos".into(),
            doc_title: "Demo".into(),
            data_revision: 1,
            locale: Locale::PtBr,
            number_locale: NumberLocale::PT_BR,
        };
        let snap = project_dashboard_data(&doc, &dash, None, &opts);
        let compressed = encode_snapshot_gzip(&snap, false).unwrap();
        let preflight = compute_export_preflight(&doc, &dash, &compressed);
        assert!(preflight.requires_echarts);
        let html = build_standalone_html(&dash, &snap, &compressed, &HtmlExportOptions::default())
            .unwrap();
        assert!(html.contains("nestor-echarts-vendor"));
        assert!(html.contains("Apache ECharts"));
        assert!(html.contains("Apache-2.0"));
        assert!(
            preflight.size_breakdown.echarts_bytes > 0
                && preflight.size_breakdown.echarts_bytes < 420 * 1024,
            "ECharts embutido gzip+base64 deve ficar bem abaixo de 420 KiB (obtido: {})",
            preflight.size_breakdown.echarts_bytes
        );
        assert!(
            !preflight.included_fields.is_empty()
                && !preflight.included_fields[0].fields.is_empty(),
            "preflight deve listar os campos incluídos por aba (DEF-16)"
        );
    }

    #[test]
    fn multi_sheet_html_export_privacy_excludes_unused_sheet_and_lists_included_sheets() {
        use crate::projection::{project_multi_sheet_dashboard_data, MultiSheetSourceInput};
        use nestor_core::{
            CellAddress, DashboardAggKind, DashboardWidget, DataOp, FieldDef, GridRect, Operation,
            ScalarKind, SchemaOp, UndoHistory, Value, WidgetId,
        };
        use nestor_formulas::EvalCache;

        let (mut doc_a, ids_a) = build_demo_document();
        let (doc_b, ids_b) = build_demo_document();
        let (mut doc_unused, ids_u) = build_demo_document();

        // Campo secreto na Aba A (não escolhido) e dado secreto na Aba C (aba inteira NÃO usada)
        let mut hist = UndoHistory::new();
        let f_secret = FieldDef::scalar("SegredoA", ScalarKind::Text);
        let id_secret = f_secret.id;
        hist.apply(
            &mut doc_a,
            Operation::Schema(SchemaOp::AddField {
                type_id: ids_a.root_type,
                field: f_secret,
                index: 1,
            }),
            "sec",
        )
        .unwrap();
        let r_a0 = doc_a.root_records[0];
        hist.apply(
            &mut doc_a,
            Operation::Data(DataOp::SetCellValue {
                address: CellAddress::new(r_a0, id_secret),
                value: Value::Text("SEGREDO_CAMPO_NAO_USADO_A".into()),
            }),
            "v_sec",
        )
        .unwrap();
        let r_u0 = doc_unused.root_records[0];
        doc_unused.record_mut(r_u0).unwrap().set_scalar(
            ids_u.ped_cliente,
            Value::Text("SEGREDO_ABA_C_NAO_USADA".into()),
        );

        let sid_a = SheetId::new();
        let sid_b = SheetId::new();
        let sid_u = SheetId::new();
        let sid_dash = SheetId::new();

        let dash = DashboardDef {
            title: Some("Painel Consolidado".into()),
            widgets: vec![
                DashboardWidget::kpi(
                    WidgetId::from_u128(1),
                    Some("Total A".into()),
                    GridRect::new(0, 0, 6, 2),
                    ids_a.pag_type,
                    Some(ids_a.pag_val),
                    DashboardAggKind::Sum,
                )
                .with_sheet(sid_a),
                DashboardWidget::kpi(
                    WidgetId::from_u128(2),
                    Some("Total B".into()),
                    GridRect::new(6, 0, 6, 2),
                    ids_b.item_type,
                    Some(ids_b.item_qtde),
                    DashboardAggKind::Sum,
                )
                .with_sheet(sid_b),
            ],
            ..DashboardDef::new_empty()
        };

        let ec_a = EvalCache::new(&doc_a);
        let ec_b = EvalCache::new(&doc_b);
        let ec_u = EvalCache::new(&doc_unused);
        let sources = [
            MultiSheetSourceInput {
                sheet_id: sid_a,
                sheet_name: "Vendas 2026".into(),
                data_revision: 1,
                doc: &doc_a,
                view_cache: None,
                eval_cache: &ec_a,
            },
            MultiSheetSourceInput {
                sheet_id: sid_b,
                sheet_name: "Estoque".into(),
                data_revision: 1,
                doc: &doc_b,
                view_cache: None,
                eval_cache: &ec_b,
            },
            MultiSheetSourceInput {
                sheet_id: sid_u,
                sheet_name: "Confidencial RH".into(),
                data_revision: 1,
                doc: &doc_unused,
                view_cache: None,
                eval_cache: &ec_u,
            },
        ];
        let opts = DashboardProjectionOptions {
            sheet_id: sid_dash,
            sheet_name: "Painel Geral".into(),
            doc_title: "Empresa".into(),
            data_revision: 1,
            locale: Locale::PtBr,
            number_locale: NumberLocale::PT_BR,
        };
        let snap = project_multi_sheet_dashboard_data(&dash, &sources, &opts);
        let compressed = encode_snapshot_gzip(&snap, false).unwrap();
        let schemas = HashMap::from([
            (sid_a, &doc_a.schema),
            (sid_b, &doc_b.schema),
            (sid_u, &doc_unused.schema),
        ]);
        let preflight =
            compute_multi_sheet_export_preflight(sid_dash, &schemas, &dash, &compressed);
        assert_eq!(
            preflight.included_sheets,
            vec!["Vendas 2026".to_string(), "Estoque".to_string()],
            "preflight deve listar exatamente as abas incluídas (sem Confidencial RH)"
        );
        assert!(preflight.issues.is_empty());

        let html = build_standalone_html(&dash, &snap, &compressed, &HtmlExportOptions::default())
            .unwrap();
        let b64 = extract_between(
            &html,
            "<script type=\"application/octet-stream\" id=\"nestor-data\">",
            "</script>",
        );
        let (json_text, decoded_snap) = decode_snapshot_gzip(&base64_decode(b64).unwrap()).unwrap();
        assert!(!json_text.contains("SEGREDO_CAMPO_NAO_USADO_A"));
        assert!(!json_text.contains("SEGREDO_ABA_C_NAO_USADA"));
        assert!(!json_text.contains("Confidencial RH"));
        assert!(!html.contains("Confidencial RH"));
        assert_eq!(decoded_snap.sheets.len(), 2);
        assert!(html.contains(
            &Locale::PtBr
                .strings()
                .dashboard
                .web
                .multi_sheet_filter_notice
        ));
    }
}
