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

//! Ajuste automático de entrada ao formato da coluna/célula (estilo Excel),
//! inferência na primeira entrada de colunas recém-inseridas e interpretação sob demanda.

use super::*;
use nestor_core::{FieldKind, FormatOp, SchemaOp};
use nestor_format::{
    format_value_for_edit, infer_column_from_values, infer_value_and_format,
    merge_inferred_format_into_column, parse_cell_input, resolve_format,
};

impl EditorApp {
    /// Formato efetivo da célula mesclando override da célula sobre o formato da coluna.
    #[must_use]
    pub fn effective_cell_format(&self, addr: CellAddress) -> Format {
        let col_fmt = self
            .document
            .schema
            .find_field(addr.field_id)
            .map(|(_, f)| &f.format);
        let cell_fmt = self.document.cell_formats.get(&addr);
        match (cell_fmt, col_fmt) {
            (Some(c), Some(col)) => c.over(col),
            (Some(c), None) => c.clone(),
            (None, Some(col)) => col.clone(),
            (None, None) => Format::default(),
        }
    }

    /// Formata um valor para edição inline (`F2`/duplo clique) e barra de endereço
    /// sem perder precisão decimal e evitando dupla divisão em células percentuais.
    #[must_use]
    pub fn format_cell_for_edit(&self, addr: CellAddress, value: &Value) -> String {
        let (kind, col_fmt) = self
            .document
            .schema
            .find_field(addr.field_id)
            .map(|(_, f)| (f.scalar_kind().unwrap_or(ScalarKind::Text), Some(&f.format)))
            .unwrap_or((ScalarKind::Text, None));
        let resolved = resolve_format(self.document.cell_formats.get(&addr), col_fmt, kind);
        format_value_for_edit(value, &resolved, self.number_locale())
    }

    /// Confirma o texto digitado em `addr` (inline ou barra de endereço):
    /// - Se for a primeira entrada em uma coluna recém-inserida, infere tipo e formato para a coluna;
    /// - Caso contrário, interpreta respeitando o formato efetivo (`célula ?? coluna`) e aplica
    ///   formato automático na célula quando o usuário digita marcador explícito (`25%`, `R$ 150`) em `Geral`.
    pub(crate) fn commit_cell_text_value(
        &mut self,
        addr: CellAddress,
        raw: &str,
        op_label: &str,
    ) -> Result<(), ScalarKind> {
        let year = NaiveDate::current_system_year();
        let locale = self.number_locale();

        if self.try_auto_infer_new_column(addr, raw, locale, year) {
            return Ok(());
        }

        let (kind, is_calc) = self
            .document
            .schema
            .find_field(addr.field_id)
            .map(|(_, f)| {
                (
                    f.scalar_kind().unwrap_or(ScalarKind::Text),
                    f.is_calculated(),
                )
            })
            .unwrap_or((ScalarKind::Text, false));

        let eff_fmt = self.effective_cell_format(addr);
        let parsed = parse_cell_input(raw, kind, Some(&eff_fmt), locale, year);
        if parsed.value.is_invalid() {
            return Err(kind);
        }

        self.apply_parsed_cell_result(
            addr,
            parsed.value,
            parsed.suggested_format,
            is_calc,
            op_label,
        );
        Ok(())
    }

    fn try_auto_infer_new_column(
        &mut self,
        addr: CellAddress,
        raw: &str,
        locale: NumberLocale,
        year: i32,
    ) -> bool {
        if !self.pending_auto_infer_columns.contains(&addr.field_id) {
            return false;
        }
        if raw.trim().is_empty() {
            return false;
        }
        self.pending_auto_infer_columns.remove(&addr.field_id);

        let Some((type_id, fdef)) = self.document.schema.find_field(addr.field_id) else {
            return false;
        };
        if fdef.is_calculated()
            || fdef.scalar_kind() != Some(ScalarKind::Text)
            || has_explicit_data_format(&fdef.format)
            || self.column_has_any_non_null_value(type_id, addr.field_id)
        {
            return false;
        }

        let Some((detected_kind, value, suggested_fmt)) = infer_value_and_format(raw, locale, year)
        else {
            return false;
        };
        if detected_kind == ScalarKind::Text {
            return false;
        }

        let mut ops = vec![Operation::Schema(SchemaOp::ChangeFieldKind {
            type_id,
            field_id: addr.field_id,
            new_kind: FieldKind::Scalar(detected_kind),
            default_year: year,
        })];
        if let Some(inferred_fmt) = suggested_fmt {
            let merged = merge_inferred_format_into_column(&fdef.format, &inferred_fmt);
            ops.push(Operation::Format(FormatOp::SetColumnFormat {
                type_id,
                field_id: addr.field_id,
                format: merged,
            }));
        }
        ops.push(Operation::Data(DataOp::SetCellValue {
            address: addr,
            value,
        }));

        let lbl = self.t().messages.op_auto_infer_col.clone();
        self.apply_op(Operation::Batch(ops), &lbl);
        true
    }

