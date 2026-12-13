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

//! Recursos complementares da Onda 7 (`I93`–`I100`): CSV/TSV com Windows-1252 e separador
//! decimal, importação da área de transferência, extração de blocos de outro `.eda`,
//! e leitura opcional de comentários/hiperlinks de planilhas `.xlsx`.

use crate::excel_import::{deduplicate_headers, ExcelImportReport};
use crate::excel_validation::resolve_sheet_xml_path;
use crate::ImportExportError;
use nestor_core::{
    parse_raw_for_kind, DataOp, Document, FieldDef, FieldId, NaiveDate, Operation, RecordId,
    RecordSubtree, ScalarKind, Schema, SchemaOp, TypeDef, TypeId, Value,
};
use nestor_i18n::Locale;
use quick_xml::events::Event;
use quick_xml::Reader as XmlReader;
use std::collections::HashMap;
use std::fs::File;
use std::path::Path;
use zip::ZipArchive;

/// Decodifica bytes CSV/TSV detectando BOM UTF-8, UTF-8 estrito ou Windows-1252 (`I93`).
#[must_use]
pub fn decode_text_bytes_auto(bytes: &[u8]) -> (String, &'static str) {
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        if let Ok(s) = std::str::from_utf8(rest) {
            return (s.to_string(), "UTF-8-BOM");
        }
    }
    if let Ok(s) = std::str::from_utf8(bytes) {
        return (s.to_string(), "UTF-8");
    }
    let (decoded, _, _) = encoding_rs::WINDOWS_1252.decode(bytes);
    (decoded.into_owned(), "Windows-1252")
}

/// Detecta automaticamente o separador predominante em CSV/TSV (`I93`).
#[must_use]
pub fn detect_delimited_separator(text: &str) -> char {
    let sample: String = text.lines().take(15).collect::<Vec<_>>().join("\n");
    let candidates = ['\t', ';', ',', '|'];
    candidates
        .into_iter()
        .max_by_key(|&ch| sample.matches(ch).count())
        .unwrap_or(';')
}

fn parse_delimited_rows(text: &str, delimiter: char) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut cur_row = Vec::new();
    let mut cur_cell = String::new();
    let mut in_quotes = false;
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if in_quotes {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    cur_cell.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                cur_cell.push(ch);
            }
        } else if ch == '"' && cur_cell.is_empty() {
            in_quotes = true;
        } else if ch == delimiter {
            cur_row.push(std::mem::take(&mut cur_cell));
        } else if ch == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            cur_row.push(std::mem::take(&mut cur_cell));
            rows.push(std::mem::take(&mut cur_row));
        } else if ch == '\n' {
            cur_row.push(std::mem::take(&mut cur_cell));
            rows.push(std::mem::take(&mut cur_row));
        } else {
            cur_cell.push(ch);
        }
    }
    if !cur_cell.is_empty() || !cur_row.is_empty() {
        cur_row.push(cur_cell);
        rows.push(cur_row);
    }
    rows
}

fn normalize_decimal_input(raw: &str, decimal_comma: bool) -> String {
    let t = raw.trim();
    if decimal_comma && t.contains(',') {
        t.replace('.', "").replace(',', ".")
    } else if !decimal_comma && t.contains('.') {
        t.replace(',', "")
    } else {
        t.to_string()
    }
}

