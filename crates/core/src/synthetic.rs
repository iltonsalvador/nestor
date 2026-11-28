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

//! Geradores de documento de exemplo e datasets sintéticos para benchmark.

use crate::date::NaiveDate;
use crate::decimal::Decimal;
use crate::document::Document;
use crate::format_model::{Alignment, ColorRgba, DateFormat, Format, NumberFormat};
use crate::ids::{CellAddress, FieldId, RecordId, TypeId};
use crate::record::RecordSubtree;
use crate::schema::{FieldDef, ScalarKind, Schema, TypeDef};
use crate::value::Value;
use std::collections::HashMap;

/// Identificadores do schema padrão de pedidos (útil para exemplos e benchmarks).
#[derive(Copy, Clone, Debug)]
pub struct OrderSchemaIds {
    pub root_type: TypeId,
    pub ped_num: FieldId,
    pub ped_cliente: FieldId,
    pub ped_data: FieldId,
    pub ped_itens: FieldId,
    pub ped_pags: FieldId,
    pub ped_anexos: FieldId,
    pub item_type: TypeId,
    pub item_prod: FieldId,
    pub item_qtde: FieldId,
    pub item_unit: FieldId,
    pub item_lotes: FieldId,
    pub lote_type: TypeId,
    pub lote_cod: FieldId,
    pub lote_val: FieldId,
    pub lote_qtd: FieldId,
    pub pag_type: TypeId,
    pub pag_forma: FieldId,
    pub pag_parc: FieldId,
    pub pag_val: FieldId,
    pub anexo_type: TypeId,
    pub anexo_nome: FieldId,
}

