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

//! Motor de fórmulas hierárquicas para colunas calculadas, agregações e relacionamentos.
//!
//! Compila expressões localizadas (`PT-BR`/`EN`) para forma canônica com UUIDs (`@F`,
//! `@B`, `@C`), mantém DAG de dependências entre colunas e avalia sob demanda com
//! cache incremental e índice hash O(1) (`docs/07-formulas.md`).

pub mod ast;
pub mod catalog;
pub mod dag;
pub mod error;
pub mod eval;
pub mod lexer;
pub mod parser;
pub mod translate;
pub mod value;

pub use ast::{BinaryOp, CompiledExpr, FieldRef, FormulaLocale, Span, UnaryOp};
pub use catalog::{
    func_meta, lookup_func_by_name, FuncCategory, FuncId, FuncMeta, FUNCTION_CATALOG,
};
pub use dag::{extract_cross_sheet_deps_from_canonical, DependencyGraph, WorkbookDependencyGraph};
pub use error::FormulaError;
pub use eval::{
    compile_canonical_expr, AllRecordsScope, CrossSheetSnapshot, EvalCache, ExternalSheetData,
    VisibilityScope,
};
pub use lexer::SyntaxError;
pub use translate::{
    block_relation, canonical_to_display, canonical_to_display_in_workbook, compile_user_formula,
    compile_user_formula_in_workbook, completion_context, extract_formula_references,
    format_click_reference, format_cross_sheet_click_reference, infer_formula_kind_and_format,
    minimal_unique_block_display, remap_formula_field_id, BlockRelation, CompiledFormula,
    CompletionContext, CompletionItemKind, FormulaCompileError, HighlightedRef, SheetSchemaRef,
    WorkbookFormulaContext,
};
pub use value::{EvalValue, LookupKey};

#[cfg(test)]
mod tests {
    use super::*;
    use nestor_core::synthetic::{build_demo_document, build_order_schema};
    use nestor_core::{
        CellAddress, CellOverride, DataOp, Decimal, Document, FieldDef, FieldId, NumberFormat,
        Operation, RecordId, RecordSubtree, ScalarKind, Schema, SchemaOp, TypeDef, TypeId,
        UndoHistory, Value,
    };

    #[test]
    fn compile_translate_and_evaluate_nested_formulas() {
        let (mut doc, ids) = build_demo_document();
        let mut total_f = FieldDef::scalar("Total", ScalarKind::Number);
        let total_fid = total_f.id;
        let dag = DependencyGraph::from_schema(&doc.schema);
        let comp_total = compile_user_formula(
            "=[Qtde] * [Unitário]",
            ids.item_type,
            Some(total_fid),
            &doc.schema,
            &dag,
            FormulaLocale::PtBr,
        )
        .unwrap();
        total_f.formula = Some(comp_total.canonical.clone());
        doc.schema
            .type_def_mut(ids.item_type)
            .unwrap()
            .fields
            .push(total_f);

        // Formula no pai: SOMA(Itens[Total]) e CONTAR(Itens).
        let mut ped_total_f = FieldDef::scalar("Total Pedido", ScalarKind::Number);
        let ped_total_fid = ped_total_f.id;
        let dag = DependencyGraph::from_schema(&doc.schema);
        let comp_ped = compile_user_formula(
            "=SOMA(Itens[Total])",
            ids.root_type,
            Some(ped_total_fid),
            &doc.schema,
            &dag,
            FormulaLocale::PtBr,
        )
        .unwrap();
        ped_total_f.formula = Some(comp_ped.canonical.clone());
        doc.schema
            .type_def_mut(ids.root_type)
            .unwrap()
            .fields
            .push(ped_total_f);

        // Formula no filho referenciando ancestral: =Pedido[Cliente]
        let mut lote_cli_f = FieldDef::scalar("Cliente Pedido", ScalarKind::Text);
        let lote_cli_fid = lote_cli_f.id;
        let dag = DependencyGraph::from_schema(&doc.schema);
        let comp_lote = compile_user_formula(
            "=Pedido[Cliente]",
            ids.lote_type,
            Some(lote_cli_fid),
            &doc.schema,
            &dag,
            FormulaLocale::PtBr,
        )
        .unwrap();
        lote_cli_f.formula = Some(comp_lote.canonical);
        doc.schema
            .type_def_mut(ids.lote_type)
            .unwrap()
            .fields
            .push(lote_cli_f);

        // Tradução EN <-> PT-BR
        assert_eq!(
            canonical_to_display(
                &comp_ped.canonical,
                ids.root_type,
                &doc.schema,
                FormulaLocale::En
            ),
            "=SUM(Itens[Total])"
        );

        let cache = EvalCache::new(&doc);
        let scope = AllRecordsScope;
        let r0 = doc.root_records[0];
        let val = cache.eval_cell(&doc, &scope, CellAddress::new(r0, ped_total_fid), false);
        // Pedido 501 itens: 3*240 + 5*150 + 2*50 = 720 + 750 + 100 = 1570
        assert_eq!(val, EvalValue::Number(Decimal::from_i64(1570)));

        // Lote do primeiro item do pedido 501 deve herdar "Alfa Ltda".
        let item0 = doc.record(r0).unwrap().children(ids.ped_itens)[0];
        let lote0 = doc.record(item0).unwrap().children(ids.item_lotes)[0];
        let cli_val = cache.eval_cell(&doc, &scope, CellAddress::new(lote0, lote_cli_fid), false);
        assert_eq!(cli_val, EvalValue::Text("Alfa Ltda".into()));

        // Edição incremental em Qtde recalcula pai: 4*240 + 750 + 100 = 1810.
        let mut hist = UndoHistory::new();
        let inv = hist
            .apply(
                &mut doc,
                Operation::Data(DataOp::SetCellValue {
                    address: CellAddress::new(item0, ids.item_qtde),
                    value: Value::Number(Decimal::from_i64(4)),
                }),
                "Edit",
            )
            .unwrap();
        let affected = cache.invalidate_on_change(&doc, &inv);
        assert!(affected.contains(&total_fid));
        assert!(affected.contains(&ped_total_fid));
        let updated = cache.eval_cell(&doc, &scope, CellAddress::new(r0, ped_total_fid), false);
        assert_eq!(updated, EvalValue::Number(Decimal::from_i64(1810)));

        // Exceção literal na célula item0/total_fid prevalece e propaga para o pai: 100 + 750 + 100 = 950.
        let inv2 = hist
            .apply(
                &mut doc,
                Operation::Data(DataOp::SetCellOverride {
                    address: CellAddress::new(item0, total_fid),
                    override_val: CellOverride::Literal(Value::Number(Decimal::from_i64(100))),
                }),
                "Override",
            )
            .unwrap();
        cache.invalidate_on_change(&doc, &inv2);
        let updated2 = cache.eval_cell(&doc, &scope, CellAddress::new(r0, ped_total_fid), false);
        assert_eq!(updated2, EvalValue::Number(Decimal::from_i64(950)));
    }

    #[test]
    fn cycle_detection_and_ref_on_deleted_field() {
        let (mut doc, ids) = build_demo_document();
        let f_a = FieldDef::scalar("A", ScalarKind::Number);
        let fid_a = f_a.id;
        let mut f_b = FieldDef::scalar("B", ScalarKind::Number);
        let fid_b = f_b.id;
        doc.schema
            .type_def_mut(ids.item_type)
            .unwrap()
            .fields
            .push(f_a);
        f_b.formula = Some(format!("=@F({}) + 1", fid_a.0));
        doc.schema
            .type_def_mut(ids.item_type)
            .unwrap()
            .fields
            .push(f_b);

        let dag = DependencyGraph::from_schema(&doc.schema);
        let err = compile_user_formula(
            "=[B] + 1",
            ids.item_type,
            Some(fid_a),
            &doc.schema,
            &dag,
            FormulaLocale::PtBr,
        )
        .unwrap_err();
        assert_eq!(err.code, Some(FormulaError::Cycle));

        // Remover coluna A faz coluna B exibir e avaliar `#REF!`.
        let mut hist = UndoHistory::new();
        hist.apply(
            &mut doc,
            Operation::Schema(SchemaOp::RemoveField {
                type_id: ids.item_type,
                field_id: fid_a,
            }),
            "Remove A",
        )
        .unwrap();
        let cache = EvalCache::new(&doc);
        let r0 = doc.root_records[0];
        let item0 = doc.record(r0).unwrap().children(ids.ped_itens)[0];
        assert_eq!(
            cache.eval_cell(
                &doc,
                &AllRecordsScope,
                CellAddress::new(item0, fid_b),
                false
            ),
            EvalValue::Error(FormulaError::Ref)
        );
        let b_canon = doc
            .schema
            .find_field(fid_b)
            .unwrap()
            .1
            .formula
            .as_ref()
            .unwrap();
        assert_eq!(
            canonical_to_display(b_canon, ids.item_type, &doc.schema, FormulaLocale::PtBr),
            "=#REF! + 1"
        );
    }