/// Importa CSV/TSV com detecção de separador, Windows-1252 e separador decimal (`I93`, `I95`).
pub fn import_delimited_with_options(
    bytes: &[u8],
    title: &str,
    block_name: &str,
    delimiter: Option<char>,
    decimal_comma: bool,
    col_prefix: &str,
) -> Result<ExcelImportReport, ImportExportError> {
    if bytes.len() > crate::MAX_IMPORT_BYTES {
        return Err(ImportExportError::SizeLimitExceeded {
            limit: crate::MAX_IMPORT_BYTES,
        });
    }
    let (text, encoding_used) = decode_text_bytes_auto(bytes);
    let sep = delimiter.unwrap_or_else(|| detect_delimited_separator(&text));
    let mut grid = parse_delimited_rows(&text, sep);
    grid.retain(|r| r.iter().any(|c| !c.trim().is_empty()));
    let ex = &Locale::from_is_en(!decimal_comma).strings().excel;
    if grid.is_empty() {
        return Err(ImportExportError::InvalidCsv(ex.err_csv_empty.clone()));
    }
    let width = grid.iter().map(Vec::len).max().unwrap_or(0);
    if width == 0 {
        return Err(ImportExportError::InvalidCsv(ex.err_csv_no_cols.clone()));
    }
    let raw_headers: Vec<String> = (0..width)
        .map(|i| grid[0].get(i).cloned().unwrap_or_default())
        .collect();
    let headers = deduplicate_headers(&raw_headers, col_prefix);

    let data_rows = &grid[1..];
    let default_year = NaiveDate::current_system_year();
    let mut kinds = Vec::with_capacity(width);
    for ci in 0..width {
        let mut all_num = true;
        let mut any_val = false;
        for row in data_rows {
            let cell = row.get(ci).map(String::as_str).unwrap_or("").trim();
            if cell.is_empty() {
                continue;
            }
            any_val = true;
            let norm = normalize_decimal_input(cell, decimal_comma);
            if parse_raw_for_kind(&norm, ScalarKind::Number, default_year).is_invalid() {
                all_num = false;
                break;
            }
        }
        kinds.push(if any_val && all_num {
            ScalarKind::Number
        } else {
            ScalarKind::Text
        });
    }

    let mut schema = Schema::new_empty_with_root_name(block_name);
    let root_tid = schema.root_type;
    let mut field_ids = Vec::with_capacity(width);
    for (ci, h) in headers.iter().enumerate() {
        let fdef = FieldDef::scalar(h, kinds[ci]);
        field_ids.push(fdef.id);
        schema.type_def_mut(root_tid).unwrap().fields.push(fdef);
    }

    let mut doc = Document::from_parts(title, schema);
    for row in data_rows {
        let rid = RecordId::new();
        let mut sub = RecordSubtree::new_empty(rid, root_tid);
        for (ci, &fid) in field_ids.iter().enumerate() {
            let cell = row.get(ci).map(String::as_str).unwrap_or("").trim();
            if cell.is_empty() {
                continue;
            }
            let val = if kinds[ci] == ScalarKind::Number {
                let norm = normalize_decimal_input(cell, decimal_comma);
                parse_raw_for_kind(&norm, ScalarKind::Number, default_year)
            } else {
                Value::Text(cell.to_string())
            };
            if !val.is_null() {
                sub.scalar_values.insert(fid, val);
            }
        }
        doc.insert_subtree_at(None, doc.root_records.len(), sub);
    }

    Ok(ExcelImportReport {
        rows_imported: doc.root_records.len(),
        cols_imported: field_ids.len(),
        warnings: vec![format!("Encoding detected: {encoding_used}, sep='{sep}'")],
        document: doc,
    })
}

/// Importa uma tabela copiada da área de transferência (TSV/CSV) como novo documento (`I95`).
pub fn import_clipboard_table_new_document(
    clipboard_text: &str,
    title: &str,
    block_name: &str,
    decimal_comma: bool,
    col_prefix: &str,
) -> Result<ExcelImportReport, ImportExportError> {
    import_delimited_with_options(
        clipboard_text.as_bytes(),
        title,
        block_name,
        None,
        decimal_comma,
        col_prefix,
    )
}

