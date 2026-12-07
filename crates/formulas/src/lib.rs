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
pub use dag::DependencyGraph;
pub use error::FormulaError;
pub use eval::{AllRecordsScope, EvalCache, VisibilityScope};
pub use lexer::SyntaxError;
pub use translate::{
    block_relation, canonical_to_display, compile_user_formula, completion_context,
    extract_formula_references, format_click_reference, infer_formula_kind_and_format,
    minimal_unique_block_display, remap_formula_field_id, BlockRelation, CompiledFormula,
    CompletionContext, CompletionItemKind, FormulaCompileError, HighlightedRef,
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
}