#[must_use]
pub fn build_order_schema() -> (Schema, OrderSchemaIds) {
    let mut f_lote_cod = FieldDef::scalar("Lote", ScalarKind::Text);
    f_lote_cod.id = FieldId::from_u128(101);
    let mut f_lote_val = FieldDef::scalar("Validade", ScalarKind::Date);
    f_lote_val.id = FieldId::from_u128(102);
    f_lote_val.format.date_format = Some(DateFormat::MonthYear);
    let mut f_lote_qtd = FieldDef::scalar("Qtd", ScalarKind::Number);
    f_lote_qtd.id = FieldId::from_u128(103);
    f_lote_qtd.format.number_format = Some(NumberFormat::Integer);

    let mut lote_type = TypeDef::new(
        "Lotes",
        vec![f_lote_cod.clone(), f_lote_val.clone(), f_lote_qtd.clone()],
    );
    lote_type.id = TypeId::from_u128(10);

    let mut f_item_prod = FieldDef::scalar("Produto", ScalarKind::Text);
    f_item_prod.id = FieldId::from_u128(201);
    let mut f_item_qtde = FieldDef::scalar("Qtde", ScalarKind::Number);
    f_item_qtde.id = FieldId::from_u128(202);
    f_item_qtde.format.number_format = Some(NumberFormat::Integer);
    let mut f_item_unit = FieldDef::scalar("Unitário", ScalarKind::Number);
    f_item_unit.id = FieldId::from_u128(203);
    f_item_unit.format.number_format = Some(NumberFormat::Currency {
        symbol: "R$".to_string(),
        decimals: 2,
    });
    let mut f_item_lotes = FieldDef::list("Lotes", lote_type.id);
    f_item_lotes.id = FieldId::from_u128(204);

    let mut item_type = TypeDef::new(
        "Itens",
        vec![
            f_item_prod.clone(),
            f_item_qtde.clone(),
            f_item_unit.clone(),
            f_item_lotes.clone(),
        ],
    );
    item_type.id = TypeId::from_u128(20);

    let mut f_pag_forma = FieldDef::scalar("Forma", ScalarKind::Text);
    f_pag_forma.id = FieldId::from_u128(301);
    let mut f_pag_parc = FieldDef::scalar("Parcelas", ScalarKind::Number);
    f_pag_parc.id = FieldId::from_u128(302);
    f_pag_parc.format.number_format = Some(NumberFormat::Integer);
    let mut f_pag_val = FieldDef::scalar("Valor", ScalarKind::Number);
    f_pag_val.id = FieldId::from_u128(303);
    f_pag_val.format.number_format = Some(NumberFormat::Currency {
        symbol: "R$".to_string(),
        decimals: 2,
    });

    let mut pag_type = TypeDef::new(
        "Pagamentos",
        vec![f_pag_forma.clone(), f_pag_parc.clone(), f_pag_val.clone()],
    );
    pag_type.id = TypeId::from_u128(30);

    let mut f_anexo_nome = FieldDef::scalar("Arquivo", ScalarKind::Text);
    f_anexo_nome.id = FieldId::from_u128(401);
    let mut anexo_type = TypeDef::new("Anexos", vec![f_anexo_nome.clone()]);
    anexo_type.id = TypeId::from_u128(40);

    let mut f_ped_num = FieldDef::scalar("Número", ScalarKind::Number);
    f_ped_num.id = FieldId::from_u128(501);
    f_ped_num.format.number_format = Some(NumberFormat::Integer);
    f_ped_num.format.alignment = Some(Alignment::Right);
    let mut f_ped_cli = FieldDef::scalar("Cliente", ScalarKind::Text);
    f_ped_cli.id = FieldId::from_u128(502);
    let mut f_ped_data = FieldDef::scalar("Data", ScalarKind::Date);
    f_ped_data.id = FieldId::from_u128(503);
    let mut f_ped_itens = FieldDef::list("Itens", item_type.id);
    f_ped_itens.id = FieldId::from_u128(504);
    let mut f_ped_pags = FieldDef::list("Pagamentos", pag_type.id);
    f_ped_pags.id = FieldId::from_u128(505);
    let mut f_ped_anexos = FieldDef::list("Anexos", anexo_type.id);
    f_ped_anexos.id = FieldId::from_u128(506);

    let mut root_type = TypeDef::new(
        "Pedido",
        vec![
            f_ped_num.clone(),
            f_ped_cli.clone(),
            f_ped_data.clone(),
            f_ped_itens.clone(),
            f_ped_pags.clone(),
            f_ped_anexos.clone(),
        ],
    );
    root_type.id = TypeId::from_u128(1);

    let mut types = HashMap::new();
    types.insert(root_type.id, root_type.clone());
    types.insert(item_type.id, item_type.clone());
    types.insert(lote_type.id, lote_type.clone());
    types.insert(pag_type.id, pag_type.clone());
    types.insert(anexo_type.id, anexo_type.clone());

    let schema = Schema {
        root_type: root_type.id,
        types,
    };
    let ids = OrderSchemaIds {
        root_type: root_type.id,
        ped_num: f_ped_num.id,
        ped_cliente: f_ped_cli.id,
        ped_data: f_ped_data.id,
        ped_itens: f_ped_itens.id,
        ped_pags: f_ped_pags.id,
        ped_anexos: f_ped_anexos.id,
        item_type: item_type.id,
        item_prod: f_item_prod.id,
        item_qtde: f_item_qtde.id,
        item_unit: f_item_unit.id,
        item_lotes: f_item_lotes.id,
        lote_type: lote_type.id,
        lote_cod: f_lote_cod.id,
        lote_val: f_lote_val.id,
        lote_qtd: f_lote_qtd.id,
        pag_type: pag_type.id,
        pag_forma: f_pag_forma.id,
        pag_parc: f_pag_parc.id,
        pag_val: f_pag_val.id,
        anexo_type: anexo_type.id,
        anexo_nome: f_anexo_nome.id,
    };
    (schema, ids)
}