    fn column_has_any_non_null_value(&self, type_id: TypeId, field_id: FieldId) -> bool {
        self.document
            .iter_records()
            .filter(|r| r.type_id == type_id)
            .any(|r| !r.get_scalar(field_id).is_null())
    }

    fn apply_parsed_cell_result(
        &mut self,
        addr: CellAddress,
        value: Value,
        suggested_format: Option<Format>,
        is_calc: bool,
        op_label: &str,
    ) {
        let format_op = suggested_format.map(|sf| {
            let existing = self
                .document
                .cell_formats
                .get(&addr)
                .cloned()
                .unwrap_or_default();
            let merged = merge_inferred_format_into_column(&existing, &sf);
            Operation::Format(FormatOp::SetCellFormat {
                address: addr,
                format: merged,
            })
        });

        if is_calc || self.edit_literal_override {
            let lbl = self.t().formulas.op_set_override.clone();
            self.edit_literal_override = false;
            let data_op = Operation::Data(DataOp::SetCellOverride {
                address: addr,
                override_val: CellOverride::Literal(value),
            });
            self.apply_cell_and_optional_format(data_op, format_op, &lbl);
            return;
        }

        let current = self.document.cell_value(addr);
        if current != &value || format_op.is_some() {
            let data_op = Operation::Data(DataOp::SetCellValue {
                address: addr,
                value,
            });
            self.apply_cell_and_optional_format(data_op, format_op, op_label);
        }
    }

    fn apply_cell_and_optional_format(
        &mut self,
        data_op: Operation,
        format_op: Option<Operation>,
        label: &str,
    ) {
        match format_op {
            Some(fop) => self.apply_op(Operation::Batch(vec![data_op, fop]), label),
            None => self.apply_op(data_op, label),
        }
    }

    /// Botão sob demanda: analisa os valores existentes da coluna, detecta o tipo e o formato
    /// dominantes e converte os valores em uma única operação de Desfazer.
    pub fn interpret_column_type_and_format(&mut self, type_id: TypeId, field_id: FieldId) {
        self.pending_auto_infer_columns.remove(&field_id);
        let Some((tid, fdef)) = self.document.schema.find_field(field_id) else {
            return;
        };
        if tid != type_id || fdef.is_calculated() {
            return;
        }
        let current_kind = fdef.scalar_kind().unwrap_or(ScalarKind::Text);
        let current_fmt = fdef.format.clone();
        let year = NaiveDate::current_system_year();
        let locale = self.number_locale();

        let rec_ids: Vec<RecordId> = self
            .document
            .iter_records()
            .filter(|r| r.type_id == type_id)
            .map(|r| r.id)
            .collect();
        let values: Vec<&Value> = rec_ids
            .iter()
            .filter_map(|&rid| self.document.record(rid).map(|r| r.get_scalar(field_id)))
            .collect();

        let Some(plan) = infer_column_from_values(&values, locale, year) else {
            self.status_message = self.t().messages.interpret_col_empty.clone();
            return;
        };

        let mut ops = Vec::new();
        if plan.kind != current_kind {
            ops.push(Operation::Schema(SchemaOp::ChangeFieldKind {
                type_id,
                field_id,
                new_kind: FieldKind::Scalar(plan.kind),
                default_year: year,
            }));
        }
        let merged_fmt = merge_inferred_format_into_column(&current_fmt, &plan.format);
        if merged_fmt != current_fmt {
            ops.push(Operation::Format(FormatOp::SetColumnFormat {
                type_id,
                field_id,
                format: merged_fmt,
            }));
        }
        let updated_count = plan.updates.len();
        for (idx, new_val) in plan.updates {
            if let Some(&rid) = rec_ids.get(idx) {
                ops.push(Operation::Data(DataOp::SetCellValue {
                    address: CellAddress::new(rid, field_id),
                    value: new_val,
                }));
            }
        }

        let op_lbl = self.t().messages.op_interpret_col.clone();
        if !ops.is_empty() {
            self.apply_op(Operation::Batch(ops), &op_lbl);
        }

        let kind_lbl = self.scalar_kind_label(plan.kind).to_string();
        let summary = if plan.invalid_count > 0 {
            fmt3(
                &self.t().messages.interpret_col_summary_invalid,
                kind_lbl,
                updated_count,
                plan.invalid_count,
            )
        } else {
            fmt2(
                &self.t().messages.interpret_col_summary,
                kind_lbl,
                updated_count,
            )
        };
        self.status_message = summary;
    }