    #[test]
    fn conditional_text_date_math_stats_positional_and_strict_types() {
        let (mut doc, ids) = build_demo_document();
        let mut cat_f = FieldDef::scalar("SomaMouse", ScalarKind::Number);
        let cat_fid = cat_f.id;
        let dag = DependencyGraph::from_schema(&doc.schema);
        cat_f.formula = Some(
            compile_user_formula(
                "=SOMASE(Itens[Qtde]; Itens[Produto]; \"Mouse*\")",
                ids.root_type,
                Some(cat_fid),
                &doc.schema,
                &dag,
                FormulaLocale::PtBr,
            )
            .unwrap()
            .canonical,
        );
        doc.schema
            .type_def_mut(ids.root_type)
            .unwrap()
            .fields
            .push(cat_f);

        let mut pos_f = FieldDef::scalar("Acum", ScalarKind::Number);
        let pos_fid = pos_f.id;
        pos_f.formula = Some(
            compile_user_formula(
                "=ACUMULADO([Qtde])",
                ids.item_type,
                Some(pos_fid),
                &doc.schema,
                &DependencyGraph::from_schema(&doc.schema),
                FormulaLocale::PtBr,
            )
            .unwrap()
            .canonical,
        );
        doc.schema
            .type_def_mut(ids.item_type)
            .unwrap()
            .fields
            .push(pos_f);

        // Sem conversão silenciosa texto -> número (F29).
        let mut bad_f = FieldDef::scalar("BadType", ScalarKind::Number);
        let bad_fid = bad_f.id;
        bad_f.formula = Some(
            compile_user_formula(
                "=\"10\" + 5",
                ids.root_type,
                Some(bad_fid),
                &doc.schema,
                &DependencyGraph::from_schema(&doc.schema),
                FormulaLocale::PtBr,
            )
            .unwrap()
            .canonical,
        );
        doc.schema
            .type_def_mut(ids.root_type)
            .unwrap()
            .fields
            .push(bad_f);

        let cache = EvalCache::new(&doc);
        let r0 = doc.root_records[0];
        assert_eq!(
            cache.eval_cell(&doc, &AllRecordsScope, CellAddress::new(r0, cat_fid), false),
            EvalValue::Number(Decimal::from_i64(5))
        );
        assert_eq!(
            cache.eval_cell(&doc, &AllRecordsScope, CellAddress::new(r0, bad_fid), false),
            EvalValue::Error(FormulaError::Type)
        );
        let item2 = doc.record(r0).unwrap().children(ids.ped_itens)[2];
        assert_eq!(
            cache.eval_cell(
                &doc,
                &AllRecordsScope,
                CellAddress::new(item2, pos_fid),
                false
            ),
            EvalValue::Number(Decimal::from_i64(10)) // 3 + 5 + 2
        );
    }

    #[test]
    fn unrelated_block_requires_all_and_lookup_scales_to_100k() {
        let mut cat_prod = FieldDef::scalar("Produto", ScalarKind::Text);
        cat_prod.id = FieldId::from_u128(9001);
        let mut cat_preco = FieldDef::scalar("Preço", ScalarKind::Number);
        cat_preco.id = FieldId::from_u128(9002);
        cat_preco.format.number_format = Some(NumberFormat::currency("R$", 2));
        let mut cat_type = TypeDef::new("Catálogo", vec![cat_prod.clone(), cat_preco.clone()]);
        cat_type.id = TypeId::from_u128(9000);

        let (mut schema, ids) = build_order_schema();
        let cat_list = FieldDef::list("Catálogo", cat_type.id);
        schema.types.insert(cat_type.id, cat_type);
        schema
            .type_def_mut(ids.root_type)
            .unwrap()
            .fields
            .push(cat_list);

        // Referenciar Catálogo a partir de Itens sem TUDO deve falhar (F08).
        let dag = DependencyGraph::from_schema(&schema);
        let err = compile_user_formula(
            "=Catálogo[Preço]",
            ids.item_type,
            None,
            &schema,
            &dag,
            FormulaLocale::PtBr,
        )
        .unwrap_err();
        assert_eq!(err.code, Some(FormulaError::Ref));

        // Com TUDO(...) e BUSCAR deve compilar e sugerir formato Moeda (F36).
        let comp = compile_user_formula(
            "=BUSCAR([Produto]; TUDO(Catálogo[Produto]); TUDO(Catálogo[Preço]))",
            ids.item_type,
            None,
            &schema,
            &dag,
            FormulaLocale::PtBr,
        )
        .unwrap();
        let (sk, fmt) = infer_formula_kind_and_format(&comp.expr, ids.item_type, &schema);
        assert_eq!(sk, ScalarKind::Number);
        assert!(matches!(
            fmt.and_then(|f| f.number_format),
            Some(NumberFormat::Currency { .. })
        ));

        // Benchmark de escala 100.000 raízes com BUSCAR + índice hash O(1).
        let mut big_root = FieldDef::scalar("Chave", ScalarKind::Text);
        big_root.id = FieldId::from_u128(8001);
        let mut big_lookup = FieldDef::scalar("Valor", ScalarKind::Number);
        big_lookup.id = FieldId::from_u128(8002);
        let mut big_root_type = TypeDef::new("Pedidos", vec![big_root.clone(), big_lookup.clone()]);
        big_root_type.id = TypeId::from_u128(8000);

        let mut big_schema = Schema::new_empty_with_root_name("Pedidos");
        big_schema.root_type = big_root_type.id;
        big_schema.types.clear();
        let mut big_cat_k = FieldDef::scalar("Chave", ScalarKind::Text);
        big_cat_k.id = FieldId::from_u128(8011);
        let mut big_cat_v = FieldDef::scalar("Preco", ScalarKind::Number);
        big_cat_v.id = FieldId::from_u128(8012);
        let mut big_cat_type = TypeDef::new("Catálogo", vec![big_cat_k.clone(), big_cat_v.clone()]);
        let big_cat_tid = TypeId::from_u128(8010);
        big_cat_type.id = big_cat_tid;
        let big_cat_list = FieldDef::list("Catálogo", big_cat_tid);
        big_root_type.fields.push(big_cat_list);
        big_schema.types.insert(big_root_type.id, big_root_type);
        big_schema.types.insert(big_cat_tid, big_cat_type);

        let big_dag = DependencyGraph::from_schema(&big_schema);
        let comp_big = compile_user_formula(
            "=BUSCAR([Chave]; TUDO(Catálogo[Chave]); TUDO(Catálogo[Preco]))",
            big_schema.root_type,
            Some(big_lookup.id),
            &big_schema,
            &big_dag,
            FormulaLocale::PtBr,
        )
        .unwrap();
        big_schema
            .type_def_mut(big_schema.root_type)
            .unwrap()
            .field_mut(big_lookup.id)
            .unwrap()
            .formula = Some(comp_big.canonical);

        let mut big_doc = Document::from_parts("100k", big_schema);
        let mut cat_subs = Vec::new();
        for c in 0..1000i64 {
            let mut sub = RecordSubtree::new_empty(RecordId::new(), big_cat_tid);
            sub.scalar_values
                .insert(big_cat_k.id, Value::Text(format!("P-{c}")));
            sub.scalar_values
                .insert(big_cat_v.id, Value::Number(Decimal::from_i64(c * 10)));
            cat_subs.push(sub);
        }
        for i in 0..100_000usize {
            let mut sub = RecordSubtree::new_empty(RecordId::new(), big_doc.schema.root_type);
            sub.scalar_values
                .insert(big_root.id, Value::Text(format!("P-{}", i % 1000)));
            if i == 0 {
                sub.children.insert(
                    big_doc
                        .schema
                        .type_def(big_doc.schema.root_type)
                        .unwrap()
                        .fields[2]
                        .id,
                    cat_subs.clone(),
                );
            }
            big_doc.insert_subtree_at(None, i, sub);
        }
        let cache = EvalCache::new(&big_doc);
        let t0 = std::time::Instant::now();
        for &rid in big_doc.root_records.iter().take(5_000) {
            let v = cache.eval_cell(
                &big_doc,
                &AllRecordsScope,
                CellAddress::new(rid, big_lookup.id),
                false,
            );
            assert!(matches!(v, EvalValue::Number(_)));
        }
        assert!(t0.elapsed().as_secs_f32() < 3.0);
    }

    #[test]
    fn text_date_math_and_statistics_functions() {
        let (mut doc, ids) = build_demo_document();
        let formulas: Vec<(&str, &str, EvalValue)> = vec![
            (
                "Txt1",
                "=CONCATENAR(MAIÚSCULA(ESQUERDA(ARRUMAR(\"  alfa  beta  \"); 4)); \"-\"; DIREITA(\"12345\"; 2); \"-\"; EXT.TEXTO(\"abcdef\"; 2; 3))",
                EvalValue::Text("ALFA-45-bcd".into()),
            ),
            (
                "TxtFmt",
                "=TEXTO(1234,5; \"#.##0,00\")",
                EvalValue::Text("1.234,50".into()),
            ),
            (
                "DtDiff",
                "=DIAS(DATAM(DATA(2026; 1; 31); 1); DATA(2026; 1; 31))",
                EvalValue::Number(Decimal::from_i64(28)),
            ),
            (
                "DtParts",
                "=ANO([Data]) * 10000 + MÊS([Data]) * 100 + DIA([Data])",
                EvalValue::Number(Decimal::from_i64(20261110)),
            ),
            (
                "Math1",
                "=ARRED(RAIZ(POTÊNCIA(3; 2) + POTÊNCIA(4; 2)) + 50% + MOD(7; 4); 2)",
                EvalValue::Number(Decimal::parse_canonical("8.5").unwrap()),
            ),
            (
                "Stats1",
                "=MEDIANA(10; 20; 30; 40) + MODO(2; 2; 3) + PERCENTIL(Itens[Qtde]; 0,5)",
                EvalValue::Number(Decimal::from_i64(30)), // 25 + 2 + 3
            ),
            (
                "Stdev1",
                "=ARRED(DESVPAD(2; 4; 4; 4; 5; 5; 7; 9); 2)",
                EvalValue::Number(Decimal::parse_canonical("2.14").unwrap()),
            ),
        ];

        let mut field_ids = Vec::new();
        for (name, raw, expected) in formulas {
            let mut f = FieldDef::scalar(name, ScalarKind::Text);
            let fid = f.id;
            let comp = compile_user_formula(
                raw,
                ids.root_type,
                Some(fid),
                &doc.schema,
                &DependencyGraph::from_schema(&doc.schema),
                FormulaLocale::PtBr,
            )
            .unwrap();
            f.formula = Some(comp.canonical);
            doc.schema
                .type_def_mut(ids.root_type)
                .unwrap()
                .fields
                .push(f);
            field_ids.push((name, fid, expected));
        }

        let cache = EvalCache::new(&doc);
        let r0 = doc.root_records[0];
        for (name, fid, expected) in field_ids {
            let got = cache.eval_cell(&doc, &AllRecordsScope, CellAddress::new(r0, fid), false);
            assert_eq!(got, expected, "mismatch in {name}");
        }
    }