/// Cria o documento de demonstração com 4 pedidos fiéis ao esboço da interface.
#[must_use]
pub fn build_demo_document() -> (Document, OrderSchemaIds) {
    let (schema, ids) = build_order_schema();
    let mut doc = Document::from_parts("pedidos-2026", schema);

    let mk_lote = |code: &str, y: i32, m: u8, q: i64| -> RecordSubtree {
        let mut s = RecordSubtree::new_empty(RecordId::new(), ids.lote_type);
        s.scalar_values
            .insert(ids.lote_cod, Value::Text(code.to_string()));
        s.scalar_values.insert(
            ids.lote_val,
            Value::Date(NaiveDate::from_ymd(y, m, 1).expect("data válida")),
        );
        s.scalar_values
            .insert(ids.lote_qtd, Value::Number(Decimal::from_i64(q)));
        s
    };

    let mk_item = |prod: &str, q: i64, unit: i64, lotes: Vec<RecordSubtree>| -> RecordSubtree {
        let mut s = RecordSubtree::new_empty(RecordId::new(), ids.item_type);
        s.scalar_values
            .insert(ids.item_prod, Value::Text(prod.to_string()));
        s.scalar_values
            .insert(ids.item_qtde, Value::Number(Decimal::from_i64(q)));
        s.scalar_values
            .insert(ids.item_unit, Value::Number(Decimal::from_i64(unit)));
        if !lotes.is_empty() {
            s.children.insert(ids.item_lotes, lotes);
        }
        s
    };

    let mk_pag = |forma: &str, parc: i64, val: i64| -> RecordSubtree {
        let mut s = RecordSubtree::new_empty(RecordId::new(), ids.pag_type);
        s.scalar_values
            .insert(ids.pag_forma, Value::Text(forma.to_string()));
        s.scalar_values
            .insert(ids.pag_parc, Value::Number(Decimal::from_i64(parc)));
        s.scalar_values
            .insert(ids.pag_val, Value::Number(Decimal::from_i64(val)));
        s
    };

    let mk_anexo = |nome: &str| -> RecordSubtree {
        let mut s = RecordSubtree::new_empty(RecordId::new(), ids.anexo_type);
        s.scalar_values
            .insert(ids.anexo_nome, Value::Text(nome.to_string()));
        s
    };

    // Pedido 501
    let mut p1 = RecordSubtree::new_empty(RecordId::new(), ids.root_type);
    p1.scalar_values
        .insert(ids.ped_num, Value::Number(Decimal::from_i64(501)));
    p1.scalar_values
        .insert(ids.ped_cliente, Value::Text("Alfa Ltda".into()));
    p1.scalar_values.insert(
        ids.ped_data,
        Value::Date(NaiveDate::from_ymd(2026, 11, 10).expect("ok")),
    );
    p1.children.insert(
        ids.ped_itens,
        vec![
            mk_item(
                "Teclado Mecânico",
                3,
                240,
                vec![mk_lote("L-101", 2027, 10, 2), mk_lote("L-102", 2028, 3, 1)],
            ),
            mk_item("Mouse Sem Fio", 5, 150, vec![mk_lote("L-205", 2027, 8, 4)]),
            mk_item("Cabo USB-C", 2, 50, vec![]),
        ],
    );
    p1.children.insert(
        ids.ped_pags,
        vec![mk_pag("Pix", 1, 640), mk_pag("Cartão", 3, 450)],
    );
    p1.children.insert(
        ids.ped_anexos,
        vec![
            mk_anexo("nf-501.pdf"),
            mk_anexo("boleto.pdf"),
            mk_anexo("recibo.pdf"),
        ],
    );

    // Pedido 502 (com exceção de formato em Suporte Articulado e Pagamentos vazio)
    let mut p2 = RecordSubtree::new_empty(RecordId::new(), ids.root_type);
    p2.scalar_values
        .insert(ids.ped_num, Value::Number(Decimal::from_i64(502)));
    p2.scalar_values
        .insert(ids.ped_cliente, Value::Text("Beta Comércio".into()));
    p2.scalar_values.insert(
        ids.ped_data,
        Value::Date(NaiveDate::from_ymd(2026, 11, 12).expect("ok")),
    );
    let item_suporte = mk_item(
        "Suporte Articulado",
        2,
        210,
        vec![mk_lote("L-320", 2027, 11, 1)],
    );
    let suporte_id = item_suporte.id;
    p2.children.insert(
        ids.ped_itens,
        vec![
            mk_item(
                "Monitor 27\"",
                1,
                1890,
                vec![mk_lote("L-310", 2028, 1, 1), mk_lote("L-311", 2028, 5, 1)],
            ),
            item_suporte,
        ],
    );

    // Pedido 503
    let mut p3 = RecordSubtree::new_empty(RecordId::new(), ids.root_type);
    p3.scalar_values
        .insert(ids.ped_num, Value::Number(Decimal::from_i64(503)));
    p3.scalar_values
        .insert(ids.ped_cliente, Value::Text("Gama Serviços".into()));
    p3.scalar_values.insert(
        ids.ped_data,
        Value::Date(NaiveDate::from_ymd(2026, 11, 15).expect("ok")),
    );
    p3.children.insert(
        ids.ped_itens,
        vec![
            mk_item("Webcam HD", 4, 280, vec![mk_lote("L-401", 2027, 6, 4)]),
            mk_item("Headset USB", 2, 320, vec![mk_lote("L-402", 2027, 9, 2)]),
        ],
    );
    p3.children
        .insert(ids.ped_pags, vec![mk_pag("Boleto", 1, 840)]);
    p3.children.insert(
        ids.ped_anexos,
        vec![mk_anexo("contrato.pdf"), mk_anexo("comprovante.pdf")],
    );

    // Pedido 504
    let mut p4 = RecordSubtree::new_empty(RecordId::new(), ids.root_type);
    p4.scalar_values
        .insert(ids.ped_num, Value::Number(Decimal::from_i64(504)));
    p4.scalar_values
        .insert(ids.ped_cliente, Value::Text("Delta Indústria".into()));
    p4.scalar_values.insert(
        ids.ped_data,
        Value::Date(NaiveDate::from_ymd(2026, 11, 18).expect("ok")),
    );
    p4.children.insert(
        ids.ped_itens,
        vec![mk_item(
            "Hub USB-C 7 portas",
            1,
            100,
            vec![mk_lote("L-501", 2028, 12, 1)],
        )],
    );
    p4.children
        .insert(ids.ped_pags, vec![mk_pag("Pix", 1, 100)]);
    p4.children
        .insert(ids.ped_anexos, vec![mk_anexo("nf-504.pdf")]);

    for (idx, p) in [p1, p2, p3, p4].into_iter().enumerate() {
        doc.insert_subtree_at(None, idx, p);
    }

    doc.cell_formats.insert(
        CellAddress::new(suporte_id, ids.item_prod),
        Format {
            bold: Some(true),
            background: Some(ColorRgba::new(255, 244, 206, 255)),
            foreground: Some(ColorRgba::new(107, 78, 0, 255)),
            ..Format::default()
        },
    );

    (doc, ids)
}

