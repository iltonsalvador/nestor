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

//! Sistema unificado de Copiar, Recortar e Colar (TSV tipado + área de transferência interna).
//!
//! Suporta células, intervalos (incluindo preenchimento 1×1, repetição por múltiplo exato,
//! intervalos multi-nível sem duplicar pai e criação automática de linhas extras),
//! linhas completas com todos os descendentes (mesmo ocultos/recolhidos) e colunas visíveis.

pub mod copy;
pub mod model;
pub mod overlay;
pub mod paste;
mod paste_columns;
mod paste_ranges;
mod paste_records;
pub mod validate;

pub use copy::capture_selection;
pub use model::{
    ClipboardOpKind, InternalClipboard, PasteError, PastePlanOutput, PasteSource, PasteSpecialMode,
    PasteTypeIssue,
};
pub use paste::{current_paste_year, plan_paste, PasteContext};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{ActiveDialog, EditorApp};
    use nestor_core::synthetic::{build_demo_document, OrderSchemaIds};
    use nestor_core::{
        CellAddress, CellOverride, ColorRgba, Decimal, FieldDef, Format, FormatOp, NaiveDate,
        NumberFormat, Operation, ScalarKind, SchemaOp, Value,
    };
    use nestor_formulas::{compile_user_formula, DependencyGraph, FormulaLocale};
    use nestor_i18n::Locale;
    use nestor_import_export::parse_tsv_matrix;
    use nestor_view::{ColumnFilter, Selection};

    fn demo_app() -> (EditorApp, OrderSchemaIds) {
        let (doc, ids) = build_demo_document();
        let mut app = EditorApp::new_headless_bench(Locale::PtBr);
        app.document = std::sync::Arc::new(doc);
        app.rebuild_view_and_layout();
        (app, ids)
    }

    #[test]
    fn cell_copy_cut_paste_special_and_undo() {
        let (mut app, ids) = demo_app();
        let p0 = app.document.root_records[0];
        let p1 = app.document.root_records[1];
        let src = CellAddress::new(p0, ids.ped_cliente);
        let dst = CellAddress::new(p1, ids.ped_cliente);

        // Formata a célula de origem com negrito + cor
        let bold_fmt = Format {
            bold: Some(true),
            foreground: Some(ColorRgba::new(20, 90, 180, 255)),
            ..Format::default()
        };
        app.apply_op(
            Operation::Format(FormatOp::SetCellFormat {
                address: src,
                format: bold_fmt.clone(),
            }),
            "fmt",
        );

        // Copiar célula e colar somente valores: valor vai, formatação não vai
        app.view.selection = Some(Selection::Cell(src));
        app.copy_selection();
        assert!(app.internal_clipboard.is_some());

        app.view.selection = Some(Selection::Cell(dst));
        app.paste_special(PasteSpecialMode::ValuesOnly);
        assert_eq!(
            app.document.cell_value(dst),
            &Value::Text("Alfa Ltda".into())
        );
        assert!(!app.document.cell_formats.contains_key(&dst));
        assert!(app.internal_clipboard.is_none()); // borda tracejada limpa após colar

        // Copiar novamente e colar somente formatação
        app.view.selection = Some(Selection::Cell(src));
        app.copy_selection();
        app.view.selection = Some(Selection::Cell(dst));
        app.paste_special(PasteSpecialMode::FormatOnly);
        assert_eq!(app.document.cell_formats.get(&dst), Some(&bold_fmt));

        // Recortar (adiado): origem permanece intacta até colar; Esc cancela sem apagar
        let p2 = app.document.root_records[2];
        let dst2 = CellAddress::new(p2, ids.ped_cliente);
        app.view.selection = Some(Selection::Cell(src));
        app.cut_selection();
        assert_eq!(
            app.document.cell_value(src),
            &Value::Text("Alfa Ltda".into())
        );
        app.clear_clipboard_highlight();
        assert!(app.internal_clipboard.is_none());
        assert_eq!(
            app.document.cell_value(src),
            &Value::Text("Alfa Ltda".into())
        );

        // Recortar e colar efetivamente: move valor + formato em 1 único Undo
        app.view.selection = Some(Selection::Cell(src));
        app.cut_selection();
        app.view.selection = Some(Selection::Cell(dst2));
        app.paste_from_clipboard();
        assert_eq!(
            app.document.cell_value(dst2),
            &Value::Text("Alfa Ltda".into())
        );
        assert_eq!(app.document.cell_formats.get(&dst2), Some(&bold_fmt));
        assert_eq!(app.document.cell_value(src), &Value::Null);

        // 1 único Undo desfaz tanto a escrita no destino quanto a limpeza na origem
        app.undo();
        assert_eq!(
            app.document.cell_value(src),
            &Value::Text("Alfa Ltda".into())
        );
        assert_eq!(
            app.document.cell_value(dst2),
            &Value::Text("Gama Serviços".into())
        );
    }

    #[test]
    fn range_tiling_single_fill_cross_level_and_auto_create_extra_rows() {
        let (mut app, ids) = demo_app();
        let p0 = app.document.root_records[0];
        let items0 = app
            .document
            .record(p0)
            .unwrap()
            .children(ids.ped_itens)
            .to_vec();
        assert!(items0.len() >= 3);

        // 1) Tiling 1x2 repetido sobre 2x2 (múltiplo exato)
        let a_src = CellAddress::new(items0[0], ids.item_prod);
        let f_src = CellAddress::new(items0[0], ids.item_qtde);
        app.view.selection = Some(Selection::VisualRange {
            anchor: a_src,
            focus: f_src,
        });
        app.copy_selection();

        app.view.selection = Some(Selection::VisualRange {
            anchor: CellAddress::new(items0[1], ids.item_prod),
            focus: CellAddress::new(items0[2], ids.item_qtde),
        });
        app.paste_from_clipboard();
        assert_eq!(
            app.document
                .cell_value(CellAddress::new(items0[1], ids.item_prod)),
            &Value::Text("Teclado Mecânico".into())
        );
        assert_eq!(
            app.document
                .cell_value(CellAddress::new(items0[2], ids.item_prod)),
            &Value::Text("Teclado Mecânico".into())
        );

        // 1b) Um único valor colado sobre uma seleção preenche toda a seleção
        let single_src = PasteSource::ExternalTsv(parse_tsv_matrix("99"));
        app.execute_paste_plan(
            single_src,
            Selection::VisualRange {
                anchor: CellAddress::new(items0[0], ids.item_qtde),
                focus: CellAddress::new(items0[2], ids.item_qtde),
            },
            PasteSpecialMode::ValuesOnly,
            false,
        );
        for &iid in &items0[..3] {
            assert_eq!(
                app.document
                    .cell_value(CellAddress::new(iid, ids.item_qtde)),
                &Value::Number(Decimal::from_i64(99))
            );
        }
        app.undo();

        // 2) Intervalo atravessando Pai (Pedido.Data) + Filho (Item.Produto): pai conta como único valor
        let cross_anchor = CellAddress::new(p0, ids.ped_data);
        let cross_focus = CellAddress::new(items0[2], ids.item_prod);
        app.view.selection = Some(Selection::VisualRange {
            anchor: cross_anchor,
            focus: cross_focus,
        });
        app.copy_selection();
        let cb = app.internal_clipboard.as_ref().unwrap();
        let tsv_lines: Vec<&str> = cb.tsv_text.lines().collect();
        // Linha 0 tem a data ISO do pai; linhas seguintes não duplicam o valor do pai
        assert_eq!(tsv_lines[0], "2026-11-10\tTeclado Mecânico");
        assert!(tsv_lines[1].starts_with('\t'));

        // 3) Colar intervalo com linhas extras no último item cria filhos automaticamente + 1 Undo
        let last_p0_item = *items0.last().unwrap();
        let before_count = app
            .document
            .record(p0)
            .unwrap()
            .children(ids.ped_itens)
            .len();
        let ext_src = PasteSource::ExternalTsv(parse_tsv_matrix("Novo A\t2\t50\nNovo B\t4\t80\n"));
        app.execute_paste_plan(
            ext_src,
            Selection::Cell(CellAddress::new(last_p0_item, ids.item_prod)),
            PasteSpecialMode::All,
            false,
        );
        // 1 sobrescreve o último existente, +1 novo filho criado sob p0
        let after_count = app
            .document
            .record(p0)
            .unwrap()
            .children(ids.ped_itens)
            .len();
        assert_eq!(after_count, before_count + 1);
        app.undo();
        assert_eq!(
            app.document
                .record(p0)
                .unwrap()
                .children(ids.ped_itens)
                .len(),
            before_count
        );
    }

    #[test]
    fn records_copy_includes_hidden_descendants_inserts_below_and_deferred_cut_moves() {
        let (mut app, ids) = demo_app();
        let p0 = app.document.root_records[0];
        let p1 = app.document.root_records[1];
        let p0_children_before = app
            .document
            .record(p0)
            .unwrap()
            .children(ids.ped_itens)
            .len();
        assert!(p0_children_before >= 2);

        // Recolhe o bloco Itens e aplica filtro ocultando filhos: cópia de linha ainda leva TODOS os descendentes!
        app.view.collapsed_blocks.insert(ids.ped_itens);
        app.rebuild_view_and_layout();

        app.view.selection = Some(Selection::Records(vec![p0]));
        app.copy_selection();

        // Colar abaixo de p1 (sem sobrescrever p1)
        let roots_before = app.document.root_records.len();
        app.view.selection = Some(Selection::Records(vec![p1]));
        app.paste_from_clipboard();
        assert_eq!(app.document.root_records.len(), roots_before + 1);
        let inserted_id = app.document.root_records[2];
        assert_ne!(inserted_id, p0);
        assert_ne!(inserted_id, p1);
        assert_eq!(
            app.document
                .record(inserted_id)
                .unwrap()
                .children(ids.ped_itens)
                .len(),
            p0_children_before
        );

        // Recortar p0 e tentar colar em bloco incompatível (Item) deve falhar sem remover p0
        let item_of_p1 = app.document.record(p1).unwrap().children(ids.ped_itens)[0];
        app.view.selection = Some(Selection::Records(vec![p0]));
        app.cut_selection();
        app.view.selection = Some(Selection::Records(vec![item_of_p1]));
        app.paste_from_clipboard();
        assert!(app.document.record(p0).is_some());
        assert!(app.error_banner.is_some());

        // Agora recortar item de p0 e mover sob outro pai (abaixo de item_of_p1) em 1 único Undo
        let item_of_p0 = app.document.record(p0).unwrap().children(ids.ped_itens)[0];
        let p1_items_before = app
            .document
            .record(p1)
            .unwrap()
            .children(ids.ped_itens)
            .len();
        app.view.selection = Some(Selection::Records(vec![item_of_p0]));
        app.cut_selection();
        assert!(app.document.record(item_of_p0).is_some()); // ainda intacto antes de colar

        app.view.selection = Some(Selection::Records(vec![item_of_p1]));
        app.paste_from_clipboard();
        assert!(app.document.record(item_of_p0).is_none()); // removido após colar com sucesso
        assert_eq!(
            app.document
                .record(p1)
                .unwrap()
                .children(ids.ped_itens)
                .len(),
            p1_items_before + 1
        );

        // 1 único Undo restaura o item na origem e remove a cópia do destino
        app.undo();
        assert!(app.document.record(item_of_p0).is_some());
        assert_eq!(
            app.document
                .record(p1)
                .unwrap()
                .children(ids.ped_itens)
                .len(),
            p1_items_before
        );
    }

    #[test]
    fn columns_copy_respects_filter_and_blocks_mismatched_cross_block_paste() {
        let (mut app, ids) = demo_app();

        // Filtra apenas 2 pedidos (501 e 502)
        let cf = ColumnFilter {
            allowed_distinct: Some(
                ["Alfa Ltda".to_owned(), "Beta Comércio".to_owned()]
                    .into_iter()
                    .collect(),
            ),
            ..Default::default()
        };
        app.view.filters.insert(ids.ped_cliente, cf);
        app.rebuild_view_and_layout();
        assert_eq!(app.view_cache.visible_roots.len(), 2);

        // Copiar coluna Cliente copia apenas os 2 visíveis na ordem exibida
        app.view.selection = Some(Selection::Columns(vec![(ids.root_type, ids.ped_cliente)]));
        app.copy_selection();
        assert_eq!(
            app.internal_clipboard.as_ref().unwrap().tsv_text,
            "Alfa Ltda\nBeta Comércio"
        );

        // Tentar colar em coluna de outro bloco (Item.Produto, que tem mais de 2 itens visíveis) deve recusar
        app.error_banner = None;
        app.view.selection = Some(Selection::Columns(vec![(ids.item_type, ids.item_prod)]));
        app.paste_from_clipboard();
        assert!(app.error_banner.is_some());
    }

    #[test]
    fn excel_tsv_roundtrip_typed_values_calculated_skip_and_invalid_type_conflict() {
        let (mut app, ids) = demo_app();
        let p0 = app.document.root_records[0];
        let items0 = app
            .document
            .record(p0)
            .unwrap()
            .children(ids.ped_itens)
            .to_vec();

        // Adiciona coluna percentual + coluna calculada em Itens
        let mut pct_f = FieldDef::scalar("Desconto", ScalarKind::Number);
        pct_f.format = Format {
            number_format: Some(NumberFormat::Percent { decimals: 0 }),
            ..Format::default()
        };
        let pct_fid = pct_f.id;
        app.apply_op(
            Operation::Schema(SchemaOp::AddField {
                type_id: ids.item_type,
                field: pct_f,
                index: 3,
            }),
            "add pct",
        );

        let mut calc_f = FieldDef::scalar("Subtotal", ScalarKind::Number);
        let calc_fid = calc_f.id;
        let comp = compile_user_formula(
            "=[Qtde] * [Unitário]",
            ids.item_type,
            Some(calc_fid),
            &app.document.schema,
            &DependencyGraph::from_schema(&app.document.schema),
            FormulaLocale::PtBr,
        )
        .unwrap();
        calc_f.formula = Some(comp.canonical.clone());
        app.apply_op(
            Operation::Schema(SchemaOp::AddField {
                type_id: ids.item_type,
                field: calc_f,
                index: 4,
            }),
            "add calc",
        );

        // Seta 25% (= 0.25) e copia TSV: moeda sai sem "R$", percentual sai "25%", calculada sai valor avaliado
        app.apply_op(
            Operation::Data(nestor_core::DataOp::SetCellValue {
                address: CellAddress::new(items0[0], pct_fid),
                value: Value::Number(Decimal::parse_canonical("0.25").unwrap()),
            }),
            "set pct",
        );
        app.view.selection = Some(Selection::VisualRange {
            anchor: CellAddress::new(items0[0], ids.item_unit),
            focus: CellAddress::new(items0[0], calc_fid),
        });
        app.copy_selection();
        let cb = app.internal_clipboard.as_ref().unwrap();
        assert_eq!(cb.tsv_text, "240\t25%\t720");

        // Colar valores sobre coluna calculada NÃO sobrescreve a fórmula
        let ext_num = PasteSource::ExternalTsv(parse_tsv_matrix("999"));
        app.execute_paste_plan(
            ext_num,
            Selection::Cell(CellAddress::new(items0[0], calc_fid)),
            PasteSpecialMode::ValuesOnly,
            false,
        );
        assert!(!app
            .document
            .cell_overrides
            .contains_key(&CellAddress::new(items0[0], calc_fid)));

        // Colar especial: somente fórmulas da coluna calculada para uma célula editável (Desconto)
        app.view.selection = Some(Selection::Cell(CellAddress::new(items0[0], calc_fid)));
        app.copy_selection();
        app.view.selection = Some(Selection::Cell(CellAddress::new(items0[1], pct_fid)));
        app.paste_special(PasteSpecialMode::FormulasOnly);
        assert!(matches!(
            app.document
                .cell_overrides
                .get(&CellAddress::new(items0[1], pct_fid)),
            Some(CellOverride::Formula(_))
        ));

        // Pré-validação de tipos: colar "abc" em coluna Número e "2026-12-25" em Data
        let mixed_tsv = PasteSource::ExternalTsv(parse_tsv_matrix("abc\n15\n"));
        app.execute_paste_plan(
            mixed_tsv,
            Selection::VisualRange {
                anchor: CellAddress::new(items0[0], ids.item_qtde),
                focus: CellAddress::new(items0[1], ids.item_qtde),
            },
            PasteSpecialMode::ValuesOnly,
            false,
        );
        // Documento NÃO foi alterado; conflito listado no diálogo com 1 válida
        assert_eq!(
            app.document
                .cell_value(CellAddress::new(items0[0], ids.item_qtde)),
            &Value::Number(Decimal::from_i64(3))
        );
        let conflict = app.dialog.take().expect("deveria abrir conflito de tipos");
        let ActiveDialog::PasteValidationConflict {
            source,
            target_selection,
            mode,
            issues,
            valid_count,
        } = conflict
        else {
            panic!("esperava PasteValidationConflict");
        };
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].raw_value, "abc");
        assert_eq!(valid_count, 1);

        // Confirmar "Colar apenas as válidas": mantém 3 na 1ª e aplica 15 na 2ª
        app.confirm_paste_valid_only(*source, target_selection, mode);
        assert_eq!(
            app.document
                .cell_value(CellAddress::new(items0[0], ids.item_qtde)),
            &Value::Number(Decimal::from_i64(3))
        );
        assert_eq!(
            app.document
                .cell_value(CellAddress::new(items0[1], ids.item_qtde)),
            &Value::Number(Decimal::from_i64(15))
        );

        // Ida e volta com Excel TSV para data ISO + moeda + percentual
        let date_tsv = PasteSource::ExternalTsv(parse_tsv_matrix("2026-12-25"));
        app.execute_paste_plan(
            date_tsv,
            Selection::Cell(CellAddress::new(p0, ids.ped_data)),
            PasteSpecialMode::All,
            false,
        );
        assert_eq!(
            app.document.cell_value(CellAddress::new(p0, ids.ped_data)),
            &Value::Date(NaiveDate::from_ymd(2026, 12, 25).unwrap())
        );
    }

    #[test]
    fn records_paste_into_structurally_compatible_different_block_remaps_ids() {
        let (mut app, ids) = demo_app();
        let p0 = app.document.root_records[0];

        // Cria um bloco irmão "Itens Extra" com esquema estruturalmente compatível ao de Itens
        let extra_td = nestor_core::TypeDef::new(
            "Item Extra",
            vec![
                FieldDef::scalar("Produto", ScalarKind::Text),
                FieldDef::scalar("Qtde", ScalarKind::Number),
                FieldDef::scalar("Unitário", ScalarKind::Number),
            ],
        );
        let extra_type = extra_td.id;
        let extra_list_field = FieldDef::list("Itens Extra", extra_type);
        let extra_list_fid = extra_list_field.id;
        app.apply_op(
            Operation::Schema(SchemaOp::AddRecordType {
                parent_type_id: ids.root_type,
                collection_field: extra_list_field,
                new_type: extra_td,
                field_index: 5,
            }),
            "add extra block",
        );

        // Cria 1 registro inicial em Itens Extra sob p0 para receber colagem abaixo dele
        let seed_subtree =
            nestor_core::RecordSubtree::new_empty(nestor_core::RecordId::new(), extra_type);
        let seed_id = seed_subtree.id;
        app.apply_op(
            Operation::Data(nestor_core::DataOp::InsertChildRecord {
                parent_id: p0,
                collection_field: extra_list_fid,
                record: seed_subtree,
                index: 0,
            }),
            "seed extra",
        );

        // Antes de adicionar o sub-bloco Lotes, os schemas diferem e a colagem deve ser recusada.
        let src_item = app.document.record(p0).unwrap().children(ids.ped_itens)[0];
        let src_lotes_count = app
            .document
            .record(src_item)
            .unwrap()
            .children(ids.item_lotes)
            .len();
        app.view.selection = Some(Selection::Records(vec![src_item]));
        app.copy_selection();
        app.view.selection = Some(Selection::Records(vec![seed_id]));
        app.paste_from_clipboard();
        assert!(app.error_banner.is_some());
        assert_eq!(
            app.document
                .record(p0)
                .unwrap()
                .children(extra_list_fid)
                .len(),
            1
        );

        // Agora adiciona o sub-bloco "Lotes" em Item Extra -> passa a ser recursivamente compatível!
        let extra_lote_td = nestor_core::TypeDef::new(
            "Lotes Extra",
            vec![
                FieldDef::scalar("Lote", ScalarKind::Text),
                FieldDef::scalar("Validade", ScalarKind::Date),
                FieldDef::scalar("Qtd", ScalarKind::Number),
            ],
        );
        let extra_lote_type = extra_lote_td.id;
        let extra_lotes_field = FieldDef::list("Lotes", extra_lote_type);
        let extra_lotes_fid = extra_lotes_field.id;
        app.apply_op(
            Operation::Schema(SchemaOp::AddRecordType {
                parent_type_id: extra_type,
                collection_field: extra_lotes_field,
                new_type: extra_lote_td,
                field_index: 3,
            }),
            "add extra lotes block",
        );

        app.error_banner = None;
        app.view.selection = Some(Selection::Records(vec![src_item]));
        app.copy_selection();
        app.view.selection = Some(Selection::Records(vec![seed_id]));
        app.paste_from_clipboard();

        let extra_children = app.document.record(p0).unwrap().children(extra_list_fid);
        assert_eq!(extra_children.len(), 2);
        let pasted_id = extra_children[1];
        assert_ne!(pasted_id, src_item);
        let extra_td = app.document.schema.type_def(extra_type).unwrap();
        let prod_fid = extra_td.fields[0].id;
        let qtde_fid = extra_td.fields[1].id;
        assert_eq!(
            app.document
                .cell_value(CellAddress::new(pasted_id, prod_fid)),
            &Value::Text("Teclado Mecânico".into())
        );
        assert_eq!(
            app.document
                .cell_value(CellAddress::new(pasted_id, qtde_fid)),
            &Value::Number(Decimal::from_i64(3))
        );
        assert_eq!(
            app.document
                .record(pasted_id)
                .unwrap()
                .children(extra_lotes_fid)
                .len(),
            src_lotes_count
        );

        app.undo();
        assert_eq!(
            app.document
                .record(p0)
                .unwrap()
                .children(extra_list_fid)
                .len(),
            1
        );
    }

    #[test]
    fn egui_shortcut_events_copy_cut_paste_and_shift_paste_work_end_to_end() {
        use eframe::egui;

        let (mut app, ids) = demo_app();
        let ctx = crate::fonts::new_embedded_only_egui_context(&app.fonts);

        let p0 = app.document.root_records[0];
        let p1 = app.document.root_records[1];
        let p2 = app.document.root_records[2];
        let src = CellAddress::new(p0, ids.ped_cliente);
        let dst = CellAddress::new(p1, ids.ped_cliente);
        let dst2 = CellAddress::new(p2, ids.ped_cliente);

        let bold_fmt = Format {
            bold: Some(true),
            ..Format::default()
        };
        app.apply_op(
            Operation::Format(FormatOp::SetCellFormat {
                address: src,
                format: bold_fmt.clone(),
            }),
            "fmt",
        );

        let run_frame =
            |ctx: &egui::Context, app: &mut EditorApp, events: Vec<egui::Event>, shift: bool| {
                let mut raw = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1280.0, 800.0),
                    )),
                    events,
                    ..Default::default()
                };
                raw.modifiers.shift = shift;
                ctx.run(raw, |c| {
                    crate::render_app_panels(c, app);
                })
            };

        // 1) Ctrl+C (egui-winit emite Event::Copy)
        app.view.selection = Some(Selection::Cell(src));
        let out = run_frame(&ctx, &mut app, vec![egui::Event::Copy], false);
        assert!(app.internal_clipboard.is_some());
        assert!(out
            .platform_output
            .commands
            .iter()
            .any(|c| matches!(c, egui::OutputCommand::CopyText(t) if t == "Alfa Ltda")));

        // 2) Ctrl+Shift+V (Event::Paste com shift=true -> somente valores, sem negrito)
        app.view.selection = Some(Selection::Cell(dst));
        run_frame(
            &ctx,
            &mut app,
            vec![egui::Event::Paste("Alfa Ltda".to_owned())],
            true,
        );
        assert_eq!(
            app.document.cell_value(dst),
            &Value::Text("Alfa Ltda".into())
        );
        assert!(!app.document.cell_formats.contains_key(&dst));

        // 3) Ctrl+X (Event::Cut) seguido de Ctrl+V (Event::Paste) -> move valor + formato em 1 Undo
        app.view.selection = Some(Selection::Cell(src));
        run_frame(&ctx, &mut app, vec![egui::Event::Cut], false);
        assert_eq!(
            app.document.cell_value(src),
            &Value::Text("Alfa Ltda".into())
        );

        app.view.selection = Some(Selection::Cell(dst2));
        run_frame(
            &ctx,
            &mut app,
            vec![egui::Event::Paste("Alfa Ltda".to_owned())],
            false,
        );
        assert_eq!(
            app.document.cell_value(dst2),
            &Value::Text("Alfa Ltda".into())
        );
        assert_eq!(app.document.cell_formats.get(&dst2), Some(&bold_fmt));
        assert_eq!(app.document.cell_value(src), &Value::Null);

        // 4) Event::Paste com texto externo (ex.: vindo do Excel)
        app.view.selection = Some(Selection::Cell(src));
        run_frame(
            &ctx,
            &mut app,
            vec![egui::Event::Paste("Externo Excel".to_owned())],
            false,
        );
        assert_eq!(
            app.document.cell_value(src),
            &Value::Text("Externo Excel".into())
        );
    }

    #[test]
    fn cross_tab_copy_and_deferred_cut_single_undo_t25() {
        let (mut app, ids) = demo_app();
        let s1 = app.active_sheet_id;
        let p0 = app.document.root_records[0];
        let src = CellAddress::new(p0, ids.ped_cliente);
        let original_text = app.document.cell_value(src).clone();

        // Duplica a aba com dados para obter aba B com schema compatível
        let s2 = app.duplicate_sheet(s1, true).unwrap();
        let s2_root = app.document.root_records[0];
        let s2_cliente_fid = app
            .document
            .schema
            .type_def(app.document.schema.root_type)
            .unwrap()
            .fields
            .iter()
            .find(|f| f.name == "Cliente")
            .unwrap()
            .id;
        let dst = CellAddress::new(s2_root, s2_cliente_fid);
        app.apply_op(
            Operation::Data(nestor_core::DataOp::SetCellValue {
                address: dst,
                value: Value::Text("Destino Inicial".into()),
            }),
            "set dst",
        );

        // 1) Recorte adiado na Aba A -> troca para Aba B -> Cola na Aba B
        assert!(app.switch_to_sheet(s1));
        app.view.selection = Some(Selection::Cell(src));
        app.cut_selection();
        assert_eq!(
            app.internal_clipboard.as_ref().map(|c| c.source_sheet_id),
            Some(s1)
        );
        // Origem ainda não foi limpa antes da colagem
        assert_eq!(app.document.cell_value(src), &original_text);

        assert!(app.switch_to_sheet(s2));
        app.view.selection = Some(Selection::Cell(dst));
        app.paste_from_clipboard();

        // Destino recebeu valor e origem na Aba A foi limpa
        assert_eq!(app.document.cell_value(dst), &original_text);
        assert_eq!(app.sheet_doc(s1).unwrap().cell_value(src), &Value::Null);

        // 2) Um único Undo global restaura a Aba A E desfaz a colagem na Aba B!
        app.undo();
        assert_eq!(
            app.sheet_doc(s2).unwrap().cell_value(dst),
            &Value::Text("Destino Inicial".into())
        );
        assert_eq!(app.sheet_doc(s1).unwrap().cell_value(src), &original_text);

        // 3) Um único Redo global reaplica ambos
        app.redo();
        assert_eq!(app.sheet_doc(s2).unwrap().cell_value(dst), &original_text);
        assert_eq!(app.sheet_doc(s1).unwrap().cell_value(src), &Value::Null);

        // 4) Excluir a aba de origem limpa o recorte pendente
        assert!(app.switch_to_sheet(s1));
        app.view.selection = Some(Selection::Cell(src));
        app.cut_selection();
        assert!(app.internal_clipboard.is_some());
        assert!(app.delete_sheet_irreversible(s1));
        assert!(
            app.internal_clipboard.is_none(),
            "excluir a aba de origem deve cancelar recorte adiado pendente"
        );
    }
}