/// Importa blocos e subárvores selecionados de outro `.eda` respeitando bloco raiz único (`I97`).
///
/// Quando `source_type_ids` inclui o tipo raiz de `source_doc`, seus registros entram no bloco raiz
/// de `target_doc`; blocos filhos selecionados são anexados como subcoleções sob `target_doc.schema.root_type`.
#[must_use]
fn collect_source_records_with_root(
    doc: &Document,
    target_type: TypeId,
) -> Vec<(RecordId, &nestor_core::Record)> {
    fn walk<'a>(
        doc: &'a Document,
        root_id: RecordId,
        rid: RecordId,
        target_type: TypeId,
        out: &mut Vec<(RecordId, &'a nestor_core::Record)>,
    ) {
        let Some(rec) = doc.record(rid) else {
            return;
        };
        if rec.type_id == target_type {
            out.push((root_id, rec));
        }
        if let Some(td) = doc.schema.type_def(rec.type_id) {
            for f in &td.fields {
                if f.list_item_type().is_some() {
                    if let Some(children) = rec.child_lists.get(&f.id) {
                        for &cid in children {
                            walk(doc, root_id, cid, target_type, out);
                        }
                    }
                }
            }
        }
    }
    let mut out = Vec::new();
    for &root_id in &doc.root_records {
        walk(doc, root_id, root_id, target_type, &mut out);
    }
    out
}

pub fn build_import_blocks_from_eda_plan(
    target_doc: &Document,
    source_doc: &Document,
    selected_type_ids: &[TypeId],
) -> Vec<Operation> {
    let mut ops = Vec::new();
    let target_root = target_doc.schema.root_type;
    let selected_set: std::collections::HashSet<TypeId> =
        selected_type_ids.iter().copied().collect();
    let mut target_root_field_count = target_doc
        .schema
        .type_def(target_root)
        .map(|t| t.fields.len())
        .unwrap_or(0);
    let mut root_id_map: HashMap<RecordId, RecordId> = HashMap::new();

    for &src_tid in selected_type_ids {
        let Some(src_td) = source_doc.schema.type_def(src_tid) else {
            continue;
        };
        if src_tid == source_doc.schema.root_type {
            // Copia campos ausentes para o bloco raiz existente + registros raiz selecionados.
            let mut field_map: HashMap<FieldId, FieldId> = HashMap::new();
            let target_td = target_doc.schema.type_def(target_root);
            for f in src_td.scalar_fields() {
                if let Some(existing_f) = target_td.and_then(|td| {
                    td.scalar_fields()
                        .find(|tf| tf.name.eq_ignore_ascii_case(&f.name))
                }) {
                    field_map.insert(f.id, existing_f.id);
                } else {
                    let mut cloned =
                        FieldDef::scalar(&f.name, f.scalar_kind().unwrap_or(ScalarKind::Text));
                    cloned.format = f.format.clone();
                    cloned.width = f.width;
                    cloned.list_options = f.list_options.clone();
                    field_map.insert(f.id, cloned.id);
                    ops.push(Operation::Schema(SchemaOp::AddField {
                        type_id: target_root,
                        field: cloned,
                        index: target_root_field_count,
                    }));
                    target_root_field_count += 1;
                }
            }

            let mut root_pos = target_doc.root_records.len();
            for &rid in &source_doc.root_records {
                if let Some(rec) = source_doc.record(rid) {
                    let new_rid = RecordId::new();
                    root_id_map.insert(rid, new_rid);
                    let mut sub = RecordSubtree::new_empty(new_rid, target_root);
                    for (old_fid, val) in &rec.scalar_values {
                        if let Some(&new_fid) = field_map.get(old_fid) {
                            if !val.is_null() {
                                sub.scalar_values.insert(new_fid, val.clone());
                            }
                        }
                    }
                    ops.push(Operation::Data(DataOp::InsertRecord {
                        record: sub,
                        index: root_pos,
                    }));
                    root_pos += 1;
                }
            }
            continue;
        }

        // Bloco filho importado sob o bloco raiz único de destino (I46, I97).
        if let Some((parent_src_tid, _)) = source_doc.schema.parent_of_type(src_tid) {
            if parent_src_tid != source_doc.schema.root_type
                && selected_set.contains(&parent_src_tid)
            {
                // Anexado sob a raiz do documento de destino mantendo ordem dos registros.
            }
        }
        let new_tid = TypeId::new();
        let mut new_td = TypeDef {
            id: new_tid,
            name: src_td.name.clone(),
            fields: Vec::new(),
        };
        let mut child_field_map: HashMap<FieldId, FieldId> = HashMap::new();
        for f in src_td.scalar_fields() {
            let mut cf = FieldDef::scalar(&f.name, f.scalar_kind().unwrap_or(ScalarKind::Text));
            cf.format = f.format.clone();
            cf.width = f.width;
            cf.list_options = f.list_options.clone();
            child_field_map.insert(f.id, cf.id);
            new_td.fields.push(cf);
        }
        let coll_field = FieldDef::list(&src_td.name, new_tid);
        let coll_fid = coll_field.id;
        ops.push(Operation::Schema(SchemaOp::AddRecordType {
            parent_type_id: target_root,
            collection_field: coll_field,
            new_type: new_td,
            field_index: target_root_field_count,
        }));
        target_root_field_count += 1;

        let src_children = collect_source_records_with_root(source_doc, src_tid);
        let mut per_parent_pos: HashMap<RecordId, usize> = HashMap::new();
        let fallback_parent = target_doc.root_records.first().copied();
        for (src_root_id, src_rec) in src_children {
            let Some(parent_id) = root_id_map.get(&src_root_id).copied().or(fallback_parent) else {
                continue;
            };
            let pos = per_parent_pos.entry(parent_id).or_insert(0);
            let mut child_sub = RecordSubtree::new_empty(RecordId::new(), new_tid);
            for (old_fid, val) in &src_rec.scalar_values {
                if let Some(&new_fid) = child_field_map.get(old_fid) {
                    if !val.is_null() {
                        child_sub.scalar_values.insert(new_fid, val.clone());
                    }
                }
            }
            ops.push(Operation::Data(DataOp::InsertChildRecord {
                parent_id,
                collection_field: coll_fid,
                record: child_sub,
                index: *pos,
            }));
            *pos += 1;
        }
    }

    ops
}

