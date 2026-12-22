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

//! Copiar e colar tabular (TSV compatível com Excel).
//!
//! Na cópia, exporta valores já formatados (incluindo colunas calculadas, F38) e pula
//! colunas ocultas por grupos recolhidos (R69); na colagem, ignora colunas calculadas
//! para não sobrescrever fórmulas com literais acidentalmente.

use nestor_core::{
    format_duration_hms, format_time_hms, parse_raw_for_kind, CellAddress, DataOp, Decimal,
    Document, FieldId, Format, NaiveDate, NumberFormat, Operation, RecordId, RecordSubtree,
    ScalarKind, TypeId, Value,
};
use nestor_format::{resolve_format, NumberLocale};
use nestor_view::{Selection, ViewCache, ViewState};
use std::collections::{BTreeMap, HashMap};

#[derive(Clone, Debug)]
pub struct PastePlan {
    pub operations: Vec<Operation>,
    /// Quantidade de linhas no TSV além do número de registros existentes no bloco alvo.
    pub extra_rows_needed: usize,
    pub target_parent: Option<(RecordId, FieldId)>,
    pub target_type: TypeId,
}

/// Gera texto TSV da seleção atual para a área de transferência (padrão pt-BR).
#[must_use]
pub fn selection_to_tsv(
    doc: &Document,
    view: &ViewState,
    cache: &ViewCache,
    cells_snapshot: &[(CellAddress, f32, i64)],
) -> String {
    selection_to_tsv_with_locale(doc, view, cache, cells_snapshot, NumberLocale::PT_BR)
}

/// Gera texto TSV da seleção atual usando o `NumberLocale` informado.
#[must_use]
pub fn selection_to_tsv_with_locale(
    doc: &Document,
    view: &ViewState,
    cache: &ViewCache,
    cells_snapshot: &[(CellAddress, f32, i64)],
    locale: NumberLocale,
) -> String {
    let Some(sel) = &view.selection else {
        return String::new();
    };
    match sel {
        Selection::Cell(addr) => format_cell_for_clipboard(doc, cache, *addr, locale),
        Selection::VisualRange { anchor, focus } => {
            range_to_tsv_lines(doc, cache, cells_snapshot, *anchor, *focus, locale).join("\n")
        }
        Selection::MultiRanges(ranges) => {
            let mut lines = Vec::new();
            for range in ranges {
                lines.extend(range_to_tsv_lines(
                    doc,
                    cache,
                    cells_snapshot,
                    range.anchor,
                    range.focus,
                    locale,
                ));
            }
            lines.join("\n")
        }
        Selection::Records(ids) => records_slice_to_tsv(doc, view, cache, ids, locale),
        Selection::AllVisible => {
            records_slice_to_tsv(doc, view, cache, &cache.visible_roots, locale)
        }
        Selection::Columns(cols) => {
            if cols.is_empty() {
                return String::new();
            }
            let hidden = view.hidden_fields_by_collapsed_groups(&doc.schema);
            // Agrupa colunas por tipo na ordem do schema (suporta múltiplos blocos), pulando ocultas (R69).
            let mut groups: Vec<(TypeId, Vec<FieldId>, Vec<RecordId>)> = Vec::new();
            for (tid, _) in doc.schema.preorder_types() {
                let Some(td) = doc.schema.type_def(tid) else {
                    continue;
                };
                let ordered_fields: Vec<FieldId> = td
                    .scalar_fields()
                    .filter(|f| cols.contains(&(tid, f.id)) && !hidden.contains(&f.id))
                    .map(|f| f.id)
                    .collect();
                if ordered_fields.is_empty() {
                    continue;
                }
                let mut rids = Vec::new();
                if tid == doc.schema.root_type {
                    rids = cache.visible_roots.clone();
                } else {
                    for &root_id in &cache.visible_roots {
                        collect_visible_records_of_type(doc, cache, root_id, tid, &mut rids);
                    }
                }
                groups.push((tid, ordered_fields, rids));
            }
            if groups.is_empty() {
                return String::new();
            }
            let max_rows = groups.iter().map(|(_, _, r)| r.len()).max().unwrap_or(0);
            let mut lines = Vec::with_capacity(max_rows);
            for row_idx in 0..max_rows {
                let mut row_cells = Vec::new();
                for (_, fields, rids) in &groups {
                    if let Some(&rid) = rids.get(row_idx) {
                        for &fid in fields {
                            row_cells.push(format_cell_for_clipboard(
                                doc,
                                cache,
                                CellAddress::new(rid, fid),
                                locale,
                            ));
                        }
                    } else {
                        for _ in fields {
                            row_cells.push(String::new());
                        }
                    }
                }
                lines.push(row_cells.join("\t"));
            }
            lines.join("\n")
        }
    }
}