    #[test]
    fn same_parent_sums_only_sibling_branch_records_under_shared_parent() {
        // Hierarquia: Raiz -> pa -> { fc, fd }
        let pa_tid = TypeId::from_u128(101);
        let fc_tid = TypeId::from_u128(102);
        let fd_tid = TypeId::from_u128(103);

        let mut fc_val_f = FieldDef::scalar("Valor", ScalarKind::Number);
        fc_val_f.id = FieldId::from_u128(201);
        let mut fc_sum_fd_f = FieldDef::scalar("SomaFd", ScalarKind::Number);
        fc_sum_fd_f.id = FieldId::from_u128(202);
        let mut fc_sum_all_f = FieldDef::scalar("SomaFdTudo", ScalarKind::Number);
        fc_sum_all_f.id = FieldId::from_u128(203);
        let mut fc_sum_sibs_f = FieldDef::scalar("SomaIrmaosFc", ScalarKind::Number);
        fc_sum_sibs_f.id = FieldId::from_u128(204);

        let mut fd_val_f = FieldDef::scalar("Valor", ScalarKind::Number);
        fd_val_f.id = FieldId::from_u128(301);

        let fc_td = TypeDef {
            id: fc_tid,
            name: "fc".to_string(),
            fields: vec![
                fc_val_f.clone(),
                fc_sum_fd_f.clone(),
                fc_sum_all_f.clone(),
                fc_sum_sibs_f.clone(),
            ],
        };
        let fd_td = TypeDef {
            id: fd_tid,
            name: "fd".to_string(),
            fields: vec![fd_val_f.clone()],
        };

        let mut pa_fc_list = FieldDef::list("fc", fc_tid);
        pa_fc_list.id = FieldId::from_u128(401);
        let mut pa_fd_list = FieldDef::list("fd", fd_tid);
        pa_fd_list.id = FieldId::from_u128(402);
        let pa_name_f = FieldDef::scalar("Nome", ScalarKind::Text);
        let pa_td = TypeDef {
            id: pa_tid,
            name: "pa".to_string(),
            fields: vec![pa_name_f.clone(), pa_fc_list.clone(), pa_fd_list.clone()],
        };

        let mut schema = Schema::new_empty_with_root_name("Raiz");
        let root_tid = schema.root_type;
        let pa_list = FieldDef::list("pa", pa_tid);
        let pa_list_fid = pa_list.id;
        schema.type_def_mut(root_tid).unwrap().fields.push(pa_list);
        schema.types.insert(pa_tid, pa_td);
        schema.types.insert(fc_tid, fc_td);
        schema.types.insert(fd_tid, fd_td);

        assert_eq!(
            schema.lowest_common_ancestor_type(fc_tid, fd_tid),
            Some(pa_tid)
        );

        // Sem wrapper, referenciar fd a partir de fc falha sugerindo TUDO.PAI (e não TUDO).
        let dag = DependencyGraph::from_schema(&schema);
        let err_pt = compile_user_formula(
            "=SOMA(fd[Valor])",
            fc_tid,
            Some(fc_sum_fd_f.id),
            &schema,
            &dag,
            FormulaLocale::PtBr,
        )
        .unwrap_err();
        assert_eq!(err_pt.code, Some(FormulaError::Ref));
        assert!(err_pt.message.contains("TUDO.PAI(fd[Valor])"));
        assert!(!err_pt.message.contains("TUDO(fd[Valor])"));

        let err_en = compile_user_formula(
            "=SUM(fd[Valor])",
            fc_tid,
            Some(fc_sum_fd_f.id),
            &schema,
            &dag,
            FormulaLocale::En,
        )
        .unwrap_err();
        assert_eq!(err_en.code, Some(FormulaError::Ref));
        assert!(err_en.message.contains("ALL_PARENT(fd[Valor])"));
        assert!(!err_en.message.contains("ALL(fd[Valor])"));

        // Clique em cabeçalho de bloco irmão sugere TUDO.PAI / ALL_PARENT.
        assert_eq!(
            format_click_reference(fc_tid, fd_tid, fd_val_f.id, &schema, FormulaLocale::PtBr),
            Some("TUDO.PAI(fd[Valor])".to_string())
        );
        assert_eq!(
            format_click_reference(fc_tid, fd_tid, fd_val_f.id, &schema, FormulaLocale::En),
            Some("ALL_PARENT(fd[Valor])".to_string())
        );

        // Compila =SOMA(TUDO.PAI(fd[Valor])) e aliases.
        let comp_same_parent = compile_user_formula(
            "=SOMA(TUDO.PAI(fd[Valor]))",
            fc_tid,
            Some(fc_sum_fd_f.id),
            &schema,
            &dag,
            FormulaLocale::PtBr,
        )
        .unwrap();
        assert_eq!(
            comp_same_parent.canonical,
            format!("=SUM(ALL_PARENT(@B({}, {})))", fd_tid.0, fd_val_f.id.0)
        );
        assert_eq!(
            canonical_to_display(
                &comp_same_parent.canonical,
                fc_tid,
                &schema,
                FormulaLocale::PtBr
            ),
            "=SOMA(TUDO.PAI(fd[Valor]))"
        );
        assert_eq!(
            canonical_to_display(
                &comp_same_parent.canonical,
                fc_tid,
                &schema,
                FormulaLocale::En
            ),
            "=SUM(ALL_PARENT(fd[Valor]))"
        );

        let comp_alias_pt = compile_user_formula(
            "=SOMA(MESMO.PAI(fd[Valor]))",
            fc_tid,
            Some(fc_sum_fd_f.id),
            &schema,
            &dag,
            FormulaLocale::PtBr,
        )
        .unwrap();
        assert_eq!(comp_alias_pt.canonical, comp_same_parent.canonical);

        let comp_alias_en = compile_user_formula(
            "=SUM(SAME.PARENT(fd[Valor]))",
            fc_tid,
            Some(fc_sum_fd_f.id),
            &schema,
            &dag,
            FormulaLocale::En,
        )
        .unwrap();
        assert_eq!(comp_alias_en.canonical, comp_same_parent.canonical);

        let comp_all = compile_user_formula(
            "=SOMA(TUDO(fd[Valor]))",
            fc_tid,
            Some(fc_sum_all_f.id),
            &schema,
            &dag,
            FormulaLocale::PtBr,
        )
        .unwrap();

        let comp_sibs = compile_user_formula(
            "=SOMA(TUDO.PAI([Valor]))",
            fc_tid,
            Some(fc_sum_sibs_f.id),
            &schema,
            &dag,
            FormulaLocale::PtBr,
        )
        .unwrap();

        schema
            .type_def_mut(fc_tid)
            .unwrap()
            .field_mut(fc_sum_fd_f.id)
            .unwrap()
            .formula = Some(comp_same_parent.canonical);
        schema
            .type_def_mut(fc_tid)
            .unwrap()
            .field_mut(fc_sum_all_f.id)
            .unwrap()
            .formula = Some(comp_all.canonical);
        schema
            .type_def_mut(fc_tid)
            .unwrap()
            .field_mut(fc_sum_sibs_f.id)
            .unwrap()
            .formula = Some(comp_sibs.canonical);

        let mut doc = Document::from_parts("SameParentTest", schema);

        let make_fc = |v: i64| {
            let mut r = RecordSubtree::new_empty(RecordId::new(), fc_tid);
            r.scalar_values
                .insert(fc_val_f.id, Value::Number(Decimal::from_i64(v)));
            r
        };
        let make_fd = |v: i64| {
            let mut r = RecordSubtree::new_empty(RecordId::new(), fd_tid);
            r.scalar_values
                .insert(fd_val_f.id, Value::Number(Decimal::from_i64(v)));
            r
        };

        // Dois registros em pa sob a raiz 0, e um terceiro pa sob a raiz 1:
        // pa1: fc=[1, 2], fd=[10, 20] -> soma fd = 30, soma fc irmãos = 3
        // pa2: fc=[5],    fd=[100]    -> soma fd = 100, soma fc irmãos = 5
        // pa3 (outra raiz): fc=[9], fd=[200] -> soma fd = 200, soma fc irmãos = 9
        let fc1a = make_fc(1);
        let fc1a_id = fc1a.id;
        let fc1b = make_fc(2);
        let fc1b_id = fc1b.id;
        let fd1a = make_fd(10);
        let fd1a_id = fd1a.id;
        let fd1b = make_fd(20);
        let mut pa1 = RecordSubtree::new_empty(RecordId::new(), pa_tid);
        let pa1_id = pa1.id;
        pa1.children.insert(pa_fc_list.id, vec![fc1a, fc1b]);
        pa1.children.insert(pa_fd_list.id, vec![fd1a, fd1b]);

        let fc2a = make_fc(5);
        let fc2a_id = fc2a.id;
        let fd2a = make_fd(100);
        let mut pa2 = RecordSubtree::new_empty(RecordId::new(), pa_tid);
        pa2.children.insert(pa_fc_list.id, vec![fc2a]);
        pa2.children.insert(pa_fd_list.id, vec![fd2a]);

        let mut root1 = RecordSubtree::new_empty(RecordId::new(), root_tid);
        root1.children.insert(pa_list_fid, vec![pa1, pa2]);
        doc.insert_subtree_at(None, 0, root1);

        let fc3a = make_fc(9);
        let fc3a_id = fc3a.id;
        let fd3a = make_fd(200);
        let mut pa3 = RecordSubtree::new_empty(RecordId::new(), pa_tid);
        pa3.children.insert(pa_fc_list.id, vec![fc3a]);
        pa3.children.insert(pa_fd_list.id, vec![fd3a]);

        let mut root2 = RecordSubtree::new_empty(RecordId::new(), root_tid);
        root2.children.insert(pa_list_fid, vec![pa3]);
        doc.insert_subtree_at(None, 1, root2);

        let cache = EvalCache::new(&doc);
        let scope = AllRecordsScope;

        assert_eq!(
            cache.eval_cell(
                &doc,
                &scope,
                CellAddress::new(fc1a_id, fc_sum_fd_f.id),
                false
            ),
            EvalValue::Number(Decimal::from_i64(30))
        );
        assert_eq!(
            cache.eval_cell(
                &doc,
                &scope,
                CellAddress::new(fc1b_id, fc_sum_fd_f.id),
                false
            ),
            EvalValue::Number(Decimal::from_i64(30))
        );
        assert_eq!(
            cache.eval_cell(
                &doc,
                &scope,
                CellAddress::new(fc2a_id, fc_sum_fd_f.id),
                false
            ),
            EvalValue::Number(Decimal::from_i64(100))
        );
        assert_eq!(
            cache.eval_cell(
                &doc,
                &scope,
                CellAddress::new(fc3a_id, fc_sum_fd_f.id),
                false
            ),
            EvalValue::Number(Decimal::from_i64(200))
        );

        // TUDO soma o documento inteiro (10 + 20 + 100 + 200 = 330).
        assert_eq!(
            cache.eval_cell(
                &doc,
                &scope,
                CellAddress::new(fc1a_id, fc_sum_all_f.id),
                false
            ),
            EvalValue::Number(Decimal::from_i64(330))
        );
        // TUDO.PAI([Valor]) dentro de fc soma apenas irmãos de fc no mesmo pa.
        assert_eq!(
            cache.eval_cell(
                &doc,
                &scope,
                CellAddress::new(fc1a_id, fc_sum_sibs_f.id),
                false
            ),
            EvalValue::Number(Decimal::from_i64(3))
        );
        assert_eq!(
            cache.eval_cell(
                &doc,
                &scope,
                CellAddress::new(fc2a_id, fc_sum_sibs_f.id),
                false
            ),
            EvalValue::Number(Decimal::from_i64(5))
        );

        // Edição de célula em fd1a invalida e atualiza pa1 sem afetar pa2.
        let mut hist = UndoHistory::new();
        let inv_edit = hist
            .apply(
                &mut doc,
                Operation::Data(DataOp::SetCellValue {
                    address: CellAddress::new(fd1a_id, fd_val_f.id),
                    value: Value::Number(Decimal::from_i64(15)),
                }),
                "Editar fd1a",
            )
            .unwrap();
        let affected_edit = cache.invalidate_on_change(&doc, &inv_edit);
        assert!(affected_edit.contains(&fc_sum_fd_f.id));
        assert_eq!(
            cache.eval_cell(
                &doc,
                &scope,
                CellAddress::new(fc1a_id, fc_sum_fd_f.id),
                false
            ),
            EvalValue::Number(Decimal::from_i64(35))
        );
        assert_eq!(
            cache.eval_cell(
                &doc,
                &scope,
                CellAddress::new(fc2a_id, fc_sum_fd_f.id),
                false
            ),
            EvalValue::Number(Decimal::from_i64(100))
        );

        // Inserção de novo filho fd em pa1 atualiza a soma em fc1a.
        let fd1c = make_fd(40);
        let fd1c_id = fd1c.id;
        let inv_ins = hist
            .apply(
                &mut doc,
                Operation::Data(DataOp::InsertChildRecord {
                    parent_id: pa1_id,
                    collection_field: pa_fd_list.id,
                    record: fd1c,
                    index: 2,
                }),
                "Inserir fd1c",
            )
            .unwrap();
        let affected_ins = cache.invalidate_on_change(&doc, &inv_ins);
        assert!(affected_ins.contains(&fc_sum_fd_f.id));
        assert_eq!(
            cache.eval_cell(
                &doc,
                &scope,
                CellAddress::new(fc1a_id, fc_sum_fd_f.id),
                false
            ),
            EvalValue::Number(Decimal::from_i64(75))
        );

        // Exclusão do filho fd1c restaura a soma em fc1a.
        let inv_del = hist
            .apply(
                &mut doc,
                Operation::Data(DataOp::DeleteChildRecord {
                    parent_id: pa1_id,
                    collection_field: pa_fd_list.id,
                    record_id: fd1c_id,
                }),
                "Excluir fd1c",
            )
            .unwrap();
        let affected_del = cache.invalidate_on_change(&doc, &inv_del);
        assert!(affected_del.contains(&fc_sum_fd_f.id));
        assert_eq!(
            cache.eval_cell(
                &doc,
                &scope,
                CellAddress::new(fc1a_id, fc_sum_fd_f.id),
                false
            ),
            EvalValue::Number(Decimal::from_i64(35))
        );
    }