/// Comentários e hiperlinks extraídos opcionalmente de uma aba `.xlsx` (`I100`).
#[derive(Clone, Debug, Default)]
pub struct SheetAnnotations {
    pub comments: HashMap<(u32, u16), String>,
    pub hyperlinks: HashMap<(u32, u16), String>,
}

fn parse_a1_ref(a1: &str) -> Option<(u32, u16)> {
    let split = a1.find(|c: char| c.is_ascii_digit())?;
    let (col_s, row_s) = a1.split_at(split);
    if col_s.is_empty() || col_s.len() > 4 {
        return None;
    }
    let mut col_1based = 0u32;
    for ch in col_s.chars() {
        if !ch.is_ascii_alphabetic() {
            return None;
        }
        let digit = (ch.to_ascii_uppercase() as u32) - (b'A' as u32) + 1;
        col_1based = col_1based.checked_mul(26)?.checked_add(digit)?;
    }
    let row_1based = row_s.parse::<u32>().ok()?;
    if col_1based == 0 || row_1based == 0 || col_1based > crate::EXCEL_MAX_COLS as u32 {
        return None;
    }
    let col_0based = u16::try_from(col_1based - 1).ok()?;
    Some((row_1based - 1, col_0based))
}

/// Extrai comentários de célula (`xl/comments*.xml`) e hiperlinks (`<hyperlinks>`) de `.xlsx` (`I100`).
#[must_use]
pub fn extract_xlsx_comments_and_hyperlinks(path: &Path, sheet_name: &str) -> SheetAnnotations {
    use crate::excel_validation::{read_zip_entry_limited, MAX_XML_BYTES};
    let mut out = SheetAnnotations::default();
    let Ok(meta) = std::fs::metadata(path) else {
        return out;
    };
    if meta.len() > crate::MAX_IMPORT_BYTES as u64 {
        return out;
    }
    let Ok(file) = File::open(path) else {
        return out;
    };
    let Ok(mut archive) = ZipArchive::new(file) else {
        return out;
    };
    let Some(sheet_xml) = resolve_sheet_xml_path(&mut archive, sheet_name) else {
        return out;
    };

    // 1. Lê `<Relationships>` da sheet para localizar alvos de hyperlinks e `commentsN.xml`.
    let rels_path = sheet_xml
        .rsplit_once('/')
        .map(|(dir, file)| format!("{dir}/_rels/{file}.rels"))
        .unwrap_or_default();
    let mut rel_targets: HashMap<String, String> = HashMap::new();
    let mut comment_files: Vec<String> = Vec::new();
    if let Ok(entry) = archive.by_name(&rels_path) {
        if let Ok(raw) = read_zip_entry_limited(entry, MAX_XML_BYTES) {
            let mut xr = XmlReader::from_str(&raw);
            let mut buf = Vec::new();
            while let Ok(ev) = xr.read_event_into(&mut buf) {
                match ev {
                    Event::Start(e) | Event::Empty(e) if e.name().as_ref() == "Relationship" => {
                        let mut id = String::new();
                        let mut target = String::new();
                        let mut rtype = String::new();
                        for a in e.attributes().flatten() {
                            match a.key.as_ref() {
                                "Id" => id = a.value.to_string(),
                                "Target" => target = a.value.to_string(),
                                "Type" => rtype = a.value.to_string(),
                                _ => {}
                            }
                        }
                        if rtype.contains("comments") {
                            let sheet_dir = sheet_xml
                                .rsplit_once('/')
                                .map(|(d, _)| d)
                                .unwrap_or("xl/worksheets");
                            if let Some(safe) =
                                crate::excel_validation::safe_zip_entry_path(sheet_dir, &target)
                            {
                                comment_files.push(safe);
                            }
                        } else if !id.is_empty() && !target.is_empty() {
                            rel_targets.insert(id, target);
                        }
                    }
                    Event::Eof => break,
                    _ => {}
                }
                buf.clear();
            }
        }
    }

    // 2. Hiperlinks no XML da aba.
    if let Ok(entry) = archive.by_name(&sheet_xml) {
        if let Ok(raw) = read_zip_entry_limited(entry, MAX_XML_BYTES) {
            let mut xr = XmlReader::from_str(&raw);
            let mut buf = Vec::new();
            while let Ok(ev) = xr.read_event_into(&mut buf) {
                match ev {
                    Event::Start(e) | Event::Empty(e) if e.name().as_ref() == "hyperlink" => {
                        let mut cell_ref = String::new();
                        let mut rid = String::new();
                        for a in e.attributes().flatten() {
                            if a.key.as_ref() == "ref" {
                                cell_ref = a.value.to_string();
                            } else if a.key.as_ref() == "r:id" || a.key.as_ref().ends_with(":id") {
                                rid = a.value.to_string();
                            }
                        }
                        if let (Some(rc), Some(url)) =
                            (parse_a1_ref(&cell_ref), rel_targets.get(&rid))
                        {
                            out.hyperlinks.insert(rc, url.clone());
                        }
                    }
                    Event::Eof => break,
                    _ => {}
                }
                buf.clear();
            }
        }
    }

    // 3. Comentários em `xl/comments*.xml`.
    for cpath in comment_files {
        if let Ok(entry) = archive.by_name(&cpath) {
            if let Ok(raw) = read_zip_entry_limited(entry, MAX_XML_BYTES) {
                let mut xr = XmlReader::from_str(&raw);
                let mut buf = Vec::new();
                let mut cur_rc: Option<(u32, u16)> = None;
                let mut cur_txt = String::new();
                let mut in_text = false;
                while let Ok(ev) = xr.read_event_into(&mut buf) {
                    match ev {
                        Event::Start(e) => {
                            if e.name().as_ref() == "comment" {
                                cur_txt.clear();
                                for a in e.attributes().flatten() {
                                    if a.key.as_ref() == "ref" {
                                        cur_rc = parse_a1_ref(a.value.as_ref());
                                    }
                                }
                            } else if e.name().as_ref() == "t" {
                                in_text = true;
                            }
                        }
                        Event::Text(t) if in_text => {
                            cur_txt.push_str(t.as_ref());
                        }
                        Event::End(e) => {
                            if e.name().as_ref() == "t" {
                                in_text = false;
                            } else if e.name().as_ref() == "comment" {
                                if let Some(rc) = cur_rc.take() {
                                    if !cur_txt.trim().is_empty() {
                                        out.comments.insert(rc, cur_txt.trim().to_string());
                                    }
                                }
                            }
                        }
                        Event::Eof => break,
                        _ => {}
                    }
                    buf.clear();
                }
            }
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use nestor_core::synthetic::build_demo_document;
    use rust_xlsxwriter::{Url, Workbook};
    use std::io::Write;
    use zip::write::SimpleFileOptions;
    use zip::ZipWriter;

    #[test]
    fn build_import_blocks_from_eda_plan_imports_child_records_too() {
        use nestor_core::UndoHistory;

        let (source_doc, src_ids) = build_demo_document();
        let mut target_doc = Document::new_empty("Destino");

        let ops = build_import_blocks_from_eda_plan(
            &target_doc,
            &source_doc,
            &[src_ids.root_type, src_ids.item_type],
        );
        let mut hist = UndoHistory::new();
        hist.apply(&mut target_doc, Operation::Batch(ops), "import-eda")
            .unwrap();

        assert_eq!(target_doc.root_records.len(), source_doc.root_records.len());
        assert!(
            target_doc.iter_records().count() > target_doc.root_records.len(),
            "registros filhos selecionados também devem ser importados"
        );
    }

    #[test]
    fn csv_windows1252_decimal_comma_and_clipboard_work() {
        // Texto em Windows-1252 ("Preço;Descrição\r\n12,50;Café")
        let (encoded, _, _) = encoding_rs::WINDOWS_1252.encode("Preço;Descrição\r\n1.234,50;Café");
        let rep =
            import_delimited_with_options(&encoded, "CSV", "Produtos", None, true, "Col").unwrap();
        assert_eq!(rep.rows_imported, 1);
        assert_eq!(rep.cols_imported, 2);
        let td = rep
            .document
            .schema
            .type_def(rep.document.schema.root_type)
            .unwrap();
        let fid_price = td.fields[0].id;
        let fid_desc = td.fields[1].id;
        let r0 = rep.document.record(rep.document.root_records[0]).unwrap();
        assert_eq!(
            r0.get_scalar(fid_price),
            &Value::Number(nestor_core::Decimal::from_parts(12345, 1).unwrap())
        );
        assert_eq!(r0.get_scalar(fid_desc), &Value::Text("Café".into()));

        let clip = import_clipboard_table_new_document(
            "Nome\tQtd\nCaneta\t5",
            "Clip",
            "Itens",
            false,
            "Col",
        )
        .unwrap();
        assert_eq!(clip.rows_imported, 1);
    }

    #[test]
    fn ods_and_xlsx_hyperlinks_and_eda_blocks_import_work() {
        // 1. Minimal ODS archive via zip para verificar leitura ODS (I94)
        let ods_path = std::env::temp_dir().join(format!(
            "nestor_xl_ods_{}.ods",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        {
            let f = File::create(&ods_path).unwrap();
            let mut zw = ZipWriter::new(f);
            let opt = SimpleFileOptions::default();
            zw.start_file("mimetype", opt).unwrap();
            zw.write_all(b"application/vnd.oasis.opendocument.spreadsheet")
                .unwrap();
            zw.start_file("META-INF/manifest.xml", opt).unwrap();
            zw.write_all(br#"<?xml version="1.0" encoding="UTF-8"?><manifest:manifest xmlns:manifest="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0"><manifest:file-entry manifest:full-path="/" manifest:media-type="application/vnd.oasis.opendocument.spreadsheet"/><manifest:file-entry manifest:full-path="content.xml" manifest:media-type="text/xml"/></manifest:manifest>"#).unwrap();
            zw.start_file("content.xml", opt).unwrap();
            zw.write_all(br#"<?xml version="1.0" encoding="UTF-8"?><office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" office:version="1.2"><office:body><office:spreadsheet><table:table table:name="PlanODS"><table:table-row><table:table-cell office:value-type="string"><text:p>Nome</text:p></table:table-cell></table:table-row><table:table-row><table:table-cell office:value-type="string"><text:p>Maria</text:p></table:table-cell></table:table-row></table:table></office:spreadsheet></office:body></office:document-content>"#).unwrap();
            zw.finish().unwrap();
        }
        let sources = crate::excel_import::inspect_excel_sources(&ods_path).unwrap();
        assert_eq!(sources.len(), 1);
        assert_eq!(sources[0].source.sheet_name, "PlanODS");
        let _ = std::fs::remove_file(ods_path);

        // 2. Hyperlink em XLSX (I100)
        let xl_path = std::env::temp_dir().join(format!(
            "nestor_xl_hl_{}.xlsx",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut wb = Workbook::new();
        let ws = wb.add_worksheet();
        ws.set_name("Links").unwrap();
        ws.write_url(1, 0, Url::new("https://example.org")).unwrap();
        wb.save(&xl_path).unwrap();
        let ann = extract_xlsx_comments_and_hyperlinks(&xl_path, "Links");
        assert!(ann
            .hyperlinks
            .get(&(1, 0))
            .is_some_and(|u| u.contains("example.org")));
        let _ = std::fs::remove_file(xl_path);

        // 3. Blocos de outro .eda respeitando bloco raiz único (I97)
        let mut target = Document::new_empty("Destino");
        let (src, ids) = build_demo_document();
        let ops = build_import_blocks_from_eda_plan(&target, &src, &[ids.item_type]);
        let mut hist = nestor_core::UndoHistory::new();
        hist.apply(&mut target, Operation::Batch(ops), "Importar .eda")
            .unwrap();
        assert_eq!(target.schema.types.len(), 2);
    }

    #[test]
    fn parse_a1_ref_rejects_overflow_without_panic() {
        assert_eq!(parse_a1_ref("AAAAAAAA1"), None);
        assert_eq!(parse_a1_ref("XFE1"), None);
        assert_eq!(parse_a1_ref("A1"), Some((0, 0)));
    }

    #[test]
    fn zip_bomb_entry_aborts_before_reading_excess_bytes() {
        let xl_path = std::env::temp_dir().join(format!(
            "nestor_xl_bomb_{}.xlsx",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        {
            let f = File::create(&xl_path).unwrap();
            let mut zw = ZipWriter::new(f);
            let opt = SimpleFileOptions::default();
            zw.start_file("xl/workbook.xml", opt).unwrap();
            zw.write_all(br#"<?xml version="1.0" encoding="UTF-8"?><workbook><sheets><sheet name="Links" r:id="rId1"/></sheets></workbook>"#).unwrap();
            zw.start_file("xl/_rels/workbook.xml.rels", opt).unwrap();
            zw.write_all(br#"<?xml version="1.0" encoding="UTF-8"?><Relationships><Relationship Id="rId1" Target="worksheets/sheet1.xml"/></Relationships>"#).unwrap();
            zw.start_file("xl/worksheets/_rels/sheet1.xml.rels", opt)
                .unwrap();
            zw.write_all(br#"<?xml version="1.0" encoding="UTF-8"?><Relationships><Relationship Id="rId9" Target="https://example.org/payload"/></Relationships>"#).unwrap();
            zw.start_file("xl/worksheets/sheet1.xml", opt).unwrap();
            // 33 MiB de espaços comprimidos antes do hyperlink válido
            zw.write_all(b"<?xml version=\"1.0\" encoding=\"UTF-8\"?><worksheet><hyperlinks>")
                .unwrap();
            let chunk = vec![b' '; 1024 * 1024];
            for _ in 0..33 {
                zw.write_all(&chunk).unwrap();
            }
            zw.write_all(br#"<hyperlink ref="A1" r:id="rId9"/></hyperlinks></worksheet>"#)
                .unwrap();
            zw.finish().unwrap();
        }

        let ann = extract_xlsx_comments_and_hyperlinks(&xl_path, "Links");
        let _ = std::fs::remove_file(&xl_path);
        assert!(
            ann.hyperlinks.is_empty(),
            "zip bomb entry (>32 MiB) must be rejected before reaching trailing elements"
        );
    }
}