/// Cria o schema padrão de pedidos em inglês.
#[must_use]
pub fn build_order_schema_en() -> (Schema, OrderSchemaIds) {
    let mut f_lote_cod = FieldDef::scalar("Batch", ScalarKind::Text);
    f_lote_cod.id = FieldId::from_u128(101);
    let mut f_lote_val = FieldDef::scalar("Expiry", ScalarKind::Date);
    f_lote_val.id = FieldId::from_u128(102);
    f_lote_val.format.date_format = Some(DateFormat::MonthYear);
    let mut f_lote_qtd = FieldDef::scalar("Qty", ScalarKind::Number);
    f_lote_qtd.id = FieldId::from_u128(103);
    f_lote_qtd.format.number_format = Some(NumberFormat::Integer);

    let mut lote_type = TypeDef::new(
        "Batches",
        vec![f_lote_cod.clone(), f_lote_val.clone(), f_lote_qtd.clone()],
    );
    lote_type.id = TypeId::from_u128(10);

    let mut f_item_prod = FieldDef::scalar("Product", ScalarKind::Text);
    f_item_prod.id = FieldId::from_u128(201);
    let mut f_item_qtde = FieldDef::scalar("Qty", ScalarKind::Number);
    f_item_qtde.id = FieldId::from_u128(202);
    f_item_qtde.format.number_format = Some(NumberFormat::Integer);
    let mut f_item_unit = FieldDef::scalar("Unit Price", ScalarKind::Number);
    f_item_unit.id = FieldId::from_u128(203);
    f_item_unit.format.number_format = Some(NumberFormat::Currency {
        symbol: "$".to_string(),
        decimals: 2,
    });
    let mut f_item_lotes = FieldDef::list("Batches", lote_type.id);
    f_item_lotes.id = FieldId::from_u128(204);

    let mut item_type = TypeDef::new(
        "Items",
        vec![
            f_item_prod.clone(),
            f_item_qtde.clone(),
            f_item_unit.clone(),
            f_item_lotes.clone(),
        ],
    );
    item_type.id = TypeId::from_u128(20);

    let mut f_pag_forma = FieldDef::scalar("Method", ScalarKind::Text);
    f_pag_forma.id = FieldId::from_u128(301);
    let mut f_pag_parc = FieldDef::scalar("Installments", ScalarKind::Number);
    f_pag_parc.id = FieldId::from_u128(302);
    f_pag_parc.format.number_format = Some(NumberFormat::Integer);
    let mut f_pag_val = FieldDef::scalar("Amount", ScalarKind::Number);
    f_pag_val.id = FieldId::from_u128(303);
    f_pag_val.format.number_format = Some(NumberFormat::Currency {
        symbol: "$".to_string(),
        decimals: 2,
    });

    let mut pag_type = TypeDef::new(
        "Payments",
        vec![f_pag_forma.clone(), f_pag_parc.clone(), f_pag_val.clone()],
    );
    pag_type.id = TypeId::from_u128(30);

    let mut f_anexo_nome = FieldDef::scalar("File", ScalarKind::Text);
    f_anexo_nome.id = FieldId::from_u128(401);
    let mut anexo_type = TypeDef::new("Attachments", vec![f_anexo_nome.clone()]);
    anexo_type.id = TypeId::from_u128(40);

    let mut f_ped_num = FieldDef::scalar("Number", ScalarKind::Number);
    f_ped_num.id = FieldId::from_u128(501);
    f_ped_num.format.number_format = Some(NumberFormat::Integer);
    f_ped_num.format.alignment = Some(Alignment::Right);
    let mut f_ped_cli = FieldDef::scalar("Customer", ScalarKind::Text);
    f_ped_cli.id = FieldId::from_u128(502);
    let mut f_ped_data = FieldDef::scalar("Date", ScalarKind::Date);
    f_ped_data.id = FieldId::from_u128(503);
    f_ped_data.format.date_format = Some(DateFormat::Iso);
    let mut f_ped_itens = FieldDef::list("Items", item_type.id);
    f_ped_itens.id = FieldId::from_u128(504);
    let mut f_ped_pags = FieldDef::list("Payments", pag_type.id);
    f_ped_pags.id = FieldId::from_u128(505);
    let mut f_ped_anexos = FieldDef::list("Attachments", anexo_type.id);
    f_ped_anexos.id = FieldId::from_u128(506);

    let mut root_type = TypeDef::new(
        "Order",
        vec![
            f_ped_num.clone(),
            f_ped_cli.clone(),
            f_ped_data.clone(),
            f_ped_itens.clone(),
            f_ped_pags.clone(),
            f_ped_anexos.clone(),
        ],
    );
    root_type.id = TypeId::from_u128(1);

    let mut types = HashMap::new();
    types.insert(root_type.id, root_type.clone());
    types.insert(item_type.id, item_type.clone());
    types.insert(lote_type.id, lote_type.clone());
    types.insert(pag_type.id, pag_type.clone());
    types.insert(anexo_type.id, anexo_type.clone());

    let schema = Schema {
        root_type: root_type.id,
        types,
    };
    let ids = OrderSchemaIds {
        root_type: root_type.id,
        ped_num: f_ped_num.id,
        ped_cliente: f_ped_cli.id,
        ped_data: f_ped_data.id,
        ped_itens: f_ped_itens.id,
        ped_pags: f_ped_pags.id,
        ped_anexos: f_ped_anexos.id,
        item_type: item_type.id,
        item_prod: f_item_prod.id,
        item_qtde: f_item_qtde.id,
        item_unit: f_item_unit.id,
        item_lotes: f_item_lotes.id,
        lote_type: lote_type.id,
        lote_cod: f_lote_cod.id,
        lote_val: f_lote_val.id,
        lote_qtd: f_lote_qtd.id,
        pag_type: pag_type.id,
        pag_forma: f_pag_forma.id,
        pag_parc: f_pag_parc.id,
        pag_val: f_pag_val.id,
        anexo_type: anexo_type.id,
        anexo_nome: f_anexo_nome.id,
    };
    (schema, ids)
}

