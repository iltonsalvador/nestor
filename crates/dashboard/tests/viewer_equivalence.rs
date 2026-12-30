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

//! Testes de equivalência entre o motor `viewer.js` (MIT) e o backend Rust
//! (`nestor_view::AggStream` e `nestor_view::charts`), executando `viewer.js` via `node`.
//!
//! Sem Node.js no PATH este teste falha explicitamente (nunca passa silenciosamente).
//! O build de release do Nestor não depende de Node.js.

use nestor_core::synthetic::build_demo_document;
use nestor_core::{
    CellAddress, DashboardAggKind, DashboardDef, DashboardWidget, DataOp, Decimal, FieldDef,
    GridRect, NaiveDate, Operation, ScalarKind, SchemaOp, SheetId, UndoHistory, Value, WidgetId,
};
use nestor_dashboard::{
    decode_snapshot_gzip, encode_snapshot_gzip, project_dashboard_data, DashboardProjectionOptions,
};
use nestor_format::NumberLocale;
use nestor_i18n::Locale;
use nestor_view::aggregate::AggStream;
use nestor_view::{compute_gantt_bar, compute_gantt_scale, AggKind};
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

#[test]
fn viewer_js_matches_agg_stream_hierarchy_filter_and_gantt_semantics() {
    let has_node = Command::new("node")
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    assert!(
        has_node,
        "Node.js não encontrado no PATH: o teste viewer_equivalence exige `node` para validar \
         viewer.js (MIT) contra AggStream/charts (para pular localmente sem Node, execute \
         `cargo test --workspace -- --skip viewer_equivalence`). O build de release não depende de Node."
    );

    let (mut doc, ids) = build_demo_document();
    let mut hist = UndoHistory::new();

    // Testa precisão monetária sem deriva f64 (0.10 + 0.20 + 0.30 = 0.60 exato) em Pagamentos.
    let p0 = doc.root_records[0];
    let p0_pags = doc.record(p0).unwrap().children(ids.ped_pags).to_vec();
    if let Some(&first_pag) = p0_pags.first() {
        hist.apply(
            &mut doc,
            Operation::Data(DataOp::SetCellValue {
                address: CellAddress::new(first_pag, ids.pag_val),
                value: Value::Number(Decimal::parse_canonical("0.10").unwrap()),
            }),
            "0.10",
        )
        .unwrap();
    }
    if let Some(&second_pag) = p0_pags.get(1) {
        hist.apply(
            &mut doc,
            Operation::Data(DataOp::SetCellValue {
                address: CellAddress::new(second_pag, ids.pag_val),
                value: Value::Number(Decimal::parse_canonical("0.20").unwrap()),
            }),
            "0.20",
        )
        .unwrap();
    }

    // Adiciona colunas de Gantt em Itens (Início, Fim, Realizado %)
    let f_start = FieldDef::scalar("Inicio", ScalarKind::Date);
    let f_start_id = f_start.id;
    let f_end = FieldDef::scalar("Fim", ScalarKind::Date);
    let f_end_id = f_end.id;
    let f_prog = FieldDef::scalar("Progresso", ScalarKind::Number);
    let f_prog_id = f_prog.id;
    for (idx, f) in [f_start, f_end, f_prog].into_iter().enumerate() {
        hist.apply(
            &mut doc,
            Operation::Schema(SchemaOp::AddField {
                type_id: ids.item_type,
                field: f,
                index: 3 + idx,
            }),
            "Add Gantt col",
        )
        .unwrap();
    }
    let p0_items = doc.record(p0).unwrap().children(ids.ped_itens).to_vec();
    let gantt_dates = [(1, 10, 40), (5, 20, 0), (18, 12, 50)]; // último invertido!
    for (i, &iid) in p0_items.iter().enumerate() {
        let (d1, d2, pct) = gantt_dates[i % gantt_dates.len()];
        doc.record_mut(iid).unwrap().set_scalar(
            f_start_id,
            Value::Date(NaiveDate::from_ymd(2026, 3, d1).unwrap()),
        );
        doc.record_mut(iid).unwrap().set_scalar(
            f_end_id,
            Value::Date(NaiveDate::from_ymd(2026, 3, d2).unwrap()),
        );
        doc.record_mut(iid)
            .unwrap()
            .set_scalar(f_prog_id, Value::Number(Decimal::from_i64(pct)));
    }

    let dash = DashboardDef {
        widgets: vec![
            DashboardWidget::kpi(
                WidgetId::from_u128(1),
                Some("Pagamentos".into()),
                GridRect::new(0, 0, 4, 2),
                ids.pag_type,
                Some(ids.pag_val),
                DashboardAggKind::Sum,
            ),
            DashboardWidget::nested_table(
                WidgetId::from_u128(2),
                Some("Tabela".into()),
                GridRect::new(0, 2, 12, 6),
                ids.root_type,
                vec![
                    (ids.root_type, vec![ids.ped_cliente], true),
                    (ids.item_type, vec![ids.item_prod, ids.item_qtde], true),
                    (ids.lote_type, vec![ids.lote_qtd], true),
                ],
                true,
            ),
            DashboardWidget::gantt(
                WidgetId::from_u128(3),
                Some("Gantt Itens".into()),
                GridRect::new(0, 8, 12, 4),
                ids.item_type,
                Some(ids.item_prod),
                f_start_id,
                f_end_id,
                Some(f_prog_id),
                true,
            ),
        ],
        ..DashboardDef::new_empty()
    };

    let snap = project_dashboard_data(
        &doc,
        &dash,
        None,
        &DashboardProjectionOptions {
            sheet_id: SheetId::new(),
            sheet_name: "Pedidos".into(),
            doc_title: "Equiv".into(),
            data_revision: 1,
            locale: Locale::PtBr,
            number_locale: NumberLocale::PT_BR,
        },
    );
    let gz = encode_snapshot_gzip(&snap, false).unwrap();
    let (raw_json, _) = decode_snapshot_gzip(&gz.gzip_bytes).unwrap();

    // Referência Rust via `AggStream` para TODOS os pagamentos e para os pagamentos do Pedido 0.
    let all_kinds = AggKind::all();
    let mut agg_all_pags = AggStream::new(all_kinds);
    let mut agg_p0_pags = AggStream::new(all_kinds);
    for (r_idx, &rid) in doc.root_records.iter().enumerate() {
        for &pid in doc.record(rid).unwrap().children(ids.ped_pags) {
            let v = doc.cell_value(CellAddress::new(pid, ids.pag_val));
            agg_all_pags.push(v);
            if r_idx == 0 {
                agg_p0_pags.push(v);
            }
        }
    }
    let ref_all = agg_all_pags.finish(all_kinds);
    let ref_p0 = agg_p0_pags.finish(all_kinds);

    // Referência Rust para contagem de Lotes do primeiro Item do Pedido 0.
    let item0_lote_count = doc
        .record(p0_items[0])
        .unwrap()
        .children(ids.item_lotes)
        .len();

    // Referência Rust de Gantt para os itens do Pedido 0.
    let gantt_pairs: Vec<(Option<f64>, Option<f64>)> = p0_items
        .iter()
        .map(|&iid| {
            let s = match doc.cell_value(CellAddress::new(iid, f_start_id)) {
                Value::Date(d) => Some(d.to_epoch_days() as f64),
                _ => None,
            };
            let e = match doc.cell_value(CellAddress::new(iid, f_end_id)) {
                Value::Date(d) => Some(d.to_epoch_days() as f64),
                _ => None,
            };
            (s, e)
        })
        .collect();
    let ref_scale = compute_gantt_scale(&gantt_pairs).unwrap();
    let ref_bar0 = compute_gantt_bar(gantt_pairs[0].0, gantt_pairs[0].1, 0.4, ref_scale);

    let viewer_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("assets")
        .join("viewer.js");

    let script = r#"
const viewer = require(process.argv[1]);
let input = '';
process.stdin.setEncoding('utf8');
process.stdin.on('data', c => input += c);
process.stdin.on('end', () => {
  const snap = JSON.parse(input);
  const store = viewer.createStore(snap);
  const rootIdx = snap.blocks.findIndex(b => b.name === 'Pedido');
  const itemIdx = snap.blocks.findIndex(b => b.name === 'Itens');
  const loteIdx = snap.blocks.findIndex(b => b.name === 'Lotes');
  const pagIdx = snap.blocks.findIndex(b => b.name === 'Pagamentos');

  const kinds = ['count', 'sum', 'avg', 'min', 'max', 'distinct'];
  const allPags = {};
  const p0Pags = {};
  const p0PagRows = store.getActiveRows(pagIdx, { [rootIdx]: 0 });
  for (const k of kinds) {
    allPags[k] = store.aggregate(pagIdx, 0, k, null);
    p0Pags[k] = store.aggregate(pagIdx, 0, k, p0PagRows);
  }

  // Drill-down 3 níveis: Pedido 0 -> Item 0 -> Lotes desse Item!
  const item0LoteRows = store.getActiveRows(loteIdx, { [rootIdx]: 0, [itemIdx]: 0 });
  // Irmão Pagamentos NÃO deve ser filtrado por selecionar um Item!
  const pagRowsWithItemSel = store.getActiveRows(pagIdx, { [rootIdx]: 0, [itemIdx]: 0 });

  // Gantt nos itens do Pedido 0
  const p0ItemRows = store.getActiveRows(itemIdx, { [rootIdx]: 0 });
  const cols = snap.blocks[itemIdx].columns;
  const gantt = store.computeGanttItems(itemIdx, {
    taskColIdx: cols.findIndex(c => c.name === 'Produto'),
    startColIdx: cols.findIndex(c => c.name === 'Inicio'),
    endColIdx: cols.findIndex(c => c.name === 'Fim'),
    progressColIdx: cols.findIndex(c => c.name === 'Progresso'),
  }, p0ItemRows);

  // Agrupamento de barras + propagação de filtro cruzado no mesmo bloco (com autoexclusão do emissor) e em descendentes
  const bars = store.groupByCategory(itemIdx, 0, 1, 'sum', null, { maxBars: 2, groupOthers: true });
  const firstBar = bars[0];
  const barSel = { [itemIdx]: { rows: firstBar.rows, label: firstBar.label, sourceWidgetId: 'w-bar' } };
  const barSelfRows = store.getActiveRows(itemIdx, barSel, 'w-bar');
  const kpiSameBlockRows = store.getActiveRows(itemIdx, barSel, 'w-kpi');
  const descendantLoteRowsFromBar = store.getActiveRows(loteIdx, barSel, 'w-lote');

  process.stdout.write(JSON.stringify({
    allPags,
    p0Pags,
    item0LoteCount: item0LoteRows.length,
    pagRowsWithItemSelCount: pagRowsWithItemSel.length,
    p0PagCount: p0PagRows.length,
    gantt,
    barsCount: bars.length,
    hasOthers: bars.some(b => b.isOthers),
    totalItemRows: snap.blocks[itemIdx].row_count,
    firstBarRowCount: firstBar.rows.length,
    barSelfRowCount: barSelfRows.length,
    kpiSameBlockRowCount: kpiSameBlockRows.length,
    descendantLoteRowsFromBarCount: descendantLoteRowsFromBar.length,
  }));
});
"#;

    let mut child = Command::new("node")
        .arg("-e")
        .arg(script)
        .arg(&viewer_path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("falha ao executar node");
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(raw_json.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "node falhou: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let js: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();

    let val_to_canon = |v: &Value| -> String {
        match v {
            Value::Number(d) => d.to_string_canonical(),
            Value::Text(s) => s.clone(),
            _ => String::new(),
        }
    };
    let kind_names = ["count", "sum", "avg", "min", "max", "distinct"];
    for (idx, kname) in kind_names.iter().enumerate() {
        let exp_all = val_to_canon(&ref_all[idx].value);
        let got_all = js["allPags"][kname]["canonical"].as_str().unwrap();
        assert_eq!(
            got_all, exp_all,
            "divergência em allPags.{kname}: JS={got_all} vs Rust={exp_all}"
        );

        let exp_p0 = val_to_canon(&ref_p0[idx].value);
        let got_p0 = js["p0Pags"][kname]["canonical"].as_str().unwrap();
        assert_eq!(
            got_p0, exp_p0,
            "divergência em p0Pags.{kname}: JS={got_p0} vs Rust={exp_p0}"
        );
    }

    assert_eq!(
        js["item0LoteCount"].as_u64().unwrap() as usize,
        item0_lote_count
    );
    assert_eq!(
        js["pagRowsWithItemSelCount"].as_u64().unwrap(),
        js["p0PagCount"].as_u64().unwrap(),
        "selecionar Item não deve filtrar bloco irmão Pagamentos"
    );

    assert_eq!(js["barsCount"].as_u64().unwrap(), 2);
    assert!(js["hasOthers"].as_bool().unwrap());

    // Filtro cruzado no mesmo bloco: emissor mantém todas as linhas; outro widget no mesmo bloco filtra!
    assert_eq!(
        js["barSelfRowCount"].as_u64().unwrap(),
        js["totalItemRows"].as_u64().unwrap(),
        "gráfico emissor não deve se autofiltrar"
    );
    assert_eq!(
        js["kpiSameBlockRowCount"].as_u64().unwrap(),
        js["firstBarRowCount"].as_u64().unwrap(),
        "KPI do mesmo bloco deve receber o filtro da barra clicada"
    );
    assert!(
        js["kpiSameBlockRowCount"].as_u64().unwrap() < js["totalItemRows"].as_u64().unwrap(),
        "barra selecionada deve restringir o conjunto de linhas"
    );
    assert!(js["descendantLoteRowsFromBarCount"].as_u64().unwrap() > 0);

    // Gantt: escala e primeira barra devem coincidir com `nestor_view::charts`!
    assert!((js["gantt"]["scale"]["minVal"].as_f64().unwrap() - ref_scale.min_val).abs() < 1e-6);
    assert!((js["gantt"]["scale"]["maxVal"].as_f64().unwrap() - ref_scale.max_val).abs() < 1e-6);
    if let nestor_view::GanttBarState::Normal {
        start_ratio,
        end_ratio,
        progress_ratio,
        is_zero,
    } = ref_bar0
    {
        let b0 = &js["gantt"]["items"][0];
        assert_eq!(b0["state"].as_str(), Some("normal"));
        assert!((b0["startRatio"].as_f64().unwrap() - f64::from(start_ratio)).abs() < 1e-5);
        assert!((b0["endRatio"].as_f64().unwrap() - f64::from(end_ratio)).abs() < 1e-5);
        assert!((b0["progressRatio"].as_f64().unwrap() - f64::from(progress_ratio)).abs() < 1e-5);
        assert_eq!(b0["isZero"].as_bool(), Some(is_zero));
    } else {
        panic!("esperada barra normal no índice 0");
    }
}

#[test]
fn viewer_js_parte1_three_emitters_and_formula_error_counts() {
    use nestor_core::{RecordId, RecordSubtree, Schema, TypeDef};
    use nestor_formulas::{compile_user_formula, DependencyGraph, FormulaLocale};

    let f_cat_a = FieldDef::scalar("Regiao", ScalarKind::Text);
    let f_cat_b = FieldDef::scalar("Canal", ScalarKind::Text);
    let f_cat_c = FieldDef::scalar("Status", ScalarKind::Text);
    let f_num = FieldDef::scalar("Valor", ScalarKind::Number);
    let f_den = FieldDef::scalar("Divisor", ScalarKind::Number);
    let id_a = f_cat_a.id;
    let id_b = f_cat_b.id;
    let id_c = f_cat_c.id;
    let id_num = f_num.id;
    let id_den = f_den.id;
    let root_td = TypeDef::new("Vendas", vec![f_cat_a, f_cat_b, f_cat_c, f_num, f_den]);
    let root_tid = root_td.id;
    let mut types = std::collections::HashMap::new();
    types.insert(root_tid, root_td);
    let mut schema = Schema::from_types(root_tid, types);

    // Coluna calculada = [Valor] / [Divisor] para gerar #DIV/0! quando Divisor == 0
    let dag = DependencyGraph::from_schema(&schema);
    let compiled = compile_user_formula(
        "=[Valor]/[Divisor]",
        root_tid,
        None,
        &schema,
        &dag,
        FormulaLocale::PtBr,
    )
    .unwrap();
    let mut f_ratio = FieldDef::scalar("Taxa", ScalarKind::Number);
    f_ratio.formula = Some(compiled.canonical);
    let id_ratio = f_ratio.id;
    schema.type_def_mut(root_tid).unwrap().fields.push(f_ratio);

    let mut doc = nestor_core::Document::from_parts("P1", schema);
    // 6 registros cobrindo combinações de Regiao × Canal × Status e 2 erros #DIV/0! (linhas 0 e 3)
    let rows_data = [
        ("Sul", "Web", "Pago", 100, 0),      // r0: #DIV/0!
        ("Sul", "Web", "Pago", 200, 2),      // r1: 100
        ("Sul", "Web", "Aberto", 300, 3),    // r2: 100
        ("Sul", "Loja", "Pago", 400, 0),     // r3: #DIV/0!
        ("Norte", "Web", "Pago", 500, 5),    // r4: 100
        ("Norte", "Loja", "Aberto", 600, 6), // r5: 100
    ];
    for (reg, can, st, val, den) in rows_data {
        let rid = RecordId::new();
        let mut sub = RecordSubtree::new_empty(rid, root_tid);
        sub.scalar_values.insert(id_a, Value::Text(reg.into()));
        sub.scalar_values.insert(id_b, Value::Text(can.into()));
        sub.scalar_values.insert(id_c, Value::Text(st.into()));
        sub.scalar_values
            .insert(id_num, Value::Number(Decimal::from_i64(val)));
        sub.scalar_values
            .insert(id_den, Value::Number(Decimal::from_i64(den)));
        doc.insert_subtree_at(None, doc.root_records.len(), sub);
    }

    let dash = DashboardDef {
        widgets: vec![
            DashboardWidget::kpi(
                WidgetId::from_u128(10),
                Some("KPI".into()),
                GridRect::new(0, 0, 4, 2),
                root_tid,
                Some(id_ratio),
                DashboardAggKind::Sum,
            ),
            DashboardWidget::bar_chart(
                WidgetId::from_u128(11),
                Some("Por Região".into()),
                GridRect::new(0, 2, 4, 4),
                root_tid,
                id_a,
                Some(id_num),
                DashboardAggKind::Sum,
            ),
            DashboardWidget::bar_chart(
                WidgetId::from_u128(12),
                Some("Por Canal".into()),
                GridRect::new(4, 2, 4, 4),
                root_tid,
                id_b,
                Some(id_num),
                DashboardAggKind::Sum,
            ),
            DashboardWidget::bar_chart(
                WidgetId::from_u128(13),
                Some("Por Status".into()),
                GridRect::new(8, 2, 4, 4),
                root_tid,
                id_c,
                Some(id_num),
                DashboardAggKind::Sum,
            ),
        ],
        ..DashboardDef::new_empty()
    };

    let snap = project_dashboard_data(
        &doc,
        &dash,
        None,
        &DashboardProjectionOptions {
            sheet_id: SheetId::new(),
            sheet_name: "Vendas".into(),
            doc_title: "P1".into(),
            data_revision: 1,
            locale: Locale::PtBr,
            number_locale: NumberLocale::PT_BR,
        },
    );
    let raw_json = serde_json::to_string(&snap).unwrap();
    let viewer_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("assets")
        .join("viewer.js");

    let script = r#"
const viewer = require(process.argv[1]);
let input = '';
process.stdin.setEncoding('utf8');
process.stdin.on('data', c => input += c);
process.stdin.on('end', () => {
  const snap = JSON.parse(input);
  const store = viewer.createStore(snap);
  const bIdx = 0;
  const cols = snap.blocks[0].columns;
  const ratioColIdx = cols.findIndex(c => c.name === 'Taxa');

  // 1) Três emissores no MESMO bloco combinados com AND via API de seleções por emissor
  let sels = viewer.createSelectionState();
  sels = viewer.toggleEmitterSelection(sels, { blockIdx: bIdx, sourceWidgetId: 'w-reg', rows: [0, 1, 2, 3], label: 'Sul' });
  sels = viewer.toggleEmitterSelection(sels, { blockIdx: bIdx, sourceWidgetId: 'w-can', rows: [0, 1, 2, 4], label: 'Web' });
  sels = viewer.toggleEmitterSelection(sels, { blockIdx: bIdx, sourceWidgetId: 'w-st',  rows: [0, 1, 3, 4], label: 'Pago' });

  const activeCount3 = viewer.listActiveSelections(sels).length;
  // KPI (não emissor) recebe interseção AND dos 3: [0, 1]
  const kpiRows3 = Array.from(store.getActiveRows(bIdx, sels, 'w-kpi'));
  // w-reg é autoexcluído do próprio filtro, mas recebe w-can AND w-st: [0, 1, 4]
  const regSelfRows = Array.from(store.getActiveRows(bIdx, sels, 'w-reg'));
  // Remover apenas w-can deixa w-reg AND w-st ativos -> [0, 1, 3]
  const selsAfterRemove1 = viewer.removeEmitterSelection(sels, 'w-can');
  const activeCount2 = viewer.listActiveSelections(selsAfterRemove1).length;
  const kpiRows2 = Array.from(store.getActiveRows(bIdx, selsAfterRemove1, 'w-kpi'));

  // 2) Contagem de erros de fórmula respeitando os filtros ativos
  const errAll = store.countFormulaErrors(bIdx, [ratioColIdx], store.getActiveRows(bIdx, null, 'w-kpi'));
  const err3 = store.countFormulaErrors(bIdx, [ratioColIdx], kpiRows3);
  const errNoErr = store.countFormulaErrors(bIdx, [ratioColIdx], [1, 2, 4, 5]);

  process.stdout.write(JSON.stringify({
    activeCount3,
    kpiRows3,
    regSelfRows,
    activeCount2,
    kpiRows2,
    errAll,
    err3,
    errNoErr,
  }));
});
"#;

    let mut child = Command::new("node")
        .arg("-e")
        .arg(script)
        .arg(&viewer_path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("falha ao executar node");
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(raw_json.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "node falhou: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let js: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(js["activeCount3"].as_u64(), Some(3));
    assert_eq!(js["kpiRows3"], serde_json::json!([0, 1]));
    assert_eq!(js["regSelfRows"], serde_json::json!([0, 1, 4]));
    assert_eq!(js["activeCount2"].as_u64(), Some(2));
    assert_eq!(js["kpiRows2"], serde_json::json!([0, 1, 3]));
    assert_eq!(js["errAll"].as_u64(), Some(2));
    assert_eq!(js["err3"].as_u64(), Some(1));
    assert_eq!(js["errNoErr"].as_u64(), Some(0));
}

#[test]
fn viewer_js_parte2_filter_by_selected_children_3_levels_and_siblings() {
    use nestor_core::{RecordId, RecordSubtree, Schema, TypeDef};

    // Hierarquia de 3 níveis (Pedido -> Itens -> Lotes) + bloco irmão (Pagamentos)
    let f_lote_cod = FieldDef::scalar("Codigo", ScalarKind::Text);
    let id_lote_cod = f_lote_cod.id;
    let lote_td = TypeDef::new("Lotes", vec![f_lote_cod]);
    let lote_tid = lote_td.id;

    let f_item_prod = FieldDef::scalar("Produto", ScalarKind::Text);
    let f_item_st = FieldDef::scalar("Status", ScalarKind::Text);
    let f_item_lotes = FieldDef::list("Lotes", lote_tid);
    let id_item_prod = f_item_prod.id;
    let id_item_st = f_item_st.id;
    let id_item_lotes = f_item_lotes.id;
    let item_td = TypeDef::new("Itens", vec![f_item_prod, f_item_st, f_item_lotes]);
    let item_tid = item_td.id;

    let f_pag_val = FieldDef::scalar("ValorPag", ScalarKind::Number);
    let id_pag_val = f_pag_val.id;
    let pag_td = TypeDef::new("Pagamentos", vec![f_pag_val]);
    let pag_tid = pag_td.id;

    let f_ped_cli = FieldDef::scalar("Cliente", ScalarKind::Text);
    let f_ped_val = FieldDef::scalar("ValorPed", ScalarKind::Number);
    let f_ped_itens = FieldDef::list("Itens", item_tid);
    let f_ped_pags = FieldDef::list("Pagamentos", pag_tid);
    let id_ped_cli = f_ped_cli.id;
    let id_ped_val = f_ped_val.id;
    let id_ped_itens = f_ped_itens.id;
    let id_ped_pags = f_ped_pags.id;
    let ped_td = TypeDef::new(
        "Pedido",
        vec![f_ped_cli, f_ped_val, f_ped_itens, f_ped_pags],
    );
    let ped_tid = ped_td.id;

    let mut types = std::collections::HashMap::new();
    types.insert(ped_tid, ped_td);
    types.insert(item_tid, item_td);
    types.insert(lote_tid, lote_td);
    types.insert(pag_tid, pag_td);
    let schema = Schema::from_types(ped_tid, types);
    let mut doc = nestor_core::Document::from_parts("Parte2", schema);

    let mk_lote = |code: &str| {
        let mut s = RecordSubtree::new_empty(RecordId::new(), lote_tid);
        s.scalar_values
            .insert(id_lote_cod, Value::Text(code.into()));
        s
    };
    let mk_item = |prod: &str, st: &str, lotes: Vec<RecordSubtree>| {
        let mut s = RecordSubtree::new_empty(RecordId::new(), item_tid);
        s.scalar_values
            .insert(id_item_prod, Value::Text(prod.into()));
        s.scalar_values.insert(id_item_st, Value::Text(st.into()));
        s.children.insert(id_item_lotes, lotes);
        s
    };
    let mk_pag = |val: i64| {
        let mut s = RecordSubtree::new_empty(RecordId::new(), pag_tid);
        s.scalar_values
            .insert(id_pag_val, Value::Number(Decimal::from_i64(val)));
        s
    };
    let mk_ped = |cli: &str, val: i64, itens: Vec<RecordSubtree>, pags: Vec<RecordSubtree>| {
        let mut s = RecordSubtree::new_empty(RecordId::new(), ped_tid);
        s.scalar_values.insert(id_ped_cli, Value::Text(cli.into()));
        s.scalar_values
            .insert(id_ped_val, Value::Number(Decimal::from_i64(val)));
        s.children.insert(id_ped_itens, itens);
        s.children.insert(id_ped_pags, pags);
        s
    };

    // Pedido 0 (1000): Item 0 (Mouse, Pendente) [L-A], Item 1 (Teclado, Entregue) [L-B], Pag 0 (1000)
    doc.insert_subtree_at(
        None,
        0,
        mk_ped(
            "P0",
            1000,
            vec![
                mk_item("Mouse", "Pendente", vec![mk_lote("L-A")]),
                mk_item("Teclado", "Entregue", vec![mk_lote("L-B")]),
            ],
            vec![mk_pag(1000)],
        ),
    );
    // Pedido 1 (2000): Item 2 (Mouse, Entregue) [L-C, L-D], Item 3 (Mouse, Entregue) [L-E], Pags (1500, 500)
    doc.insert_subtree_at(
        None,
        1,
        mk_ped(
            "P1",
            2000,
            vec![
                mk_item("Mouse", "Entregue", vec![mk_lote("L-C"), mk_lote("L-D")]),
                mk_item("Mouse", "Entregue", vec![mk_lote("L-E")]),
            ],
            vec![mk_pag(1500), mk_pag(500)],
        ),
    );
    // Pedido 2 (3000): Item 4 (Monitor, Pendente) [L-F], Pag 3 (3000)
    doc.insert_subtree_at(
        None,
        2,
        mk_ped(
            "P2",
            3000,
            vec![mk_item("Monitor", "Pendente", vec![mk_lote("L-F")])],
            vec![mk_pag(3000)],
        ),
    );

    let dash = DashboardDef {
        widgets: vec![
            DashboardWidget::kpi(
                WidgetId::from_u128(1),
                Some("KPI Pedido".into()),
                GridRect::new(0, 0, 4, 2),
                ped_tid,
                Some(id_ped_val),
                DashboardAggKind::Sum,
            ),
            DashboardWidget::kpi(
                WidgetId::from_u128(2),
                Some("KPI Pag".into()),
                GridRect::new(4, 0, 4, 2),
                pag_tid,
                Some(id_pag_val),
                DashboardAggKind::Sum,
            ),
            DashboardWidget::bar_chart(
                WidgetId::from_u128(3),
                Some("Prod".into()),
                GridRect::new(0, 2, 4, 4),
                item_tid,
                id_item_prod,
                None,
                DashboardAggKind::Count,
            ),
            DashboardWidget::bar_chart(
                WidgetId::from_u128(4),
                Some("Status".into()),
                GridRect::new(4, 2, 4, 4),
                item_tid,
                id_item_st,
                None,
                DashboardAggKind::Count,
            ),
            DashboardWidget::bar_chart(
                WidgetId::from_u128(5),
                Some("Lotes".into()),
                GridRect::new(8, 2, 4, 4),
                lote_tid,
                id_lote_cod,
                None,
                DashboardAggKind::Count,
            ),
        ],
        ..DashboardDef::new_empty()
    };

    let snap = project_dashboard_data(
        &doc,
        &dash,
        None,
        &DashboardProjectionOptions {
            sheet_id: SheetId::new(),
            sheet_name: "Pedidos".into(),
            doc_title: "P2".into(),
            data_revision: 1,
            locale: Locale::PtBr,
            number_locale: NumberLocale::PT_BR,
        },
    );
    let raw_json = serde_json::to_string(&snap).unwrap();
    let viewer_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("assets")
        .join("viewer.js");

    let script = r#"
const viewer = require(process.argv[1]);
let input = '';
process.stdin.setEncoding('utf8');
process.stdin.on('data', c => input += c);
process.stdin.on('end', () => {
  const snap = JSON.parse(input);
  const store = viewer.createStore(snap);
  const pedIdx = snap.blocks.findIndex(b => b.name === 'Pedido');
  const itemIdx = snap.blocks.findIndex(b => b.name === 'Itens');
  const loteIdx = snap.blocks.findIndex(b => b.name === 'Lotes');
  const pagIdx = snap.blocks.findIndex(b => b.name === 'Pagamentos');

  // Cenário A: Seleção no 3º nível (Lote L-C -> row 2, sob Item 2 de Pedido 1)
  let selLote = viewer.createSelectionState();
  selLote = viewer.toggleEmitterSelection(selLote, { blockIdx: loteIdx, sourceWidgetId: 'w-lote', rows: [2], label: 'L-C' });

  const pedDefault = Array.from(store.getActiveRows(pedIdx, selLote, 'w-kpi-ped', { filterBySelectedChildren: false }));
  const pagDefault = Array.from(store.getActiveRows(pagIdx, selLote, 'w-kpi-pag', { filterBySelectedChildren: false }));
  const itemUp = Array.from(store.getActiveRows(itemIdx, selLote, 'w-kpi-item', { filterBySelectedChildren: true }));
  const pedUp = Array.from(store.getActiveRows(pedIdx, selLote, 'w-kpi-ped', { filterBySelectedChildren: true }));
  const pagUp = Array.from(store.getActiveRows(pagIdx, selLote, 'w-kpi-pag', { filterBySelectedChildren: true }));
  const pedUpSum = store.aggregate(pedIdx, 0, 'sum', pedUp).canonical;
  const pagUpSum = store.aggregate(pagIdx, 0, 'sum', pagUp).canonical;

  // Cenário B: Dois filtros no MESMO bloco filho (Itens: Produto=Mouse [0,2,3] AND Status=Entregue [1,2,3])
  // Pedido 0 tem Mouse(Pendente) e Teclado(Entregue) -> NENHUM filho único atende aos dois -> Pedido 0 EXCLUÍDO!
  // Pedido 1 tem 2 filhos atendendo aos dois -> Pedido 1 entra 1 vez inteira (2000, sem rateio/duplicação)!
  let selTwoItems = viewer.createSelectionState();
  selTwoItems = viewer.toggleEmitterSelection(selTwoItems, { blockIdx: itemIdx, sourceWidgetId: 'w-prod', rows: [0, 2, 3], label: 'Mouse' });
  selTwoItems = viewer.toggleEmitterSelection(selTwoItems, { blockIdx: itemIdx, sourceWidgetId: 'w-st',   rows: [1, 2, 3], label: 'Entregue' });

  const pedTwoUp = Array.from(store.getActiveRows(pedIdx, selTwoItems, 'w-kpi-ped', { filterBySelectedChildren: true }));
  const pagTwoUp = Array.from(store.getActiveRows(pagIdx, selTwoItems, 'w-kpi-pag', { filterBySelectedChildren: true }));
  const pedTwoSum = store.aggregate(pedIdx, 0, 'sum', pedTwoUp).canonical;
  const pagTwoSum = store.aggregate(pagIdx, 0, 'sum', pagTwoUp).canonical;

  process.stdout.write(JSON.stringify({
    pedDefault,
    pagDefault,
    itemUp,
    pedUp,
    pagUp,
    pedUpSum,
    pagUpSum,
    pedTwoUp,
    pagTwoUp,
    pedTwoSum,
    pagTwoSum,
  }));
});
"#;

    let mut child = Command::new("node")
        .arg("-e")
        .arg(script)
        .arg(&viewer_path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("falha ao executar node");
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(raw_json.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "node falhou: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let js: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(js["pedDefault"], serde_json::json!([0, 1, 2]));
    assert_eq!(js["pagDefault"], serde_json::json!([0, 1, 2, 3]));
    assert_eq!(js["itemUp"], serde_json::json!([2]));
    assert_eq!(js["pedUp"], serde_json::json!([1]));
    assert_eq!(js["pagUp"], serde_json::json!([1, 2]));
    assert_eq!(js["pedUpSum"].as_str(), Some("2000"));
    assert_eq!(js["pagUpSum"].as_str(), Some("2000"));
    assert_eq!(
        js["pedTwoUp"],
        serde_json::json!([1]),
        "com 2 filtros no filho, o mesmo registro filho deve atender a ambos"
    );
    assert_eq!(js["pagTwoUp"], serde_json::json!([1, 2]));
    assert_eq!(
        js["pedTwoSum"].as_str(),
        Some("2000"),
        "sem rateio e sem duplicação de valor do pai"
    );
    assert_eq!(js["pagTwoSum"].as_str(), Some("2000"));
}

#[test]
fn viewer_js_onda6_date_grouping_cartesian_pareto_scurve() {
    use nestor_core::{NaiveDate, RecordId, RecordSubtree, Schema, TypeDef};

    let f_cat = FieldDef::scalar("Categoria", ScalarKind::Text);
    let f_ser = FieldDef::scalar("Regiao", ScalarKind::Text);
    let f_dt = FieldDef::scalar("Data", ScalarKind::Date);
    let f_plan = FieldDef::scalar("Previsto", ScalarKind::Number);
    let f_real = FieldDef::scalar("Realizado", ScalarKind::Number);
    let id_cat = f_cat.id;
    let id_ser = f_ser.id;
    let id_dt = f_dt.id;
    let id_plan = f_plan.id;
    let id_real = f_real.id;

    let td = TypeDef::new("Lancamento", vec![f_cat, f_ser, f_dt, f_plan, f_real]);
    let tid = td.id;
    let mut types = std::collections::HashMap::new();
    types.insert(tid, td);
    let mut doc = nestor_core::Document::from_parts("Onda6", Schema::from_types(tid, types));

    // Datas reais (UTC):
    // 2025-12-29 = epoch day 20451 (segunda-feira -> semana ISO 2026-W01!)
    // 2026-01-15 = 2026-01, Q1
    // 2026-02-10 = 2026-02, Q1
    // 2026-04-05 = 2026-04, Q2
    let d = |y, m, day| NaiveDate::from_ymd(y, m, day).unwrap();
    let rows_data: &[(&str, &str, NaiveDate, i64, Option<i64>)] = &[
        ("Alfa", "Norte", d(2025, 12, 29), 100, Some(80)),
        ("Beta", "Sul", d(2026, 1, 15), 200, Some(150)),
        ("Alfa", "Sul", d(2026, 1, 15), 50, Some(70)),
        ("Gama", "Norte", d(2026, 2, 10), 300, Some(260)),
        ("Negativo", "Norte", d(2026, 4, 5), -40, None),
    ];
    for (idx, (cat, ser, dt, plan, real)) in rows_data.iter().enumerate() {
        let mut s = RecordSubtree::new_empty(RecordId::new(), tid);
        s.scalar_values.insert(id_cat, Value::Text((*cat).into()));
        s.scalar_values.insert(id_ser, Value::Text((*ser).into()));
        s.scalar_values.insert(id_dt, Value::Date(*dt));
        s.scalar_values
            .insert(id_plan, Value::Number(Decimal::from_i64(*plan)));
        if let Some(rv) = real {
            s.scalar_values
                .insert(id_real, Value::Number(Decimal::from_i64(*rv)));
        }
        doc.insert_subtree_at(None, idx, s);
    }

    let dash = DashboardDef {
        widgets: vec![
            DashboardWidget::cartesian(
                WidgetId::from_u128(601),
                Some("Curva S".into()),
                GridRect::new(0, 0, 6, 4),
                "s_curve",
                tid,
                id_dt,
                None,
                vec![
                    (Some(id_plan), DashboardAggKind::Sum, "line", 0),
                    (Some(id_real), DashboardAggKind::Sum, "line", 0),
                ],
            ),
            DashboardWidget::bar_chart(
                WidgetId::from_u128(602),
                Some("Cat".into()),
                GridRect::new(6, 0, 6, 4),
                tid,
                id_cat,
                Some(id_real),
                DashboardAggKind::Sum,
            ),
            DashboardWidget::bar_chart(
                WidgetId::from_u128(603),
                Some("Reg".into()),
                GridRect::new(0, 4, 6, 4),
                tid,
                id_ser,
                None,
                DashboardAggKind::Count,
            ),
        ],
        ..DashboardDef::new_empty()
    };

    let snap = project_dashboard_data(
        &doc,
        &dash,
        None,
        &DashboardProjectionOptions {
            sheet_id: SheetId::new(),
            sheet_name: "Projeto".into(),
            doc_title: "Onda6".into(),
            data_revision: 1,
            locale: Locale::PtBr,
            number_locale: NumberLocale::PT_BR,
        },
    );
    let raw_json = serde_json::to_string(&snap).unwrap();
    let viewer_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("assets")
        .join("viewer.js");

    let script = r#"
const viewer = require(process.argv[1]);
let input = '';
process.stdin.setEncoding('utf8');
process.stdin.on('data', c => input += c);
process.stdin.on('end', () => {
  const snap = JSON.parse(input);
  const store = viewer.createStore(snap);
  const bIdx = 0;
  const colIdx = (name) => snap.blocks[0].columns.findIndex(c => c.name === name);
  const cCat = colIdx('Categoria');
  const cSer = colIdx('Regiao');
  const cDt = colIdx('Data');
  const cPlan = colIdx('Previsto');
  const cReal = colIdx('Realizado');

  // D29: ISO week boundary (2025-12-29 is Monday of ISO week 2026-W01!)
  const wkBoundary = viewer.dateBucketKey(20451, 'week');
  const qLabels = {
    'pt-BR': viewer.formatDateBucketLabel('2026-Q1', 'quarter', 'pt-BR'),
    'en': viewer.formatDateBucketLabel('2026-Q1', 'quarter', 'en'),
    'es': viewer.formatDateBucketLabel('2026-Q1', 'quarter', 'es'),
    'fr': viewer.formatDateBucketLabel('2026-Q1', 'quarter', 'fr'),
    'zh-CN': viewer.formatDateBucketLabel('2026-Q1', 'quarter', 'zh-CN'),
  };

  // D30: bar_stacked_100 with negative -> warning neg_stacked_100
  const stacked100 = store.buildCartesianData(bIdx, {
    preset: 'bar_stacked_100',
    catColIdx: cCat,
    seriesColIdx: cSer,
    measures: [{ colIdx: cPlan, agg: 'sum', chartType: 'bar', yAxis: 0, name: 'Previsto' }],
  });

  // D30: combo dual axis (2 measures)
  const combo = store.buildCartesianData(bIdx, {
    preset: 'combo',
    catColIdx: cDt,
    dateGranularity: 'month',
    measures: [
      { colIdx: cPlan, agg: 'sum', chartType: 'bar', yAxis: 0, name: 'Previsto' },
      { colIdx: cReal, agg: 'sum', chartType: 'line', yAxis: 1, name: 'Realizado' },
    ],
  });

  // D31: Pareto descending + cumulative % + omits negative with warning
  const pareto = store.buildCartesianData(bIdx, {
    preset: 'pareto',
    catColIdx: cCat,
    measures: [{ colIdx: cPlan, agg: 'sum', chartType: 'bar', yAxis: 0, name: 'Previsto' }],
  });

  // D31: S-Curve cumulative planned vs actual with cutoff = '2026-02'
  const scurve = store.buildCartesianData(bIdx, {
    preset: 's_curve',
    catColIdx: cDt,
    dateGranularity: 'month',
    actualCutoff: '2026-02',
    measures: [
      { colIdx: cPlan, agg: 'sum', chartType: 'line', yAxis: 0, name: 'Previsto' },
      { colIdx: cReal, agg: 'sum', chartType: 'line', yAxis: 0, name: 'Realizado' },
    ],
  });

  process.stdout.write(JSON.stringify({
    wkBoundary,
    qLabels,
    stacked100Warnings: stacked100.warnings,
    comboCats: combo.categories.map(c => c.key),
    comboAxes: combo.series.map(s => s.yAxisIndex),
    paretoCats: pareto.categories.map(c => c.label),
    paretoBars: pareto.series[0].values,
    paretoCum: pareto.series[1].values,
    paretoWarnings: pareto.warnings,
    scurveCats: scurve.categories.map(c => c.key),
    scurvePlan: scurve.series[0].values,
    scurveReal: scurve.series[1].values,
  }));
});
"#;

    let mut child = Command::new("node")
        .arg("-e")
        .arg(script)
        .arg(&viewer_path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("falha ao executar node");
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(raw_json.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "node falhou: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let js: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        js["wkBoundary"].as_str(),
        Some("2026-W01"),
        "2025-12-29 deve cair na semana ISO 2026-W01"
    );
    assert_eq!(js["qLabels"]["pt-BR"].as_str(), Some("T1/2026"));
    assert_eq!(js["qLabels"]["en"].as_str(), Some("Q1 2026"));
    assert_eq!(js["qLabels"]["es"].as_str(), Some("T1/2026"));
    assert_eq!(js["qLabels"]["fr"].as_str(), Some("T1/2026"));
    assert_eq!(js["qLabels"]["zh-CN"].as_str(), Some("2026年Q1"));

    assert_eq!(
        js["stacked100Warnings"][0]["kind"].as_str(),
        Some("neg_stacked_100"),
        "bar_stacked_100 deve sinalizar aviso ao detectar negativos"
    );
    assert_eq!(js["comboAxes"], serde_json::json!([0, 1]));
    assert_eq!(
        js["comboCats"],
        serde_json::json!(["2025-12", "2026-01", "2026-02", "2026-04"])
    );

    // Pareto: Gama(300), Beta(200), Alfa(150); Negativo(-40) omitido com aviso!
    assert_eq!(
        js["paretoCats"],
        serde_json::json!(["Gama", "Beta", "Alfa"])
    );
    assert_eq!(js["paretoBars"], serde_json::json!([300, 200, 150]));
    assert_eq!(js["paretoWarnings"][0]["kind"].as_str(), Some("neg_pareto"));
    let cum_last = js["paretoCum"][2].as_f64().unwrap();
    assert!(
        (cum_last - 100.0).abs() < 0.01,
        "Pareto acumulado final deve ser 100%, foi {cum_last}"
    );

    // Curva S: acumulado Previsto = [100, 350, 650, 610], Realizado com corte 2026-02 = [80, 300, 560, null]
    assert_eq!(js["scurvePlan"], serde_json::json!([100, 350, 650, 610]));
    assert_eq!(js["scurveReal"][0].as_f64(), Some(80.0));
    assert_eq!(js["scurveReal"][1].as_f64(), Some(300.0));
    assert_eq!(js["scurveReal"][2].as_f64(), Some(560.0));
    assert!(
        js["scurveReal"][3].is_null(),
        "Curva S deve interromper linha realizada após data de corte (2026-02)"
    );
}

#[test]
fn viewer_js_onda7_filters_ctrl_click_cross_filter_role_and_kpi_target() {
    use nestor_core::{NaiveDate, RecordId, RecordSubtree, Schema, TypeDef};

    let f_cat = FieldDef::scalar("Categoria", ScalarKind::Text);
    let f_dt = FieldDef::scalar("Data", ScalarKind::Date);
    let f_val = FieldDef::scalar("Valor", ScalarKind::Number);
    let id_cat = f_cat.id;
    let id_dt = f_dt.id;
    let id_val = f_val.id;

    let td = TypeDef::new("Venda", vec![f_cat, f_dt, f_val]);
    let tid = td.id;
    let mut types = std::collections::HashMap::new();
    types.insert(tid, td);
    let mut doc = nestor_core::Document::from_parts("Onda7", Schema::from_types(tid, types));

    let d = |y, m, day| NaiveDate::from_ymd(y, m, day).unwrap();
    let rows: &[(&str, NaiveDate, i64)] = &[
        ("A", d(2026, 1, 10), 100),
        ("B", d(2026, 1, 20), 200),
        ("C", d(2026, 2, 15), 300),
        ("A", d(2026, 3, 10), 400),
    ];
    for (i, (c, dt, v)) in rows.iter().enumerate() {
        let mut s = RecordSubtree::new_empty(RecordId::new(), tid);
        s.scalar_values.insert(id_cat, Value::Text((*c).into()));
        s.scalar_values.insert(id_dt, Value::Date(*dt));
        s.scalar_values
            .insert(id_val, Value::Number(Decimal::from_i64(*v)));
        doc.insert_subtree_at(None, i, s);
    }

    let mut w_flist = DashboardWidget::filter_list(
        WidgetId::from_u128(701),
        Some("Cat".into()),
        GridRect::new(0, 0, 4, 3),
        tid,
        id_cat,
    );
    w_flist.config["initial_values"] = serde_json::json!(["A", "B"]);

    let mut w_fdate = DashboardWidget::filter_date(
        WidgetId::from_u128(702),
        Some("Data".into()),
        GridRect::new(4, 0, 4, 3),
        tid,
        id_dt,
    );
    w_fdate.config["initial_start"] = serde_json::json!("2026-01-01");
    w_fdate.config["initial_end"] = serde_json::json!("2026-01-31");

    let mut w_frange = DashboardWidget::filter_range(
        WidgetId::from_u128(703),
        Some("Faixa".into()),
        GridRect::new(8, 0, 4, 3),
        tid,
        id_val,
    );
    w_frange.config["initial_min"] = serde_json::json!(150);

    let dash = DashboardDef {
        widgets: vec![w_flist, w_fdate, w_frange],
        ..DashboardDef::new_empty()
    };

    // Verifica que dashboard somente com filtros NÃO exige ECharts (0 B de ECharts!)
    assert!(
        !dash.requires_echarts(),
        "dashboard somente com filtros não deve exigir ECharts"
    );

    let snap = project_dashboard_data(
        &doc,
        &dash,
        None,
        &DashboardProjectionOptions {
            sheet_id: SheetId::new(),
            sheet_name: "Vendas".into(),
            doc_title: "Onda7".into(),
            data_revision: 1,
            locale: Locale::PtBr,
            number_locale: NumberLocale::PT_BR,
        },
    );
    let payload = serde_json::json!({ "dash": dash, "snap": snap });
    let viewer_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("assets")
        .join("viewer.js");

    let script = r#"
const viewer = require(process.argv[1]);
let input = '';
process.stdin.setEncoding('utf8');
process.stdin.on('data', c => input += c);
process.stdin.on('end', () => {
  const { dash, snap } = JSON.parse(input);
  const store = viewer.createStore(snap);

  // 1. Seed inicial: filter_list(A OR B -> [0,1,3]) AND filter_date(Jan -> [0,1]) AND filter_range(>=150 -> [1,2,3]) = [1] (200)
  const seeded = viewer.seedInitialFilterSelections(dash, store, {});
  const rowsSeeded = Array.from(store.getActiveRows(0, seeded, 'kpi-1'));
  const sumSeeded = store.aggregate(0, 2, 'sum', rowsSeeded).canonical;

  // 2. Ctrl+Click (additive OR na mesma dimensão): seleciona A ([0,3]) + Ctrl+Click C ([2]) => [0,2,3]
  let cf = viewer.createSelectionState();
  cf = viewer.toggleEmitterSelection(cf, { blockIdx: 0, sourceWidgetId: 'bar-1', rows: [0, 3], label: 'A', itemKey: 'A' });
  cf = viewer.toggleEmitterSelection(cf, { blockIdx: 0, sourceWidgetId: 'bar-1', rows: [2], label: 'C', itemKey: 'C', additive: true });
  const rowsCtrlAdd = Array.from(store.getActiveRows(0, cf, 'kpi-1'));
  const labelCtrlAdd = cf[0].label;

  // Ctrl+Click novamente em A desmarca A e mantém C ([2])
  cf = viewer.toggleEmitterSelection(cf, { blockIdx: 0, sourceWidgetId: 'bar-1', rows: [0, 3], label: 'A', itemKey: 'A', additive: true });
  const rowsCtrlToggleOff = Array.from(store.getActiveRows(0, cf, 'kpi-1'));

  // 3. cross_filter_role: source_only/none ignora cross-filters mas ainda respeita filter_widget!
  const mixed = seeded.concat(cf);
  const rowsIgnoreCf = Array.from(store.getActiveRows(0, mixed, 'kpi-iso', { ignoreCrossFilters: true }));
  const rowsWithCf = Array.from(store.getActiveRows(0, mixed, 'kpi-norm', { ignoreCrossFilters: false }));

  process.stdout.write(JSON.stringify({
    seededCount: seeded.length,
    rowsSeeded,
    sumSeeded,
    rowsCtrlAdd,
    labelCtrlAdd,
    rowsCtrlToggleOff,
    rowsIgnoreCf,
    rowsWithCf,
  }));
});
"#;

    let mut child = Command::new("node")
        .arg("-e")
        .arg(script)
        .arg(&viewer_path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("falha ao executar node");
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(serde_json::to_string(&payload).unwrap().as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "node falhou: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let js: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(js["seededCount"].as_u64(), Some(3));
    assert_eq!(js["rowsSeeded"], serde_json::json!([1]));
    assert_eq!(js["sumSeeded"].as_str(), Some("200"));
    assert_eq!(js["rowsCtrlAdd"], serde_json::json!([0, 2, 3]));
    assert_eq!(js["labelCtrlAdd"].as_str(), Some("A + C"));
    assert_eq!(js["rowsCtrlToggleOff"], serde_json::json!([2]));
    assert_eq!(
        js["rowsIgnoreCf"],
        serde_json::json!([1]),
        "ignoreCrossFilters deve ignorar cross-filter mas manter filter_widget"
    );
    assert_eq!(
        js["rowsWithCf"],
        serde_json::json!([]),
        "interseção de [1] (filtros) com [2] (cross-filter) deve resultar em []"
    );
}

#[test]
fn viewer_js_onda8_pie_waterfall_scatter_and_bullet_zero_echarts() {
    use nestor_core::{RecordId, RecordSubtree, Schema, TypeDef};
    use nestor_dashboard::html_export::{build_standalone_html, HtmlExportOptions};

    let f_cat = FieldDef::scalar("Categoria", ScalarKind::Text);
    let f_x = FieldDef::scalar("Custo", ScalarKind::Number);
    let f_y = FieldDef::scalar("Margem", ScalarKind::Number);
    let f_sz = FieldDef::scalar("Volume", ScalarKind::Number);
    let id_cat = f_cat.id;
    let id_x = f_x.id;
    let id_y = f_y.id;
    let id_sz = f_sz.id;

    let td = TypeDef::new("DRE", vec![f_cat, f_x, f_y, f_sz]);
    let tid = td.id;
    let mut types = std::collections::HashMap::new();
    types.insert(tid, td);
    let mut doc = nestor_core::Document::from_parts("Onda8", Schema::from_types(tid, types));

    let rows: &[(&str, i64, i64, i64)] = &[
        ("Receita", 100, 500, 20),
        ("Servicos", 120, 200, 15),
        ("Impostos", 50, -150, -10), // negativo!
        ("Despesas", 80, -100, 12),
    ];
    for (i, (c, x, y, sz)) in rows.iter().enumerate() {
        let mut s = RecordSubtree::new_empty(RecordId::new(), tid);
        s.scalar_values.insert(id_cat, Value::Text((*c).into()));
        s.scalar_values
            .insert(id_x, Value::Number(Decimal::from_i64(*x)));
        s.scalar_values
            .insert(id_y, Value::Number(Decimal::from_i64(*y)));
        s.scalar_values
            .insert(id_sz, Value::Number(Decimal::from_i64(*sz)));
        doc.insert_subtree_at(None, i, s);
    }

    // 1. Bullet-only dashboard -> 0 B ECharts in exported HTML!
    let bullet_dash = DashboardDef {
        widgets: vec![DashboardWidget::gauge_bullet(
            WidgetId::from_u128(801),
            Some("Meta".into()),
            GridRect::new(0, 0, 4, 2),
            tid,
            Some(id_y),
            DashboardAggKind::Sum,
            "bullet",
            Some(500.0),
        )],
        ..DashboardDef::new_empty()
    };
    assert!(
        !bullet_dash.requires_echarts(),
        "Bullet SVG não deve exigir ECharts"
    );
    let gauge_dash = DashboardDef {
        widgets: vec![DashboardWidget::gauge_bullet(
            WidgetId::from_u128(802),
            Some("Gauge".into()),
            GridRect::new(0, 0, 4, 3),
            tid,
            Some(id_y),
            DashboardAggKind::Sum,
            "gauge",
            Some(500.0),
        )],
        ..DashboardDef::new_empty()
    };
    assert!(
        gauge_dash.requires_echarts(),
        "Gauge semicircular deve exigir ECharts"
    );

    let full_dash = DashboardDef {
        widgets: vec![
            DashboardWidget::pie_donut(
                WidgetId::from_u128(803),
                Some("Rosca".into()),
                GridRect::new(0, 0, 4, 4),
                tid,
                id_cat,
                Some(id_y),
                DashboardAggKind::Sum,
                true,
            ),
            DashboardWidget::scatter(
                WidgetId::from_u128(804),
                Some("Bolhas".into()),
                GridRect::new(4, 0, 4, 4),
                tid,
                id_x,
                id_y,
                Some(id_sz),
                Some(id_cat),
            ),
        ],
        ..DashboardDef::new_empty()
    };

    let snap_bullet = project_dashboard_data(
        &doc,
        &bullet_dash,
        None,
        &DashboardProjectionOptions {
            sheet_id: SheetId::new(),
            sheet_name: "DRE".into(),
            doc_title: "Onda8".into(),
            data_revision: 1,
            locale: Locale::PtBr,
            number_locale: NumberLocale::PT_BR,
        },
    );
    let gz_bullet =
        nestor_dashboard::projection::encode_snapshot_gzip(&snap_bullet, false).unwrap();
    let html_bullet = build_standalone_html(
        &bullet_dash,
        &snap_bullet,
        &gz_bullet,
        &HtmlExportOptions::default(),
    )
    .unwrap();
    assert!(
        !html_bullet.contains("nestor-echarts-gz"),
        "HTML somente com Bullet SVG deve embutir 0 B de ECharts"
    );

    let snap = project_dashboard_data(
        &doc,
        &full_dash,
        None,
        &DashboardProjectionOptions {
            sheet_id: SheetId::new(),
            sheet_name: "DRE".into(),
            doc_title: "Onda8".into(),
            data_revision: 1,
            locale: Locale::PtBr,
            number_locale: NumberLocale::PT_BR,
        },
    );
    let raw_json = serde_json::to_string(&snap).unwrap();
    let viewer_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("assets")
        .join("viewer.js");

    let script = r#"
const viewer = require(process.argv[1]);
let input = '';
process.stdin.setEncoding('utf8');
process.stdin.on('data', c => input += c);
process.stdin.on('end', () => {
  const snap = JSON.parse(input);
  const store = viewer.createStore(snap);
  const colIdx = (n) => snap.blocks[0].columns.findIndex(c => c.name === n);
  const cCat = colIdx('Categoria');
  const cX = colIdx('Custo');
  const cY = colIdx('Margem');
  const cSz = colIdx('Volume');

  const pie = store.buildPieData(0, { catColIdx: cCat, valColIdx: cY, agg: 'sum', maxSlices: 6 });
  const wf = store.buildWaterfallData(0, { catColIdx: cCat, valColIdx: cY, agg: 'sum', showTotal: true });
  const scDefault = store.buildScatterData(0, { xColIdx: cX, yColIdx: cY, sizeColIdx: cSz, useAbsSize: false });
  const scAbs = store.buildScatterData(0, { xColIdx: cX, yColIdx: cY, sizeColIdx: cSz, useAbsSize: true });

  process.stdout.write(JSON.stringify({
    pieSlices: pie.slices.map(s => [s.label, s.numericValue]),
    pieWarn: pie.warnings,
    wfTotal: wf.totalValue,
    wfLastIsTotal: wf.steps[wf.steps.length - 1].isTotal,
    scDefPts: scDefault.totalPts,
    scDefWarn: scDefault.warnings,
    scAbsPts: scAbs.totalPts,
    scAbsWarn: scAbs.warnings,
  }));
});
"#;

    let mut child = Command::new("node")
        .arg("-e")
        .arg(script)
        .arg(&viewer_path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("falha ao executar node");
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(raw_json.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "node falhou: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let js: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        js["pieSlices"],
        serde_json::json!([["Receita", 500], ["Servicos", 200]])
    );
    assert_eq!(js["pieWarn"][0]["kind"].as_str(), Some("neg_pie"));
    assert_eq!(js["pieWarn"][0]["count"].as_u64(), Some(2));
    assert_eq!(js["wfTotal"].as_f64(), Some(450.0));
    assert_eq!(js["wfLastIsTotal"].as_bool(), Some(true));
    assert_eq!(js["scDefPts"].as_u64(), Some(3));
    assert_eq!(js["scDefWarn"][0]["kind"].as_str(), Some("neg_bubble"));
    assert_eq!(js["scAbsPts"].as_u64(), Some(4));
    assert_eq!(js["scAbsWarn"][0]["kind"].as_str(), Some("neg_bubble_abs"));
}

#[test]
fn viewer_js_onda9_pivot_treemap_heatmap_funnel_and_conditional() {
    use nestor_core::{RecordId, RecordSubtree, Schema, TypeDef};

    let f_reg = FieldDef::scalar("Regiao", ScalarKind::Text);
    let f_prod = FieldDef::scalar("Produto", ScalarKind::Text);
    let f_canal = FieldDef::scalar("Canal", ScalarKind::Text);
    let f_val = FieldDef::scalar("Valor", ScalarKind::Number);
    let id_reg = f_reg.id;
    let id_prod = f_prod.id;
    let id_canal = f_canal.id;
    let id_val = f_val.id;

    let td = TypeDef::new("Venda", vec![f_reg, f_prod, f_canal, f_val]);
    let tid = td.id;
    let mut types = std::collections::HashMap::new();
    types.insert(tid, td);
    let mut doc = nestor_core::Document::from_parts("Onda9", Schema::from_types(tid, types));

    let rows: &[(&str, &str, &str, i64)] = &[
        ("Norte", "A", "Web", 100),
        ("Norte", "B", "Loja", 50),
        ("Sul", "A", "Web", 200),
        ("Sul", "B", "Loja", 150),
        ("Estorno", "C", "Web", -20),
    ];
    for (i, (r, p, c, v)) in rows.iter().enumerate() {
        let mut s = RecordSubtree::new_empty(RecordId::new(), tid);
        s.scalar_values.insert(id_reg, Value::Text((*r).into()));
        s.scalar_values.insert(id_prod, Value::Text((*p).into()));
        s.scalar_values.insert(id_canal, Value::Text((*c).into()));
        s.scalar_values
            .insert(id_val, Value::Number(Decimal::from_i64(*v)));
        doc.insert_subtree_at(None, i, s);
    }

    let pivot_w = DashboardWidget::pivot_table(
        WidgetId::from_u128(901),
        Some("Pivot".into()),
        GridRect::new(0, 0, 8, 5),
        tid,
        vec![id_reg, id_prod],
        Some(id_canal),
        vec![(Some(id_val), DashboardAggKind::Sum)],
    );
    let pivot_only = DashboardDef {
        widgets: vec![pivot_w],
        ..DashboardDef::new_empty()
    };
    assert!(
        !pivot_only.requires_echarts(),
        "Tabela Dinâmica virtualizada não exige ECharts"
    );

    let snap = project_dashboard_data(
        &doc,
        &pivot_only,
        None,
        &DashboardProjectionOptions {
            sheet_id: SheetId::new(),
            sheet_name: "Vendas".into(),
            doc_title: "Onda9".into(),
            data_revision: 1,
            locale: Locale::PtBr,
            number_locale: NumberLocale::PT_BR,
        },
    );
    let raw_json = serde_json::to_string(&snap).unwrap();
    let viewer_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("assets")
        .join("viewer.js");

    let script = r#"
const viewer = require(process.argv[1]);
let input = '';
process.stdin.setEncoding('utf8');
process.stdin.on('data', c => input += c);
process.stdin.on('end', () => {
  const snap = JSON.parse(input);
  const store = viewer.createStore(snap);
  const colIdx = (n) => snap.blocks[0].columns.findIndex(c => c.name === n);
  const cReg = colIdx('Regiao');
  const cProd = colIdx('Produto');
  const cCanal = colIdx('Canal');
  const cVal = colIdx('Valor');

  // 1. Pivot Table (2 row dims + 1 col dim + grand total exact parity: 100+50+200+150-20 = 480)
  const exp = new Map([['pivot:p1:Norte', true]]);
  const pivot = store.buildPivotData(0, {
    rowDimCols: [cReg, cProd],
    colDimCol: cCanal,
    measures: [{ colIdx: cVal, agg: 'sum', name: 'Valor' }],
    expandedSet: exp,
    widgetId: 'p1',
  });
  const grandRow = pivot.flatRows[pivot.flatRows.length - 1];
  const grandTotalCanon = grandRow.cells[grandRow.cells.length - 1].canonical;

  // 2. Treemap (omits negative with warning)
  const tm = store.buildTreemapData(0, { catColIdx: cReg, subColIdx: cProd, valColIdx: cVal, agg: 'sum' });

  // 3. Heatmap (capped at 2x2 -> triggers warning heatmap_capped!)
  const hm = store.buildHeatmapData(0, { xColIdx: cReg, yColIdx: cProd, valColIdx: cVal, agg: 'sum', maxX: 2, maxY: 2 });

  // 4. Funnel (omits negative with warning, calculates % prev & % top)
  const fn = store.buildFunnelData(0, { catColIdx: cReg, valColIdx: cVal, agg: 'sum' });

  // 5. Conditional formatting engine
  const variant = viewer.DEFAULT_PALETTE.light;
  const cfHit = viewer.evaluateConditionalFormat(350, [
    { kind: 'threshold', op: 'gte', value: 200, color_role: 'positive' },
    { kind: 'data_bar', color_role: 'accent' },
  ], variant, 0, 500);

  process.stdout.write(JSON.stringify({
    pivotRowCount: pivot.flatRows.length,
    grandTotalCanon,
    tmNodes: tm.nodes.length,
    tmWarn: tm.warnings,
    hmWarn: hm.warnings,
    fnStages: fn.stages.map(s => [s.label, s.value, s.pctTop]),
    fnWarn: fn.warnings,
    cfFg: cfHit.fg,
    cfBarPct: cfHit.barPct,
  }));
});
"#;

    let mut child = Command::new("node")
        .arg("-e")
        .arg(script)
        .arg(&viewer_path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("falha ao executar node");
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(raw_json.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "node falhou: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let js: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    // 3 regiões + 2 filhos expandidos de Norte + 1 Total geral = 6 linhas
    assert_eq!(js["pivotRowCount"].as_u64(), Some(6));
    assert_eq!(js["grandTotalCanon"].as_str(), Some("480"));
    assert_eq!(js["tmNodes"].as_u64(), Some(2));
    assert_eq!(js["tmWarn"][0]["kind"].as_str(), Some("neg_treemap"));
    assert_eq!(js["hmWarn"][0]["kind"].as_str(), Some("heatmap_capped"));
    assert_eq!(js["fnWarn"][0]["kind"].as_str(), Some("neg_funnel"));
    assert_eq!(js["fnStages"][0][0].as_str(), Some("Sul"));
    assert_eq!(js["fnStages"][0][1].as_f64(), Some(350.0));
    assert_eq!(js["fnStages"][0][2].as_f64(), Some(100.0));
    assert_eq!(
        js["cfFg"].as_str(),
        Some(
            nestor_core::DashboardPalette::default_nestor()
                .light
                .positive
                .as_str()
        )
    );
    assert!((js["cfBarPct"].as_f64().unwrap() - 70.0).abs() < 0.01);
}

#[test]
fn viewer_js_onda10_multipage_editorial_xss_and_pruning() {
    use nestor_core::{DashboardPage, RecordId, RecordSubtree, Schema, TypeDef};
    use nestor_dashboard::html_export::{build_standalone_html, HtmlExportOptions};
    use nestor_dashboard::image_sanitizer::sanitize_and_encode_image;

    let f_name = FieldDef::scalar("Item", ScalarKind::Text);
    let id_name = f_name.id;
    let td = TypeDef::new("Bloco", vec![f_name]);
    let tid = td.id;
    let mut types = std::collections::HashMap::new();
    types.insert(tid, td);
    let mut doc = nestor_core::Document::from_parts("RelatorioQ1", Schema::from_types(tid, types));
    let mut r0 = RecordSubtree::new_empty(RecordId::new(), tid);
    r0.scalar_values.insert(id_name, Value::Text("A".into()));
    doc.insert_subtree_at(None, 0, r0);

    let mk_png = |payload: &[u8]| {
        let mut v = Vec::new();
        v.extend_from_slice(b"\x89PNG\r\n\x1a\n");
        let chunk = |out: &mut Vec<u8>, tag: &[u8; 4], d: &[u8]| {
            out.extend_from_slice(&(d.len() as u32).to_be_bytes());
            out.extend_from_slice(tag);
            out.extend_from_slice(d);
            out.extend_from_slice(&[0, 0, 0, 0]);
        };
        chunk(&mut v, b"IHDR", &[0; 13]);
        chunk(&mut v, b"IDAT", payload);
        chunk(&mut v, b"IEND", b"");
        v
    };
    let used_asset =
        sanitize_and_encode_image(&mk_png(b"\x78\x9c\x03\x00\x00\x00\x00\x01")).unwrap();
    let orphan_asset =
        sanitize_and_encode_image(&mk_png(b"\x78\x9c\x03\x00\x00\x00\x00\x02ORPHAN")).unwrap();

    let dash = DashboardDef {
        title: Some("RelatorioQ1".into()),
        pages: vec![
            DashboardPage {
                id: "p1".into(),
                name: "Resumo".into(),
            },
            DashboardPage {
                id: "p2".into(),
                name: "Detalhes".into(),
            },
        ],
        assets: vec![used_asset.clone(), orphan_asset.clone()],
        widgets: vec![
            DashboardWidget::editorial_title(
                WidgetId::from_u128(1001),
                GridRect::new(0, 0, 12, 2),
                "{{doc_title}} / {{sheet_name}}",
                Some("Subtitulo".into()),
            )
            .with_page("p1"),
            DashboardWidget::editorial_text(
                WidgetId::from_u128(1002),
                Some("Notas".into()),
                GridRect::new(0, 2, 6, 2),
                "<script>window.__xss=1</script> Texto seguro",
            )
            .with_page("p1"),
            DashboardWidget::editorial_divider(
                WidgetId::from_u128(1003),
                GridRect::new(0, 4, 12, 1),
                Some("Secao 2".into()),
            )
            .with_page("p2"),
            DashboardWidget::editorial_image(
                WidgetId::from_u128(1004),
                Some("Logo".into()),
                GridRect::new(0, 5, 4, 3),
                Some(used_asset.sha256.clone()),
                "Logotipo",
            )
            .with_page("p2"),
        ],
        ..DashboardDef::new_empty()
    };

    assert!(
        !dash.requires_echarts(),
        "blocos editoriais não devem exigir ECharts"
    );

    let snap = project_dashboard_data(
        &doc,
        &dash,
        None,
        &DashboardProjectionOptions {
            sheet_id: SheetId::new(),
            sheet_name: "AbaPrincipal".into(),
            doc_title: "RelatorioQ1".into(),
            data_revision: 1,
            locale: Locale::PtBr,
            number_locale: NumberLocale::PT_BR,
        },
    );
    let gz = nestor_dashboard::projection::encode_snapshot_gzip(&snap, false).unwrap();
    let html = build_standalone_html(&dash, &snap, &gz, &HtmlExportOptions::default()).unwrap();
    assert!(
        html.contains(&used_asset.sha256),
        "asset usado deve constar no HTML exportado"
    );
    assert!(
        !html.contains(&orphan_asset.sha256),
        "asset órfão NÃO pode vazar no HTML exportado"
    );
    assert!(
        !html.contains("nestor-echarts-gz"),
        "HTML somente com blocos editoriais deve ter 0 B de ECharts"
    );

    let viewer_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("assets")
        .join("viewer.js");
    let script = r#"
const viewer = require(process.argv[1]);
const pages = viewer.resolvePages({ pages: [{ id: 'p1', name: 'Resumo' }, { id: 'p2', name: 'Detalhes' }] }, {});
const sub = viewer.substituteSafePlaceholders('{{doc_title}} - {{sheet_name}}', { snapshot: { doc_title: 'RelatorioQ1', sheet_name: 'AbaPrincipal' } }, {});
process.stdout.write(JSON.stringify({ pagesCount: pages.length, sub }));
"#;
    let out = Command::new("node")
        .arg("-e")
        .arg(script)
        .arg(&viewer_path)
        .output()
        .expect("falha ao executar node");
    assert!(out.status.success());
    let js: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(js["pagesCount"].as_u64(), Some(2));
    assert_eq!(js["sub"].as_str(), Some("RelatorioQ1 - AbaPrincipal"));
}

#[test]
fn viewer_js_onda11_cross_sheet_links_propagation_and_isolation() {
    use nestor_core::{DashboardSheetLink, RecordId, RecordSubtree, Schema, TypeDef};
    use nestor_dashboard::projection::{project_multi_sheet_dashboard_data, MultiSheetSourceInput};

    // Aba A: Vendas (Regiao, Valor)
    let fa_reg = FieldDef::scalar("Regiao", ScalarKind::Text);
    let fa_val = FieldDef::scalar("Valor", ScalarKind::Number);
    let ida_reg = fa_reg.id;
    let ida_val = fa_val.id;
    let tda = TypeDef::new("Venda", vec![fa_reg, fa_val]);
    let tida = tda.id;
    let mut doc_a = nestor_core::Document::from_parts(
        "Multi",
        Schema::from_types(tida, [(tida, tda)].into_iter().collect()),
    );
    for (i, (r, v)) in [("Sul", 100), ("Norte", 250)].iter().enumerate() {
        let mut s = RecordSubtree::new_empty(RecordId::new(), tida);
        s.scalar_values.insert(ida_reg, Value::Text((*r).into()));
        s.scalar_values
            .insert(ida_val, Value::Number(Decimal::from_i64(*v)));
        doc_a.insert_subtree_at(None, i, s);
    }

    // Aba B: Metas (Regiao, Meta) -> VINCULADA a Vendas.Regiao!
    let fb_reg = FieldDef::scalar("Regiao", ScalarKind::Text);
    let fb_meta = FieldDef::scalar("Meta", ScalarKind::Number);
    let idb_reg = fb_reg.id;
    let idb_meta = fb_meta.id;
    let tdb = TypeDef::new("Meta", vec![fb_reg, fb_meta]);
    let tidb = tdb.id;
    let mut doc_b = nestor_core::Document::from_parts(
        "Multi",
        Schema::from_types(tidb, [(tidb, tdb)].into_iter().collect()),
    );
    for (i, (r, m)) in [("Sul", 120), ("Norte", 300)].iter().enumerate() {
        let mut s = RecordSubtree::new_empty(RecordId::new(), tidb);
        s.scalar_values.insert(idb_reg, Value::Text((*r).into()));
        s.scalar_values
            .insert(idb_meta, Value::Number(Decimal::from_i64(*m)));
        doc_b.insert_subtree_at(None, i, s);
    }

    // Aba C: Custos (Centro, Custo) -> NÃO vinculada (deve permanecer 100% isolada!)
    let fc_c = FieldDef::scalar("Centro", ScalarKind::Text);
    let fc_v = FieldDef::scalar("Custo", ScalarKind::Number);
    let idc_c = fc_c.id;
    let idc_v = fc_v.id;
    let tdc = TypeDef::new("Custo", vec![fc_c, fc_v]);
    let tidc = tdc.id;
    let mut doc_c = nestor_core::Document::from_parts(
        "Multi",
        Schema::from_types(tidc, [(tidc, tdc)].into_iter().collect()),
    );
    let mut rc = RecordSubtree::new_empty(RecordId::new(), tidc);
    rc.scalar_values.insert(idc_c, Value::Text("TI".into()));
    rc.scalar_values
        .insert(idc_v, Value::Number(Decimal::from_i64(500)));
    doc_c.insert_subtree_at(None, 0, rc);

    let sid_a = SheetId::new();
    let sid_b = SheetId::new();
    let sid_c = SheetId::new();

    // Note que KPI de Metas NÃO referencia fb_reg diretamente — somente o sheet_link referencia fb_reg!
    // Ainda assim, referenced_fields_for_sheet DEVE projetar fb_reg para o vínculo funcionar!
    let dash = DashboardDef {
        sheet_links: vec![DashboardSheetLink {
            id: "lk1".into(),
            from_sheet_id: sid_a,
            from_type_id: tida,
            from_field_id: ida_reg,
            to_sheet_id: sid_b,
            to_type_id: tidb,
            to_field_id: idb_reg,
        }],
        widgets: vec![
            DashboardWidget::bar_chart(
                WidgetId::from_u128(1101),
                Some("Vendas".into()),
                GridRect::new(0, 0, 4, 4),
                tida,
                ida_reg,
                Some(ida_val),
                DashboardAggKind::Sum,
            )
            .with_sheet(sid_a),
            DashboardWidget::kpi(
                WidgetId::from_u128(1102),
                Some("Metas".into()),
                GridRect::new(4, 0, 4, 2),
                tidb,
                Some(idb_meta),
                DashboardAggKind::Sum,
            )
            .with_sheet(sid_b),
            DashboardWidget::kpi(
                WidgetId::from_u128(1103),
                Some("Custos".into()),
                GridRect::new(8, 0, 4, 2),
                tidc,
                Some(idc_v),
                DashboardAggKind::Sum,
            )
            .with_sheet(sid_c),
        ],
        ..DashboardDef::new_empty()
    };

    let ec_a = nestor_formulas::EvalCache::new(&doc_a);
    let ec_b = nestor_formulas::EvalCache::new(&doc_b);
    let ec_c = nestor_formulas::EvalCache::new(&doc_c);
    let snap = project_multi_sheet_dashboard_data(
        &dash,
        &[
            MultiSheetSourceInput {
                sheet_id: sid_a,
                sheet_name: "Vendas".into(),
                doc: &doc_a,
                data_revision: 1,
                view_cache: None,
                eval_cache: &ec_a,
            },
            MultiSheetSourceInput {
                sheet_id: sid_b,
                sheet_name: "Metas".into(),
                doc: &doc_b,
                data_revision: 1,
                view_cache: None,
                eval_cache: &ec_b,
            },
            MultiSheetSourceInput {
                sheet_id: sid_c,
                sheet_name: "Custos".into(),
                doc: &doc_c,
                data_revision: 1,
                view_cache: None,
                eval_cache: &ec_c,
            },
        ],
        &DashboardProjectionOptions {
            sheet_id: SheetId::new(),
            sheet_name: "Executivo".into(),
            doc_title: "Multi".into(),
            data_revision: 1,
            locale: Locale::PtBr,
            number_locale: NumberLocale::PT_BR,
        },
    );

    let payload = serde_json::json!({
        "dash": dash,
        "snap": snap,
        "sidA": sid_a,
        "sidB": sid_b,
        "sidC": sid_c,
    });
    let viewer_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("assets")
        .join("viewer.js");
    let script = r#"
const viewer = require(process.argv[1]);
let input = '';
process.stdin.setEncoding('utf8');
process.stdin.on('data', c => input += c);
process.stdin.on('end', () => {
  const { dash, snap, sidA, sidB, sidC } = JSON.parse(input);
  const store = viewer.createStore(snap);
  // Seleciona "Sul" (row 0) na Aba Vendas (sidA)
  const sels = viewer.toggleEmitterSelection([], {
    sheetId: sidA,
    blockIdx: 0,
    sourceWidgetId: 'bar-a',
    rows: [0],
    label: 'Sul',
  });
  const expanded = viewer.expandCrossSheetSelections(sels, dash, store);
  const stB = store.forSheet(sidB);
  const stC = store.forSheet(sidC);
  const rowsB = Array.from(stB.getActiveRows(0, expanded, 'kpi-b'));
  const rowsC = Array.from(stC.getActiveRows(0, expanded, 'kpi-c'));
  const colMeta = stB.blocks[0].columns.findIndex(c => c.name === 'Meta');
  const colCusto = stC.blocks[0].columns.findIndex(c => c.name === 'Custo');
  process.stdout.write(JSON.stringify({
    metaSum: stB.aggregate(0, colMeta, 'sum', rowsB).canonical,
    custoSum: stC.aggregate(0, colCusto, 'sum', rowsC).canonical,
  }));
});
"#;
    let mut child = Command::new("node")
        .arg("-e")
        .arg(script)
        .arg(&viewer_path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("falha ao executar node");
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(serde_json::to_string(&payload).unwrap().as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "node falhou: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let js: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        js["metaSum"].as_str(),
        Some("120"),
        "vínculo explícito Vendas.Regiao ↔ Metas.Regiao deve propagar Sul -> Meta=120"
    );
    assert_eq!(
        js["custoSum"].as_str(),
        Some("500"),
        "aba Custos sem vínculo deve permanecer 100% isolada (500)"
    );
}
