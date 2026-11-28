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

use nestor_core::{
    parse_raw_for_kind, CellAddress, DataOp, Document, FieldId, NaiveDate, Operation, RecordId,
    RecordSubtree, ScalarKind, TypeId,
};
use nestor_format::{format_value_with_locale, resolve_format, NumberLocale};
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
        Selection::Cell(addr) => format_cell_for_clipboard(doc, *addr, locale),
        Selection::VisualRange { anchor, focus } => {
            let a_box = cells_snapshot.iter().find(|(c, _, _)| c == anchor);
            let f_box = cells_snapshot.iter().find(|(c, _, _)| c == focus);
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
                        .map(|(_, addr)| format_cell_for_clipboard(doc, addr, locale))
                        .collect();
                    lines.push(cols.join("\t"));
                }
                lines.join("\n")
            } else {
                format_cell_for_clipboard(doc, *focus, locale)
            }
        }
        Selection::Records(ids) => {
            let mut lines = Vec::new();
            let _ = cache;
            for &rid in ids {
                if let Some(rec) = doc.record(rid) {
                    if let Some(td) = doc.schema.type_def(rec.type_id) {
                        let cols: Vec<String> = td
                            .scalar_fields()
                            .map(|f| {
                                format_cell_for_clipboard(doc, CellAddress::new(rid, f.id), locale)
                            })
                            .collect();
                        lines.push(cols.join("\t"));
                    }
                }
            }
            lines.join("\n")
        }
        Selection::Columns { type_id, fields } => {
            let Some(td) = doc.schema.type_def(*type_id) else {
                return String::new();
            };
            let ordered_fields: Vec<FieldId> = td
                .scalar_fields()
                .filter(|f| fields.contains(&f.id))
                .map(|f| f.id)
                .collect();
            if ordered_fields.is_empty() {
                return String::new();
            }
            let mut rids = Vec::new();
            if *type_id == doc.schema.root_type {
                rids = cache.visible_roots.clone();
            } else {
                for &root_id in &cache.visible_roots {
                    collect_visible_records_of_type(doc, cache, root_id, *type_id, &mut rids);
                }
            }
            let mut lines = Vec::with_capacity(rids.len());
            for rid in rids {
                let cols: Vec<String> = ordered_fields
                    .iter()
                    .map(|&fid| format_cell_for_clipboard(doc, CellAddress::new(rid, fid), locale))
                    .collect();
                lines.push(cols.join("\t"));
            }
            lines.join("\n")
        }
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

fn format_cell_for_clipboard(doc: &Document, addr: CellAddress, locale: NumberLocale) -> String {
    let kind = doc
        .schema
        .find_field(addr.field_id)
        .and_then(|(_, f)| f.scalar_kind())
        .unwrap_or(ScalarKind::Text);
    let col_fmt = doc.schema.find_field(addr.field_id).map(|(_, f)| &f.format);
    let resolved = resolve_format(doc.cell_formats.get(&addr), col_fmt, kind);
    format_value_with_locale(doc.cell_value(addr), &resolved, locale)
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
    let scalar_fields: Vec<(FieldId, ScalarKind)> = td
        .scalar_fields()
        .map(|f| (f.id, f.scalar_kind().unwrap_or(ScalarKind::Text)))
        .collect();
    let start_col_idx = scalar_fields
        .iter()
        .position(|(fid, _)| *fid == start_cell.field_id)?;

    let siblings: Vec<RecordId> = match start_rec.parent {
        Some((pid, cfid)) => cache.children_for(doc, pid, cfid).to_vec(),
        None => cache.visible_roots.clone(),
    };
    let start_row_idx = siblings.iter().position(|id| *id == start_cell.record_id)?;

    let available_rows = siblings.len() - start_row_idx;
    let extra_rows_needed = matrix.len().saturating_sub(available_rows);
    let default_year = NaiveDate::current_system_year();
    let mut ops = Vec::new();

    // Preenche linhas existentes.
    let existing_count = matrix.len().min(available_rows);
    for (r_off, row_vals) in matrix.iter().take(existing_count).enumerate() {
        let target_rid = siblings[start_row_idx + r_off];
        for (c_off, raw) in row_vals.iter().enumerate() {
            let Some(&(fid, sk)) = scalar_fields.get(start_col_idx + c_off) else {
                break;
            };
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
                let Some(&(fid, sk)) = scalar_fields.get(start_col_idx + c_off) else {
                    break;
                };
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
        assert_eq!(tsv_row, "501\tAlfa Ltda\t10/11/2026");

        let mut view_cols = ViewState::new();
        view_cols.selection = Some(Selection::Columns {
            type_id: ids.root_type,
            fields: vec![ids.ped_cliente, ids.ped_num],
        });
        let tsv_cols = selection_to_tsv(&doc, &view_cols, &cache, &[]);
        assert_eq!(
            tsv_cols,
            "501\tAlfa Ltda\n502\tBeta Comércio\n503\tGama Serviços\n504\tDelta Indústria"
        );
    }
}