fn records_slice_to_tsv(
    doc: &Document,
    view: &ViewState,
    cache: &ViewCache,
    ids: &[RecordId],
    locale: NumberLocale,
) -> String {
    let mut lines = Vec::with_capacity(ids.len());
    let hidden = view.hidden_fields_by_collapsed_groups(&doc.schema);
    for &rid in ids {
        if let Some(rec) = doc.record(rid) {
            if let Some(td) = doc.schema.type_def(rec.type_id) {
                let cols: Vec<String> = td
                    .scalar_fields()
                    .filter(|f| !hidden.contains(&f.id))
                    .map(|f| {
                        format_cell_for_clipboard(doc, cache, CellAddress::new(rid, f.id), locale)
                    })
                    .collect();
                lines.push(cols.join("\t"));
            }
        }
    }
    lines.join("\n")
}

fn range_to_tsv_lines(
    doc: &Document,
    cache: &ViewCache,
    cells_snapshot: &[(CellAddress, f32, i64)],
    anchor: CellAddress,
    focus: CellAddress,
    locale: NumberLocale,
) -> Vec<String> {
    let a_box = cells_snapshot.iter().find(|(c, _, _)| *c == anchor);
    let f_box = cells_snapshot.iter().find(|(c, _, _)| *c == focus);
    if let (Some((_, ax, ay)), Some((_, fx, fy))) = (a_box, f_box) {
        let min_x = ax.min(*fx) - 1.0;
        let max_x = ax.max(*fx) + 1.0;
        let min_y = (*ay).min(*fy);
        let max_y = (*ay).max(*fy);

        let mut by_y: BTreeMap<i64, Vec<(f32, CellAddress)>> = BTreeMap::new();
        for &(addr, cx, cy) in cells_snapshot {
            if cx >= min_x && cx <= max_x && cy >= min_y && cy <= max_y {
                by_y.entry(cy).or_default().push((cx, addr));
            }
        }
        let mut lines = Vec::with_capacity(by_y.len());
        for (_, mut row) in by_y {
            row.sort_by(|a, b| a.0.total_cmp(&b.0));
            let cols: Vec<String> = row
                .into_iter()
                .map(|(_, addr)| format_cell_for_clipboard(doc, cache, addr, locale))
                .collect();
            lines.push(cols.join("\t"));
        }
        lines
    } else {
        vec![format_cell_for_clipboard(doc, cache, focus, locale)]
    }
}

fn collect_visible_records_of_type(
    doc: &Document,
    cache: &ViewCache,
    record_id: RecordId,
    target_type: TypeId,
    out: &mut Vec<RecordId>,
) {
    let Some(rec) = doc.record(record_id) else {
        return;
    };
    if rec.type_id == target_type {
        out.push(record_id);
        return;
    }
    let Some(td) = doc.schema.type_def(rec.type_id) else {
        return;
    };
    for f in td.list_fields() {
        for &cid in cache.children_for(doc, record_id, f.id) {
            collect_visible_records_of_type(doc, cache, cid, target_type, out);
        }
    }
}

