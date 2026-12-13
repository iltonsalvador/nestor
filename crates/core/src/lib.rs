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

//! Núcleo de domínio do nestor (Nested Data Editor).
//!
//! Concentra schema em árvore estrita, tipos de valor sem perda de precisão,
//! documento indexado em arena (`SlotMap`) e histórico transacional de undo/redo,
//! sem depender de interface gráfica nem de SQLite (`docs/03-modelo-e-arquitetura.md`).

pub mod atomic_fs;
pub mod date;
pub mod decimal;
pub mod document;
pub mod format_model;
pub mod history;
pub mod ids;
pub mod operation;
pub mod record;
pub mod schema;
pub mod synthetic;
pub mod value;

pub use date::{DateError, NaiveDate};
pub use decimal::{Decimal, DecimalError};
pub use document::{Document, ImportHistoryEntry, ImportProfileRecord, RecordKey};
pub use format_model::{
    Alignment, BoolFormat, ColorRgba, CurrencyPosition, DateFormat, Format, NegativeStyle,
    NumberFormat, SpecialFormat,
};
pub use history::{OperationError, UndoHistory};
pub use ids::{CellAddress, ColumnGroupId, CustomFormatId, FieldId, OperationId, RecordId, TypeId};
pub use operation::{ChangeInvalidation, DataOp, FormatOp, Operation, OperationEnvelope, SchemaOp};
pub use record::{Record, RecordSubtree};
pub use schema::{
    ColumnGroup, CustomFormatDef, FieldDef, FieldKind, ListOption, ScalarKind, Schema, SchemaError,
    TypeDef, UniquePolicy, UniqueScope,
};
pub use value::{
    format_duration_hms, format_time_hm, format_time_hms, parse_datetime_value,
    parse_duration_seconds, parse_raw_for_kind, parse_time_seconds, CellOverride, Value,
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::synthetic::{build_demo_document, build_order_schema};

    #[test]
    fn decimal_exact_arithmetic_and_normalization() {
        let a = Decimal::parse_user_input("R$ 1.234,50").unwrap();
        let b = Decimal::parse_canonical("1234.5").unwrap();
        assert_eq!(a, b);
        assert_eq!(a.scale(), 1);
        let sum = a
            .checked_add(Decimal::parse_canonical("0.55").unwrap())
            .unwrap();
        assert_eq!(sum.to_string_canonical(), "1235.05");
        let avg = Decimal::parse_canonical("10")
            .unwrap()
            .div_rounded(Decimal::from_i64(3), 2)
            .unwrap();
        assert_eq!(avg.to_string_canonical(), "3.33");
    }

    #[test]
    fn date_leap_year_and_short_pt_br() {
        assert!(NaiveDate::from_ymd(2024, 2, 29).is_ok());
        assert!(NaiveDate::from_ymd(2025, 2, 29).is_err());
        assert_eq!(
            NaiveDate::parse_user_input("5/11", 2026).unwrap(),
            NaiveDate::from_ymd(2026, 11, 5).unwrap()
        );
        assert_eq!(
            NaiveDate::parse_user_input("25/11/2026", 2026)
                .unwrap()
                .format_iso(),
            "2026-11-25"
        );
    }

    #[test]
    fn schema_enforces_strict_tree_no_cycles_no_sharing() {
        let (mut schema, ids) = build_order_schema();
        assert!(schema.validate_strict_tree().is_ok());

        // Compartilhar lote_type em Pagamentos deve falhar.
        schema
            .type_def_mut(ids.pag_type)
            .unwrap()
            .fields
            .push(FieldDef::list("LotesDup", ids.lote_type));
        assert!(matches!(
            schema.validate_strict_tree(),
            Err(SchemaError::SharedTypeNotAllowed(_))
        ));

        // Ciclo referenciando root_type deve falhar.
        let (mut schema2, ids2) = build_order_schema();
        schema2
            .type_def_mut(ids2.lote_type)
            .unwrap()
            .fields
            .push(FieldDef::list("Volta", ids2.root_type));
        assert!(matches!(
            schema2.validate_strict_tree(),
            Err(SchemaError::CycleDetected(_))
        ));
    }

    #[test]
    fn undo_redo_field_removal_and_type_conversion_without_data_loss() {
        let (mut doc, ids) = build_demo_document();
        let mut hist = UndoHistory::new();
        let initial_roots = doc.root_records.clone();
        let first_item_id = doc
            .record(initial_roots[0])
            .unwrap()
            .children(ids.ped_itens)[0];

        // Colocar texto inválido ao converter Qtde para Date e depois desfazer.
        hist.apply(
            &mut doc,
            Operation::Schema(SchemaOp::ChangeFieldKind {
                type_id: ids.item_type,
                field_id: ids.item_qtde,
                new_kind: FieldKind::Scalar(ScalarKind::Date),
                default_year: 2026,
            }),
            "Converter Qtde",
        )
        .unwrap();

        let converted = doc
            .record(first_item_id)
            .unwrap()
            .get_scalar(ids.item_qtde)
            .clone();
        assert!(matches!(converted, Value::Invalid { .. }));

        hist.undo(&mut doc).unwrap();
        assert_eq!(
            doc.record(first_item_id).unwrap().get_scalar(ids.item_qtde),
            &Value::Number(Decimal::from_i64(3))
        );

        // Remover campo e restaurar com valores intactos.
        hist.apply(
            &mut doc,
            Operation::Schema(SchemaOp::RemoveField {
                type_id: ids.item_type,
                field_id: ids.item_prod,
            }),
            "Remover Produto",
        )
        .unwrap();
        assert!(doc
            .schema
            .type_def(ids.item_type)
            .unwrap()
            .field(ids.item_prod)
            .is_none());

        hist.undo(&mut doc).unwrap();
        assert_eq!(
            doc.record(first_item_id).unwrap().get_scalar(ids.item_prod),
            &Value::Text("Teclado Mecânico".to_string())
        );

        // Batch + DeleteRecord em cascata.
        let total_before = doc.total_records();
        hist.apply(
            &mut doc,
            Operation::Batch(vec![Operation::Data(DataOp::DeleteRecord {
                record_id: initial_roots[0],
            })]),
            "Excluir pedido",
        )
        .unwrap();
        assert!(doc.total_records() < total_before);
        hist.undo(&mut doc).unwrap();
        assert_eq!(doc.total_records(), total_before);
        hist.redo(&mut doc).unwrap();
        assert!(doc.total_records() < total_before);
    }

    #[test]
    fn column_group_r68_and_duplicate_field_name() {
        let (mut doc, ids) = build_demo_document();
        let mut hist = UndoHistory::new();
        let grp = ColumnGroup {
            id: ColumnGroupId::new(),
            type_id: ids.item_type,
            fields: vec![ids.item_prod, ids.item_qtde],
            summary_on_left: false,
        };
        hist.apply(
            &mut doc,
            Operation::Schema(SchemaOp::SetColumnGroups { groups: vec![grp] }),
            "Agrupar",
        )
        .unwrap();

        // Duplicado no mesmo bloco deve falhar.
        let dup = FieldDef::scalar("Produto", ScalarKind::Text);
        assert!(matches!(
            hist.apply(
                &mut doc,
                Operation::Schema(SchemaOp::AddField {
                    type_id: ids.item_type,
                    field: dup,
                    index: 0,
                }),
                "Dup",
            ),
            Err(OperationError::Schema(SchemaError::DuplicateFieldName(_)))
        ));

        // Coluna inserida estritamente dentro do grupo (index 1 entre item_prod e item_qtde) entra nele (R68).
        let mid = FieldDef::scalar("SKU", ScalarKind::Text);
        let mid_id = mid.id;
        hist.apply(
            &mut doc,
            Operation::Schema(SchemaOp::AddField {
                type_id: ids.item_type,
                field: mid,
                index: 1,
            }),
            "Add inside",
        )
        .unwrap();
        assert!(doc.schema.column_groups[0].fields.contains(&mid_id));

        // Coluna inserida na borda esquerda (index 0) fica de fora (R68).
        let edge = FieldDef::scalar("Cod", ScalarKind::Text);
        let edge_id = edge.id;
        hist.apply(
            &mut doc,
            Operation::Schema(SchemaOp::AddField {
                type_id: ids.item_type,
                field: edge,
                index: 0,
            }),
            "Add edge",
        )
        .unwrap();
        assert!(!doc.schema.column_groups[0].fields.contains(&edge_id));
    }

    #[test]
    fn formula_schema_ops_duplicate_and_overrides_undo_redo() {
        let (mut doc, ids) = build_demo_document();
        let mut hist = UndoHistory::new();
        let first_item = doc
            .record(doc.root_records[0])
            .unwrap()
            .children(ids.ped_itens)[0];

        // Converter coluna existente mantendo valores como exceção, depois desfazer.
        hist.apply(
            &mut doc,
            Operation::Schema(SchemaOp::SetFieldFormula {
                type_id: ids.item_type,
                field_id: ids.item_qtde,
                formula: Some("=10".to_string()),
                preserve_existing_as_overrides: true,
                frozen_values: Vec::new(),
            }),
            "Definir fórmula",
        )
        .unwrap();
        assert_eq!(
            doc.cell_overrides
                .get(&CellAddress::new(first_item, ids.item_qtde)),
            Some(&CellOverride::Literal(Value::Number(Decimal::from_i64(3))))
        );
        hist.undo(&mut doc).unwrap();
        assert!(doc.cell_overrides.is_empty());
        assert_eq!(
            doc.record(first_item).unwrap().get_scalar(ids.item_qtde),
            &Value::Number(Decimal::from_i64(3))
        );

        // Duplicar campo escalar e desfazer.
        let mut dup = FieldDef::scalar("Qtde (Cópia)", ScalarKind::Number);
        let dup_id = dup.id;
        dup.format = doc
            .schema
            .find_field(ids.item_qtde)
            .unwrap()
            .1
            .format
            .clone();
        hist.apply(
            &mut doc,
            Operation::Schema(SchemaOp::DuplicateField {
                type_id: ids.item_type,
                source_field_id: ids.item_qtde,
                new_field: dup,
                index: 2,
            }),
            "Duplicar Qtde",
        )
        .unwrap();
        assert_eq!(
            doc.record(first_item).unwrap().get_scalar(dup_id),
            &Value::Number(Decimal::from_i64(3))
        );
        hist.undo(&mut doc).unwrap();
        assert!(doc
            .schema
            .type_def(ids.item_type)
            .unwrap()
            .field(dup_id)
            .is_none());
    }

    #[test]
    fn set_field_uniqueness_undo_redo() {
        let (mut doc, ids) = build_demo_document();
        let mut hist = UndoHistory::new();
        hist.apply(
            &mut doc,
            Operation::Schema(SchemaOp::SetFieldUniqueness {
                type_id: ids.root_type,
                field_id: ids.ped_cliente,
                unique_policy: UniquePolicy::Enforce,
                unique_scope: UniqueScope::WithinParent,
            }),
            "Definir unicidade",
        )
        .unwrap();
        let f = doc.schema.find_field(ids.ped_cliente).unwrap().1;
        assert_eq!(f.unique_policy, UniquePolicy::Enforce);
        assert_eq!(f.unique_scope, UniqueScope::WithinParent);

        hist.undo(&mut doc).unwrap();
        let f_back = doc.schema.find_field(ids.ped_cliente).unwrap().1;
        assert_eq!(f_back.unique_policy, UniquePolicy::None);
        assert_eq!(f_back.unique_scope, UniqueScope::Block);

        hist.redo(&mut doc).unwrap();
        let f_redo = doc.schema.find_field(ids.ped_cliente).unwrap().1;
        assert_eq!(f_redo.unique_policy, UniquePolicy::Enforce);
        assert_eq!(f_redo.unique_scope, UniqueScope::WithinParent);
    }
}
