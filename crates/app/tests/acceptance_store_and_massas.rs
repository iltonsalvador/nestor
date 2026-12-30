//! Fase 2 (Massas reproduzíveis) + Fase 3 (Segurança, Persistência, Recuperação, Privacidade,
//! Preflight, Imagens, Temas Office, Arquitetura D26/D27/D28/D28A/D41).
//! Não altera nenhum código de produto.

use nestor_core::synthetic::build_synthetic_benchmark;
use nestor_core::{
    apply_workbook_replay_effect, check_palette_contrast, clone_sheet_deterministic,
    DashboardAggKind, DashboardDef, DashboardImageAsset, DashboardPalette, DashboardPaletteExport,
    DashboardSheetLink, DashboardWidget, DataOp, Decimal, Document, FieldDef, FieldId, FieldKind,
    GridRect, NaiveDate, Operation, RecordId, RecordSubtree, ScalarKind, SchemaOp, SheetEntry,
    SheetId, TypeDef, TypeId, UndoHistory, Value, WidgetFieldBinding, WidgetId, Workbook,
    WorkbookReplayEffect,
};
use nestor_dashboard::image_sanitizer::{
    sanitize_and_encode_image, sha256_hex, ImageSanitizeError, MAX_IMAGE_BYTES,
};
use nestor_dashboard::office_theme::{
    import_office_theme_palette, OfficeThemeError, MAX_THEME_XML_BYTES,
};
use nestor_dashboard::{
    base64_decode, build_launch_plans, build_standalone_html, compute_export_preflight,
    compute_multi_sheet_export_preflight, decode_snapshot_gzip, detect_available_browsers,
    encode_snapshot_gzip, launch_dashboard_browser, project_dashboard_data,
    project_multi_sheet_dashboard_data, BrowserLaunchError, DashboardBrowserPref,
    DashboardHostEvent, DashboardProjectionOptions, DashboardServer, DashboardServerConfig,
    DashboardSheetContext, HtmlExportOptions, MultiSheetSourceInput, PlatformEnv, VIEWER_CSS,
    VIEWER_JS,
};
use nestor_format::NumberLocale;
use nestor_i18n::Locale;
use nestor_store::{
    append_oplog_effect, oplog_path_for, read_oplog, SheetViews, SqliteStore, Store,
};
use nestor_view::{ColumnFilter, ViewCache, ViewState};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

fn massas_dir() -> PathBuf {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let root = manifest_dir
        .parent()
        .and_then(|p| p.parent())
        .expect("workspace root");
    let dir = root.join("evidencias-aceite").join("massas");
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn make_subtree(type_id: TypeId, pairs: Vec<(FieldId, Value)>) -> RecordSubtree {
    let mut sub = RecordSubtree::new_empty(RecordId::new(), type_id);
    for (k, v) in pairs {
        sub.scalar_values.insert(k, v);
    }
    sub
}

fn make_formula_field(name: &str, kind: ScalarKind, formula: &str) -> FieldDef {
    let mut f = FieldDef::scalar(name, kind);
    f.formula = Some(formula.to_string());
    f
}

fn extract_between<'a>(haystack: &'a str, start_marker: &str, end_marker: &str) -> &'a str {
    let start = haystack
        .find(start_marker)
        .expect("marcador inicial ausente")
        + start_marker.len();
    let rest = &haystack[start..];
    let end = rest.find(end_marker).expect("marcador final ausente");
    &rest[..end]
}

fn send_raw_http(addr: SocketAddr, raw: &str) -> String {
    let mut s = TcpStream::connect(addr).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    s.write_all(raw.as_bytes()).unwrap();
    let mut resp = String::new();
    let _ = s.read_to_string(&mut resp);
    resp
}

fn http_status(resp: &str) -> u16 {
    resp.lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|c| c.parse::<u16>().ok())
        .unwrap_or(0)
}

fn exchange_bootstrap(addr: SocketAddr, bootstrap: &str) -> (u16, Option<String>) {
    let host = format!("127.0.0.1:{}", addr.port());
    let body = serde_json::json!({ "bootstrap_token": bootstrap }).to_string();
    let req = format!(
        "POST /api/auth/exchange HTTP/1.1\r\n\
         Host: {host}\r\n\
         Origin: http://{host}\r\n\
         Content-Type: application/json\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n\r\n\
         {body}",
        body.len()
    );
    let resp = send_raw_http(addr, &req);
    let code = http_status(&resp);
    let tok = resp
        .split("\r\n\r\n")
        .nth(1)
        .and_then(|b| serde_json::from_str::<serde_json::Value>(b).ok())
        .and_then(|v| v["session_token"].as_str().map(str::to_string));
    (code, tok)
}

fn mk_png_with_exif_and_text(extra_idat_bytes: usize) -> Vec<u8> {
    fn chunk(ctype: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut c = Vec::new();
        c.extend_from_slice(&(data.len() as u32).to_be_bytes());
        c.extend_from_slice(ctype);
        c.extend_from_slice(data);
        c.extend_from_slice(&[0, 0, 0, 0]);
        c
    }
    let mut png = Vec::new();
    png.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    let ihdr = [0, 0, 0, 1, 0, 0, 0, 1, 8, 2, 0, 0, 0];
    png.extend_from_slice(&chunk(b"IHDR", &ihdr));
    png.extend_from_slice(&chunk(b"eXIf", b"Exif\0\0GPS_LAT_SECRET_23.5505S"));
    png.extend_from_slice(&chunk(b"tEXt", b"Author\0SEGREDO_AUTOR_GPS"));
    let mut idat = vec![
        0x78, 0x9c, 0x63, 0x60, 0x60, 0x60, 0x00, 0x00, 0x00, 0x04, 0x00, 0x01,
    ];
    if extra_idat_bytes > 0 {
        idat.resize(extra_idat_bytes, 0x42);
    }
    png.extend_from_slice(&chunk(b"IDAT", &idat));
    png.extend_from_slice(&chunk(b"IEND", &[]));
    png
}

fn mk_jpeg_with_exif_gps() -> Vec<u8> {
    let mut jpg = Vec::new();
    jpg.extend_from_slice(&[0xFF, 0xD8]);
    jpg.extend_from_slice(&[0xFF, 0xE0, 0x00, 0x10]);
    jpg.extend_from_slice(b"JFIF\0\x01\x01\x00\x00\x01\x00\x01\x00\x00");
    let exif_payload = b"Exif\0\0GPSLatitude_SECRET_46.6333W_CAMERA_MODEL";
    let seg_len = (exif_payload.len() + 2) as u16;
    jpg.extend_from_slice(&[0xFF, 0xE1]);
    jpg.extend_from_slice(&seg_len.to_be_bytes());
    jpg.extend_from_slice(exif_payload);
    let com = b"SECRET_COMMENT_999";
    jpg.extend_from_slice(&[0xFF, 0xFE]);
    jpg.extend_from_slice(&((com.len() + 2) as u16).to_be_bytes());
    jpg.extend_from_slice(com);
    jpg.extend_from_slice(&[0xFF, 0xDA, 0x00, 0x08, 0x01, 0x01, 0x00, 0x00, 0x3F, 0x00]);
    jpg.extend_from_slice(&[0x00, 0xFF, 0xD9]);
    jpg
}

