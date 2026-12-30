// Copyright (C) 2026 Ilton Salvador
//
// Teste de persistência (.eda salvar e reabrir) para escolhas de bloco-base e vínculos
// entre blocos (dimensão ancestral + medida no bloco-base) do DEF-17.

use nestor_core::{
    DashboardDef, DashboardWidget, Document, FieldDef, GridRect, ScalarKind, Schema, TypeDef,
    WidgetFieldBinding, WidgetId, Workbook,
};
use nestor_store::{SheetViews, SqliteStore, Store};
use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

#[test]
fn def17_eda_save_reopen_preserves_base_block_and_ancestor_bindings() {
    let lotes_custo_f = FieldDef::scalar("CustoLote", ScalarKind::Number);
    let lotes_custo = lotes_custo_f.id;
    let lotes_td = TypeDef::new("Lotes", vec![lotes_custo_f]);
    let lotes_tid = lotes_td.id;

    let itens_cat_f = FieldDef::scalar("Categoria", ScalarKind::Text);
    let itens_cat = itens_cat_f.id;
    let itens_lotes_f = FieldDef::list("Lotes", lotes_tid);
    let itens_td = TypeDef::new("Itens", vec![itens_cat_f, itens_lotes_f]);
    let itens_tid = itens_td.id;

    let pag_valor_f = FieldDef::scalar("ValorPago", ScalarKind::Number);
    let pag_valor = pag_valor_f.id;
    let pag_td = TypeDef::new("Pagamentos", vec![pag_valor_f]);
    let pag_tid = pag_td.id;

    let ped_reg_f = FieldDef::scalar("Regiao", ScalarKind::Text);
    let ped_reg = ped_reg_f.id;
    let ped_itens_f = FieldDef::list("Itens", itens_tid);
    let ped_pags_f = FieldDef::list("Pagamentos", pag_tid);
    let ped_td = TypeDef::new("Pedido", vec![ped_reg_f, ped_itens_f, ped_pags_f]);
    let ped_tid = ped_td.id;

    let schema = Schema::from_types(
        ped_tid,
        HashMap::from([
            (ped_tid, ped_td),
            (itens_tid, itens_td),
            (lotes_tid, lotes_td),
            (pag_tid, pag_td),
        ]),
    );
    let doc = Document::from_parts("DEF-17 Persistência", schema);
    let mut wb = Workbook::from_single_document(doc, "Pedidos");

    let w_lotes_pivot = WidgetId::from_u128(501);
    let w_pag_cleared = WidgetId::from_u128(502);

    let mut dash = DashboardDef::new_empty();
    dash.widgets = vec![
        // Pivot no neto (Lotes) com dimensão do avô (Pedido.Regiao) + dimensão do pai (Itens.Categoria) + medida do neto (Lotes.CustoLote)
        DashboardWidget {
            id: w_lotes_pivot,
            widget_type: "pivot_table".into(),
            title: Some("Lotes por Região e Categoria".into()),
            page_id: None,
            layout: GridRect::new(0, 0, 8, 5),
            bindings: vec![
                WidgetFieldBinding::field("row_dim", ped_tid, ped_reg, vec![]),
                WidgetFieldBinding::field("row_dim", itens_tid, itens_cat, vec![]),
                WidgetFieldBinding::field(
                    "value",
                    lotes_tid,
                    lotes_custo,
                    vec![ScalarKind::Number],
                )
                .with_options(serde_json::json!({ "agg": "sum" })),
                WidgetFieldBinding::block("base_block", lotes_tid),
            ],
            config: serde_json::json!({ "max_cols": 40 }),
        },
        // Componente no irmão (Pagamentos) após troca de bloco com vínculos limpos (apenas base_block persistido!)
        DashboardWidget {
            id: w_pag_cleared,
            widget_type: "filter_date".into(),
            title: Some("Filtro Data em Pagamentos".into()),
            page_id: None,
            layout: GridRect::new(8, 0, 4, 3),
            bindings: vec![WidgetFieldBinding::block("base_block", pag_tid)],
            config: serde_json::json!({ "scope": "page" }),
        },
    ];
    let sid = wb.sheets[0].meta.id;
    wb.sheets[0].dashboard = Some(dash.clone());

    let path = std::env::temp_dir().join(format!(
        "nestor_def17_persist_{}.eda",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let store = SqliteStore::new();
    store
        .save(&path, &wb, &SheetViews::new())
        .expect("salvar .eda");
    let (reopened, _) = store.load(&path).expect("reabrir .eda");
    let _ = std::fs::remove_file(&path);

    let re_dash = reopened
        .sheets
        .iter()
        .find(|s| s.meta.id == sid)
        .and_then(|s| s.dashboard.as_ref())
        .expect("dashboard preservado ao reabrir .eda");
    assert_eq!(
        *re_dash, dash,
        "bindings de base_block e ancestrais devem sobreviver intactos ao salvar/reabrir .eda"
    );
    assert_eq!(
        re_dash.widgets[0].bindings.last().unwrap().slot,
        "base_block"
    );
    assert_eq!(
        re_dash.widgets[0].bindings.last().unwrap().type_id,
        lotes_tid
    );
    assert_eq!(re_dash.widgets[1].bindings[0].slot, "base_block");
    assert_eq!(re_dash.widgets[1].bindings[0].type_id, pag_tid);
    let issues = re_dash.validate_against_schema(&reopened.sheets[0].doc.schema);
    assert!(
        issues.is_empty(),
        "nenhum problema de validação ao reabrir: {issues:?}"
    );
    let _ = pag_valor;
}