    /// Aciona `interpret_column_type_and_format` para a coluna ativa (seleção de coluna ou célula ativa).
    pub fn interpret_active_column_type_and_format(&mut self) {
        if let Some(Selection::Columns(cols)) = self.view.selection.clone() {
            if let Some(&(tid, fid)) = cols.first() {
                self.interpret_column_type_and_format(tid, fid);
                return;
            }
        }
        if let Some(GridTarget::Cell(addr)) = self.active_target {
            if let Some((tid, _)) = self.document.schema.find_field(addr.field_id) {
                self.interpret_column_type_and_format(tid, addr.field_id);
            }
        }
    }
}

fn has_explicit_data_format(fmt: &Format) -> bool {
    fmt.force_text == Some(true)
        || fmt.date_format.is_some()
        || fmt.bool_format.is_some()
        || fmt.special_format.is_some()
        || fmt.custom_format.is_some()
        || fmt
            .number_format
            .as_ref()
            .is_some_and(|nf| !matches!(nf, NumberFormat::General))
}

#[cfg(test)]
mod tests {
    use super::*;
    use nestor_core::synthetic::build_demo_document;
    use nestor_core::Decimal;
    use nestor_format::format_value_with_locale;

    fn demo_app() -> (EditorApp, nestor_core::synthetic::OrderSchemaIds) {
        let (doc, ids) = build_demo_document();
        let mut app = EditorApp::new_headless_bench(Locale::PtBr);
        app.document = std::sync::Arc::new(doc);
        app.rebuild_view_and_layout();
        (app, ids)
    }

    #[test]
    fn date_percent_decimals_auto_format_and_f2_edit_roundtrip() {
        let (mut app, ids) = demo_app();
        let year = NaiveDate::current_system_year();
        let p0 = app.document.root_records[0];
        let items0 = app
            .document
            .record(p0)
            .unwrap()
            .children(ids.ped_itens)
            .to_vec();

        // 1) Coluna Data (DD/MM/AAAA): digitar "25/8" ajusta para 25/08/<ano>
        let date_addr = CellAddress::new(p0, ids.ped_data);
        app.start_cell_edit(date_addr, EditMode::Typing, Some("25/8".into()));
        assert!(app.commit_cell_edit());
        assert_eq!(
            app.document.cell_value(date_addr),
            &Value::Date(NaiveDate::from_ymd(year, 8, 25).unwrap())
        );

        // 2) Override de célula Percentual em coluna Número: digitar "25" -> 0.25 -> F2 abre "25%" -> Enter mantém 0.25!
        let qty_addr = CellAddress::new(items0[0], ids.item_qtde);
        app.view.selection = Some(Selection::Cell(qty_addr));
        app.apply_number_format_to_selection(NumberFormat::Percent { decimals: 2 });
        app.start_cell_edit(qty_addr, EditMode::Typing, Some("25".into()));
        assert!(app.commit_cell_edit());
        assert_eq!(
            app.document.cell_value(qty_addr),
            &Value::Number(Decimal::parse_canonical("0.25").unwrap())
        );
        app.start_cell_edit(qty_addr, EditMode::Editing, None);
        assert_eq!(app.edit_session.as_ref().unwrap().buffer, "25%");
        assert!(app.commit_cell_edit());
        assert_eq!(
            app.document.cell_value(qty_addr),
            &Value::Number(Decimal::parse_canonical("0.25").unwrap())
        );

        // 3) Precisão preservada (A2): digitar "12,346" em Moeda (2 casas) guarda 12.346 e exibe "R$ 12,35"
        let unit_addr = CellAddress::new(items0[0], ids.item_unit);
        app.start_cell_edit(unit_addr, EditMode::Typing, Some("12,346".into()));
        assert!(app.commit_cell_edit());
        assert_eq!(
            app.document.cell_value(unit_addr),
            &Value::Number(Decimal::parse_canonical("12.346").unwrap())
        );
        let eff = app.effective_cell_format(unit_addr);
        let res = resolve_format(Some(&eff), None, ScalarKind::Number);
        assert_eq!(
            format_value_with_locale(
                app.document.cell_value(unit_addr),
                &res,
                NumberLocale::PT_BR
            ),
            "R$ 12,35"
        );
        app.start_cell_edit(unit_addr, EditMode::Editing, None);
        assert_eq!(app.edit_session.as_ref().unwrap().buffer, "12,346");
        app.cancel_cell_edit();

        // 4) Auto-formato em célula Geral (A3): digitar "15%" aplica Percent na célula em 1 único Undo
        let num_field = FieldDef::scalar("Taxa", ScalarKind::Number);
        let taxa_fid = num_field.id;
        app.apply_op(
            Operation::Schema(SchemaOp::AddField {
                type_id: ids.root_type,
                field: num_field,
                index: 4,
            }),
            "add taxa",
        );
        let taxa_addr = CellAddress::new(p0, taxa_fid);
        app.start_cell_edit(taxa_addr, EditMode::Typing, Some("15%".into()));
        assert!(app.commit_cell_edit());
        assert_eq!(
            app.document.cell_value(taxa_addr),
            &Value::Number(Decimal::parse_canonical("0.15").unwrap())
        );
        assert_eq!(
            app.document
                .cell_formats
                .get(&taxa_addr)
                .and_then(|f| f.number_format.clone()),
            Some(NumberFormat::Percent { decimals: 0 })
        );
        app.undo();
        assert_eq!(app.document.cell_value(taxa_addr), &Value::Null);
        assert!(!app.document.cell_formats.contains_key(&taxa_addr));
    }

