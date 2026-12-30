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

//! Servidor local efêmero (`127.0.0.1`), lançador de navegador e assets do editor de dashboard.
//!
//! Onda 1 (`proposta-dashboard.md`): prova mínima de janela controlada pelo Nestor e
//! comunicação segura (token único de inicialização trocado por token de sessão sem quebrar `F5`,
//! validação estrita de `Host` e `Origin`, parsing HTTP via `httparse` e WebSocket via
//! `tungstenite`, detecção de fechamento pela conexão com período de graça).

pub mod browser;
pub mod html_export;
pub mod image_sanitizer;
pub mod office_theme;
pub mod projection;
pub mod server;

pub use browser::{
    build_launch_plans, detect_available_browsers, launch_dashboard_browser,
    open_system_default_browser, BrowserFamily, BrowserLaunchError, BrowserLaunchOutcome,
    BrowserPackaging, DashboardBrowserPref, DetectedBrowser, LaunchPlan, PlatformEnv,
};
pub use html_export::{
    base64_decode, base64_encode, build_standalone_html, compute_export_preflight,
    compute_multi_sheet_export_preflight, export_standalone_html_atomic, DashboardExportPreflight,
    HtmlExportOptions, PreflightSizeBreakdown, LARGE_HTML_BYTES_THRESHOLD, LARGE_RECORDS_THRESHOLD,
};
pub use projection::{
    decode_snapshot_gzip, encode_snapshot_gzip, project_dashboard_data,
    project_dashboard_data_with_eval_cache, project_multi_sheet_dashboard_data,
    CompressedJobOutput, CompressedSnapshot, DashboardProjectionOptions, MantissaJson,
    MultiSheetPlanEntry, MultiSheetSlicedProjector, MultiSheetSourceInput, ProjectedBlock,
    ProjectedColumn, ProjectedColumnKind, ProjectedColumnValues, ProjectedFormatHint,
    ProjectedSheetData, ProjectedSheetFields, ProjectedSnapshot, ProjectionStepResult,
    SlicedDashboardProjector, SnapshotCompressor, SNAPSHOT_FORMAT_VERSION,
};
pub use server::{
    DashboardBlockSchema, DashboardEditorStatePayload, DashboardFieldSchema, DashboardHostEvent,
    DashboardSchemaSummary, DashboardServer, DashboardServerConfig, DashboardServerError,
    DashboardSheetContext, DashboardSheetSchemaEntry,
};

/// Assets embutidos do viewer compartilhado (licença MIT).
pub const VIEWER_CSS: &str = include_str!("../assets/viewer.css");
pub const VIEWER_JS: &str = include_str!("../assets/viewer.js");

/// Assets embutidos exclusivos do editor local (licença GPL-3.0-or-later).
pub const EDITOR_CSS: &str = include_str!("../assets/editor.css");
pub const EDITOR_JS: &str = include_str!("../assets/editor.js");

/// Bundle modular Apache ECharts (licença Apache-2.0, pré-comprimido em gzip, build sem Node).
pub const ECHARTS_BUNDLE_GZ: &[u8] = include_bytes!("../assets/vendor/echarts.nestor.min.js.gz");
pub const ECHARTS_MANIFEST_JSON: &str = include_str!("../assets/vendor/echarts.manifest.json");

/// Retorna o bundle JS descomprimido do Apache ECharts (cacheado em memória uma única vez).
#[must_use]
pub fn echarts_bundle_js() -> &'static str {
    static JS: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    JS.get_or_init(|| {
        use flate2::read::GzDecoder;
        use std::io::Read;
        let mut decoder = GzDecoder::new(ECHARTS_BUNDLE_GZ);
        let mut out = String::new();
        decoder
            .read_to_string(&mut out)
            .expect("vendored echarts.nestor.min.js.gz deve ser um gzip válido");
        out
    })
}

#[cfg(test)]
mod vendor_tests {
    use super::*;

    #[test]
    fn vendored_echarts_bundle_matches_manifest_sizes_and_exports_global() {
        let manifest: serde_json::Value =
            serde_json::from_str(ECHARTS_MANIFEST_JSON).expect("manifesto ECharts válido");
        assert_eq!(manifest["license"].as_str(), Some("Apache-2.0"));
        assert_eq!(
            manifest["gzip_bytes"].as_u64(),
            Some(ECHARTS_BUNDLE_GZ.len() as u64)
        );
        let js = echarts_bundle_js();
        assert_eq!(manifest["raw_bytes"].as_u64(), Some(js.len() as u64));
        assert!(js.contains("Apache ECharts"));
        assert!(js.contains("nestorECharts"));
    }
}