/// Cria o documento de demonstração em inglês com 4 pedidos.
#[must_use]
pub fn build_demo_document_en() -> (Document, OrderSchemaIds) {
    let (schema, ids) = build_order_schema_en();
    let mut doc = Document::from_parts("orders-2026", schema);

    let mk_lote = |code: &str, y: i32, m: u8, q: i64| -> RecordSubtree {
        let mut s = RecordSubtree::new_empty(RecordId::new(), ids.lote_type);
        s.scalar_values
            .insert(ids.lote_cod, Value::Text(code.to_string()));
        s.scalar_values.insert(
            ids.lote_val,
            Value::Date(NaiveDate::from_ymd(y, m, 1).expect("valid date")),
        );
        s.scalar_values
            .insert(ids.lote_qtd, Value::Number(Decimal::from_i64(q)));
        s
    };

    let mk_item = |prod: &str, q: i64, unit: i64, lotes: Vec<RecordSubtree>| -> RecordSubtree {
        let mut s = RecordSubtree::new_empty(RecordId::new(), ids.item_type);
        s.scalar_values
            .insert(ids.item_prod, Value::Text(prod.to_string()));
        s.scalar_values
            .insert(ids.item_qtde, Value::Number(Decimal::from_i64(q)));
        s.scalar_values
            .insert(ids.item_unit, Value::Number(Decimal::from_i64(unit)));
        if !lotes.is_empty() {
            s.children.insert(ids.item_lotes, lotes);
        }
        s
    };

    let mk_pag = |forma: &str, parc: i64, val: i64| -> RecordSubtree {
        let mut s = RecordSubtree::new_empty(RecordId::new(), ids.pag_type);
        s.scalar_values
            .insert(ids.pag_forma, Value::Text(forma.to_string()));
        s.scalar_values
            .insert(ids.pag_parc, Value::Number(Decimal::from_i64(parc)));
        s.scalar_values
            .insert(ids.pag_val, Value::Number(Decimal::from_i64(val)));
        s
    };

    let mk_anexo = |nome: &str| -> RecordSubtree {
        let mut s = RecordSubtree::new_empty(RecordId::new(), ids.anexo_type);
        s.scalar_values
            .insert(ids.anexo_nome, Value::Text(nome.to_string()));
        s
    };

    let mut p1 = RecordSubtree::new_empty(RecordId::new(), ids.root_type);
    p1.scalar_values
        .insert(ids.ped_num, Value::Number(Decimal::from_i64(501)));
    p1.scalar_values
        .insert(ids.ped_cliente, Value::Text("Alpha LLC".into()));
    p1.scalar_values.insert(
        ids.ped_data,
        Value::Date(NaiveDate::from_ymd(2026, 11, 10).expect("ok")),
    );
    p1.children.insert(
        ids.ped_itens,
        vec![
            mk_item(
                "Mechanical Keyboard",
                3,
                240,
                vec![mk_lote("B-101", 2027, 10, 2), mk_lote("B-102", 2028, 3, 1)],
            ),
            mk_item("Wireless Mouse", 5, 150, vec![mk_lote("B-205", 2027, 8, 4)]),
            mk_item("USB-C Cable", 2, 50, vec![]),
        ],
    );
    p1.children.insert(
        ids.ped_pags,
        vec![mk_pag("Wire", 1, 640), mk_pag("Card", 3, 450)],
    );
    p1.children.insert(
        ids.ped_anexos,
        vec![
            mk_anexo("inv-501.pdf"),
            mk_anexo("statement.pdf"),
            mk_anexo("receipt.pdf"),
        ],
    );

    let mut p2 = RecordSubtree::new_empty(RecordId::new(), ids.root_type);
    p2.scalar_values
        .insert(ids.ped_num, Value::Number(Decimal::from_i64(502)));
    p2.scalar_values
        .insert(ids.ped_cliente, Value::Text("Beta Commerce".into()));
    p2.scalar_values.insert(
        ids.ped_data,
        Value::Date(NaiveDate::from_ymd(2026, 11, 12).expect("ok")),
    );
    let item_suporte = mk_item("Monitor Arm", 2, 210, vec![mk_lote("B-320", 2027, 11, 1)]);
    let suporte_id = item_suporte.id;
    p2.children.insert(
        ids.ped_itens,
        vec![
            mk_item(
                "27\" Monitor",
                1,
                1890,
                vec![mk_lote("B-310", 2028, 1, 1), mk_lote("B-311", 2028, 5, 1)],
            ),
            item_suporte,
        ],
    );

    let mut p3 = RecordSubtree::new_empty(RecordId::new(), ids.root_type);
    p3.scalar_values
        .insert(ids.ped_num, Value::Number(Decimal::from_i64(503)));
    p3.scalar_values
        .insert(ids.ped_cliente, Value::Text("Gamma Services".into()));
    p3.scalar_values.insert(
        ids.ped_data,
        Value::Date(NaiveDate::from_ymd(2026, 11, 15).expect("ok")),
    );
    p3.children.insert(
        ids.ped_itens,
        vec![
            mk_item("HD Webcam", 4, 280, vec![mk_lote("B-401", 2027, 6, 4)]),
            mk_item("USB Headset", 2, 320, vec![mk_lote("B-402", 2027, 9, 2)]),
        ],
    );
    p3.children
        .insert(ids.ped_pags, vec![mk_pag("Invoice", 1, 840)]);
    p3.children.insert(
        ids.ped_anexos,
        vec![mk_anexo("contract.pdf"), mk_anexo("voucher.pdf")],
    );

    let mut p4 = RecordSubtree::new_empty(RecordId::new(), ids.root_type);
    p4.scalar_values
        .insert(ids.ped_num, Value::Number(Decimal::from_i64(504)));
    p4.scalar_values
        .insert(ids.ped_cliente, Value::Text("Delta Industry".into()));
    p4.scalar_values.insert(
        ids.ped_data,
        Value::Date(NaiveDate::from_ymd(2026, 11, 18).expect("ok")),
    );
    p4.children.insert(
        ids.ped_itens,
        vec![mk_item(
            "7-Port USB-C Hub",
            1,
            100,
            vec![mk_lote("B-501", 2028, 12, 1)],
        )],
    );
    p4.children
        .insert(ids.ped_pags, vec![mk_pag("Wire", 1, 100)]);
    p4.children
        .insert(ids.ped_anexos, vec![mk_anexo("inv-504.pdf")]);

    for (idx, p) in [p1, p2, p3, p4].into_iter().enumerate() {
        doc.insert_subtree_at(None, idx, p);
    }

    doc.cell_formats.insert(
        CellAddress::new(suporte_id, ids.item_prod),
        Format {
            bold: Some(true),
            background: Some(ColorRgba::new(255, 244, 206, 255)),
            foreground: Some(ColorRgba::new(107, 78, 0, 255)),
            ..Format::default()
        },
    );

    (doc, ids)
}