/// Serializa o valor tipado de uma célula para TSV compatível com Excel/LibreOffice:
/// - Número: decimal no separador do locale ativo sem moeda/milhar (ex.: `1234,56`);
/// - Percentual: valor × 100 com `%` (ex.: `25%`);
/// - Data/Hora: ISO `YYYY-MM-DD` / `YYYY-MM-DD HH:MM:SS` / `HH:MM:SS`;
/// - Booleano: `TRUE` / `FALSE`.
#[must_use]
pub fn format_typed_value_for_tsv(
    val: &Value,
    col_fmt: Option<&Format>,
    locale: NumberLocale,
) -> String {
    match val {
        Value::Null => String::new(),
        Value::Text(s) => sanitize_tsv_cell(s),
        Value::Number(d) => format_typed_number_for_tsv(*d, col_fmt, locale),
        Value::Date(d) => d.format_iso(),
        Value::Time(secs) => format_time_hms(*secs),
        Value::DateTime { date, seconds } => {
            format!("{} {}", date.format_iso(), format_time_hms(*seconds))
        }
        Value::Duration(secs) => format_duration_hms(*secs),
        Value::Boolean(b) => {
            if *b {
                "TRUE".to_owned()
            } else {
                "FALSE".to_owned()
            }
        }
        Value::Invalid { raw, .. } => sanitize_tsv_cell(raw),
    }
}

fn format_typed_number_for_tsv(
    n: Decimal,
    col_fmt: Option<&Format>,
    locale: NumberLocale,
) -> String {
    let is_percent = matches!(
        col_fmt.and_then(|f| f.number_format.as_ref()),
        Some(NumberFormat::Percent { .. })
    );
    let effective = if is_percent {
        n.checked_mul(Decimal::from_i64(100)).unwrap_or(n)
    } else {
        n
    };
    let mut s = effective.to_string_canonical();
    if locale.decimal_sep != '.' {
        s = s.replace('.', &locale.decimal_sep.to_string());
    }
    if is_percent {
        s.push('%');
    }
    s
}

fn format_cell_for_clipboard(
    doc: &Document,
    cache: &ViewCache,
    addr: CellAddress,
    locale: NumberLocale,
) -> String {
    let kind = doc
        .schema
        .find_field(addr.field_id)
        .and_then(|(_, f)| f.scalar_kind())
        .unwrap_or(ScalarKind::Text);
    let col_fmt = doc.schema.find_field(addr.field_id).map(|(_, f)| &f.format);
    let resolved = resolve_format(doc.cell_formats.get(&addr), col_fmt, kind);
    let effective_fmt = Format {
        number_format: Some(resolved.number_format),
        ..Format::default()
    };
    let val = cache.eval_cell_as_value(doc, addr);
    format_typed_value_for_tsv(&val, Some(&effective_fmt), locale)
}

fn sanitize_tsv_cell(raw: &str) -> String {
    if !raw.contains(['\t', '\n', '\r']) {
        return raw.to_string();
    }
    raw.replace("\r\n", " ").replace(['\r', '\n', '\t'], " ")
}

#[must_use]
pub fn parse_tsv_matrix(text: &str) -> Vec<Vec<String>> {
    let cleaned = text.replace("\r\n", "\n");
    let mut lines: Vec<&str> = cleaned.split('\n').collect();
    if lines.last().is_some_and(|l| l.is_empty()) && lines.len() > 1 {
        lines.pop();
    }
    lines
        .into_iter()
        .map(|line| line.split('\t').map(ToString::to_string).collect())
        .collect()
}