    #[test]
    fn all_catalog_functions_have_complete_i18n_entries() {
        use std::collections::{HashMap, HashSet};

        let catalog_keys: HashSet<&str> = FUNCTION_CATALOG.iter().map(|m| m.canonical).collect();
        assert_eq!(catalog_keys.len(), FUNCTION_CATALOG.len());

        let mut seen_names: HashMap<String, FuncId> = HashMap::new();
        for &loc in nestor_i18n::Locale::all() {
            let funcs = &loc.strings().formulas.functions;
            assert_eq!(
                funcs.len(),
                FUNCTION_CATALOG.len(),
                "divergência na contagem de funções em '{}'",
                loc.code()
            );
            for meta in FUNCTION_CATALOG {
                let entry = funcs.get(meta.canonical).unwrap_or_else(|| {
                    panic!("função '{}' ausente em '{}'", meta.canonical, loc.code())
                });
                assert!(!entry.name.trim().is_empty());
                assert!(!entry.description.trim().is_empty());
                assert!(!entry.example.trim().is_empty());

                for token in std::iter::once(meta.canonical)
                    .chain(std::iter::once(entry.name.as_str()))
                    .chain(entry.aliases.iter().map(String::as_str))
                {
                    let norm = token.trim().to_uppercase();
                    if let Some(&prev_id) = seen_names.get(&norm) {
                        assert_eq!(
                            prev_id, meta.id,
                            "colisão de nome/alias '{norm}' entre funções distintas"
                        );
                    } else {
                        seen_names.insert(norm, meta.id);
                    }
                    let found = lookup_func_by_name(token)
                        .unwrap_or_else(|| panic!("lookup_func_by_name falhou para '{token}'"));
                    assert_eq!(found.id, meta.id);
                }
            }
        }
    }

    #[test]
    fn es_fr_zh_cn_formula_compile_and_display_roundtrip() {
        let mut schema = Schema::new_empty_with_root_name("Pedido");
        let root_tid = schema.root_type;
        let qty_f = FieldDef::scalar("Qty", ScalarKind::Number);
        let total_f = FieldDef::scalar("Total", ScalarKind::Number);
        let total_fid = total_f.id;
        schema.type_def_mut(root_tid).unwrap().fields.push(qty_f);
        schema.type_def_mut(root_tid).unwrap().fields.push(total_f);
        let dag = DependencyGraph::from_schema(&schema);

        // Español: decimales con ',', argumentos con ';', NO(...) como función
        let c_es = compile_user_formula(
            "=SI(NO(ESBLANCO([Qty])); REDONDEAR([Qty] * 1,5; 2); 0)",
            root_tid,
            Some(total_fid),
            &schema,
            &dag,
            FormulaLocale::Es,
        )
        .unwrap();
        assert_eq!(
            canonical_to_display(&c_es.canonical, root_tid, &schema, FormulaLocale::Es),
            "=SI(NO(ESBLANCO([Qty])); REDONDEAR([Qty] * 1,5; 2); 0)"
        );
        // Mesmo canônico exibido em Francês
        assert_eq!(
            canonical_to_display(&c_es.canonical, root_tid, &schema, FormulaLocale::Fr),
            "=SI(NON(ESTVIDE([Qty])); ARRONDI([Qty] * 1,5; 2); 0)"
        );
        // Mesmo canônico exibido em Chinês Simplificado (padrão Excel zh-CN: nomes EN, '.' e ',')
        assert_eq!(
            canonical_to_display(&c_es.canonical, root_tid, &schema, FormulaLocale::ZhCn),
            "=IF(NOT(ISBLANK([Qty])), ROUND([Qty] * 1.5, 2), 0)"
        );
    }

    #[test]
    fn exact_decimal_rounding_mod_and_extreme_date_errors_i03() {
        let mut doc = Document::new_empty("DecimalTest");
        let root_tid = doc.schema.root_type;
        let out_f = FieldDef::scalar("Out", ScalarKind::Number);
        let out_fid = out_f.id;
        doc.schema
            .type_def_mut(root_tid)
            .unwrap()
            .fields
            .push(out_f);
        let rid = RecordId::new();
        doc.insert_subtree_at(None, 0, RecordSubtree::new_empty(rid, root_tid));

        let eval_one = |doc: &mut Document, formula: &str| {
            let dag = DependencyGraph::from_schema(&doc.schema);
            let compiled = compile_user_formula(
                formula,
                root_tid,
                Some(out_fid),
                &doc.schema,
                &dag,
                FormulaLocale::PtBr,
            )
            .unwrap();
            doc.cell_overrides.insert(
                CellAddress::new(rid, out_fid),
                nestor_core::CellOverride::Formula(compiled.canonical),
            );
            let cache = EvalCache::new(doc);
            let scope = AllRecordsScope;
            cache.eval_cell(doc, &scope, CellAddress::new(rid, out_fid), false)
        };

        assert_eq!(
            eval_one(&mut doc, "=ARREDONDAR.PARA.CIMA(0,14; 2)"),
            EvalValue::Number(Decimal::parse_canonical("0.14").unwrap())
        );
        assert_eq!(
            eval_one(&mut doc, "=ARREDONDAR.PARA.BAIXO(1,15; 2)"),
            EvalValue::Number(Decimal::parse_canonical("1.15").unwrap())
        );
        assert_eq!(
            eval_one(&mut doc, "=MOD(0,3; 0,1)"),
            EvalValue::Number(Decimal::ZERO)
        );
        assert_eq!(
            eval_one(&mut doc, "=DATA(1969;1;1) + 9223372036854775807"),
            EvalValue::Error(FormulaError::Num)
        );
    }