    #[test]
    fn new_column_auto_infers_on_first_entry_and_existing_column_uses_on_demand_interpret() {
        let (mut app, ids) = demo_app();
        let year = NaiveDate::current_system_year();
        let p0 = app.document.root_records[0];
        let p1 = app.document.root_records[1];

        // 1) A1: inserir coluna nova -> primeira entrada "25/8" ajusta tipo para Date + DD/MM/AAAA em 1 Undo
        app.start_insert_column_inline(ids.root_type, 4);
        let new_fid = match app.view.selection {
            Some(Selection::Columns(ref cols)) => cols[0].1,
            _ => panic!("esperava nova coluna selecionada"),
        };
        app.header_rename = None;

        let c0 = CellAddress::new(p0, new_fid);
        app.start_cell_edit(c0, EditMode::Typing, Some("25/8".into()));
        assert!(app.commit_cell_edit());
        let (_, fdef) = app.document.schema.find_field(new_fid).unwrap();
        assert_eq!(fdef.scalar_kind(), Some(ScalarKind::Date));
        assert_eq!(fdef.format.date_format, Some(DateFormat::PtBr));
        assert_eq!(
            app.document.cell_value(c0),
            &Value::Date(NaiveDate::from_ymd(year, 8, 25).unwrap())
        );
        // 1 único Undo desfaz tudo (tipo, formato e valor)
        app.undo();
        assert_eq!(
            app.document
                .schema
                .find_field(new_fid)
                .unwrap()
                .1
                .scalar_kind(),
            Some(ScalarKind::Text)
        );
        assert_eq!(app.document.cell_value(c0), &Value::Null);

        // 2) A1 + A4: coluna existente Texto sem formato mantém "25/8" como texto; botão sob demanda converte!
        let existing_addr0 = CellAddress::new(p0, ids.ped_cliente);
        let existing_addr1 = CellAddress::new(p1, ids.ped_cliente);
        let p2 = app.document.root_records[2];
        let existing_addr2 = CellAddress::new(p2, ids.ped_cliente);
        app.start_cell_edit(existing_addr0, EditMode::Typing, Some("25/8".into()));
        assert!(app.commit_cell_edit());
        assert_eq!(
            app.document.cell_value(existing_addr0),
            &Value::Text("25/8".into())
        );
        app.start_cell_edit(existing_addr1, EditMode::Typing, Some("01/09/2026".into()));
        assert!(app.commit_cell_edit());
        app.start_cell_edit(existing_addr2, EditMode::Typing, Some("15/10".into()));
        assert!(app.commit_cell_edit());

        // Agora usuário solicita interpretação sob demanda
        app.interpret_column_type_and_format(ids.root_type, ids.ped_cliente);
        let (_, cli_def) = app.document.schema.find_field(ids.ped_cliente).unwrap();
        assert_eq!(cli_def.scalar_kind(), Some(ScalarKind::Date));
        assert_eq!(cli_def.format.date_format, Some(DateFormat::PtBr));
        assert_eq!(
            app.document.cell_value(existing_addr0),
            &Value::Date(NaiveDate::from_ymd(year, 8, 25).unwrap())
        );
        assert_eq!(
            app.document.cell_value(existing_addr1),
            &Value::Date(NaiveDate::from_ymd(2026, 9, 1).unwrap())
        );

        // 1 único Undo restaura tudo para Texto original
        app.undo();
        assert_eq!(
            app.document
                .schema
                .find_field(ids.ped_cliente)
                .unwrap()
                .1
                .scalar_kind(),
            Some(ScalarKind::Text)
        );
        assert_eq!(
            app.document.cell_value(existing_addr0),
            &Value::Text("25/8".into())
        );
    }
}