/// Gera dataset sintético com `root_count` registros raiz e 3 níveis para benchmark.
#[must_use]
pub fn build_synthetic_benchmark(root_count: usize, seed: u64) -> (Document, OrderSchemaIds) {
    let (schema, ids) = build_order_schema();
    let mut doc = Document::from_parts("benchmark-100k", schema);
    doc.root_records.reserve(root_count);

    let clients = [
        "Alfa Ltda",
        "Beta Comércio",
        "Gama Serviços",
        "Delta Indústria",
        "Ômega Logística",
    ];
    let products = [
        "Teclado Mecânico",
        "Mouse Sem Fio",
        "Monitor 27\"",
        "Cabo USB-C",
        "Headset USB",
    ];
    let formas = ["Pix", "Cartão", "Boleto"];

    let mut state = seed ^ 0x9E37_79B9_7F4A_7C15;
    let mut next_rand = || -> u64 {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        state >> 32
    };

    for i in 0..root_count {
        let r = next_rand();
        let mut root_sub =
            RecordSubtree::new_empty(RecordId::from_u128(1_000_000 + i as u128), ids.root_type);
        root_sub.scalar_values.insert(
            ids.ped_num,
            Value::Number(Decimal::from_i64((i + 1) as i64)),
        );
        root_sub.scalar_values.insert(
            ids.ped_cliente,
            Value::Text(clients[(r as usize) % clients.len()].to_string()),
        );
        root_sub.scalar_values.insert(
            ids.ped_data,
            Value::Date(
                NaiveDate::from_ymd(2026, ((r % 12) + 1) as u8, ((r % 28) + 1) as u8)
                    .expect("valid"),
            ),
        );

        let item_count = ((r >> 4) % 3) + 1;
        let mut items = Vec::with_capacity(item_count as usize);
        for j in 0..item_count {
            let r2 = next_rand();
            let mut item_sub = RecordSubtree::new_empty(RecordId::new(), ids.item_type);
            item_sub.scalar_values.insert(
                ids.item_prod,
                Value::Text(products[(r2 as usize) % products.len()].to_string()),
            );
            item_sub.scalar_values.insert(
                ids.item_qtde,
                Value::Number(Decimal::from_i64(((r2 % 10) + 1) as i64)),
            );
            item_sub.scalar_values.insert(
                ids.item_unit,
                Value::Number(Decimal::from_i64((((r2 >> 5) % 500) + 20) as i64)),
            );
            let lote_count = ((r2 >> 8) % 2) + 1;
            let mut lotes = Vec::with_capacity(lote_count as usize);
            for k in 0..lote_count {
                let mut lote_sub = RecordSubtree::new_empty(RecordId::new(), ids.lote_type);
                lote_sub.scalar_values.insert(
                    ids.lote_cod,
                    Value::Text(format!("L-{}-{}-{}", i + 1, j + 1, k + 1)),
                );
                lote_sub.scalar_values.insert(
                    ids.lote_val,
                    Value::Date(NaiveDate::from_ymd(2027, ((k % 12) + 1) as u8, 1).expect("ok")),
                );
                lote_sub.scalar_values.insert(
                    ids.lote_qtd,
                    Value::Number(Decimal::from_i64(((r2 % 5) + 1) as i64)),
                );
                lotes.push(lote_sub);
            }
            item_sub.children.insert(ids.item_lotes, lotes);
            items.push(item_sub);
        }
        root_sub.children.insert(ids.ped_itens, items);

        let pag_count = ((r >> 10) % 2) + 1;
        let mut pags = Vec::with_capacity(pag_count as usize);
        for _ in 0..pag_count {
            let r3 = next_rand();
            let mut pag_sub = RecordSubtree::new_empty(RecordId::new(), ids.pag_type);
            pag_sub.scalar_values.insert(
                ids.pag_forma,
                Value::Text(formas[(r3 as usize) % formas.len()].to_string()),
            );
            pag_sub.scalar_values.insert(
                ids.pag_parc,
                Value::Number(Decimal::from_i64(((r3 % 6) + 1) as i64)),
            );
            pag_sub.scalar_values.insert(
                ids.pag_val,
                Value::Number(Decimal::from_i64((((r3 >> 3) % 900) + 50) as i64)),
            );
            pags.push(pag_sub);
        }
        root_sub.children.insert(ids.ped_pags, pags);

        doc.insert_subtree_at(None, i, root_sub);
    }

    (doc, ids)
}