    #[test]
    fn cell_override_formula_updates_dag_dependents_and_locale_cache_i04() {
        use nestor_core::{CellOverride, DataOp, Operation, UndoHistory};

        let mut doc = Document::new_empty("OverrideDagTest");
        let root_tid = doc.schema.root_type;
        let in_f = FieldDef::scalar("Entrada", ScalarKind::Number);
        let in_fid = in_f.id;
        let a_f = FieldDef::scalar("A", ScalarKind::Number);
        let a_fid = a_f.id;
        let mut b_f = FieldDef::scalar("B", ScalarKind::Number);
        let b_fid = b_f.id;
        let mut c_f = FieldDef::scalar("C", ScalarKind::Text);
        let c_fid = c_f.id;

        {
            let td = doc.schema.type_def_mut(root_tid).unwrap();
            td.fields.push(in_f);
            td.fields.push(a_f);
            b_f.formula = Some(format!("=@F({}) + 10", a_fid.0));
            c_f.formula = Some(format!("=(@F({}) / 4) & \"\"", a_fid.0));
            td.fields.push(b_f);
            td.fields.push(c_f);
        }

        let mut sub = RecordSubtree::new_empty(RecordId::new(), root_tid);
        let r0 = sub.id;
        sub.scalar_values
            .insert(in_fid, Value::Number(Decimal::from_i64(5)));
        doc.insert_subtree_at(None, 0, sub);

        let mut hist = UndoHistory::new();
        let cache = EvalCache::new(&doc);
        let scope = AllRecordsScope;

        // Define fórmula por célula em (r0, A) = Entrada * 2
        let dag0 = cache.dag();
        let comp = compile_user_formula(
            "=[Entrada] * 2",
            root_tid,
            Some(a_fid),
            &doc.schema,
            &dag0,
            FormulaLocale::PtBr,
        )
        .unwrap();
        let inv1 = hist
            .apply(
                &mut doc,
                Operation::Data(DataOp::SetCellOverride {
                    address: CellAddress::new(r0, a_fid),
                    override_val: CellOverride::Formula(comp.canonical),
                }),
                "Override A",
            )
            .unwrap();
        cache.invalidate_on_change(&doc, &inv1);

        assert_eq!(
            cache.eval_cell(&doc, &scope, CellAddress::new(r0, a_fid), false),
            EvalValue::Number(Decimal::from_i64(10))
        );
        assert_eq!(
            cache.eval_cell(&doc, &scope, CellAddress::new(r0, b_fid), false),
            EvalValue::Number(Decimal::from_i64(20))
        );

        // Edita [Entrada] de 5 -> 25; tanto (r0, A) quanto (r0, B) precisam atualizar!
        let inv2 = hist
            .apply(
                &mut doc,
                Operation::Data(DataOp::SetCellValue {
                    address: CellAddress::new(r0, in_fid),
                    value: Value::Number(Decimal::from_i64(25)),
                }),
                "Editar Entrada",
            )
            .unwrap();
        cache.invalidate_on_change(&doc, &inv2);

        assert_eq!(
            cache.eval_cell(&doc, &scope, CellAddress::new(r0, a_fid), false),
            EvalValue::Number(Decimal::from_i64(50))
        );
        assert_eq!(
            cache.eval_cell(&doc, &scope, CellAddress::new(r0, b_fid), false),
            EvalValue::Number(Decimal::from_i64(60))
        );

        // Troca de idioma (is_en false -> true) invalida cache de valores formatados/concatenados
        assert_eq!(
            cache.eval_cell(&doc, &scope, CellAddress::new(r0, c_fid), false),
            EvalValue::Text("12,5".to_string())
        );
        assert_eq!(
            cache.eval_cell(&doc, &scope, CellAddress::new(r0, c_fid), true),
            EvalValue::Text("12.5".to_string())
        );
    }

    #[test]
    fn eval_cache_lookup_agg_running_sum_and_targeted_invalidation_d04() {
        use nestor_core::{DataOp, Operation, UndoHistory};

        let mut doc = Document::new_empty("PerfD04");
        let root_tid = doc.schema.root_type;

        let cat_f = FieldDef::scalar("Categoria", ScalarKind::Text);
        let cat_fid = cat_f.id;
        let val_f = FieldDef::scalar("Valor", ScalarKind::Number);
        let val_fid = val_f.id;
        let cnt_f = FieldDef::scalar("QtdCat", ScalarKind::Number);
        let cnt_fid = cnt_f.id;
        let sumif_f = FieldDef::scalar("SomaCat", ScalarKind::Number);
        let sumif_fid = sumif_f.id;
        let avgif_f = FieldDef::scalar("MediaCatExcel", ScalarKind::Number);
        let avgif_fid = avgif_f.id;
        let allsum_f = FieldDef::scalar("TotalGeral", ScalarKind::Number);
        let allsum_fid = allsum_f.id;
        let rownum_f = FieldDef::scalar("NumReg", ScalarKind::Number);
        let rownum_fid = rownum_f.id;
        let sibs_f = FieldDef::scalar("Irmaos", ScalarKind::Number);
        let sibs_fid = sibs_f.id;
        let runsum_f = FieldDef::scalar("Acumulado", ScalarKind::Number);
        let runsum_fid = runsum_f.id;
        let dbl_f = FieldDef::scalar("Dobro", ScalarKind::Number);
        let dbl_fid = dbl_f.id;

        {
            let td = doc.schema.type_def_mut(root_tid).unwrap();
            td.fields.push(cat_f);
            td.fields.push(val_f);
            td.fields.push(cnt_f);
            td.fields.push(sumif_f);
            td.fields.push(avgif_f);
            td.fields.push(allsum_f);
            td.fields.push(rownum_f);
            td.fields.push(sibs_f);
            td.fields.push(runsum_f);
            td.fields.push(dbl_f);
        }

        let root_name = doc.schema.type_def(root_tid).unwrap().name.clone();
        let dag0 = DependencyGraph::from_schema(&doc.schema);
        let f_cnt = format!("=CONT.SE(TUDO({root_name}[Categoria]); [Categoria])");
        let f_sumif =
            format!("=SOMASE(TUDO({root_name}[Valor]); TUDO({root_name}[Categoria]); [Categoria])");
        let f_avgif = format!(
            "=MÉDIASE(TUDO({root_name}[Categoria]); [Categoria]; TUDO({root_name}[Valor]))"
        );
        let f_allsum = format!("=SOMA(TUDO({root_name}[Valor]))");
        let formulas: Vec<(FieldId, &str)> = vec![
            (cnt_fid, &f_cnt),
            (sumif_fid, &f_sumif),
            (avgif_fid, &f_avgif),
            (allsum_fid, &f_allsum),
            (rownum_fid, "=NUM.REG()"),
            (sibs_fid, "=QTD.IRMÃOS()"),
            (runsum_fid, "=ACUMULADO([Valor])"),
            (dbl_fid, "=[Valor] * 2"),
        ];
        for (fid, src) in formulas {
            let comp = compile_user_formula(
                src,
                root_tid,
                Some(fid),
                &doc.schema,
                &dag0,
                FormulaLocale::PtBr,
            )
            .unwrap();
            doc.schema
                .type_def_mut(root_tid)
                .unwrap()
                .field_mut(fid)
                .unwrap()
                .formula = Some(comp.canonical);
        }

        let n = 1_500usize;
        for i in 0..n {
            let mut sub = RecordSubtree::new_empty(RecordId::new(), root_tid);
            let cat = if i % 3 == 0 { "A" } else { "B" };
            sub.scalar_values
                .insert(cat_fid, Value::Text(cat.to_string()));
            sub.scalar_values.insert(
                val_fid,
                Value::Number(Decimal::from_i64((i % 10 + 1) as i64)),
            );
            doc.insert_subtree_at(None, i, sub);
        }

        let mut hist = UndoHistory::new();
        let cache = EvalCache::new(&doc);
        let scope = AllRecordsScope;

        let r0 = doc.root_records[0]; // cat A (500 records)
        let r_mid = doc.root_records[749];
        let r_last = doc.root_records[n - 1];

        // Evaluate all rows on Acumulado, Dobro, NumReg, Irmaos, SumIf, CountIf, AverageIf, AllSum
        for &rid in &doc.root_records {
            let _ = cache.eval_cell(&doc, &scope, CellAddress::new(rid, dbl_fid), false);
            let _ = cache.eval_cell(&doc, &scope, CellAddress::new(rid, runsum_fid), false);
        }
        assert_eq!(
            cache.eval_cell(&doc, &scope, CellAddress::new(r0, cnt_fid), false),
            EvalValue::Number(Decimal::from_i64(500))
        );
        // 1500/10 = 150 cycles of (1..=10) = 150 * 55 = 8250
        assert_eq!(
            cache.eval_cell(&doc, &scope, CellAddress::new(r_last, allsum_fid), false),
            EvalValue::Number(Decimal::from_i64(8250))
        );
        assert_eq!(
            cache.eval_cell(&doc, &scope, CellAddress::new(r_last, runsum_fid), false),
            EvalValue::Number(Decimal::from_i64(8250))
        );
        assert_eq!(
            cache.eval_cell(&doc, &scope, CellAddress::new(r_mid, rownum_fid), false),
            EvalValue::Number(Decimal::from_i64(750))
        );
        assert_eq!(
            cache.eval_cell(&doc, &scope, CellAddress::new(r_mid, sibs_fid), false),
            EvalValue::Number(Decimal::from_i64(1500))
        );

        let r0_sum_before = cache.eval_cell(&doc, &scope, CellAddress::new(r0, sumif_fid), false);
        let r0_avg_before = cache.eval_cell(&doc, &scope, CellAddress::new(r0, avgif_fid), false);
        let EvalValue::Number(s0) = r0_sum_before else {
            panic!("esperado número em SOMASE: {r0_sum_before:?}");
        };
        let EvalValue::Number(a0) = r0_avg_before else {
            panic!("esperado número em MÉDIASE: {r0_avg_before:?}");
        };
        assert_eq!(s0.div_rounded(Decimal::from_i64(500), 12).unwrap(), a0);

        // Cache stats: all_agg_cache / running_sum_cache / sibling_positions ativos
        assert!(cache.has_cached_all_agg());
        assert!(cache.has_cached_running_sum());

        // Edição pontual em r0 invalida r0, AllSum e RunningSum, preservando Dobro dos outros 1499 registros
        let dbl_r_last_addr = CellAddress::new(r_last, dbl_fid);
        let dbl_before = cache.cached_value_count();
        let inv = hist
            .apply(
                &mut doc,
                Operation::Data(DataOp::SetCellValue {
                    address: CellAddress::new(r0, val_fid),
                    value: Value::Number(Decimal::from_i64(101)), // era 1 (+100)
                }),
                "Add 100",
            )
            .unwrap();
        cache.invalidate_on_change(&doc, &inv);

        assert!(cache.has_cached_value(&dbl_r_last_addr));
        assert!(dbl_before >= n);
        assert_eq!(
            cache.eval_cell(&doc, &scope, CellAddress::new(r_last, allsum_fid), false),
            EvalValue::Number(Decimal::from_i64(8350))
        );
        assert_eq!(
            cache.eval_cell(&doc, &scope, CellAddress::new(r_last, runsum_fid), false),
            EvalValue::Number(Decimal::from_i64(8350))
        );
        assert_eq!(
            cache.eval_cell(&doc, &scope, CellAddress::new(r0, sumif_fid), false),
            EvalValue::Number(s0.checked_add(Decimal::from_i64(100)).unwrap())
        );
    }

