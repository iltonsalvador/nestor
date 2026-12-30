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
pub mod charts;
pub mod conditional;
pub mod dashboard;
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
pub mod workbook;

pub use charts::{
    BlockChartDef, ChartKind, GanttChartConfig, GanttScaleScope, GANTT_DEFAULT_DONE_COLOR,
    GANTT_DEFAULT_REMAINING_COLOR, GANTT_DEFAULT_ZERO_COLOR,
};
pub use conditional::{
    ColorScaleStop, ConditionalFormatRule, ConditionalRuleKind, DataBarFill, HighlightCondition,
    IconSetStyle, IconThreshold, RelativeDateKind, ThresholdValue,
};
pub use dashboard::{
    builtin_dashboard_palettes, check_palette_contrast, normalize_hex_color, wcag_contrast_ratio,
    ColorBinding, ColorRole, DashboardAggKind, DashboardDef, DashboardImageAsset,
    DashboardIssueKind, DashboardPage, DashboardPalette, DashboardPaletteExport,
    DashboardSchemaIssue, DashboardSheetLink, DashboardWidget, GridRect, PaletteContrastWarning,
    PaletteScales, PaletteVariant, WidgetFieldBinding, DASHBOARD_SCHEMA_VERSION,
    DEFAULT_BAR_MAX_ITEMS, DEFAULT_DASHBOARD_GRID_COLUMNS, ECHARTS_WIDGET_TYPES,
    PALETTE_EXPORT_SCHEMA, PALETTE_EXPORT_VERSION,
};
pub use date::{DateError, NaiveDate};
pub use decimal::{Decimal, DecimalError};
pub use document::{Document, ImportHistoryEntry, ImportProfileRecord, RecordKey};
pub use format_model::{
    Alignment, BoolFormat, ColorRgba, CurrencyPosition, DateFormat, Format, NegativeStyle,
    NumberFormat, SpecialFormat, TextScript, UnderlineStyle,
};
pub use history::{apply_replay_effect, InverseAction, OperationError, ReplayEffect, UndoHistory};
pub use ids::{
    CellAddress, ChartId, ColumnGroupId, ConditionalFormatId, CustomFormatId, FieldId, OperationId,
    RecordId, SheetId, TypeId, WidgetId,
};
pub use operation::{ChangeInvalidation, DataOp, FormatOp, Operation, OperationEnvelope, SchemaOp};
pub use record::{FieldMap, Record, RecordSubtree};
pub use schema::{
    ColumnGroup, CustomFormatDef, FieldDef, FieldKind, ListOption, ScalarKind, Schema, SchemaError,
    TypeDef, UniquePolicy, UniqueScope,
};
pub use value::{
    format_duration_hms, format_time_hm, format_time_hms, parse_datetime_value,
    parse_duration_seconds, parse_raw_for_kind, parse_time_seconds, CellOverride, Value,
};
pub use workbook::{
    apply_workbook_replay_effect, clone_sheet_deterministic, derive_cloned_uuid,
    next_duplicate_sheet_name, remap_canonical_formula_tokens, sanitize_sheet_name,
    validate_sheet_name, CrossSheetDep, MultiSheetMutation, SheetCloneIdMap, SheetEntry, SheetKind,
    SheetMeta, SheetNameError, SheetSnapshotPayload, Workbook, WorkbookChange, WorkbookHistory,
    WorkbookMetaInverse, WorkbookMetaOp, WorkbookMetaOutcome, WorkbookReplayEffect,
    WorkbookStepTarget, MAX_SHEET_NAME_CHARS,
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
    fn decimal_div_cmp_rounding_mod_and_date_limits_i03() {
        // (3*10^37) / 0.999999999 = 30000000030000000030000000030000000030 (sem perder 10^9)
        let big = Decimal::parse_canonical("30000000000000000000000000000000000000").unwrap();
        let near_one = Decimal::parse_canonical("0.999999999").unwrap();
        let q = big.div_rounded(near_one, 2).unwrap();
        assert_eq!(
            q,
            Decimal::parse_canonical("30000000030000000030000000030000000030").unwrap()
        );

        // Comparação negativa quando o rescaling de escala estoura i128: -X.8 < -X.5
        let a_neg = Decimal::parse_canonical("-170141183460469231731.8").unwrap();
        let b_neg = Decimal::parse_canonical("-170141183460469231731.500000000000000001").unwrap();
        assert!(
            a_neg < b_neg,
            "a_neg ({a_neg}) deveria ser menor que b_neg ({b_neg})"
        );
        assert!(b_neg > a_neg);

        // Duração absurda e datas extremas não causam panic
        assert!(parse_duration_seconds("99999999999999999:00:00").is_none());
        assert!(NaiveDate::from_epoch_days(i64::MAX - 365).is_err());
        assert!(NaiveDate::from_epoch_days(i64::MIN + 365).is_err());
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

    #[test]
    fn unique_enforce_rejects_duplicates_in_direct_insert_move_override_and_batch_i01() {
        let (mut doc, ids) = build_demo_document();
        let mut hist = UndoHistory::new();

        // 1. Escopo Block na raiz: Pedidos -> Codigo único
        hist.apply(
            &mut doc,
            Operation::Schema(SchemaOp::SetFieldUniqueness {
                type_id: ids.root_type,
                field_id: ids.ped_num,
                unique_policy: UniquePolicy::Enforce,
                unique_scope: UniqueScope::Block,
            }),
            "Unicidade Numero",
        )
        .unwrap();

        let p0 = doc.root_records[0];
        let p1 = doc.root_records[1];
        let code0 = doc.record(p0).unwrap().get_scalar(ids.ped_num).clone();
        let code1 = doc.record(p1).unwrap().get_scalar(ids.ped_num).clone();
        assert_ne!(code0, code1);

        // SetCellValue duplicado -> erro e valor antigo preservado
        let res = hist.apply(
            &mut doc,
            Operation::Data(DataOp::SetCellValue {
                address: CellAddress::new(p1, ids.ped_num),
                value: code0.clone(),
            }),
            "Dup direct",
        );
        assert!(
            matches!(res, Err(OperationError::UniqueViolation { .. })),
            "SetCellValue duplicado deve retornar UniqueViolation"
        );
        assert_eq!(doc.record(p1).unwrap().get_scalar(ids.ped_num), &code1);

        // SetCellOverride Literal duplicado -> erro
        let res_ovr = hist.apply(
            &mut doc,
            Operation::Data(DataOp::SetCellOverride {
                address: CellAddress::new(p1, ids.ped_num),
                override_val: CellOverride::Literal(code0.clone()),
            }),
            "Dup override",
        );
        assert!(
            matches!(res_ovr, Err(OperationError::UniqueViolation { .. })),
            "SetCellOverride duplicado deve retornar UniqueViolation"
        );

        // InsertRecord duplicado -> erro e contagem preservada
        let before_roots = doc.root_records.len();
        let mut dup_sub = RecordSubtree::new_empty(RecordId::new(), ids.root_type);
        dup_sub.scalar_values.insert(ids.ped_num, code0.clone());
        let res_ins = hist.apply(
            &mut doc,
            Operation::Data(DataOp::InsertRecord {
                record: dup_sub,
                index: before_roots,
            }),
            "Dup insert",
        );
        assert!(res_ins.is_err(), "InsertRecord duplicado deve falhar");
        assert_eq!(doc.root_records.len(), before_roots);

        // Múltiplos Null são permitidos mesmo com Enforce
        hist.apply(
            &mut doc,
            Operation::Data(DataOp::SetCellValue {
                address: CellAddress::new(p0, ids.ped_num),
                value: Value::Null,
            }),
            "Null 0",
        )
        .unwrap();
        hist.apply(
            &mut doc,
            Operation::Data(DataOp::SetCellValue {
                address: CellAddress::new(p1, ids.ped_num),
                value: Value::Null,
            }),
            "Null 1",
        )
        .unwrap();
        hist.undo(&mut doc).unwrap();
        hist.undo(&mut doc).unwrap();

        // Batch com swap válido (p0: code0->code1, p1: code1->code0) é permitido
        hist.apply(
            &mut doc,
            Operation::Batch(vec![
                Operation::Data(DataOp::SetCellValue {
                    address: CellAddress::new(p0, ids.ped_num),
                    value: code1.clone(),
                }),
                Operation::Data(DataOp::SetCellValue {
                    address: CellAddress::new(p1, ids.ped_num),
                    value: code0.clone(),
                }),
            ]),
            "Swap batch",
        )
        .unwrap();
        assert_eq!(doc.record(p0).unwrap().get_scalar(ids.ped_num), &code1);
        assert_eq!(doc.record(p1).unwrap().get_scalar(ids.ped_num), &code0);

        // Batch que termina com duplicata falha e faz rollback completo
        let res_bad_batch = hist.apply(
            &mut doc,
            Operation::Batch(vec![
                Operation::Data(DataOp::SetCellValue {
                    address: CellAddress::new(p0, ids.ped_num),
                    value: Value::Text("TEMP-UNICO".into()),
                }),
                Operation::Data(DataOp::SetCellValue {
                    address: CellAddress::new(p1, ids.ped_num),
                    value: Value::Text("TEMP-UNICO".into()),
                }),
            ]),
            "Dup batch",
        );
        assert!(
            matches!(res_bad_batch, Err(OperationError::UniqueViolation { .. })),
            "Batch duplicado deve retornar UniqueViolation"
        );
        assert_eq!(doc.record(p0).unwrap().get_scalar(ids.ped_num), &code1);
        assert_eq!(doc.record(p1).unwrap().get_scalar(ids.ped_num), &code0);

        // 2. Escopo WithinParent em Itens -> Produto
        let mut prod_item_a = RecordSubtree::new_empty(RecordId::new(), ids.item_type);
        let item_a_id = prod_item_a.id;
        prod_item_a
            .scalar_values
            .insert(ids.item_prod, Value::Text("SKU-UNICO".into()));
        hist.apply(
            &mut doc,
            Operation::Data(DataOp::InsertChildRecord {
                parent_id: p0,
                collection_field: ids.ped_itens,
                record: prod_item_a,
                index: 0,
            }),
            "Item A em p0",
        )
        .unwrap();

        let mut prod_item_b = RecordSubtree::new_empty(RecordId::new(), ids.item_type);
        let item_b_id = prod_item_b.id;
        prod_item_b
            .scalar_values
            .insert(ids.item_prod, Value::Text("SKU-UNICO".into()));
        hist.apply(
            &mut doc,
            Operation::Data(DataOp::InsertChildRecord {
                parent_id: p1,
                collection_field: ids.ped_itens,
                record: prod_item_b,
                index: 0,
            }),
            "Item B em p1",
        )
        .unwrap();

        hist.apply(
            &mut doc,
            Operation::Schema(SchemaOp::SetFieldUniqueness {
                type_id: ids.item_type,
                field_id: ids.item_prod,
                unique_policy: UniquePolicy::Enforce,
                unique_scope: UniqueScope::WithinParent,
            }),
            "Unicidade WithinParent",
        )
        .unwrap();

        // Mesmo produto no mesmo pai -> InsertChildRecord rejeitado
        let mut prod_item_c = RecordSubtree::new_empty(RecordId::new(), ids.item_type);
        prod_item_c
            .scalar_values
            .insert(ids.item_prod, Value::Text("sku-unico".into()));
        let res_child_ins = hist.apply(
            &mut doc,
            Operation::Data(DataOp::InsertChildRecord {
                parent_id: p0,
                collection_field: ids.ped_itens,
                record: prod_item_c,
                index: 0,
            }),
            "Dup child insert",
        );
        assert!(res_child_ins.is_err());

        // MoveRecord de item_b (p1 -> p0) criaria duplicata sob p0 -> rejeitado
        let res_move = hist.apply(
            &mut doc,
            Operation::Data(DataOp::MoveRecord {
                record_id: item_b_id,
                new_parent: Some((p0, ids.ped_itens)),
                new_index: 0,
            }),
            "Dup move",
        );
        assert!(res_move.is_err());
        assert_eq!(
            doc.record(item_b_id).unwrap().parent,
            Some((p1, ids.ped_itens))
        );
        assert_eq!(
            doc.record(item_a_id).unwrap().parent,
            Some((p0, ids.ped_itens))
        );
    }

    #[allow(clippy::type_complexity)]
    fn snapshot_tree(
        doc: &Document,
    ) -> (
        Vec<RecordId>,
        Vec<(
            RecordId,
            TypeId,
            Option<(RecordId, FieldId)>,
            Vec<(FieldId, Vec<RecordId>)>,
        )>,
        usize,
    ) {
        let mut recs: Vec<_> = doc
            .iter_records()
            .map(|r| {
                let mut cl: Vec<(FieldId, Vec<RecordId>)> = r
                    .child_lists
                    .iter()
                    .filter(|(_, v)| !v.is_empty())
                    .map(|(f, v)| (*f, v.clone()))
                    .collect();
                cl.sort_by_key(|(f, _)| f.0);
                (r.id, r.type_id, r.parent, cl)
            })
            .collect();
        recs.sort_by_key(|(id, ..)| id.0);
        let total_fields: usize = doc.schema.types.values().map(|t| t.fields.len()).sum();
        (
            doc.root_records.clone(),
            recs,
            doc.schema.types.len() * 1000 + total_fields,
        )
    }

    #[test]
    fn invalid_operations_leave_document_unchanged_i02() {
        let (mut doc, ids) = build_demo_document();
        let mut hist = UndoHistory::new();
        let snap0 = snapshot_tree(&doc);

        // 1. AddField criando ciclo no schema (List apontando para root_type) não pode mutar o schema
        let bad_field = FieldDef::list("CicloRaiz", ids.root_type);
        let r1 = hist.apply(
            &mut doc,
            Operation::Schema(SchemaOp::AddField {
                type_id: ids.item_type,
                field: bad_field,
                index: 0,
            }),
            "Ciclo AddField",
        );
        assert!(r1.is_err());
        assert_eq!(snapshot_tree(&doc), snap0);

        // 2. AddRecordType com id já existente não pode sobrescrever nem deixar campo órfão
        let dup_type = doc.schema.type_def(ids.item_type).unwrap().clone();
        let r2 = hist.apply(
            &mut doc,
            Operation::Schema(SchemaOp::AddRecordType {
                parent_type_id: ids.root_type,
                collection_field: FieldDef::list("DupSub", ids.item_type),
                new_type: dup_type,
                field_index: 0,
            }),
            "Dup AddRecordType",
        );
        assert!(r2.is_err());
        assert_eq!(snapshot_tree(&doc), snap0);

        // 3. InsertRecord / InsertChildRecord com RecordId duplicado é rejeitado sem mutação
        let existing_root = doc.root_records[0];
        let mut dup_sub = RecordSubtree::new_empty(existing_root, ids.root_type);
        dup_sub
            .scalar_values
            .insert(ids.ped_cliente, Value::Text("Corrompido".into()));
        let r3 = hist.apply(
            &mut doc,
            Operation::Data(DataOp::InsertRecord {
                record: dup_sub,
                index: 0,
            }),
            "Dup RecordId",
        );
        assert!(r3.is_err());
        assert_eq!(snapshot_tree(&doc), snap0);

        // 4. MoveRecord para pai de tipo incompatível / inexistente / ciclo deixa árvore intacta
        let p0 = doc.root_records[0];
        let p1 = doc.root_records[1];
        let item0 = doc.record(p0).unwrap().children(ids.ped_itens)[0];

        // Item tentando virar raiz (new_parent = None mas item_type != root_type)
        let r4a = hist.apply(
            &mut doc,
            Operation::Data(DataOp::MoveRecord {
                record_id: item0,
                new_parent: None,
                new_index: 0,
            }),
            "Item na raiz",
        );
        assert!(r4a.is_err());
        assert_eq!(snapshot_tree(&doc), snap0);

        // Pai inexistente
        let r4b = hist.apply(
            &mut doc,
            Operation::Data(DataOp::MoveRecord {
                record_id: item0,
                new_parent: Some((RecordId::new(), ids.ped_itens)),
                new_index: 0,
            }),
            "Pai inexistente",
        );
        assert!(r4b.is_err());
        assert_eq!(snapshot_tree(&doc), snap0);

        // Pedido movido para dentro de outro Pedido (ciclo / incompatível)
        let r4c = hist.apply(
            &mut doc,
            Operation::Data(DataOp::MoveRecord {
                record_id: p0,
                new_parent: Some((p1, ids.ped_itens)),
                new_index: 0,
            }),
            "Ciclo / tipo inválido",
        );
        assert!(r4c.is_err());
        assert_eq!(snapshot_tree(&doc), snap0);

        // 5. ReorderRecords não-permutação (duplicata / faltando) é rejeitado sem alterar ordem
        let mut bad_order = doc.root_records.clone();
        bad_order[1] = bad_order[0];
        let r5a = hist.apply(
            &mut doc,
            Operation::Data(DataOp::ReorderRecords {
                parent: None,
                new_order: bad_order,
            }),
            "Reorder duplicado",
        );
        assert!(r5a.is_err());
        assert_eq!(snapshot_tree(&doc), snap0);

        let mut short_order = doc.root_records.clone();
        short_order.pop();
        let r5b = hist.apply(
            &mut doc,
            Operation::Data(DataOp::ReorderRecords {
                parent: None,
                new_order: short_order,
            }),
            "Reorder curto",
        );
        assert!(r5b.is_err());
        assert_eq!(snapshot_tree(&doc), snap0);
    }

    fn assert_tree_invariants(doc: &Document) {
        let mut count = 0usize;
        let mut seen_ids = std::collections::HashSet::new();
        for rec in doc.iter_records() {
            count += 1;
            assert!(
                seen_ids.insert(rec.id),
                "RecordId duplicado no SlotMap: {:?}",
                rec.id
            );
            assert!(doc.schema.type_def(rec.type_id).is_some());
            match rec.parent {
                None => {
                    assert_eq!(rec.type_id, doc.schema.root_type);
                    assert!(doc.root_records.contains(&rec.id));
                }
                Some((pid, coll_fid)) => {
                    assert!(!doc.root_records.contains(&rec.id));
                    let p = doc.record(pid).expect("pai deve existir (sem órfãos)");
                    let p_td = doc.schema.type_def(p.type_id).unwrap();
                    let list_f = p_td.field(coll_fid).expect("campo coleção no pai");
                    assert_eq!(list_f.list_item_type(), Some(rec.type_id));
                    let siblings = p
                        .child_lists
                        .get(&coll_fid)
                        .expect("lista de filhos deve existir no pai");
                    assert_eq!(siblings.iter().filter(|&&id| id == rec.id).count(), 1);
                }
            }
            for (&coll_fid, children) in &rec.child_lists {
                let mut child_seen = std::collections::HashSet::new();
                for &cid in children {
                    assert!(child_seen.insert(cid), "filho duplicado na lista");
                    let c = doc.record(cid).expect("filho apontado deve existir");
                    assert_eq!(c.parent, Some((rec.id, coll_fid)));
                }
            }
            // Caminhada até raiz sem ciclo e terminando em root_records
            let mut cur = rec.id;
            let mut hops = 0usize;
            while let Some((pid, _)) = doc.record(cur).unwrap().parent {
                cur = pid;
                hops += 1;
                assert!(hops <= doc.total_records(), "ciclo na hierarquia de dados");
            }
            assert!(doc.root_records.contains(&cur));
        }
        assert_eq!(count, doc.total_records());

        let mut roots_seen = std::collections::HashSet::new();
        for &rid in &doc.root_records {
            assert!(roots_seen.insert(rid), "raiz duplicada em root_records");
            let r = doc.record(rid).expect("root_records aponta para existente");
            assert!(r.parent.is_none());
        }
        for addr in doc.cell_formats.keys() {
            assert!(
                doc.record(addr.record_id).is_some(),
                "formato órfão em cell_formats"
            );
        }
        for addr in doc.cell_overrides.keys() {
            assert!(
                doc.record(addr.record_id).is_some(),
                "override órfão em cell_overrides"
            );
        }
    }

    #[derive(Clone, Debug)]
    enum PropOp {
        InsertRoot(usize),
        InsertChild(usize, usize),
        EditText(usize, String),
        SetOverride(usize, String),
        MoveChild(usize, usize),
        DeleteChild(usize),
        DeleteRoot(usize),
        Undo,
        Redo,
    }

    fn prop_op_strategy() -> impl proptest::strategy::Strategy<Value = PropOp> {
        use proptest::prelude::*;
        prop_oneof![
            (0usize..32).prop_map(PropOp::InsertRoot),
            (0usize..32, 0usize..32).prop_map(|(a, b)| PropOp::InsertChild(a, b)),
            (0usize..64, "[a-zA-Z0-9 ]{0,16}").prop_map(|(i, s)| PropOp::EditText(i, s)),
            (0usize..64, "[a-zA-Z0-9]{1,12}").prop_map(|(i, s)| PropOp::SetOverride(i, s)),
            (0usize..64, 0usize..32).prop_map(|(a, b)| PropOp::MoveChild(a, b)),
            (0usize..64).prop_map(PropOp::DeleteChild),
            (0usize..32).prop_map(PropOp::DeleteRoot),
            Just(PropOp::Undo),
            Just(PropOp::Redo),
        ]
    }

    proptest::proptest! {
        #![proptest_config(proptest::prelude::ProptestConfig::with_cases(40))]
        #[test]
        fn prop_tree_invariants_and_full_undo_redo_roundtrip_l07(
            ops in proptest::collection::vec(prop_op_strategy(), 1..50)
        ) {
            let (mut doc, ids) = build_demo_document();
            let initial_snap = snapshot_tree(&doc);
            let mut hist = UndoHistory::new();
            assert_tree_invariants(&doc);

            for step in ops {
                match step {
                    PropOp::InsertRoot(pos) => {
                        let idx = pos % (doc.root_records.len() + 1);
                        let sub = RecordSubtree::new_empty(RecordId::new(), ids.root_type);
                        let _ = hist.apply(&mut doc, Operation::Data(DataOp::InsertRecord { record: sub, index: idx }), "ins-r");
                    }
                    PropOp::InsertChild(r_pick, pos) => {
                        if !doc.root_records.is_empty() {
                            let pid = doc.root_records[r_pick % doc.root_records.len()];
                            let cur_len = doc.record(pid).map(|r| r.children(ids.ped_itens).len()).unwrap_or(0);
                            let idx = pos % (cur_len + 1);
                            let sub = RecordSubtree::new_empty(RecordId::new(), ids.item_type);
                            let _ = hist.apply(&mut doc, Operation::Data(DataOp::InsertChildRecord {
                                parent_id: pid,
                                collection_field: ids.ped_itens,
                                record: sub,
                                index: idx,
                            }), "ins-c");
                        }
                    }
                    PropOp::EditText(pick, text) => {
                        if !doc.root_records.is_empty() {
                            let rid = doc.root_records[pick % doc.root_records.len()];
                            let _ = hist.apply(&mut doc, Operation::Data(DataOp::SetCellValue {
                                address: CellAddress::new(rid, ids.ped_cliente),
                                value: Value::Text(text),
                            }), "edit");
                        }
                    }
                    PropOp::SetOverride(pick, txt) => {
                        let all_rids: Vec<RecordId> = doc.iter_records().map(|r| r.id).collect();
                        if !all_rids.is_empty() {
                            let rid = all_rids[pick % all_rids.len()];
                            let rec_tid = doc.record(rid).unwrap().type_id;
                            if let Some(fid) = doc.schema.type_def(rec_tid).and_then(|td| td.scalar_fields().next()).map(|f| f.id) {
                                let _ = hist.apply(&mut doc, Operation::Data(DataOp::SetCellOverride {
                                    address: CellAddress::new(rid, fid),
                                    override_val: CellOverride::Literal(Value::Text(txt)),
                                }), "ov");
                            }
                        }
                    }
                    PropOp::MoveChild(c_pick, p_pick) => {
                        let item_ids: Vec<RecordId> = doc.iter_records()
                            .filter(|r| r.type_id == ids.item_type)
                            .map(|r| r.id)
                            .collect();
                        if !item_ids.is_empty() && !doc.root_records.is_empty() {
                            let cid = item_ids[c_pick % item_ids.len()];
                            let pid = doc.root_records[p_pick % doc.root_records.len()];
                            let _ = hist.apply(&mut doc, Operation::Data(DataOp::MoveRecord {
                                record_id: cid,
                                new_parent: Some((pid, ids.ped_itens)),
                                new_index: 0,
                            }), "mv");
                        }
                    }
                    PropOp::DeleteChild(c_pick) => {
                        let item_ids: Vec<RecordId> = doc.iter_records()
                            .filter(|r| r.type_id == ids.item_type)
                            .map(|r| r.id)
                            .collect();
                        if !item_ids.is_empty() {
                            let cid = item_ids[c_pick % item_ids.len()];
                            let _ = hist.apply(&mut doc, Operation::Data(DataOp::DeleteRecord { record_id: cid }), "del-c");
                        }
                    }
                    PropOp::DeleteRoot(r_pick) => {
                        if doc.root_records.len() > 1 {
                            let rid = doc.root_records[r_pick % doc.root_records.len()];
                            let _ = hist.apply(&mut doc, Operation::Data(DataOp::DeleteRecord { record_id: rid }), "del-r");
                        }
                    }
                    PropOp::Undo => {
                        let _ = hist.undo(&mut doc);
                    }
                    PropOp::Redo => {
                        let _ = hist.redo(&mut doc);
                    }
                }
                assert_tree_invariants(&doc);
            }

            let peak_snap = snapshot_tree(&doc);
            let mut steps_to_peak = 0usize;
            while hist.can_undo() {
                hist.undo(&mut doc).unwrap();
                steps_to_peak += 1;
                assert_tree_invariants(&doc);
            }
            assert_eq!(snapshot_tree(&doc), initial_snap);

            for _ in 0..steps_to_peak {
                hist.redo(&mut doc).unwrap();
                assert_tree_invariants(&doc);
            }
            assert_eq!(snapshot_tree(&doc), peak_snap);
        }
    }

    #[test]
    fn change_field_kind_converts_and_restores_cell_override_literal_l08() {
        let (mut doc, ids) = build_demo_document();
        let r0 = doc.root_records[0];
        let mut hist = UndoHistory::new();
        let addr = CellAddress::new(r0, ids.ped_cliente);

        hist.apply(
            &mut doc,
            Operation::Data(DataOp::SetCellOverride {
                address: addr,
                override_val: CellOverride::Literal(Value::Text("42".into())),
            }),
            "set-ov",
        )
        .unwrap();

        hist.apply(
            &mut doc,
            Operation::Schema(SchemaOp::ChangeFieldKind {
                type_id: ids.root_type,
                field_id: ids.ped_cliente,
                new_kind: FieldKind::Scalar(ScalarKind::Number),
                default_year: 2026,
            }),
            "to-num",
        )
        .unwrap();

        assert_eq!(
            doc.cell_overrides.get(&addr),
            Some(&CellOverride::Literal(Value::Number(Decimal::from_i64(42))))
        );

        hist.undo(&mut doc).unwrap();
        assert_eq!(
            doc.cell_overrides.get(&addr),
            Some(&CellOverride::Literal(Value::Text("42".into())))
        );
    }

    #[test]
    fn compact_record_value_and_decimal_memory_layout_e01() {
        let dec_sz = std::mem::size_of::<Decimal>();
        let val_sz = std::mem::size_of::<Value>();
        let rec_sz = std::mem::size_of::<Record>();
        assert!(
            dec_sz <= 24,
            "Decimal deve ocupar <= 24 bytes (atual: {dec_sz})"
        );
        assert!(
            val_sz <= 32,
            "Value deve ocupar <= 32 bytes (atual: {val_sz})"
        );
        assert!(
            rec_sz <= 128,
            "Record deve ocupar <= 128 bytes (atual: {rec_sz})"
        );

        // Valida semântica de FieldMap (inserção, remoção, entry, igualdade independente de ordem e JSON serde).
        let f1 = FieldId::from_u128(1);
        let f2 = FieldId::from_u128(2);
        let f3 = FieldId::from_u128(3);
        let mut a: FieldMap<Vec<u32>> = FieldMap::with_capacity(2);
        assert!(a.is_empty());
        assert_eq!(a.insert(f1, vec![1, 2]), None);
        assert_eq!(a.insert(f2, vec![3]), None);
        assert_eq!(a.insert(f1, vec![10]), Some(vec![1, 2]));
        a.entry(f3).or_default().push(99);
        assert_eq!(a.get(&f3).map(Vec::as_slice), Some(&[99][..]));
        assert_eq!(a.remove(&f2), Some(vec![3]));
        assert!(!a.contains_key(&f2));

        let mut b: FieldMap<Vec<u32>> = FieldMap::new();
        b.insert(f3, vec![99]);
        b.insert(f1, vec![10]);
        assert_eq!(a, b);

        let json = serde_json::to_string(&a).unwrap();
        let back: FieldMap<Vec<u32>> = serde_json::from_str(&json).unwrap();
        assert_eq!(back, a);

        let dec = Decimal::parse_canonical("-123456789012345.6789").unwrap();
        let dec_json = serde_json::to_string(&dec).unwrap();
        let dec_back: Decimal = serde_json::from_str(&dec_json).unwrap();
        assert_eq!(dec_back, dec);
    }

    #[test]
    fn extended_font_format_and_conditional_rules_undo_redo() {
        let (mut doc, _ids) = build_demo_document();
        let mut hist = UndoHistory::new();
        let root_tid = doc.schema.root_type;
        let first_fid = doc.schema.types[&root_tid].fields[0].id;

        // Extended font formatting over/is_empty and JSON backward compatibility
        let old_json = r#"{"bold":true}"#;
        let parsed: Format = serde_json::from_str(old_json).unwrap();
        assert_eq!(parsed.bold, Some(true));
        assert_eq!(parsed.font_family, None);
        assert_eq!(parsed.underline, None);

        let col_fmt = Format {
            font_family: Some("DejaVu Sans".into()),
            font_size: Some(Format::font_size_from_pt(14.5)),
            underline: Some(UnderlineStyle::Double),
            strikethrough: Some(true),
            script: Some(TextScript::Superscript),
            ..Format::default()
        };
        assert!(!col_fmt.is_empty());
        assert_eq!(col_fmt.font_size_pt(), Some(14.5));

        let cell_fmt = Format {
            font_size: Some(Format::font_size_from_pt(18.0)),
            ..Format::default()
        };
        let merged = cell_fmt.over(&col_fmt);
        assert_eq!(merged.font_family.as_deref(), Some("DejaVu Sans"));
        assert_eq!(merged.font_size, Some(180));
        assert_eq!(merged.underline, Some(UnderlineStyle::Double));
        assert_eq!(merged.strikethrough, Some(true));
        assert_eq!(merged.script, Some(TextScript::Superscript));

        // Conditional formatting undo/redo and pruning on RemoveField
        let rule = ConditionalFormatRule::new(
            first_fid,
            ConditionalRuleKind::IconSet {
                style: IconSetStyle::TrafficLights3,
                thresholds: IconSetStyle::TrafficLights3.default_thresholds(),
                reverse_order: false,
                show_icon_only: false,
            },
        );
        hist.apply(
            &mut doc,
            Operation::Format(FormatOp::SetConditionalFormats {
                rules: vec![rule.clone()],
            }),
            "Add CF",
        )
        .unwrap();
        assert_eq!(doc.schema.conditional_formats.len(), 1);

        hist.undo(&mut doc).unwrap();
        assert!(doc.schema.conditional_formats.is_empty());
        hist.redo(&mut doc).unwrap();
        assert_eq!(doc.schema.conditional_formats, vec![rule.clone()]);

        hist.apply(
            &mut doc,
            Operation::Schema(SchemaOp::RemoveField {
                type_id: root_tid,
                field_id: first_fid,
            }),
            "Remove field",
        )
        .unwrap();
        assert!(doc.schema.conditional_formats.is_empty());
        hist.undo(&mut doc).unwrap();
        assert_eq!(doc.schema.conditional_formats, vec![rule]);
    }
}