/// Planeja a colagem de uma matriz TSV a partir de `start_cell` dentro do mesmo bloco.
#[must_use]
pub fn build_paste_batch(
    doc: &Document,
    cache: &ViewCache,
    start_cell: CellAddress,
    matrix: &[Vec<String>],
    create_extra_rows: bool,
) -> Option<PastePlan> {
    if matrix.is_empty() {
        return None;
    }
    let start_rec = doc.record(start_cell.record_id)?;
    let td = doc.schema.type_def(start_rec.type_id)?;
    let scalar_fields: Vec<(FieldId, ScalarKind, bool)> = td
        .scalar_fields()
        .map(|f| {
            (
                f.id,
                f.scalar_kind().unwrap_or(ScalarKind::Text),
                f.is_calculated(),
            )
        })
        .collect();
    let start_col_idx = scalar_fields
        .iter()
        .position(|(fid, _, _)| *fid == start_cell.field_id)?;

    let siblings: Vec<RecordId> = match start_rec.parent {
        Some((pid, cfid)) => cache.children_for(doc, pid, cfid).to_vec(),
        None => cache.visible_roots.clone(),
    };
    let start_row_idx = siblings.iter().position(|id| *id == start_cell.record_id)?;

    let available_rows = siblings.len() - start_row_idx;
    let extra_rows_needed = matrix.len().saturating_sub(available_rows);
    let default_year = NaiveDate::current_system_year();
    let mut ops = Vec::new();

    // Preenche linhas existentes (colando apenas em colunas editáveis, F38).
    let existing_count = matrix.len().min(available_rows);
    for (r_off, row_vals) in matrix.iter().take(existing_count).enumerate() {
        let target_rid = siblings[start_row_idx + r_off];
        for (c_off, raw) in row_vals.iter().enumerate() {
            let Some(&(fid, sk, is_calc)) = scalar_fields.get(start_col_idx + c_off) else {
                break;
            };
            // Colunas calculadas não aceitam colagem literal em lote (F38).
            if is_calc {
                continue;
            }
            let val = parse_raw_for_kind(raw, sk, default_year);
            ops.push(Operation::Data(DataOp::SetCellValue {
                address: CellAddress::new(target_rid, fid),
                value: val,
            }));
        }
    }

    // Cria novos registros no bloco se autorizado.
    if create_extra_rows && extra_rows_needed > 0 {
        let base_insert_pos = match start_rec.parent {
            Some((pid, cfid)) => doc.record(pid).map(|p| p.children(cfid).len()).unwrap_or(0),
            None => doc.root_records.len(),
        };
        for (extra_i, row_vals) in matrix.iter().skip(existing_count).enumerate() {
            let new_rid = RecordId::new();
            let mut scalar_values = HashMap::new();
            for (c_off, raw) in row_vals.iter().enumerate() {
                let Some(&(fid, sk, is_calc)) = scalar_fields.get(start_col_idx + c_off) else {
                    break;
                };
                // Colunas calculadas não aceitam colagem literal em lote (F38).
                if is_calc {
                    continue;
                }
                let val = parse_raw_for_kind(raw, sk, default_year);
                if !val.is_null() {
                    scalar_values.insert(fid, val);
                }
            }
            let sub = RecordSubtree {
                id: new_rid,
                type_id: start_rec.type_id,
                scalar_values,
                children: HashMap::new(),
            };
            let op = match start_rec.parent {
                Some((pid, cfid)) => DataOp::InsertChildRecord {
                    parent_id: pid,
                    collection_field: cfid,
                    record: sub,
                    index: base_insert_pos + extra_i,
                },
                None => DataOp::InsertRecord {
                    record: sub,
                    index: base_insert_pos + extra_i,
                },
            };
            ops.push(Operation::Data(op));
        }
    }

    Some(PastePlan {
        operations: ops,
        extra_rows_needed,
        target_parent: start_rec.parent,
        target_type: start_rec.type_id,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::csv::{export_csv_block, import_csv_new_document};
    use crate::json::{export_json, import_json, inspect_json, JsonImportOptions};
    use nestor_core::synthetic::build_demo_document;
    use nestor_core::UndoHistory;

    #[test]
    fn json_inspect_flags_scalar_arrays_and_roundtrips() {
        let sample = br#"[
            {
                "pedido": 10,
                "tags": ["urgente", "vip"],
                "itens": [
                    { "produto": "Mouse", "qtde": 2 }
                ]
            }
        ]"#;
        let preview = inspect_json(sample, 1024 * 1024).unwrap();
        assert_eq!(preview.root_record_count, 1);
        assert_eq!(preview.scalar_array_warnings.len(), 1);

        let (doc, report) = import_json(
            sample,
            1024 * 1024,
            &JsonImportOptions {
                title: "teste".into(),
                root_type_name: "Pedidos".into(),
                skip_scalar_arrays: true,
                locale: None,
            },
        )
        .unwrap();
        assert_eq!(report.imported_records, 2);
        let exported = export_json(&doc, None).unwrap();
        assert!(exported.contains("\"produto\": \"Mouse\""));
    }

    #[test]
    fn csv_import_and_block_export_warns_omitted_relations() {
        let csv_bytes = b"Nome;Valor;Data\nAlfa;120,50;10/11/2026\nBeta;300;12/11/2026\n";
        let (_doc, count) =
            import_csv_new_document(csv_bytes, 1024 * 1024, "clientes", "Clientes", None).unwrap();
        assert_eq!(count, 2);

        let (demo, ids) = build_demo_document();
        let exported = export_csv_block(&demo, None, ids.item_type, ';').unwrap();
        assert_eq!(exported.rows_exported, 8);
        assert!(!exported.omitted_relations.is_empty());
        assert!(exported.csv_text.contains("Teclado Mecânico"));
    }

    #[test]
    fn tsv_paste_extra_rows_creates_batch() {
        let (mut doc, ids) = build_demo_document();
        let cache = ViewCache::build(&doc, &ViewState::new());
        let p1 = doc.root_records[0];
        let items = cache.children_for(&doc, p1, ids.ped_itens);
        let last_item = *items.last().unwrap();

        let matrix = parse_tsv_matrix("Adaptador\t1\t35\nCabo HDMI\t2\t60\n");
        let plan_prompt = build_paste_batch(
            &doc,
            &cache,
            CellAddress::new(last_item, ids.item_prod),
            &matrix,
            false,
        )
        .unwrap();
        assert_eq!(plan_prompt.extra_rows_needed, 1);

        let plan_create = build_paste_batch(
            &doc,
            &cache,
            CellAddress::new(last_item, ids.item_prod),
            &matrix,
            true,
        )
        .unwrap();
        let mut hist = UndoHistory::new();
        hist.apply(
            &mut doc,
            Operation::Batch(plan_create.operations),
            "Colar TSV",
        )
        .unwrap();
        assert_eq!(doc.record(p1).unwrap().children(ids.ped_itens).len(), 4);
    }

    #[test]
    fn tsv_copy_records_and_columns() {
        let (doc, ids) = build_demo_document();
        let cache = ViewCache::build(&doc, &ViewState::new());

        let mut view_rows = ViewState::new();
        view_rows.selection = Some(Selection::Records(vec![doc.root_records[0]]));
        let tsv_row = selection_to_tsv(&doc, &view_rows, &cache, &[]);
        assert_eq!(tsv_row, "501\tAlfa Ltda\t2026-11-10");

        let mut view_cols = ViewState::new();
        view_cols.selection = Some(Selection::Columns(vec![
            (ids.root_type, ids.ped_cliente),
            (ids.root_type, ids.ped_num),
        ]));
        let tsv_cols = selection_to_tsv(&doc, &view_cols, &cache, &[]);
        assert_eq!(
            tsv_cols,
            "501\tAlfa Ltda\n502\tBeta Comércio\n503\tGama Serviços\n504\tDelta Indústria"
        );

        let mut view_multi = ViewState::new();
        view_multi.selection = Some(Selection::MultiRanges(vec![
            nestor_view::CellRange::new(
                CellAddress::new(doc.root_records[0], ids.ped_num),
                CellAddress::new(doc.root_records[0], ids.ped_num),
            ),
            nestor_view::CellRange::new(
                CellAddress::new(doc.root_records[2], ids.ped_cliente),
                CellAddress::new(doc.root_records[2], ids.ped_cliente),
            ),
        ]));
        let snap = vec![
            (CellAddress::new(doc.root_records[0], ids.ped_num), 0.0, 0),
            (
                CellAddress::new(doc.root_records[2], ids.ped_cliente),
                100.0,
                48,
            ),
        ];
        assert_eq!(
            selection_to_tsv(&doc, &view_multi, &cache, &snap),
            "501\nGama Serviços"
        );

        // R69: grupo de colunas recolhido exclui colunas ocultas da cópia TSV.
        let mut doc_grp = doc.clone();
        let gid = nestor_core::ColumnGroupId::new();
        doc_grp.schema.column_groups.push(nestor_core::ColumnGroup {
            id: gid,
            type_id: ids.root_type,
            fields: vec![ids.ped_cliente],
            summary_on_left: false,
        });
        let mut view_grp = ViewState::new();
        view_grp.collapsed_column_groups.insert(gid);
        view_grp.selection = Some(Selection::Columns(vec![
            (ids.root_type, ids.ped_num),
            (ids.root_type, ids.ped_cliente),
        ]));
        let tsv_visible_only = selection_to_tsv(&doc_grp, &view_grp, &cache, &[]);
        assert_eq!(tsv_visible_only, "501\n502\n503\n504");
    }

    #[test]
    fn calculated_column_exports_values_and_skips_paste() {
        use nestor_core::FieldDef;
        use nestor_formulas::{compile_user_formula, DependencyGraph, FormulaLocale};

        let (mut doc, ids) = build_demo_document();
        let mut total_f = FieldDef::scalar("Total", ScalarKind::Number);
        let total_fid = total_f.id;
        let comp = compile_user_formula(
            "=[Qtde] * [Unitário]",
            ids.item_type,
            Some(total_fid),
            &doc.schema,
            &DependencyGraph::from_schema(&doc.schema),
            FormulaLocale::PtBr,
        )
        .unwrap();
        total_f.formula = Some(comp.canonical);
        doc.schema
            .type_def_mut(ids.item_type)
            .unwrap()
            .fields
            .push(total_f);

        let cache = ViewCache::build(&doc, &ViewState::new());
        let p1 = doc.root_records[0];
        let item0 = cache.children_for(&doc, p1, ids.ped_itens)[0];

        // Copiar TSV retorna valor calculado (720 = 3 * 240).
        let mut view_cell = ViewState::new();
        view_cell.selection = Some(Selection::Cell(CellAddress::new(item0, total_fid)));
        assert_eq!(selection_to_tsv(&doc, &view_cell, &cache, &[]), "720");

        // Exportar CSV e JSON inclui o valor calculado 720.
        let csv_res = export_csv_block(&doc, Some(&cache), ids.item_type, ';').unwrap();
        assert!(
            csv_res
                .csv_text
                .contains("Teclado Mecânico;3;R$ 240,00;720"),
            "unexpected csv: {}",
            csv_res.csv_text
        );
        let json_res = export_json(&doc, Some(&cache)).unwrap();
        assert!(json_res.contains("\"Total\": 720"));

        // Colar sobre coluna calculada ignora a coluna calculada (F38).
        let matrix = parse_tsv_matrix("999\n");
        let plan = build_paste_batch(
            &doc,
            &cache,
            CellAddress::new(item0, total_fid),
            &matrix,
            false,
        )
        .unwrap();
        assert!(plan.operations.is_empty());
    }

    #[test]
    fn json_import_empty_nested_array_registers_valid_child_type() {
        let sample = br#"[{"pedido": 10, "itens": []}]"#;
        let (doc, _report) = import_json(
            sample,
            1024 * 1024,
            &JsonImportOptions {
                title: "teste".into(),
                root_type_name: "Pedidos".into(),
                skip_scalar_arrays: true,
                locale: None,
            },
        )
        .unwrap();

        let root_td = doc.schema.type_def(doc.schema.root_type).unwrap();
        let itens_field = root_td.fields.iter().find(|f| f.name == "itens");
        assert!(
            itens_field.is_some(),
            "array aninhado vazio [] deve registrar coleção filha no schema"
        );
        if let Some(f) = itens_field {
            if let nestor_core::FieldKind::List { item_type } = f.kind {
                assert!(doc.schema.type_def(item_type).is_some());
            } else {
                panic!("campo itens deveria ser List");
            }
        }
    }

    #[test]
    fn tsv_export_sanitizes_tabs_and_newlines_inside_cells_l08() {
        let (mut doc, ids) = build_demo_document();
        let r0 = doc.root_records[0];
        doc.record_mut(r0).unwrap().set_scalar(
            ids.ped_cliente,
            nestor_core::Value::Text("Alfa\tBeta\nLinha2\r\nFim".into()),
        );
        let cache = ViewCache::build(&doc, &ViewState::new());
        let mut view = ViewState::new();
        view.selection = Some(Selection::Records(vec![r0]));

        let tsv = selection_to_tsv(&doc, &view, &cache, &[]);
        // Deve gerar exatamente 1 linha TSV sem quebrar a coluna por \t ou criar nova linha por \n/\r
        assert_eq!(tsv.lines().count(), 1, "TSV quebrou linha: {tsv:?}");
        assert!(
            !tsv.contains('\n') && !tsv.contains('\r'),
            "TSV manteve quebra interna: {tsv:?}"
        );
        let parsed = parse_tsv_matrix(&tsv);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0][1], "Alfa Beta Linha2 Fim");
    }
}