/// Gera dataset com poucas faixas raiz e milhares de filhos para testar virtualização intra-faixa.
#[must_use]
pub fn build_giant_band_benchmark(
    root_count: usize,
    children_per_root: usize,
) -> (Document, OrderSchemaIds) {
    let (schema, ids) = build_order_schema();
    let mut doc = Document::from_parts("benchmark-faixa-gigante", schema);
    for r in 0..root_count {
        let mut root_sub = RecordSubtree::new_empty(RecordId::new(), ids.root_type);
        root_sub.scalar_values.insert(
            ids.ped_num,
            Value::Number(Decimal::from_i64((r + 1) as i64)),
        );
        root_sub.scalar_values.insert(
            ids.ped_cliente,
            Value::Text(format!("Cliente Gigante {}", r + 1)),
        );
        root_sub.scalar_values.insert(
            ids.ped_data,
            Value::Date(NaiveDate::from_ymd(2026, 11, 20).expect("ok")),
        );

        let mut items = Vec::with_capacity(children_per_root);
        for c in 0..children_per_root {
            let mut item = RecordSubtree::new_empty(RecordId::new(), ids.item_type);
            item.scalar_values
                .insert(ids.item_prod, Value::Text(format!("Item #{c}")));
            item.scalar_values.insert(
                ids.item_qtde,
                Value::Number(Decimal::from_i64((c % 10 + 1) as i64)),
            );
            item.scalar_values.insert(
                ids.item_unit,
                Value::Number(Decimal::from_i64(((c % 100) + 10) as i64)),
            );
            items.push(item);
        }
        root_sub.children.insert(ids.ped_itens, items);
        doc.insert_subtree_at(None, r, root_sub);
    }
    (doc, ids)
}