fn mk_webp_with_exif() -> Vec<u8> {
    let mut payload = Vec::new();
    payload.extend_from_slice(b"WEBP");
    payload.extend_from_slice(b"VP8X");
    payload.extend_from_slice(&10u32.to_le_bytes());
    payload.extend_from_slice(&[0x0C, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    let vp8l = [0x2F, 0x00, 0x00, 0x00, 0x10, 0x07, 0x10, 0x11];
    payload.extend_from_slice(b"VP8L");
    payload.extend_from_slice(&(vp8l.len() as u32).to_le_bytes());
    payload.extend_from_slice(&vp8l);
    let exif = b"EXIF_GPS_SECRET_WEBP_1234";
    payload.extend_from_slice(b"EXIF");
    payload.extend_from_slice(&(exif.len() as u32).to_le_bytes());
    payload.extend_from_slice(exif);
    payload.push(0);
    let mut out = Vec::new();
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(&payload);
    out
}

fn build_zip_entry(entry_path: &str, content: &[u8]) -> Vec<u8> {
    let tmp = std::env::temp_dir().join(format!(
        "nestor_zip_{}_{}.zip",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let content_file = tmp.with_extension("xml");
    std::fs::write(&content_file, content).unwrap();
    let py = format!(
        "import zipfile; z=zipfile.ZipFile(r'{}','w',zipfile.ZIP_DEFLATED); z.write(r'{}', r'{}'); z.close()",
        tmp.display(),
        content_file.display(),
        entry_path
    );
    let st = Command::new("python3")
        .args(["-c", &py])
        .status()
        .expect("python3 zipfile");
    assert!(st.success());
    let bytes = std::fs::read(&tmp).unwrap();
    let _ = std::fs::remove_file(&tmp);
    let _ = std::fs::remove_file(&content_file);
    bytes
}

const SAMPLE_OFFICE_THEME_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" name="Aceite Corporativo">
  <a:themeElements>
    <a:clrScheme name="Aceite Corporativo">
      <a:dk1><a:sysClr val="windowText" lastClr="111827"/></a:dk1>
      <a:lt1><a:sysClr val="window" lastClr="FFFFFF"/></a:lt1>
      <a:dk2><a:srgbClr val="475569"/></a:dk2>
      <a:lt2><a:srgbClr val="F8FAFC"/></a:lt2>
      <a:accent1><a:srgbClr val="1D4ED8"/></a:accent1>
      <a:accent2><a:srgbClr val="D97706"/></a:accent2>
      <a:accent3><a:srgbClr val="059669"/></a:accent3>
      <a:accent4><a:srgbClr val="7C3AED"/></a:accent4>
      <a:accent5><a:srgbClr val="DC2626"/></a:accent5>
      <a:accent6><a:srgbClr val="0891B2"/></a:accent6>
    </a:clrScheme>
  </a:themeElements>
</a:theme>"#;

type SheetMetaMap = HashMap<String, (SheetId, TypeId, Vec<FieldId>)>;

fn build_fase2_multitab_workbook() -> (Workbook, SheetMetaMap) {
    let mut wb = Workbook::new_empty("Massa Aceite 4 Abas", "Pedidos", "Pedido");
    let mut meta_map = HashMap::new();

    let s1_id = wb.sheets[0].meta.id;
    let doc1 = &mut wb.sheets[0].doc;
    let ped_type = doc1.schema.root_type;
    let mut hist1 = UndoHistory::new();
    let f_cliente = FieldDef::scalar("Cliente", ScalarKind::Text);
    let f_regiao = FieldDef::scalar("Regiao", ScalarKind::Text);
    let f_valor = FieldDef::scalar("Valor", ScalarKind::Number);
    let f_cpf = FieldDef::scalar("CPF_Sensivel", ScalarKind::Text);
    let f_data = FieldDef::scalar("DataPedido", ScalarKind::Date);
    let (id_cli, id_reg, id_val, id_cpf, id_dt) =
        (f_cliente.id, f_regiao.id, f_valor.id, f_cpf.id, f_data.id);
    for (idx, f) in [f_cliente, f_regiao, f_valor, f_cpf, f_data]
        .into_iter()
        .enumerate()
    {
        hist1
            .apply(
                doc1,
                Operation::Schema(SchemaOp::AddField {
                    type_id: ped_type,
                    field: f,
                    index: idx,
                }),
                "f",
            )
            .unwrap();
    }

    // Bloco filho Itens
    let f_prod = FieldDef::scalar("Produto", ScalarKind::Text);
    let f_qtde = FieldDef::scalar("Qtde", ScalarKind::Number);
    let f_ini = FieldDef::scalar("Inicio", ScalarKind::Date);
    let f_fim = FieldDef::scalar("Fim", ScalarKind::Date);
    let f_prog = FieldDef::scalar("Progresso", ScalarKind::Number);
    let (id_prod, id_qtde, id_ini, id_fim, id_prog) =
        (f_prod.id, f_qtde.id, f_ini.id, f_fim.id, f_prog.id);
    let item_def = TypeDef::new("Item", vec![f_prod, f_qtde, f_ini, f_fim, f_prog]);
    let item_type = item_def.id;
    let item_rel = FieldDef::list("Itens", item_type);
    let item_rel_id = item_rel.id;
    hist1
        .apply(
            doc1,
            Operation::Schema(SchemaOp::AddRecordType {
                parent_type_id: ped_type,
                collection_field: item_rel,
                new_type: item_def,
                field_index: 5,
            }),
            "item_type",
        )
        .unwrap();

    // Bloco neto Lotes
    let f_lote_cod = FieldDef::scalar("CodigoLote", ScalarKind::Text);
    let f_lote_qtd = FieldDef::scalar("QtdLote", ScalarKind::Number);
    let (id_lcod, id_lqtd) = (f_lote_cod.id, f_lote_qtd.id);
    let lote_def = TypeDef::new("Lote", vec![f_lote_cod, f_lote_qtd]);
    let lote_type = lote_def.id;
    let lote_rel = FieldDef::list("Lotes", lote_type);
    let lote_rel_id = lote_rel.id;
    hist1
        .apply(
            doc1,
            Operation::Schema(SchemaOp::AddRecordType {
                parent_type_id: item_type,
                collection_field: lote_rel,
                new_type: lote_def,
                field_index: 5,
            }),
            "lote_type",
        )
        .unwrap();

    // Bloco irmão Pagamentos
    let f_pag_meio = FieldDef::scalar("Meio", ScalarKind::Text);
    let f_pag_val = FieldDef::scalar("ValorPago", ScalarKind::Number);
    let (id_pmeio, id_pval) = (f_pag_meio.id, f_pag_val.id);
    let pag_def = TypeDef::new("Pagamento", vec![f_pag_meio, f_pag_val]);
    let pag_type = pag_def.id;
    let pag_rel = FieldDef::list("Pagamentos", pag_type);
    let pag_rel_id = pag_rel.id;
    hist1
        .apply(
            doc1,
            Operation::Schema(SchemaOp::AddRecordType {
                parent_type_id: ped_type,
                collection_field: pag_rel,
                new_type: pag_def,
                field_index: 6,
            }),
            "pag_type",
        )
        .unwrap();

    let pedidos_seed = [
        (
            "Alpha",
            "Sul",
            1000i64,
            "SEGREDO_CPF_999_01",
            NaiveDate::from_ymd(2026, 1, 10).unwrap(),
        ),
        (
            "Beta",
            "Norte",
            2000,
            "SEGREDO_CPF_999_02",
            NaiveDate::from_ymd(2026, 2, 15).unwrap(),
        ),
        (
            "Gamma",
            "Sul",
            1500,
            "SEGREDO_CPF_999_03",
            NaiveDate::from_ymd(2026, 3, 20).unwrap(),
        ),
        (
            "Delta",
            "Leste",
            800,
            "SEGREDO_CPF_999_04",
            NaiveDate::from_ymd(2026, 4, 5).unwrap(),
        ),
    ];
    for (pi, (cli, reg, val, cpf, dt)) in pedidos_seed.iter().enumerate() {
        let mut ped_sub = make_subtree(
            ped_type,
            vec![
                (id_cli, Value::Text((*cli).into())),
                (id_reg, Value::Text((*reg).into())),
                (id_val, Value::Number(Decimal::from_i64(*val))),
                (id_cpf, Value::Text((*cpf).into())),
                (id_dt, Value::Date(*dt)),
            ],
        );
        let mut items_vec = Vec::new();
        for ii in 0..2usize {
            let mut item_sub = make_subtree(
                item_type,
                vec![
                    (id_prod, Value::Text(format!("Prod-{}", (pi + ii) % 3))),
                    (
                        id_qtde,
                        Value::Number(Decimal::from_i64(((pi + 1) * 5 + ii * 2) as i64)),
                    ),
                    (
                        id_ini,
                        Value::Date(NaiveDate::from_ymd(2026, 1, (1 + pi * 2 + ii) as u8).unwrap()),
                    ),
                    (
                        id_fim,
                        Value::Date(
                            NaiveDate::from_ymd(2026, 1, (10 + pi * 2 + ii) as u8).unwrap(),
                        ),
                    ),
                    (id_prog, Value::Number(Decimal::from_i64(50))),
                ],
            );
            let lote_sub = make_subtree(
                lote_type,
                vec![
                    (id_lcod, Value::Text(format!("L-{pi}-{ii}"))),
                    (
                        id_lqtd,
                        Value::Number(Decimal::from_i64((pi + ii + 1) as i64)),
                    ),
                ],
            );
            item_sub.children.insert(lote_rel_id, vec![lote_sub]);
            items_vec.push(item_sub);
        }
        ped_sub.children.insert(item_rel_id, items_vec);
        let pag_sub = make_subtree(
            pag_type,
            vec![
                (
                    id_pmeio,
                    Value::Text(if pi % 2 == 0 { "PIX" } else { "Boleto" }.into()),
                ),
                (id_pval, Value::Number(Decimal::from_i64(*val))),
            ],
        );
        ped_sub.children.insert(pag_rel_id, vec![pag_sub]);

        hist1
            .apply(
                doc1,
                Operation::Data(DataOp::InsertRecord {
                    record: ped_sub,
                    index: pi,
                }),
                "ped",
            )
            .unwrap();
    }
    meta_map.insert(
        "Pedidos".into(),
        (s1_id, ped_type, vec![id_cli, id_reg, id_val, id_cpf, id_dt]),
    );
    meta_map.insert(
        "Itens".into(),
        (
            s1_id,
            item_type,
            vec![id_prod, id_qtde, id_ini, id_fim, id_prog],
        ),
    );
    meta_map.insert("Lotes".into(), (s1_id, lote_type, vec![id_lcod, id_lqtd]));
    meta_map.insert(
        "Pagamentos".into(),
        (s1_id, pag_type, vec![id_pmeio, id_pval]),
    );

    let add_simple_tab =
        |wb: &mut Workbook, name: &str, f1_name: &str, f2_name: &str, rows: &[(&str, i64)]| {
            let mut entry = SheetEntry::new_empty(name, name, name);
            let tid = entry.doc.schema.root_type;
            let mut h = UndoHistory::new();
            let f1 = FieldDef::scalar(f1_name, ScalarKind::Text);
            let f2 = FieldDef::scalar(f2_name, ScalarKind::Number);
            let (id1, id2) = (f1.id, f2.id);
            h.apply(
                &mut entry.doc,
                Operation::Schema(SchemaOp::AddField {
                    type_id: tid,
                    field: f1,
                    index: 0,
                }),
                "f1",
            )
            .unwrap();
            h.apply(
                &mut entry.doc,
                Operation::Schema(SchemaOp::AddField {
                    type_id: tid,
                    field: f2,
                    index: 1,
                }),
                "f2",
            )
            .unwrap();
            for (i, (k, v)) in rows.iter().enumerate() {
                let sub = make_subtree(
                    tid,
                    vec![
                        (id1, Value::Text((*k).into())),
                        (id2, Value::Number(Decimal::from_i64(*v))),
                    ],
                );
                h.apply(
                    &mut entry.doc,
                    Operation::Data(DataOp::InsertRecord {
                        record: sub,
                        index: i,
                    }),
                    "r",
                )
                .unwrap();
            }
            let sid = entry.meta.id;
            wb.sheets.push(entry);
            (sid, tid, vec![id1, id2])
        };

    let m2 = add_simple_tab(
        &mut wb,
        "Metas",
        "Regiao",
        "Meta",
        &[("Sul", 3000), ("Norte", 2500), ("Leste", 1000)],
    );
    let m3 = add_simple_tab(
        &mut wb,
        "Custos",
        "Regiao",
        "Custo",
        &[("Sul", 900), ("Norte", 700), ("Leste", 400)],
    );
    let m4 = add_simple_tab(
        &mut wb,
        "AbaSecreta",
        "Segredo",
        "ValorSecreto",
        &[("SEGREDO_CPF_999", 999999)],
    );
    meta_map.insert("Metas".into(), m2.clone());
    meta_map.insert("Custos".into(), m3.clone());
    meta_map.insert("AbaSecreta".into(), m4.clone());

    let mut dash_sheet = SheetEntry::new_dashboard("PainelExecutivo", None, "Massa Aceite 4 Abas");
    let mut dash = DashboardDef::new_empty();
    dash.title = Some("Painel Executivo Multi-Abas".into());
    dash.widgets = vec![
        DashboardWidget::kpi(
            WidgetId::new(),
            Some("Total Pedidos".into()),
            GridRect::new(0, 0, 4, 2),
            ped_type,
            Some(id_val),
            DashboardAggKind::Sum,
        )
        .with_sheet(s1_id),
        DashboardWidget::kpi(
            WidgetId::new(),
            Some("Total Metas".into()),
            GridRect::new(4, 0, 4, 2),
            m2.1,
            Some(m2.2[1]),
            DashboardAggKind::Sum,
        )
        .with_sheet(m2.0),
        DashboardWidget::kpi(
            WidgetId::new(),
            Some("Total Custos".into()),
            GridRect::new(8, 0, 4, 2),
            m3.1,
            Some(m3.2[1]),
            DashboardAggKind::Sum,
        )
        .with_sheet(m3.0),
    ];
    dash.sheet_links = vec![DashboardSheetLink {
        id: "lk-1".into(),
        from_sheet_id: s1_id,
        from_type_id: ped_type,
        from_field_id: id_reg,
        to_sheet_id: m2.0,
        to_type_id: m2.1,
        to_field_id: m2.2[0],
    }];
    dash_sheet.dashboard = Some(dash);
    wb.sheets.push(dash_sheet);

    (wb, meta_map)
}

#[test]
#[ignore = "gera massas reproduzíveis em evidencias-aceite/massas/ (requer python3)"]
fn fase2_generate_all_reproducible_datasets_and_assets() {
    let dir = massas_dir();
    let store = SqliteStore;

    let (wb4, _meta) = build_fase2_multitab_workbook();
    let p_hier = dir.join("hierarquia-4-abas.eda");
    store.save(&p_hier, &wb4, &SheetViews::new()).unwrap();
    assert!(p_hier.exists());

    // Casos difíceis
    let mut wb_hard = Workbook::new_empty("Casos Dificeis", "Dados", "Registro");
    {
        let doc = &mut wb_hard.sheets[0].doc;
        let tid = doc.schema.root_type;
        let mut h = UndoHistory::new();
        let f_cat = FieldDef::scalar("Categoria", ScalarKind::Text);
        let f_sub = FieldDef::scalar("Subcat", ScalarKind::Text);
        let f_val = FieldDef::scalar("Valor", ScalarKind::Number);
        let f_zero = FieldDef::scalar("TodosZero", ScalarKind::Number);
        let f_big = FieldDef::scalar("DecimalGrande", ScalarKind::Number);
        let f_dt = FieldDef::scalar("DataIni", ScalarKind::Date);
        let f_dt2 = FieldDef::scalar("DataFim", ScalarKind::Date);
        let f_xss = FieldDef::scalar("TextoXSS", ScalarKind::Text);
        let f_div0 = make_formula_field("CalcDiv0", ScalarKind::Number, "=1/0");
        let (id_cat, id_sub, id_val, id_zero, id_big, id_dt, id_dt2, id_xss) = (
            f_cat.id, f_sub.id, f_val.id, f_zero.id, f_big.id, f_dt.id, f_dt2.id, f_xss.id,
        );
        for (idx, f) in [
            f_cat, f_sub, f_val, f_zero, f_big, f_dt, f_dt2, f_xss, f_div0,
        ]
        .into_iter()
        .enumerate()
        {
            h.apply(
                doc,
                Operation::Schema(SchemaOp::AddField {
                    type_id: tid,
                    field: f,
                    index: idx,
                }),
                "f",
            )
            .unwrap();
        }
        let iso_dates = [
            Some(NaiveDate::from_ymd(2020, 12, 31).unwrap()),
            Some(NaiveDate::from_ymd(2021, 1, 1).unwrap()),
            Some(NaiveDate::from_ymd(2024, 12, 30).unwrap()),
            Some(NaiveDate::from_ymd(2025, 12, 29).unwrap()),
            Some(NaiveDate::from_ymd(2026, 1, 1).unwrap()),
            Some(NaiveDate::from_ymd(2026, 12, 31).unwrap()),
            None,
        ];
        for i in 0..55usize {
            let cat_val = if i % 11 == 0 {
                Value::Null
            } else {
                Value::Text(format!("Cat-{i:02}"))
            };
            let sub_val = Value::Text(format!("Sub-{:02}", i % 36));
            let num_val = match i % 5 {
                0 => Value::Null,
                1 => Value::Number(Decimal::from_i64(-((i as i64) * 10))),
                2 => Value::Number(Decimal::from_i64(0)),
                _ => Value::Number(Decimal::from_i64((i as i64 + 1) * 100)),
            };
            let big_val = if i == 0 {
                Value::Number(Decimal::parse_canonical("99999999999999.99").unwrap())
            } else if i == 1 {
                Value::Number(Decimal::parse_canonical("0.01").unwrap())
            } else {
                Value::Null
            };
            let d0 = iso_dates[i % iso_dates.len()];
            let d1 = match d0 {
                Some(_) if i % 4 == 0 => Some(NaiveDate::from_ymd(2019, 1, 1).unwrap()),
                Some(d) => Some(d),
                None => None,
            };
            let xss = match i % 4 {
                0 => "</script><script>window.__xss=1</script>",
                1 => "<!-- comentario --><img src=x onerror=\"window.__xss=2\">",
                2 => "<b>HTML</b> Café 日本語 🚀",
                _ => "Normal",
            };
            let sub = make_subtree(
                tid,
                vec![
                    (id_cat, cat_val),
                    (id_sub, sub_val),
                    (id_val, num_val),
                    (id_zero, Value::Number(Decimal::from_i64(0))),
                    (id_big, big_val),
                    (id_dt, d0.map(Value::Date).unwrap_or(Value::Null)),
                    (id_dt2, d1.map(Value::Date).unwrap_or(Value::Null)),
                    (id_xss, Value::Text(xss.into())),
                ],
            );
            h.apply(
                doc,
                Operation::Data(DataOp::InsertRecord {
                    record: sub,
                    index: i,
                }),
                "r",
            )
            .unwrap();
        }
    }
    store
        .save(
            &dir.join("casos-dificeis.eda"),
            &wb_hard,
            &SheetViews::new(),
        )
        .unwrap();

    // Volumes: 1k, 10k, Pivot 10.000 grupos
    let (doc_1k, _) = build_synthetic_benchmark(1_000, 42);
    store
        .save(
            &dir.join("volume-1k.eda"),
            &Workbook::from_single_document(doc_1k, "Pedidos1k"),
            &SheetViews::new(),
        )
        .unwrap();
    let (doc_10k, _) = build_synthetic_benchmark(10_000, 42);
    store
        .save(
            &dir.join("volume-10k.eda"),
            &Workbook::from_single_document(doc_10k, "Pedidos10k"),
            &SheetViews::new(),
        )
        .unwrap();

    let mut wb_piv = Workbook::new_empty("Pivot 10k Grupos", "Grupos", "Linha");
    {
        let doc = &mut wb_piv.sheets[0].doc;
        let tid = doc.schema.root_type;
        let mut h = UndoHistory::new();
        let f_grp = FieldDef::scalar("Grupo", ScalarKind::Text);
        let f_col = FieldDef::scalar("Trimestre", ScalarKind::Text);
        let f_val = FieldDef::scalar("Valor", ScalarKind::Number);
        let (id_g, id_c, id_v) = (f_grp.id, f_col.id, f_val.id);
        for (idx, f) in [f_grp, f_col, f_val].into_iter().enumerate() {
            h.apply(
                doc,
                Operation::Schema(SchemaOp::AddField {
                    type_id: tid,
                    field: f,
                    index: idx,
                }),
                "f",
            )
            .unwrap();
        }
        let mut batch = Vec::with_capacity(10_000);
        for i in 0..10_000usize {
            let sub = make_subtree(
                tid,
                vec![
                    (id_g, Value::Text(format!("GRP-{i:05}"))),
                    (id_c, Value::Text(format!("Q{}", (i % 4) + 1))),
                    (id_v, Value::Number(Decimal::from_i64((i % 100 + 1) as i64))),
                ],
            );
            batch.push(Operation::Data(DataOp::InsertRecord {
                record: sub,
                index: i,
            }));
        }
        h.apply(doc, Operation::Batch(batch), "10k").unwrap();
    }
    store
        .save(
            &dir.join("pivot-10k-grupos.eda"),
            &wb_piv,
            &SheetViews::new(),
        )
        .unwrap();

    let assets_dir = dir.join("assets");
    std::fs::create_dir_all(&assets_dir).unwrap();
    std::fs::write(
        assets_dir.join("valid-exif.png"),
        mk_png_with_exif_and_text(0),
    )
    .unwrap();
    std::fs::write(
        assets_dir.join("valid-exif-gps.jpg"),
        mk_jpeg_with_exif_gps(),
    )
    .unwrap();
    std::fs::write(assets_dir.join("valid-exif.webp"), mk_webp_with_exif()).unwrap();
    std::fs::write(
        assets_dir.join("disguised-svg.png"),
        b"<svg xmlns='http://www.w3.org/2000/svg'><script>alert(1)</script></svg>",
    )
    .unwrap();
    std::fs::write(
        assets_dir.join("disguised-html.png"),
        b"<!DOCTYPE html><html><body><script>alert(1)</script></body></html>",
    )
    .unwrap();
    std::fs::write(
        assets_dir.join("oversize-600k.png"),
        mk_png_with_exif_and_text(600 * 1024),
    )
    .unwrap();

    std::fs::write(
        assets_dir.join("corporativo.thmx"),
        build_zip_entry("theme/theme/theme1.xml", SAMPLE_OFFICE_THEME_XML.as_bytes()),
    )
    .unwrap();
    std::fs::write(
        assets_dir.join("corporativo.docx"),
        build_zip_entry("word/theme/theme1.xml", SAMPLE_OFFICE_THEME_XML.as_bytes()),
    )
    .unwrap();
    std::fs::write(
        assets_dir.join("corporativo.pptx"),
        build_zip_entry("ppt/theme/theme1.xml", SAMPLE_OFFICE_THEME_XML.as_bytes()),
    )
    .unwrap();
    std::fs::write(
        assets_dir.join("corrompido.thmx"),
        b"PK\x03\x04corrupted_not_a_real_zip",
    )
    .unwrap();
    let bomb_xml = format!(
        "<?xml version=\"1.0\"?><a:theme xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\">{}</a:theme>",
        " ".repeat((MAX_THEME_XML_BYTES as usize) + 256 * 1024)
    );
    let bomb_zip = build_zip_entry("theme/theme/theme1.xml", bomb_xml.as_bytes());
    assert!(bomb_zip.len() < 16 * 1024, "zip bomb deve comprimir bem");
    std::fs::write(assets_dir.join("zipbomb.thmx"), bomb_zip).unwrap();

    println!("FASE2_OK: massas geradas em {}", dir.display());
}

#[test]
#[ignore = "suíte de aceite Linux + Brave (requer /usr/bin/brave e utilitário ss)"]
fn fase3_d02_d03_d04_d06_d07_d08_browser_fallback_timeout_ss_and_security() {
    let detected = detect_available_browsers();
    assert!(
        detected
            .iter()
            .any(|b| b.id == "brave" && b.executable == Path::new("/usr/bin/brave")),
        "D02-01: Brave nativo deve ser detectado em /usr/bin/brave: {detected:?}"
    );

    let env_linux = PlatformEnv {
        is_windows: false,
        is_macos: false,
        wayland_session: true,
        host_sandboxed: false,
        home_dir: Some(PathBuf::from("/tmp/fake-home")),
        state_dir: PathBuf::from("/tmp/fake-state"),
    };
    let fake_pref = DashboardBrowserPref::Custom {
        path: PathBuf::from("/nonexistent/nestor-fake-browser-bin"),
        app_mode: true,
    };
    let plans = build_launch_plans(
        &fake_pref,
        "http://127.0.0.1:9999/#bootstrap=abc",
        &[],
        &env_linux,
    );
    assert_eq!(plans.len(), 2);
    assert!(plans[0].uses_app_mode);
    assert!(plans[0].args.iter().any(|a| a == "--password-store=basic"));
    assert!(plans[0]
        .args
        .iter()
        .any(|a| a == "--ozone-platform-hint=auto"));
    assert_eq!(plans[1].program, PathBuf::from("xdg-open"));

    let orig_path = std::env::var_os("PATH");
    let empty_dir = std::env::temp_dir().join("nestor_empty_path_d04");
    let _ = std::fs::create_dir_all(&empty_dir);
    unsafe { std::env::set_var("PATH", &empty_dir) };
    let launch_err = launch_dashboard_browser(
        &fake_pref,
        "http://127.0.0.1:9999/#bootstrap=abc",
        &empty_dir,
    );
    if let Some(p) = orig_path {
        unsafe { std::env::set_var("PATH", p) };
    }
    let _ = std::fs::remove_dir_all(&empty_dir);
    assert!(
        matches!(
            launch_err,
            Err(BrowserLaunchError::AllAttemptsFailed { .. })
        ),
        "D04-02: falha de --app e xdg-open deve retornar AllAttemptsFailed: {launch_err:?}"
    );

    let default_cfg = DashboardServerConfig::default();
    assert_eq!(default_cfg.initial_connect_timeout, Duration::from_secs(20));

    let short_cfg = DashboardServerConfig {
        initial_connect_timeout: Duration::from_millis(250),
        manual_open_timeout: Duration::from_secs(5),
        ping_interval: Duration::from_secs(2),
        pong_timeout: Duration::from_secs(5),
        close_grace_period: Duration::from_millis(200),
        ws_auth_timeout: Duration::from_secs(2),
    };
    let ctx = DashboardSheetContext {
        sheet_id: SheetId::new(),
        sheet_name: "Pedidos".into(),
        doc_title: "Aceite".into(),
        data_revision: 1,
        record_count: 10,
        dark_mode: false,
        locale: "pt-BR".into(),
    };

    let my_pid = std::process::id();
    let count_my_listen_ports = || -> Vec<u16> {
        let out = Command::new("ss")
            .args(["-ltnp"])
            .output()
            .expect("ss disponível");
        let txt = String::from_utf8_lossy(&out.stdout);
        let needle = format!("pid={my_pid},");
        txt.lines()
            .filter(|l| l.contains(&needle))
            .filter_map(|l| {
                l.split_whitespace()
                    .nth(3)
                    .and_then(|addr| addr.rsplit(':').next())
                    .and_then(|p| p.parse::<u16>().ok())
            })
            .collect()
    };
    assert!(
        count_my_listen_ports().is_empty(),
        "D06-03: nenhuma porta em LISTEN antes"
    );

    let srv1 = DashboardServer::start(ctx.clone(), short_cfg.clone(), Arc::new(|| {})).unwrap();
    let addr1 = srv1.local_addr();
    assert_eq!(addr1.ip().to_string(), "127.0.0.1");
    assert!(srv1.bootstrap_url().contains("#bootstrap="));
    assert!(
        !srv1.bootstrap_url().contains("?token=") && !srv1.bootstrap_url().contains("?bootstrap=")
    );

    let srv2 = DashboardServer::start(ctx.clone(), short_cfg.clone(), Arc::new(|| {})).unwrap();
    let addr2 = srv2.local_addr();
    assert_ne!(addr1.port(), addr2.port());
    let listening = count_my_listen_ports();
    assert!(listening.contains(&addr1.port()) && listening.contains(&addr2.port()));

    thread::sleep(Duration::from_millis(450));
    let evs1 = srv1.drain_events();
    assert!(
        evs1.contains(&DashboardHostEvent::ConnectionTimeout),
        "D04-01: esperado ConnectionTimeout"
    );
    assert!(!srv1.is_stopped());

    let host1 = format!("127.0.0.1:{}", addr1.port());
    let bootstrap1 = srv1
        .bootstrap_url()
        .split("#bootstrap=")
        .nth(1)
        .unwrap()
        .to_string();

    assert_eq!(
        http_status(&send_raw_http(
            addr1,
            "GET / HTTP/1.1\r\nHost: evil.example:1234\r\nConnection: close\r\n\r\n"
        )),
        403
    );
    assert_eq!(
        http_status(&send_raw_http(
            addr1,
            &format!(
                "GET / HTTP/1.1\r\nHost: localhost:{}\r\nConnection: close\r\n\r\n",
                addr1.port()
            )
        )),
        403
    );
    assert_eq!(http_status(&send_raw_http(addr1, &format!("POST /api/auth/exchange HTTP/1.1\r\nHost: {host1}\r\nOrigin: https://evil.example\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"))), 403);
    assert_eq!(http_status(&send_raw_http(addr1, &format!("GET /ws HTTP/1.1\r\nHost: {host1}\r\nOrigin: https://evil.example\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"))), 403);
    assert_eq!(
        http_status(&send_raw_http(
            addr1,
            &format!("GET /api/state HTTP/1.1\r\nHost: {host1}\r\nConnection: close\r\n\r\n")
        )),
        403
    );
    assert_eq!(http_status(&send_raw_http(addr1, &format!("GET /api/state HTTP/1.1\r\nHost: {host1}\r\nX-Nestor-Token: invalid000\r\nConnection: close\r\n\r\n"))), 403);
    assert_eq!(
        http_status(&send_raw_http(
            addr1,
            &format!("GET /api/snapshot HTTP/1.1\r\nHost: {host1}\r\nConnection: close\r\n\r\n")
        )),
        403
    );

    let (c1, session_tok) = exchange_bootstrap(addr1, &bootstrap1);
    assert_eq!(c1, 200);
    let session_tok = session_tok.expect("session_token");
    assert_eq!(exchange_bootstrap(addr1, &bootstrap1).0, 403);

    assert_ne!(http_status(&send_raw_http(addr1, &format!("GET /assets/../../Cargo.toml HTTP/1.1\r\nHost: {host1}\r\nConnection: close\r\n\r\n"))), 200);
    assert_ne!(http_status(&send_raw_http(addr1, &format!("GET /assets/%2e%2e/%2e%2e/Cargo.toml HTTP/1.1\r\nHost: {host1}\r\nConnection: close\r\n\r\n"))), 200);

    let huge_hdr = "X".repeat(20 * 1024);
    let big_code = http_status(&send_raw_http(
        addr1,
        &format!(
            "GET / HTTP/1.1\r\nHost: {host1}\r\nX-Pad: {huge_hdr}\r\nConnection: close\r\n\r\n"
        ),
    ));
    assert!(
        big_code == 431 || big_code == 413 || big_code == 400 || big_code == 0,
        "Cabeçalho > 16 KiB deve ser rejeitado: {big_code}"
    );

    let r_root = send_raw_http(
        addr1,
        &format!("GET / HTTP/1.1\r\nHost: {host1}\r\nConnection: close\r\n\r\n"),
    );
    assert_eq!(http_status(&r_root), 200);
    let hdrs_lower = r_root
        .split("\r\n\r\n")
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    assert!(hdrs_lower.contains("content-security-policy:"));
    assert!(hdrs_lower.contains("x-content-type-options: nosniff"));
    assert!(hdrs_lower.contains("referrer-policy: no-referrer"));
    assert!(hdrs_lower.contains("cache-control: no-store"));

    let fetch_asset = |path: &str| -> String {
        let r = send_raw_http(
            addr1,
            &format!("GET {path} HTTP/1.1\r\nHost: {host1}\r\nConnection: close\r\n\r\n"),
        );
        assert_eq!(http_status(&r), 200);
        r.split("\r\n\r\n").nth(1).unwrap_or("").to_string()
    };
    assert_eq!(
        sha256_hex(fetch_asset("/assets/viewer.js").as_bytes()),
        sha256_hex(VIEWER_JS.as_bytes())
    );
    assert_eq!(
        sha256_hex(fetch_asset("/assets/viewer.css").as_bytes()),
        sha256_hex(VIEWER_CSS.as_bytes())
    );

    let post_raw_endpoint = |path: &str, ctype: &str, payload: &[u8]| -> (u16, String) {
        let mut s = TcpStream::connect(addr1).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let hdr = format!(
            "POST {path} HTTP/1.1\r\nHost: {host1}\r\nOrigin: http://{host1}\r\nX-Nestor-Token: {session_tok}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            payload.len()
        );
        s.write_all(hdr.as_bytes()).unwrap();
        s.write_all(payload).unwrap();
        let mut resp = String::new();
        let _ = s.read_to_string(&mut resp);
        (http_status(&resp), resp)
    };
    let (img_ok_code, img_ok_resp) = post_raw_endpoint(
        "/api/assets/image",
        "image/png",
        &mk_png_with_exif_and_text(0),
    );
    assert_eq!(img_ok_code, 200);
    assert!(!img_ok_resp.contains("GPS_LAT_SECRET"));
    assert_eq!(
        post_raw_endpoint(
            "/api/assets/image",
            "image/png",
            b"<svg><script>alert(1)</script></svg>"
        )
        .0,
        400
    );
    assert_eq!(
        post_raw_endpoint(
            "/api/assets/image",
            "image/png",
            b"<!DOCTYPE html><html><script>alert(1)</script></html>"
        )
        .0,
        400
    );

    let thmx = build_zip_entry("theme/theme/theme1.xml", SAMPLE_OFFICE_THEME_XML.as_bytes());
    let (thmx_code, thmx_resp) = post_raw_endpoint(
        "/api/palettes/import-office",
        "application/octet-stream",
        &thmx,
    );
    assert_eq!(thmx_code, 200);
    assert!(thmx_resp.contains("Aceite Corporativo"));
    let bomb_xml = format!(
        "<a:theme>{}</a:theme>",
        " ".repeat((MAX_THEME_XML_BYTES as usize) + 65536)
    );
    let bomb_zip = build_zip_entry("theme/theme/theme1.xml", bomb_xml.as_bytes());
    assert_eq!(
        post_raw_endpoint(
            "/api/palettes/import-office",
            "application/octet-stream",
            &bomb_zip
        )
        .0,
        400
    );

    srv1.shutdown();
    srv2.shutdown();
    let t_close = Instant::now();
    while !count_my_listen_ports().is_empty() && t_close.elapsed() < Duration::from_secs(5) {
        thread::sleep(Duration::from_millis(50));
    }
    assert!(
        count_my_listen_ports().is_empty(),
        "D06-03/D07-01: porta ainda em LISTEN"
    );
    println!("FASE3_SECURITY_OK: D02/D03/D04/D06/D07/D08/D21/D37-http/D39-http passaram");
}

#[test]
#[ignore = "suíte de aceite local (requer bash e python3)"]
fn fase3_d11_d12_d14_d23_d24_d26_d27_d28_d28a_d37_d39_d41_persistence_privacy_and_recovery() {
    let store = SqliteStore;
    let tmp = std::env::temp_dir().join(format!("nestor_aceite_store_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();

    let (mut wb, meta) = build_fase2_multitab_workbook();
    let (s1_id, ped_type, ped_fields) = meta["Pedidos"].clone();
    let (s2_id, _, _) = meta["Metas"].clone();
    let (s3_id, _, _) = meta["Custos"].clone();
    let (s4_id, _, _) = meta["AbaSecreta"].clone();
    let dash_sheet_id = wb.sheets[4].meta.id;

    let custom_w = DashboardWidget {
        id: WidgetId::new(),
        widget_type: "custom_probe".into(),
        title: Some("Probe Custom".into()),
        page_id: None,
        layout: GridRect::new(0, 0, 4, 2),
        bindings: vec![WidgetFieldBinding::field(
            "value",
            ped_type,
            ped_fields[2],
            vec![ScalarKind::Number],
        )],
        config: serde_json::json!({ "custom_flag": 42 }),
    };
    let unknown_w = DashboardWidget {
        id: WidgetId::new(),
        widget_type: "future_sankey".into(),
        title: Some("Futuro Sankey".into()),
        page_id: None,
        layout: GridRect::new(4, 0, 4, 2),
        bindings: vec![WidgetFieldBinding::field(
            "source",
            ped_type,
            ped_fields[1],
            vec![ScalarKind::Text],
        )],
        config: serde_json::json!({ "depth": 3, "preserve_me": "ok" }),
    };
    let mut d1 = DashboardDef::new_empty();
    d1.widgets = vec![custom_w, unknown_w];
    wb.sheets[0].dashboard = Some(d1);

    let eda_path = tmp.join("multi.eda");
    store.save(&eda_path, &wb, &SheetViews::new()).unwrap();

    let (lazy_wb, _views) = store.load_lazy(&eda_path).unwrap();
    assert!(lazy_wb.discarded_dashboards.is_empty());
    assert!(
        lazy_wb.sheets[0].doc.is_some(),
        "aba 0 deve estar carregada"
    );
    assert!(
        lazy_wb.sheets[1].doc.is_none(),
        "D11-02: Metas deve ficar Unloaded"
    );
    assert!(
        lazy_wb.sheets[2].doc.is_none(),
        "D11-02: Custos deve ficar Unloaded"
    );
    assert!(
        lazy_wb.sheets[3].doc.is_none(),
        "D11-02: AbaSecreta deve ficar Unloaded"
    );

    let mut unloaded_ids = std::collections::HashSet::new();
    let mut partial_wb = wb.clone();
    for s in &lazy_wb.sheets {
        if s.doc.is_none() {
            unloaded_ids.insert(s.meta.id);
        }
    }
    // Limpa os registros das abas Unloaded no partial_wb mantendo o schema (como load_lazy faz) para provar que save_preserving_unloaded copia os dados do original
    for entry in &mut partial_wb.sheets {
        if unloaded_ids.contains(&entry.meta.id) {
            entry.doc = Document::from_parts("placeholder", entry.doc.schema.clone());
            entry.dashboard = None;
        }
    }
    let eda_path2 = tmp.join("multi_preserved.eda");
    store
        .save_preserving_unloaded(
            &eda_path,
            &eda_path2,
            &partial_wb,
            &SheetViews::new(),
            &unloaded_ids,
        )
        .unwrap();
    let (reopened, _) = store.load(&eda_path2).unwrap();
    let d1_re = reopened.sheets[0]
        .dashboard
        .as_ref()
        .expect("dashboard aba 1 preservado");
    assert_eq!(d1_re.widgets.len(), 2);
    assert_eq!(d1_re.widgets[0].widget_type, "custom_probe");
    assert_eq!(d1_re.widgets[0].config["custom_flag"], 42);
    assert_eq!(d1_re.widgets[1].widget_type, "future_sankey");
    assert_eq!(d1_re.widgets[1].config["preserve_me"], "ok");
    assert!(reopened.sheets[4].dashboard.is_some());

    let proj_opts = DashboardProjectionOptions {
        sheet_id: s1_id,
        sheet_name: "Pedidos".into(),
        doc_title: "Aceite".into(),
        data_revision: 1,
        locale: Locale::PtBr,
        number_locale: NumberLocale::from_locale(Locale::PtBr),
    };
    let custom_snap = project_dashboard_data(&reopened.sheets[0].doc, d1_re, None, &proj_opts);
    assert_eq!(custom_snap.blocks.len(), 1);
    assert_eq!(custom_snap.blocks[0].columns.len(), 2);

    let mut doc1_mut = reopened.sheets[0].doc.clone();
    let mut hist = UndoHistory::new();
    hist.apply(
        &mut doc1_mut,
        Operation::Schema(SchemaOp::ChangeFieldKind {
            type_id: ped_type,
            field_id: ped_fields[2],
            new_kind: FieldKind::Scalar(ScalarKind::Text),
            default_year: 2026,
        }),
        "kind",
    )
    .unwrap();
    assert!(!d1_re.validate_against_schema(&doc1_mut.schema).is_empty());
    hist.undo(&mut doc1_mut).unwrap();
    assert!(d1_re.validate_against_schema(&doc1_mut.schema).is_empty());

    hist.apply(
        &mut doc1_mut,
        Operation::Schema(SchemaOp::RemoveField {
            type_id: ped_type,
            field_id: ped_fields[2],
        }),
        "rm field",
    )
    .unwrap();
    assert!(!d1_re.validate_against_schema(&doc1_mut.schema).is_empty());
    hist.undo(&mut doc1_mut).unwrap();
    assert!(d1_re.validate_against_schema(&doc1_mut.schema).is_empty());

    let dup_id = SheetId::new();
    let (cloned, _id_map) = clone_sheet_deterministic(
        &reopened.sheets[0],
        dup_id,
        "Pedidos (Cópia)".into(),
        true,
        [7u8; 16],
    );
    let d_cloned = cloned.dashboard.as_ref().unwrap();
    assert_ne!(d_cloned.widgets[0].id, d1_re.widgets[0].id);
    assert_ne!(
        d_cloned.widgets[0].bindings[0].field_id,
        d1_re.widgets[0].bindings[0].field_id
    );
    assert!(d_cloned
        .validate_against_schema(&cloned.doc.schema)
        .is_empty());

    // D14-01: SIGKILL + .recovery.oplog
    let crash_eda = tmp.join("crash.eda");
    store
        .save(&crash_eda, &reopened, &SheetViews::new())
        .unwrap();
    let identity = SqliteStore::read_document_identity(&crash_eda).expect("identity");
    let mut updated_dash = d1_re.clone();
    updated_dash.title = Some("Sobreviveu SIGKILL".into());
    append_oplog_effect(
        &crash_eda,
        identity,
        1,
        &WorkbookReplayEffect::SetSheetDashboard {
            sheet_id: s1_id,
            dashboard: Some(Box::new(updated_dash)),
        },
    )
    .unwrap();
    let status = Command::new("bash")
        .args(["-c", "kill -9 $$"])
        .status()
        .unwrap();
    assert!(!status.success());
    assert!(oplog_path_for(&crash_eda).exists());
    let replay = read_oplog(&crash_eda).unwrap().expect("oplog lido");
    let mut recovered_wb = store.load(&crash_eda).unwrap().0;
    for eff in &replay.effects {
        apply_workbook_replay_effect(&mut recovered_wb, eff).unwrap();
    }
    assert_eq!(
        recovered_wb.sheets[0]
            .dashboard
            .as_ref()
            .unwrap()
            .title
            .as_deref(),
        Some("Sobreviveu SIGKILL")
    );

    // D28-01: .eda v7 com dashboard v1: dados íntegros, aviso, SHA-256 idêntico até salvar
    let v1_eda = tmp.join("legacy_v1_dash.eda");
    std::fs::copy(&eda_path, &v1_eda).unwrap();
    let py = format!(
        "import sqlite3; c=sqlite3.connect(r'{}'); cur=c.execute(\"UPDATE sheet_dashboards SET schema_version=1, dashboard_json='{{\\\"version\\\":1,\\\"widgets\\\":[]}}' WHERE sheet_seq=(SELECT MIN(sheet_seq) FROM sheet_dashboards)\"); assert cur.rowcount == 1; c.commit(); c.close()",
        v1_eda.display()
    );
    assert!(Command::new("python3")
        .args(["-c", &py])
        .status()
        .unwrap()
        .success());
    let sha_before = sha256_hex(&std::fs::read(&v1_eda).unwrap());
    let (lazy_v1, _) = store.load_lazy(&v1_eda).unwrap();
    let sha_after_open = sha256_hex(&std::fs::read(&v1_eda).unwrap());
    assert_eq!(
        sha_before, sha_after_open,
        "D28-01: arquivo alterado ao abrir!"
    );
    assert!(!lazy_v1.discarded_dashboards.is_empty());
    let s0_doc = lazy_v1.sheets[0].doc.as_ref().expect("aba 0 carregada");
    assert_eq!(s0_doc.root_records.len(), 4);
    assert!(lazy_v1.sheets[0].dashboard.is_none());

    // D23-01 / D28A-04 / D37-02 / D41-01
    let mut multi_dash = reopened.sheets[4].dashboard.clone().unwrap();
    let used_img = sanitize_and_encode_image(&mk_png_with_exif_and_text(0)).unwrap();
    let orphan_img = DashboardImageAsset {
        sha256: "orphan_secret_hash_999".into(),
        mime: "image/png".into(),
        data_base64: "U0VHUkVET19JTUFHRU1fT1JGQQ==".into(),
        size_bytes: 20,
    };
    multi_dash.assets = vec![used_img.clone(), orphan_img];
    multi_dash.widgets.push(DashboardWidget::editorial_image(
        WidgetId::new(),
        Some("Logo".into()),
        GridRect::new(0, 2, 4, 2),
        Some(used_img.sha256.clone()),
        "Logo",
    ));
    let mut secret_pal = DashboardPalette::default_nestor();
    secret_pal.id = "pal-secreta".into();
    secret_pal.name = "PALETA_SECRETA_NAO_USADA".into();
    let mut low_pal = DashboardPalette::default_nestor();
    low_pal.light.text = "#cccccc".into();
    low_pal.light.surface = "#ffffff".into();
    assert!(!check_palette_contrast(&low_pal).is_empty());
    let pal_json =
        serde_json::to_string(&DashboardPaletteExport::from_palette(secret_pal)).unwrap();
    assert_eq!(
        DashboardPaletteExport::parse_json(&pal_json).unwrap().name,
        "PALETA_SECRETA_NAO_USADA"
    );

    let ec_empty = nestor_formulas::EvalCache::default();
    let sources = vec![
        MultiSheetSourceInput {
            sheet_id: s1_id,
            sheet_name: "Pedidos".into(),
            data_revision: 1,
            doc: &reopened.sheets[0].doc,
            view_cache: None,
            eval_cache: &ec_empty,
        },
        MultiSheetSourceInput {
            sheet_id: s2_id,
            sheet_name: "Metas".into(),
            data_revision: 1,
            doc: &reopened.sheets[1].doc,
            view_cache: None,
            eval_cache: &ec_empty,
        },
        MultiSheetSourceInput {
            sheet_id: s3_id,
            sheet_name: "Custos".into(),
            data_revision: 1,
            doc: &reopened.sheets[2].doc,
            view_cache: None,
            eval_cache: &ec_empty,
        },
        MultiSheetSourceInput {
            sheet_id: s4_id,
            sheet_name: "AbaSecreta".into(),
            data_revision: 1,
            doc: &reopened.sheets[3].doc,
            view_cache: None,
            eval_cache: &ec_empty,
        },
    ];
    let ms_opts = DashboardProjectionOptions {
        sheet_id: dash_sheet_id,
        sheet_name: "PainelExecutivo".into(),
        doc_title: "Aceite".into(),
        data_revision: 1,
        locale: Locale::PtBr,
        number_locale: NumberLocale::from_locale(Locale::PtBr),
    };
    let ms_snap = project_multi_sheet_dashboard_data(&multi_dash, &sources, &ms_opts);
    let ms_comp = encode_snapshot_gzip(&ms_snap, false).unwrap();
    let html_multi = build_standalone_html(
        &multi_dash,
        &ms_snap,
        &ms_comp,
        &HtmlExportOptions::default(),
    )
    .unwrap();

    let b64 = extract_between(
        &html_multi,
        "<script type=\"application/octet-stream\" id=\"nestor-data\">",
        "</script>",
    );
    let gz = base64_decode(b64).unwrap();
    let decoded_snap = decode_snapshot_gzip(&gz).unwrap();
    let decoded_json = serde_json::to_string(&decoded_snap).unwrap();

    for forbidden in [
        "SEGREDO_CPF_999",
        "CPF_Sensivel",
        "AbaSecreta",
        "ValorSecreto",
        "PALETA_SECRETA_NAO_USADA",
        "orphan_secret_hash_999",
        "U0VHUkVET19JTUFHRU1fT1JGQQ==",
        "GPS_LAT_SECRET",
        "SEGREDO_AUTOR_GPS",
    ] {
        assert!(
            !html_multi.contains(forbidden),
            "PRIVACIDADE VIOLADA no HTML: {forbidden}"
        );
        assert!(
            !decoded_json.contains(forbidden),
            "PRIVACIDADE VIOLADA no payload: {forbidden}"
        );
    }
    assert!(!html_multi.contains("nestor-echarts-vendor"));

    // D27-01: tamanho do HTML sem ECharts e sem dados (~75 KB)
    let empty_doc = Document::new_empty("Vazio");
    let empty_dash = DashboardDef::new_empty();
    let empty_snap = project_dashboard_data(&empty_doc, &empty_dash, None, &proj_opts);
    let empty_comp = encode_snapshot_gzip(&empty_snap, false).unwrap();
    let empty_html = build_standalone_html(
        &empty_dash,
        &empty_snap,
        &empty_comp,
        &HtmlExportOptions::default(),
    )
    .unwrap();
    println!(
        "D27-01: HTML vazio sem ECharts = {} bytes ({:.1} KiB), VIEWER_JS={} B ({:.1} KiB), VIEWER_CSS={} B ({:.1} KiB)",
        empty_html.len(),
        empty_html.len() as f64 / 1024.0,
        VIEWER_JS.len(),
        VIEWER_JS.len() as f64 / 1024.0,
        VIEWER_CSS.len(),
        VIEWER_CSS.len() as f64 / 1024.0
    );

    // D24-02: Preflight
    let mut schemas_map = HashMap::new();
    schemas_map.insert(s1_id, &reopened.sheets[0].doc.schema);
    schemas_map.insert(s2_id, &reopened.sheets[1].doc.schema);
    schemas_map.insert(s3_id, &reopened.sheets[2].doc.schema);
    let pf =
        compute_multi_sheet_export_preflight(dash_sheet_id, &schemas_map, &multi_dash, &ms_comp);
    assert_eq!(pf.included_sheets.len(), 3);
    assert!(!pf.included_sheets.contains(&"AbaSecreta".to_string()));
    assert!(!pf.requires_echarts);

    let mut vs = ViewState::default();
    vs.filters.insert(
        ped_fields[1],
        ColumnFilter {
            allowed_distinct: Some(["Sul".to_string()].into_iter().collect()),
            include_empty_in_distinct: false,
            condition: None,
            show_empty_parents: false,
        },
    );
    let vc = ViewCache::build(&reopened.sheets[0].doc, &vs);
    let mut d_filt = DashboardDef::new_empty();
    d_filt.respect_sheet_filter = false;
    d_filt.widgets.push(DashboardWidget::kpi(
        WidgetId::new(),
        None,
        GridRect::new(0, 0, 4, 2),
        ped_type,
        Some(ped_fields[2]),
        DashboardAggKind::Sum,
    ));
    let snap_f = project_dashboard_data(&reopened.sheets[0].doc, &d_filt, Some(&vc), &proj_opts);
    let comp_f = encode_snapshot_gzip(&snap_f, false).unwrap();
    let pf_f = compute_export_preflight(&reopened.sheets[0].doc, &d_filt, &comp_f);
    assert!(pf_f.hidden_records_included > 0);

    // D37-02
    let jpg_clean = sanitize_and_encode_image(&mk_jpeg_with_exif_gps()).unwrap();
    let jpg_bytes = base64_decode(&jpg_clean.data_base64).unwrap();
    assert!(!String::from_utf8_lossy(&jpg_bytes).contains("GPSLatitude_SECRET"));
    assert!(!String::from_utf8_lossy(&jpg_bytes).contains("SECRET_COMMENT_999"));
    let webp_clean = sanitize_and_encode_image(&mk_webp_with_exif()).unwrap();
    let webp_bytes = base64_decode(&webp_clean.data_base64).unwrap();
    assert!(!String::from_utf8_lossy(&webp_bytes).contains("EXIF_GPS_SECRET_WEBP"));
    assert_eq!(
        sanitize_and_encode_image(&mk_png_with_exif_and_text(0))
            .unwrap()
            .sha256,
        used_img.sha256
    );
    assert!(matches!(
        sanitize_and_encode_image(&mk_png_with_exif_and_text(MAX_IMAGE_BYTES + 1024)),
        Err(ImageSanitizeError::TooLarge { .. })
    ));
    assert_eq!(
        sanitize_and_encode_image(b"<svg><script>x</script></svg>"),
        Err(ImageSanitizeError::UnsupportedFormat)
    );
    assert_eq!(
        sanitize_and_encode_image(b"<!DOCTYPE html><html></html>"),
        Err(ImageSanitizeError::UnsupportedFormat)
    );

    // D39-02
    for path in [
        "theme/theme/theme1.xml",
        "word/theme/theme1.xml",
        "ppt/theme/theme1.xml",
    ] {
        let z = build_zip_entry(path, SAMPLE_OFFICE_THEME_XML.as_bytes());
        let p = import_office_theme_palette(&z, None).unwrap();
        assert_eq!(p.name, "Aceite Corporativo");
        assert_eq!(p.light.accent, "#1d4ed8");
    }
    assert!(matches!(
        import_office_theme_palette(b"corrupt", None),
        Err(OfficeThemeError::InvalidArchive(_))
    ));
    let bomb_xml = format!(
        "<a:theme>{}</a:theme>",
        " ".repeat((MAX_THEME_XML_BYTES as usize) + 65536)
    );
    let bomb_z = build_zip_entry("theme/theme/theme1.xml", bomb_xml.as_bytes());
    assert_eq!(
        import_office_theme_palette(&bomb_z, None),
        Err(OfficeThemeError::XmlTooLarge)
    );

    let _ = std::fs::remove_dir_all(&tmp);
    println!("FASE3_STORE_PRIVACY_OK: D11/D12/D14/D23/D24/D26/D27/D28/D28A/D37/D39/D41 passaram");
}