    #[test]
    fn extract_formula_references_matches_unicode_case_insensitively_l08() {
        let mut schema = nestor_core::Schema::new_empty_with_root_name("Pedido");
        let root_tid = schema.root_type;
        let area_f = nestor_core::FieldDef::scalar("Área", nestor_core::ScalarKind::Number);
        let area_fid = area_f.id;
        schema.type_def_mut(root_tid).unwrap().fields.push(area_f);

        let refs =
            extract_formula_references("=[área] * 2", root_tid, &schema, FormulaLocale::PtBr);
        assert_eq!(refs.len(), 1);
        assert_eq!(refs[0].field_id, Some(area_fid));
    }

    #[test]
    fn positional_formulas_match_naive_oracle_on_1000_siblings_and_mutations_b01() {
        use nestor_core::{
            DataOp, FieldDef, Operation, RecordId, RecordSubtree, ScalarKind, Schema, TypeDef,
            UndoHistory,
        };
        use std::collections::HashMap;

        let mut schema = Schema::new_empty_with_root_name("Pedido");
        let root_tid = schema.root_type;

        let item_val_f = FieldDef::scalar("Valor", ScalarKind::Number);
        let item_val_fid = item_val_f.id;
        let item_rn_f = FieldDef::scalar("NumReg", ScalarKind::Number);
        let item_rn_fid = item_rn_f.id;
        let item_sib_f = FieldDef::scalar("Irmaos", ScalarKind::Number);
        let item_sib_fid = item_sib_f.id;
        let item_acum_f = FieldDef::scalar("Acum", ScalarKind::Number);
        let item_acum_fid = item_acum_f.id;
        let item_td = TypeDef::new(
            "Itens",
            vec![item_val_f, item_rn_f, item_sib_f, item_acum_f],
        );
        let item_tid = item_td.id;
        schema.types.insert(item_tid, item_td);

        let root_val_f = FieldDef::scalar("Valor", ScalarKind::Number);
        let root_val_fid = root_val_f.id;
        let root_rn_f = FieldDef::scalar("NumReg", ScalarKind::Number);
        let root_rn_fid = root_rn_f.id;
        let root_sib_f = FieldDef::scalar("Irmaos", ScalarKind::Number);
        let root_sib_fid = root_sib_f.id;
        let root_acum_f = FieldDef::scalar("Acum", ScalarKind::Number);
        let root_acum_fid = root_acum_f.id;
        let root_itens_f = FieldDef::list("Itens", item_tid);
        let root_itens_fid = root_itens_f.id;
        let root_td = schema.type_def_mut(root_tid).unwrap();
        root_td
            .fields
            .extend([root_val_f, root_rn_f, root_sib_f, root_acum_f, root_itens_f]);

        let dag0 = DependencyGraph::from_schema(&schema);
        for (tid, fid, src) in [
            (root_tid, root_rn_fid, "=NUM.REG()"),
            (root_tid, root_sib_fid, "=QTD.IRMÃOS()"),
            (root_tid, root_acum_fid, "=ACUMULADO([Valor])"),
            (item_tid, item_rn_fid, "=NUM.REG()"),
            (item_tid, item_sib_fid, "=QTD.IRMÃOS()"),
            (item_tid, item_acum_fid, "=ACUMULADO([Valor])"),
        ] {
            let comp =
                compile_user_formula(src, tid, Some(fid), &schema, &dag0, FormulaLocale::PtBr)
                    .unwrap();
            schema
                .type_def_mut(tid)
                .unwrap()
                .field_mut(fid)
                .unwrap()
                .formula = Some(comp.canonical);
        }

        let mut doc = Document::from_parts("oracle-b01", schema);
        for i in 0..1_000usize {
            let mut rsub =
                RecordSubtree::new_empty(RecordId::from_u128(100_000 + i as u128), root_tid);
            rsub.scalar_values.insert(
                root_val_fid,
                Value::Number(Decimal::from_i64(((i % 13) + 1) as i64)),
            );
            if i < 2 {
                let mut children = Vec::with_capacity(12);
                for j in 0..12usize {
                    let mut csub = RecordSubtree::new_empty(
                        RecordId::from_u128(200_000 + (i * 100 + j) as u128),
                        item_tid,
                    );
                    csub.scalar_values.insert(
                        item_val_fid,
                        Value::Number(Decimal::from_i64(((j % 5) + 1) as i64)),
                    );
                    children.push(csub);
                }
                rsub.children.insert(root_itens_fid, children);
            }
            doc.insert_subtree_at(None, i, rsub);
        }

        struct FilteredReversedScope {
            roots: Vec<RecordId>,
            children: HashMap<(RecordId, FieldId), Vec<RecordId>>,
        }
        impl VisibilityScope for FilteredReversedScope {
            fn visible_roots<'a>(&'a self, _doc: &'a Document) -> &'a [RecordId] {
                &self.roots
            }
            fn visible_children<'a>(
                &'a self,
                doc: &'a Document,
                parent_id: RecordId,
                collection_field: FieldId,
            ) -> &'a [RecordId] {
                self.children
                    .get(&(parent_id, collection_field))
                    .map(Vec::as_slice)
                    .unwrap_or_else(|| {
                        doc.record(parent_id)
                            .map(|r| r.children(collection_field))
                            .unwrap_or(&[])
                    })
            }
        }

        let assert_matches_oracle =
            |doc: &Document, cache: &EvalCache, scope: &dyn VisibilityScope| {
                let n = doc.root_records.len();
                for idx in 0..n {
                    let rid = doc.root_records[idx];
                    // Oráculo ingênuo O(N²)
                    let expected_sum: i64 = (0..=idx)
                        .map(|k| {
                            match doc
                                .record(doc.root_records[k])
                                .unwrap()
                                .get_scalar(root_val_fid)
                            {
                                Value::Number(d) => {
                                    d.mantissa() as i64 / 10i64.pow(d.scale() as u32)
                                }
                                _ => 0,
                            }
                        })
                        .sum();
                    assert_eq!(
                        cache.eval_cell(doc, scope, CellAddress::new(rid, root_rn_fid), false),
                        EvalValue::Number(Decimal::from_i64((idx + 1) as i64))
                    );
                    assert_eq!(
                        cache.eval_cell(doc, scope, CellAddress::new(rid, root_sib_fid), false),
                        EvalValue::Number(Decimal::from_i64(n as i64))
                    );
                    assert_eq!(
                        cache.eval_cell(doc, scope, CellAddress::new(rid, root_acum_fid), false),
                        EvalValue::Number(Decimal::from_i64(expected_sum))
                    );
                }
                for &pid in doc.root_records.iter().take(2) {
                    let kids = doc.record(pid).unwrap().children(root_itens_fid);
                    for kidx in 0..kids.len() {
                        let kid = kids[kidx];
                        let expected_sum: i64 = (0..=kidx)
                            .map(
                                |k| match doc.record(kids[k]).unwrap().get_scalar(item_val_fid) {
                                    Value::Number(d) => {
                                        d.mantissa() as i64 / 10i64.pow(d.scale() as u32)
                                    }
                                    _ => 0,
                                },
                            )
                            .sum();
                        assert_eq!(
                            cache.eval_cell(doc, scope, CellAddress::new(kid, item_rn_fid), false),
                            EvalValue::Number(Decimal::from_i64((kidx + 1) as i64))
                        );
                        assert_eq!(
                            cache.eval_cell(doc, scope, CellAddress::new(kid, item_sib_fid), false),
                            EvalValue::Number(Decimal::from_i64(kids.len() as i64))
                        );
                        assert_eq!(
                            cache.eval_cell(
                                doc,
                                scope,
                                CellAddress::new(kid, item_acum_fid),
                                false
                            ),
                            EvalValue::Number(Decimal::from_i64(expected_sum))
                        );
                    }
                }
            };

        let mut hist = UndoHistory::new();
        let cache = EvalCache::new(&doc);
        let all_scope = AllRecordsScope;
        assert_matches_oracle(&doc, &cache, &all_scope);

        // Com filtro e ordenação simulados no VisibilityScope, fórmulas posicionais ainda seguem ordem física
        let rev_roots: Vec<RecordId> = doc.root_records.iter().copied().step_by(2).rev().collect();
        let mut rev_children = HashMap::new();
        let p0 = doc.root_records[0];
        rev_children.insert(
            (p0, root_itens_fid),
            doc.record(p0)
                .unwrap()
                .children(root_itens_fid)
                .iter()
                .copied()
                .rev()
                .collect(),
        );
        let vis_scope = FilteredReversedScope {
            roots: rev_roots,
            children: rev_children,
        };
        assert_matches_oracle(&doc, &cache, &vis_scope);

        // Mutações: editar, inserir, mover e excluir (raízes e filhos)
        let r_edit = doc.root_records[500];
        let inv1 = hist
            .apply(
                &mut doc,
                Operation::Data(DataOp::SetCellValue {
                    address: CellAddress::new(r_edit, root_val_fid),
                    value: Value::Number(Decimal::from_i64(77)),
                }),
                "edit root",
            )
            .unwrap();
        cache.invalidate_on_change(&doc, &inv1);
        assert_matches_oracle(&doc, &cache, &all_scope);

        let mut ins_sub = RecordSubtree::new_empty(RecordId::from_u128(999_001), root_tid);
        ins_sub
            .scalar_values
            .insert(root_val_fid, Value::Number(Decimal::from_i64(50)));
        let inv2 = hist
            .apply(
                &mut doc,
                Operation::Data(DataOp::InsertRecord {
                    record: ins_sub,
                    index: 250,
                }),
                "insert root",
            )
            .unwrap();
        cache.invalidate_on_change(&doc, &inv2);
        assert_matches_oracle(&doc, &cache, &all_scope);

        let r_move = doc.root_records[800];
        let inv3 = hist
            .apply(
                &mut doc,
                Operation::Data(DataOp::MoveRecord {
                    record_id: r_move,
                    new_parent: None,
                    new_index: 100,
                }),
                "move root",
            )
            .unwrap();
        cache.invalidate_on_change(&doc, &inv3);
        assert_matches_oracle(&doc, &cache, &all_scope);

        let r_del = doc.root_records[400];
        let inv4 = hist
            .apply(
                &mut doc,
                Operation::Data(DataOp::DeleteRecord { record_id: r_del }),
                "delete root",
            )
            .unwrap();
        cache.invalidate_on_change(&doc, &inv4);
        assert_matches_oracle(&doc, &cache, &all_scope);

        // Mutações em filho
        let kid_del = doc.record(p0).unwrap().children(root_itens_fid)[3];
        let inv5 = hist
            .apply(
                &mut doc,
                Operation::Data(DataOp::DeleteChildRecord {
                    parent_id: p0,
                    collection_field: root_itens_fid,
                    record_id: kid_del,
                }),
                "delete child",
            )
            .unwrap();
        cache.invalidate_on_change(&doc, &inv5);
        assert_matches_oracle(&doc, &cache, &all_scope);
    }

    #[test]
    fn running_sum_and_rownum_are_lazy_and_scoped_per_parent_block_b01() {
        use nestor_core::{
            DataOp, FieldDef, Operation, RecordId, RecordSubtree, ScalarKind, Schema, TypeDef,
            UndoHistory,
        };

        let mut schema = Schema::new_empty_with_root_name("Pedido");
        let root_tid = schema.root_type;

        let item_val_f = FieldDef::scalar("Valor", ScalarKind::Number);
        let item_val_fid = item_val_f.id;
        let item_acum_f = FieldDef::scalar("AcumItem", ScalarKind::Number);
        let item_acum_fid = item_acum_f.id;
        let item_td = TypeDef::new("Itens", vec![item_val_f, item_acum_f]);
        let item_tid = item_td.id;
        schema.types.insert(item_tid, item_td);

        let root_val_f = FieldDef::scalar("Valor", ScalarKind::Number);
        let root_val_fid = root_val_f.id;
        let root_acum_f = FieldDef::scalar("AcumRaiz", ScalarKind::Number);
        let root_acum_fid = root_acum_f.id;
        let root_itens_f = FieldDef::list("Itens", item_tid);
        let root_itens_fid = root_itens_f.id;
        schema.type_def_mut(root_tid).unwrap().fields.extend([
            root_val_f,
            root_acum_f,
            root_itens_f,
        ]);

        let dag0 = DependencyGraph::from_schema(&schema);
        for (tid, fid, src) in [
            (root_tid, root_acum_fid, "=ACUMULADO([Valor])"),
            (item_tid, item_acum_fid, "=ACUMULADO([Valor])"),
        ] {
            let comp =
                compile_user_formula(src, tid, Some(fid), &schema, &dag0, FormulaLocale::PtBr)
                    .unwrap();
            schema
                .type_def_mut(tid)
                .unwrap()
                .field_mut(fid)
                .unwrap()
                .formula = Some(comp.canonical);
        }

        let mut doc = Document::from_parts("lazy-b01", schema);
        for i in 0..500usize {
            let mut rsub =
                RecordSubtree::new_empty(RecordId::from_u128(10_000 + i as u128), root_tid);
            rsub.scalar_values
                .insert(root_val_fid, Value::Number(Decimal::from_i64(1)));
            if i < 2 {
                let mut kids = Vec::with_capacity(500);
                for j in 0..500usize {
                    let mut csub = RecordSubtree::new_empty(
                        RecordId::from_u128(50_000 + (i * 1_000 + j) as u128),
                        item_tid,
                    );
                    csub.scalar_values
                        .insert(item_val_fid, Value::Number(Decimal::from_i64(2)));
                    kids.push(csub);
                }
                rsub.children.insert(root_itens_fid, kids);
            }
            doc.insert_subtree_at(None, i, rsub);
        }

        let cache = EvalCache::new(&doc);
        let scope = AllRecordsScope;
        let r0 = doc.root_records[0];
        let r1 = doc.root_records[1];

        // 1. Avaliar índice 0 da raiz NÃO pode materializar prefixo até o índice 499
        assert_eq!(
            cache.eval_cell(&doc, &scope, CellAddress::new(r0, root_acum_fid), false),
            EvalValue::Number(Decimal::from_i64(1))
        );
        assert_eq!(cache.running_sum_prefix_len(None, root_val_fid), 1);

        // 2. Avaliar filhos de p1 e p2 e editar apenas p1 não pode invalidar p2
        let p1_last = doc.record(r0).unwrap().children(root_itens_fid)[499];
        let p2_last = doc.record(r1).unwrap().children(root_itens_fid)[499];
        assert_eq!(
            cache.eval_cell(
                &doc,
                &scope,
                CellAddress::new(p1_last, item_acum_fid),
                false
            ),
            EvalValue::Number(Decimal::from_i64(1000))
        );
        assert_eq!(
            cache.eval_cell(
                &doc,
                &scope,
                CellAddress::new(p2_last, item_acum_fid),
                false
            ),
            EvalValue::Number(Decimal::from_i64(1000))
        );
        let p1_first = doc.record(r0).unwrap().children(root_itens_fid)[0];
        let mut hist = UndoHistory::new();
        let inv_p1 = hist
            .apply(
                &mut doc,
                Operation::Data(DataOp::SetCellValue {
                    address: CellAddress::new(p1_first, item_val_fid),
                    value: Value::Number(Decimal::from_i64(10)),
                }),
                "edit p1",
            )
            .unwrap();
        cache.invalidate_on_change(&doc, &inv_p1);
        assert_eq!(
            cache.running_sum_prefix_len(Some((r1, root_itens_fid)), item_val_fid),
            500,
            "prefixo de bloco irmão p2 não deve ser reconstruído nem invalidado"
        );
        assert!(
            cache.has_cached_value(&CellAddress::new(p2_last, item_acum_fid)),
            "valores cacheados do bloco p2 não devem ser invalidados"
        );

        // 3. Avaliar todas as 500 raízes e editar raiz 250 preserva prefixo 0..250
        let r_last = doc.root_records[499];
        assert_eq!(
            cache.eval_cell(&doc, &scope, CellAddress::new(r_last, root_acum_fid), false),
            EvalValue::Number(Decimal::from_i64(500))
        );
        assert_eq!(cache.running_sum_prefix_len(None, root_val_fid), 500);

        let r250 = doc.root_records[250];
        let inv_r250 = hist
            .apply(
                &mut doc,
                Operation::Data(DataOp::SetCellValue {
                    address: CellAddress::new(r250, root_val_fid),
                    value: Value::Number(Decimal::from_i64(5)),
                }),
                "edit r250",
            )
            .unwrap();
        cache.invalidate_on_change(&doc, &inv_r250);
        assert_eq!(
            cache.running_sum_prefix_len(None, root_val_fid),
            250,
            "editar índice 250 deve truncar o prefixo apenas em 250, mantendo 0..250"
        );
    }

    #[test]
    fn cross_sheet_formulas_locales_rename_cycles_lookup_and_ref_t37_t42() {
        use nestor_core::SheetId;
        use std::collections::HashMap;
        use std::sync::Arc;

        // Aba A ("Tabela Precos"): Produto, Preco
        let sid_a = SheetId::new();
        let mut doc_a = Document::new_empty_with_root("WB", "Produtos");
        let tid_a = doc_a.schema.root_type;
        let f_prod_a = FieldDef::scalar("Produto", ScalarKind::Text);
        let fid_prod_a = f_prod_a.id;
        let f_preco_a = FieldDef::scalar("Preco", ScalarKind::Number);
        let fid_preco_a = f_preco_a.id;
        doc_a.schema.type_def_mut(tid_a).unwrap().fields = vec![f_prod_a, f_preco_a];
        let mut r_a1 = RecordSubtree::new_empty(RecordId::new(), tid_a);
        r_a1.scalar_values
            .insert(fid_prod_a, Value::Text("Teclado".into()));
        r_a1.scalar_values
            .insert(fid_preco_a, Value::Number(Decimal::from_i64(250)));
        let mut r_a2 = RecordSubtree::new_empty(RecordId::new(), tid_a);
        r_a2.scalar_values
            .insert(fid_prod_a, Value::Text("Mouse".into()));
        r_a2.scalar_values
            .insert(fid_preco_a, Value::Number(Decimal::from_i64(80)));
        let rid_a1 = r_a1.id;
        doc_a.insert_subtree_at(None, 0, r_a1);
        doc_a.insert_subtree_at(None, 1, r_a2);

        // Aba B ("Vendas"): Item, Unitario (calc BUSCAR), TotalTabela (calc SOMA)
        let sid_b = SheetId::new();
        let mut doc_b = Document::new_empty_with_root("WB", "Pedidos");
        let tid_b = doc_b.schema.root_type;
        let f_item_b = FieldDef::scalar("Item", ScalarKind::Text);
        let fid_item_b = f_item_b.id;
        let f_unit_b = FieldDef::scalar("Unitario", ScalarKind::Number);
        let fid_unit_b = f_unit_b.id;
        let f_sum_b = FieldDef::scalar("TotalTabela", ScalarKind::Number);
        let fid_sum_b = f_sum_b.id;
        doc_b.schema.type_def_mut(tid_b).unwrap().fields = vec![f_item_b, f_unit_b, f_sum_b];
        let mut r_b1 = RecordSubtree::new_empty(RecordId::new(), tid_b);
        r_b1.scalar_values
            .insert(fid_item_b, Value::Text("Mouse".into()));
        let rid_b1 = r_b1.id;
        doc_b.insert_subtree_at(None, 0, r_b1);

        // Aba C ("Resumo"): para testar ciclo de 3 abas A -> B -> C -> A
        let sid_c = SheetId::new();
        let mut doc_c = Document::new_empty_with_root("WB", "Metricas");
        let tid_c = doc_c.schema.root_type;
        let f_c = FieldDef::scalar("Valor", ScalarKind::Number);
        let fid_c = f_c.id;
        doc_c.schema.type_def_mut(tid_c).unwrap().fields = vec![f_c];

        let wb_ctx = WorkbookFormulaContext {
            active_sheet_id: Some(sid_b),
            sheets: vec![
                SheetSchemaRef {
                    id: sid_a,
                    name: "Tabela Precos",
                    schema: &doc_a.schema,
                },
                SheetSchemaRef {
                    id: sid_b,
                    name: "Vendas",
                    schema: &doc_b.schema,
                },
                SheetSchemaRef {
                    id: sid_c,
                    name: "Resumo",
                    schema: &doc_c.schema,
                },
            ],
        };
        let wb_dag = WorkbookDependencyGraph::from_context(&wb_ctx);

        // T37: rejeita referência direta sem TUDO(...) e rejeita TUDO.PAI(...) entre abas
        assert!(compile_user_formula_in_workbook(
            "='Tabela Precos'!Produtos[Preco]",
            sid_b,
            tid_b,
            Some(fid_sum_b),
            &wb_ctx,
            &wb_dag,
            FormulaLocale::PtBr,
        )
        .is_err());
        assert!(compile_user_formula_in_workbook(
            "=SOMA(TUDO.PAI('Tabela Precos'!Produtos[Preco]))",
            sid_b,
            tid_b,
            Some(fid_sum_b),
            &wb_ctx,
            &wb_dag,
            FormulaLocale::PtBr,
        )
        .is_err());

        // T37 + T38: compila SOMA e BUSCAR entre abas com forma canônica @X(...)
        let comp_sum = compile_user_formula_in_workbook(
            "=SOMA(TUDO('Tabela Precos'!Produtos[Preco]))",
            sid_b,
            tid_b,
            Some(fid_sum_b),
            &wb_ctx,
            &wb_dag,
            FormulaLocale::PtBr,
        )
        .unwrap();
        assert!(comp_sum.canonical.contains("@X("));
        assert_eq!(comp_sum.cross_sheet_deps.len(), 1);

        let comp_lookup = compile_user_formula_in_workbook(
            "=BUSCAR([Item]; TUDO('Tabela Precos'!Produtos[Produto]); TUDO('Tabela Precos'!Produtos[Preco]))",
            sid_b,
            tid_b,
            Some(fid_unit_b),
            &wb_ctx,
            &wb_dag,
            FormulaLocale::PtBr,
        )
        .unwrap();
        assert_eq!(comp_lookup.cross_sheet_deps.len(), 2);

        // Tradução nos 5 idiomas (T37) e sobrevivência a renomeação da aba (T38)
        for loc in [
            FormulaLocale::PtBr,
            FormulaLocale::En,
            FormulaLocale::Es,
            FormulaLocale::Fr,
            FormulaLocale::ZhCn,
        ] {
            let disp = canonical_to_display_in_workbook(
                &comp_sum.canonical,
                tid_b,
                &doc_b.schema,
                Some(&wb_ctx),
                loc,
            );
            assert!(
                disp.contains("'Tabela Precos'!Produtos[Preco]"),
                "{loc:?}: {disp}"
            );
            let recomp = compile_user_formula_in_workbook(
                &disp,
                sid_b,
                tid_b,
                Some(fid_sum_b),
                &wb_ctx,
                &wb_dag,
                loc,
            )
            .unwrap();
            assert_eq!(recomp.canonical, comp_sum.canonical);
        }

        let wb_ctx_renamed = WorkbookFormulaContext {
            active_sheet_id: Some(sid_b),
            sheets: vec![
                SheetSchemaRef {
                    id: sid_a,
                    name: "Precos2026",
                    schema: &doc_a.schema,
                },
                SheetSchemaRef {
                    id: sid_b,
                    name: "Vendas",
                    schema: &doc_b.schema,
                },
            ],
        };
        assert_eq!(
            canonical_to_display_in_workbook(
                &comp_sum.canonical,
                tid_b,
                &doc_b.schema,
                Some(&wb_ctx_renamed),
                FormulaLocale::PtBr,
            ),
            "=SOMA(TUDO(Precos2026!Produtos[Preco]))"
        );

        // Instala fórmulas na Aba B e avalia com CrossSheetSnapshot (T41, T42)
        doc_b
            .schema
            .type_def_mut(tid_b)
            .unwrap()
            .fields
            .iter_mut()
            .find(|f| f.id == fid_sum_b)
            .unwrap()
            .formula = Some(comp_sum.canonical.clone());
        doc_b
            .schema
            .type_def_mut(tid_b)
            .unwrap()
            .fields
            .iter_mut()
            .find(|f| f.id == fid_unit_b)
            .unwrap()
            .formula = Some(comp_lookup.canonical.clone());

        let cache_b = EvalCache::new(&doc_b);
        let mut snap = HashMap::new();
        snap.insert(
            sid_a,
            ExternalSheetData {
                doc: Arc::new(doc_a.clone()),
                data_revision: 1,
            },
        );
        cache_b.set_cross_sheets(Arc::new(snap));

        assert_eq!(
            cache_b.eval_cell(
                &doc_b,
                &AllRecordsScope,
                CellAddress::new(rid_b1, fid_sum_b),
                false
            ),
            EvalValue::Number(Decimal::from_i64(330))
        );
        assert_eq!(
            cache_b.eval_cell(
                &doc_b,
                &AllRecordsScope,
                CellAddress::new(rid_b1, fid_unit_b),
                false
            ),
            EvalValue::Number(Decimal::from_i64(80))
        );

        // Atualizar data_revision na Aba A invalida o cache da Aba B (T42)
        doc_a
            .record_mut(rid_a1)
            .unwrap()
            .set_scalar(fid_preco_a, Value::Number(Decimal::from_i64(300)));
        let mut snap2 = HashMap::new();
        snap2.insert(
            sid_a,
            ExternalSheetData {
                doc: Arc::new(doc_a.clone()),
                data_revision: 2,
            },
        );
        assert!(cache_b.set_cross_sheets(Arc::new(snap2)));
        assert_eq!(
            cache_b.eval_cell(
                &doc_b,
                &AllRecordsScope,
                CellAddress::new(rid_b1, fid_sum_b),
                false
            ),
            EvalValue::Number(Decimal::from_i64(380))
        );

        // Excluir Aba A do snapshot faz Aba B avaliar #REF! (T39)
        cache_b.set_cross_sheets(Arc::new(HashMap::new()));
        assert_eq!(
            cache_b.eval_cell(
                &doc_b,
                &AllRecordsScope,
                CellAddress::new(rid_b1, fid_sum_b),
                false
            ),
            EvalValue::Error(FormulaError::Ref)
        );

        // T40: detecção de ciclos em 2 abas (A -> B -> A) e 3 abas (A -> B -> C -> A)
        let wb_ctx_2 = WorkbookFormulaContext {
            active_sheet_id: Some(sid_a),
            sheets: vec![
                SheetSchemaRef {
                    id: sid_a,
                    name: "Tabela Precos",
                    schema: &doc_a.schema,
                },
                SheetSchemaRef {
                    id: sid_b,
                    name: "Vendas",
                    schema: &doc_b.schema,
                },
                SheetSchemaRef {
                    id: sid_c,
                    name: "Resumo",
                    schema: &doc_c.schema,
                },
            ],
        };
        let wb_dag_2 = WorkbookDependencyGraph::from_context(&wb_ctx_2);
        // 2-tab cycle: Preco (A) -> TotalTabela (B) -> Preco (A)
        let err_2tab = compile_user_formula_in_workbook(
            "=SOMA(TUDO(Vendas!Pedidos[TotalTabela]))",
            sid_a,
            tid_a,
            Some(fid_preco_a),
            &wb_ctx_2,
            &wb_dag_2,
            FormulaLocale::PtBr,
        )
        .unwrap_err();
        assert_eq!(err_2tab.code, Some(FormulaError::Cycle));

        // 3-tab cycle: C depende de B (que depende de A); tentar fazer A depender de C fecha ciclo A->C->B->A
        let comp_c = compile_user_formula_in_workbook(
            "=SOMA(TUDO(Vendas!Pedidos[TotalTabela]))",
            sid_c,
            tid_c,
            Some(fid_c),
            &wb_ctx_2,
            &wb_dag_2,
            FormulaLocale::PtBr,
        )
        .unwrap();
        doc_c
            .schema
            .type_def_mut(tid_c)
            .unwrap()
            .fields
            .iter_mut()
            .find(|f| f.id == fid_c)
            .unwrap()
            .formula = Some(comp_c.canonical);
        let wb_ctx_3 = WorkbookFormulaContext {
            active_sheet_id: Some(sid_a),
            sheets: vec![
                SheetSchemaRef {
                    id: sid_a,
                    name: "Tabela Precos",
                    schema: &doc_a.schema,
                },
                SheetSchemaRef {
                    id: sid_b,
                    name: "Vendas",
                    schema: &doc_b.schema,
                },
                SheetSchemaRef {
                    id: sid_c,
                    name: "Resumo",
                    schema: &doc_c.schema,
                },
            ],
        };
        let wb_dag_3 = WorkbookDependencyGraph::from_context(&wb_ctx_3);
        let err_3tab = compile_user_formula_in_workbook(
            "=SOMA(TUDO(Resumo!Metricas[Valor]))",
            sid_a,
            tid_a,
            Some(fid_preco_a),
            &wb_ctx_3,
            &wb_dag_3,
            FormulaLocale::PtBr,
        )
        .unwrap_err();
        assert_eq!(err_3tab.code, Some(FormulaError::Cycle));
    }
}
