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

//! Importação com prévia/inferência e exportação hierárquica em JSON.
//!
//! Infere um schema em árvore estrita (cada caminho de coleção recebe um `TypeDef`
//! próprio para evitar compartilhamento de tipos na v1) e aplica teto de 64 MiB
//! (`docs/05-persistencia-e-intercambio.md`).

use crate::ImportExportError;
use nestor_core::{
    parse_raw_for_kind, Decimal, Document, FieldDef, FieldId, FieldKind, NaiveDate, RecordId,
    RecordSubtree, ScalarKind, Schema, TypeDef, TypeId, Value,
};
use nestor_i18n::{fmt2, fmt4, Locale};
use nestor_view::ViewCache;
use serde_json::{Map, Value as JsonVal};
use std::collections::{BTreeSet, HashMap, HashSet};

/// Limite padrão de 64 MiB para evitar alocações descontroladas na importação.
pub const MAX_IMPORT_BYTES: usize = 64 * 1024 * 1024;

#[derive(Clone, Debug)]
pub struct JsonTypeSummary {
    pub type_name: String,
    pub scalar_fields: Vec<(String, ScalarKind)>,
    pub list_fields: Vec<String>,
    pub record_count: usize,
}

#[derive(Clone, Debug)]
pub struct JsonPreview {
    pub root_record_count: usize,
    pub type_summaries: Vec<JsonTypeSummary>,
    pub type_conflicts: Vec<String>,
    pub scalar_array_warnings: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct JsonImportOptions {
    pub title: String,
    pub root_type_name: String,
    /// Se `true`, arrays de escalares são ignorados na importação; caso contrário, preservados como texto JSON.
    pub skip_scalar_arrays: bool,
    pub locale: Option<Locale>,
}

impl Default for JsonImportOptions {
    fn default() -> Self {
        let d = &Locale::PtBr.strings().schema_defaults;
        Self {
            title: d.imported_title.clone(),
            root_type_name: d.root_type_name.clone(),
            skip_scalar_arrays: false,
            locale: None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct ImportReport {
    pub imported_records: usize,
    pub warnings: Vec<String>,
}

/// Analisa JSON, infere tipos e reporta conflitos e arrays de escalares sem aplicar ao documento.
pub fn inspect_json(bytes: &[u8], max_bytes: usize) -> Result<JsonPreview, ImportExportError> {
    inspect_json_with_locale(
        bytes,
        max_bytes,
        &Locale::PtBr.strings().schema_defaults.root_type_name,
        Locale::PtBr,
    )
}

/// Analisa JSON usando o nome de tipo raiz informado.
pub fn inspect_json_with_root_name(
    bytes: &[u8],
    max_bytes: usize,
    root_type_name: &str,
) -> Result<JsonPreview, ImportExportError> {
    inspect_json_with_locale(bytes, max_bytes, root_type_name, Locale::PtBr)
}

/// Analisa JSON usando o nome de tipo raiz e o idioma especificados.
pub fn inspect_json_with_locale(
    bytes: &[u8],
    max_bytes: usize,
    root_type_name: &str,
    locale: Locale,
) -> Result<JsonPreview, ImportExportError> {
    if bytes.len() > max_bytes {
        return Err(ImportExportError::SizeLimitExceeded { limit: max_bytes });
    }
    let root_val: JsonVal = serde_json::from_slice(bytes)?;
    let root_objs = extract_root_objects(&root_val, locale)?;

    let mut ctx = InferenceCtx {
        locale,
        ..InferenceCtx::default()
    };
    inspect_objects(&root_objs, root_type_name, &mut ctx);

    let type_summaries = ctx
        .types_order
        .iter()
        .filter_map(|name| {
            ctx.types.get(name).map(|t| JsonTypeSummary {
                type_name: name.clone(),
                scalar_fields: t
                    .field_order
                    .iter()
                    .filter_map(|fname| match t.fields.get(fname) {
                        Some(InferredField::Scalar(sk)) => Some((fname.clone(), *sk)),
                        _ => None,
                    })
                    .collect(),
                list_fields: t
                    .field_order
                    .iter()
                    .filter_map(|fname| match t.fields.get(fname) {
                        Some(InferredField::List(child)) => Some(format!("{fname} ({child})")),
                        _ => None,
                    })
                    .collect(),
                record_count: t.count,
            })
        })
        .collect();

    Ok(JsonPreview {
        root_record_count: root_objs.len(),
        type_summaries,
        type_conflicts: ctx.conflicts,
        scalar_array_warnings: ctx.scalar_array_warnings,
    })
}

/// Importa bytes JSON para um novo `Document` hierárquico com relatório.
pub fn import_json(
    bytes: &[u8],
    max_bytes: usize,
    opts: &JsonImportOptions,
) -> Result<(Document, ImportReport), ImportExportError> {
    if bytes.len() > max_bytes {
        return Err(ImportExportError::SizeLimitExceeded { limit: max_bytes });
    }
    let loc = opts.locale.unwrap_or(Locale::PtBr);
    let root_val: JsonVal = serde_json::from_slice(bytes)?;
    let root_objs = extract_root_objects(&root_val, loc)?;

    let mut ctx = InferenceCtx {
        locale: loc,
        ..InferenceCtx::default()
    };
    inspect_objects(&root_objs, &opts.root_type_name, &mut ctx);

    // Constrói Schema em árvore estrita (cada caminho de coleção recebe seu próprio TypeDef).
    let mut type_defs: HashMap<String, TypeDef> = HashMap::new();
    let mut field_lookup: HashMap<(String, String), (FieldId, FieldKind)> = HashMap::new();

    // Cria TypeDefs primeiro.
    for tname in &ctx.types_order {
        let td = TypeDef::new(display_type_name(tname), Vec::new());
        type_defs.insert(tname.clone(), td);
    }

    // Popula campos na ordem observada.
    for tname in &ctx.types_order {
        let Some(inf) = ctx.types.get(tname) else {
            continue;
        };
        let mut fields = Vec::new();
        for fname in &inf.field_order {
            if let Some(kind_inf) = inf.fields.get(fname) {
                match kind_inf {
                    InferredField::Scalar(sk) => {
                        let f = FieldDef::scalar(fname, *sk);
                        field_lookup.insert((tname.clone(), fname.clone()), (f.id, f.kind.clone()));
                        fields.push(f);
                    }
                    InferredField::List(child_key) => {
                        if let Some(child_td) = type_defs.get(child_key) {
                            let f = FieldDef::list(fname, child_td.id);
                            field_lookup
                                .insert((tname.clone(), fname.clone()), (f.id, f.kind.clone()));
                            fields.push(f);
                        }
                    }
                    InferredField::ScalarArray => {
                        if !opts.skip_scalar_arrays {
                            let f = FieldDef::scalar(fname, ScalarKind::Text);
                            field_lookup
                                .insert((tname.clone(), fname.clone()), (f.id, f.kind.clone()));
                            fields.push(f);
                        }
                    }
                }
            }
        }
        if let Some(td) = type_defs.get_mut(tname) {
            td.fields = fields;
        }
    }

    let root_tid = type_defs
        .get(&opts.root_type_name)
        .map(|t| t.id)
        .ok_or_else(|| {
            ImportExportError::UnsupportedStructure(loc.strings().excel.err_json_root_empty.clone())
        })?;
    let mut types_map: HashMap<TypeId, TypeDef> =
        type_defs.into_values().map(|t| (t.id, t)).collect();
    let mut reachable = HashSet::new();
    let mut stack = vec![root_tid];
    while let Some(tid) = stack.pop() {
        if !reachable.insert(tid) {
            continue;
        }
        if let Some(td) = types_map.get(&tid) {
            for f in &td.fields {
                if let Some(child_tid) = f.list_item_type() {
                    stack.push(child_tid);
                }
            }
        }
    }
    types_map.retain(|tid, _| reachable.contains(tid));
    let schema = Schema::from_types(root_tid, types_map);

    let mut doc = Document::from_parts(&opts.title, schema);
    let mut imported_records = 0usize;
    let default_year = NaiveDate::current_system_year();

    for (idx, obj) in root_objs.iter().enumerate() {
        let sub = build_subtree_from_json(
            obj,
            &opts.root_type_name,
            &doc.schema,
            &ctx,
            &field_lookup,
            opts.skip_scalar_arrays,
            default_year,
            &mut imported_records,
        );
        doc.insert_subtree_at(None, idx, sub);
    }

    let mut warnings = ctx.conflicts;
    warnings.extend(ctx.scalar_array_warnings);

    Ok((
        doc,
        ImportReport {
            imported_records,
            warnings,
        },
    ))
}

/// Exporta o documento (ou apenas os registros visíveis se `cache` for informado) em JSON hierárquico.
pub fn export_json(doc: &Document, cache: Option<&ViewCache>) -> Result<String, ImportExportError> {
    let arr = export_document_json_array(doc, cache);
    Ok(serde_json::to_string_pretty(&JsonVal::Array(arr))?)
}

/// Exporta todas as abas de um `Workbook` em ordem visual para JSON hierárquico (`T28`).
pub fn export_workbook_json(
    wb: &nestor_core::Workbook,
    active_cache: Option<(nestor_core::SheetId, &ViewCache)>,
) -> Result<String, ImportExportError> {
    let mut sheets_arr = Vec::with_capacity(wb.sheets.len());
    for entry in &wb.sheets {
        if !entry.meta.kind.is_data() {
            continue;
        }
        let cache_for_sheet = active_cache.and_then(|(sid, c)| (sid == entry.meta.id).then_some(c));
        let records = export_document_json_array(&entry.doc, cache_for_sheet);
        let mut obj = Map::new();
        obj.insert("name".to_string(), JsonVal::String(entry.meta.name.clone()));
        obj.insert("records".to_string(), JsonVal::Array(records));
        sheets_arr.push(JsonVal::Object(obj));
    }
    let mut root = Map::new();
    root.insert("title".to_string(), JsonVal::String(wb.title.clone()));
    root.insert("sheets".to_string(), JsonVal::Array(sheets_arr));
    Ok(serde_json::to_string_pretty(&JsonVal::Object(root))?)
}

fn export_document_json_array(doc: &Document, cache: Option<&ViewCache>) -> Vec<JsonVal> {
    let fallback_eval = if cache.is_none() {
        Some(nestor_formulas::EvalCache::new(doc))
    } else {
        None
    };
    let roots = match cache {
        Some(c) => &c.visible_roots,
        None => &doc.root_records,
    };
    let mut arr = Vec::with_capacity(roots.len());
    for &rid in roots {
        if let Some(val) = export_record(doc, cache, fallback_eval.as_ref(), rid) {
            arr.push(val);
        }
    }
    arr
}

fn export_record(
    doc: &Document,
    cache: Option<&ViewCache>,
    fallback_eval: Option<&nestor_formulas::EvalCache>,
    rid: RecordId,
) -> Option<JsonVal> {
    let rec = doc.record(rid)?;
    let td = doc.schema.type_def(rec.type_id)?;
    let mut map = Map::new();
    for f in &td.fields {
        match f.kind {
            FieldKind::Scalar(_) => {
                let addr = nestor_core::CellAddress::new(rid, f.id);
                let v = match cache {
                    Some(c) => c.eval_cell_as_value(doc, addr),
                    None => fallback_eval
                        .map(|ec| {
                            ec.eval_cell(doc, &nestor_formulas::AllRecordsScope, addr, false)
                                .to_core_value()
                        })
                        .unwrap_or_else(|| rec.get_scalar(f.id).clone()),
                };
                map.insert(f.name.clone(), value_to_json(&v));
            }
            FieldKind::List { .. } => {
                let children = match cache {
                    Some(c) => c.children_for(doc, rid, f.id),
                    None => rec.children(f.id),
                };
                let mut child_arr = Vec::with_capacity(children.len());
                for &cid in children {
                    if let Some(cv) = export_record(doc, cache, fallback_eval, cid) {
                        child_arr.push(cv);
                    }
                }
                map.insert(f.name.clone(), JsonVal::Array(child_arr));
            }
        }
    }
    Some(JsonVal::Object(map))
}

fn value_to_json(val: &Value) -> JsonVal {
    match val {
        Value::Null => JsonVal::Null,
        Value::Text(s) => JsonVal::String(s.clone()),
        Value::Number(d) => {
            if let Ok(n) = serde_json::Number::from_string_unchecked_or_f64(d) {
                JsonVal::Number(n)
            } else {
                JsonVal::String(d.to_string_canonical())
            }
        }
        Value::Date(d) => JsonVal::String(d.format_iso()),
        Value::Time(s) => JsonVal::String(nestor_core::format_time_hms(*s)),
        Value::DateTime { date, seconds } => JsonVal::String(format!(
            "{}T{}",
            date.format_iso(),
            nestor_core::format_time_hms(*seconds)
        )),
        Value::Duration(secs) => JsonVal::String(nestor_core::format_duration_hms(*secs)),
        Value::Boolean(b) => JsonVal::Bool(*b),
        Value::Invalid { raw, .. } => JsonVal::String(raw.clone()),
    }
}

trait NumExt {
    fn from_string_unchecked_or_f64(d: &Decimal) -> Result<serde_json::Number, ()>;
}

impl NumExt for serde_json::Number {
    fn from_string_unchecked_or_f64(d: &Decimal) -> Result<serde_json::Number, ()> {
        let s = d.to_string_canonical();
        s.parse::<serde_json::Number>().map_err(|_| ())
    }
}

#[derive(Clone, Debug)]
enum InferredField {
    Scalar(ScalarKind),
    List(String),
    ScalarArray,
}

#[derive(Clone, Debug, Default)]
struct InferredType {
    field_order: Vec<String>,
    fields: HashMap<String, InferredField>,
    count: usize,
}

struct InferenceCtx {
    locale: Locale,
    types_order: Vec<String>,
    types: HashMap<String, InferredType>,
    conflicts: Vec<String>,
    scalar_array_warnings: Vec<String>,
    seen_warnings: BTreeSet<String>,
}

impl Default for InferenceCtx {
    fn default() -> Self {
        Self {
            locale: Locale::PtBr,
            types_order: Vec::new(),
            types: HashMap::new(),
            conflicts: Vec::new(),
            scalar_array_warnings: Vec::new(),
            seen_warnings: BTreeSet::new(),
        }
    }
}

fn extract_root_objects(
    val: &JsonVal,
    locale: Locale,
) -> Result<Vec<Map<String, JsonVal>>, ImportExportError> {
    let ex = &locale.strings().excel;
    match val {
        JsonVal::Array(arr) => {
            let mut out = Vec::with_capacity(arr.len());
            for item in arr {
                match item {
                    JsonVal::Object(m) => out.push(m.clone()),
                    _ => {
                        return Err(ImportExportError::UnsupportedStructure(
                            ex.err_json_root_array_objects.clone(),
                        ));
                    }
                }
            }
            Ok(out)
        }
        JsonVal::Object(m) => Ok(vec![m.clone()]),
        _ => Err(ImportExportError::UnsupportedStructure(
            ex.err_json_root_must_be_obj.clone(),
        )),
    }
}

fn kind_label(kind: ScalarKind, locale: Locale) -> &'static str {
    let app = &locale.strings().app;
    match kind {
        ScalarKind::Text => app.kind_text.as_str(),
        ScalarKind::Number => app.kind_number.as_str(),
        ScalarKind::Date => app.kind_date.as_str(),
        ScalarKind::Boolean => app.kind_boolean.as_str(),
    }
}

fn inspect_objects(objs: &[Map<String, JsonVal>], type_key: &str, ctx: &mut InferenceCtx) {
    let ex = &ctx.locale.strings().excel;
    if !ctx.types.contains_key(type_key) {
        ctx.types_order.push(type_key.to_string());
        ctx.types
            .insert(type_key.to_string(), InferredType::default());
    }
    if let Some(t) = ctx.types.get_mut(type_key) {
        t.count += objs.len();
    }

    let mut nested_batches: Vec<(String, Vec<Map<String, JsonVal>>)> = Vec::new();

    for obj in objs {
        for (k, v) in obj {
            let child_type_key = format!("{type_key} › {k}");
            let observed = match v {
                JsonVal::Null => continue,
                JsonVal::Bool(_) => InferredField::Scalar(ScalarKind::Boolean),
                JsonVal::Number(_) => InferredField::Scalar(ScalarKind::Number),
                JsonVal::String(s) => {
                    if NaiveDate::parse_iso(s).is_ok() {
                        InferredField::Scalar(ScalarKind::Date)
                    } else {
                        InferredField::Scalar(ScalarKind::Text)
                    }
                }
                JsonVal::Object(child_obj) => {
                    // Objeto aninhado vira coleção de 1 registro para manter modelo uniforme.
                    nested_batches.push((child_type_key.clone(), vec![child_obj.clone()]));
                    InferredField::List(child_type_key)
                }
                JsonVal::Array(arr) => {
                    if arr.is_empty() {
                        if !ctx.types.contains_key(&child_type_key) {
                            ctx.types_order.push(child_type_key.clone());
                            ctx.types
                                .insert(child_type_key.clone(), InferredType::default());
                        }
                        InferredField::List(child_type_key)
                    } else if arr.iter().all(|x| matches!(x, JsonVal::Object(_))) {
                        let child_objs: Vec<Map<String, JsonVal>> =
                            arr.iter().filter_map(|x| x.as_object().cloned()).collect();
                        nested_batches.push((child_type_key.clone(), child_objs));
                        InferredField::List(child_type_key)
                    } else {
                        let warn = fmt2(&ex.warn_json_scalar_array, k, display_type_name(type_key));
                        if ctx.seen_warnings.insert(warn.clone()) {
                            ctx.scalar_array_warnings.push(warn);
                        }
                        InferredField::ScalarArray
                    }
                }
            };

            let t = ctx.types.get_mut(type_key).expect("type exists");
            if let Some(prev) = t.fields.get_mut(k) {
                match (prev.clone(), observed) {
                    (InferredField::Scalar(a), InferredField::Scalar(b)) if a != b => {
                        *prev = InferredField::Scalar(ScalarKind::Text);
                        let msg = fmt4(
                            &ex.warn_json_type_conflict,
                            display_type_name(type_key),
                            k,
                            kind_label(a, ctx.locale),
                            kind_label(b, ctx.locale),
                        );
                        if ctx.seen_warnings.insert(msg.clone()) {
                            ctx.conflicts.push(msg);
                        }
                    }
                    (InferredField::List(_), InferredField::Scalar(_))
                    | (InferredField::Scalar(_), InferredField::List(_)) => {
                        *prev = InferredField::Scalar(ScalarKind::Text);
                        let msg = fmt2(
                            &ex.warn_json_struct_conflict,
                            display_type_name(type_key),
                            k,
                        );
                        if ctx.seen_warnings.insert(msg.clone()) {
                            ctx.conflicts.push(msg);
                        }
                    }
                    _ => {}
                }
            } else {
                t.field_order.push(k.clone());
                t.fields.insert(k.clone(), observed);
            }
        }
    }

    for (child_key, batch) in nested_batches {
        inspect_objects(&batch, &child_key, ctx);
    }
}

#[allow(clippy::too_many_arguments)]
fn build_subtree_from_json(
    obj: &Map<String, JsonVal>,
    type_key: &str,
    schema: &Schema,
    ctx: &InferenceCtx,
    field_lookup: &HashMap<(String, String), (FieldId, FieldKind)>,
    skip_scalar_arrays: bool,
    default_year: i32,
    counter: &mut usize,
) -> RecordSubtree {
    let type_id = ctx
        .types_order
        .iter()
        .position(|k| k == type_key)
        .and_then(|_| {
            // Busca TypeId a partir de qualquer campo conhecido ou root.
            schema
                .types
                .values()
                .find(|td| td.name == display_type_name(type_key))
                .map(|td| td.id)
        })
        .unwrap_or(schema.root_type);

    // Mais confiável: resolver TypeId via parent field_lookup quando existir.
    let resolved_tid = resolve_type_id(type_key, schema, field_lookup).unwrap_or(type_id);
    let mut sub = RecordSubtree::new_empty(RecordId::new(), resolved_tid);
    *counter += 1;

    for (k, v) in obj {
        let Some((fid, fkind)) = field_lookup.get(&(type_key.to_string(), k.clone())) else {
            continue;
        };
        match fkind {
            FieldKind::Scalar(sk) => {
                let val = json_to_scalar(v, *sk, skip_scalar_arrays, default_year, ctx.locale);
                if !val.is_null() {
                    sub.scalar_values.insert(*fid, val);
                }
            }
            FieldKind::List { .. } => {
                let child_key = format!("{type_key} › {k}");
                let child_objs: Vec<Map<String, JsonVal>> = match v {
                    JsonVal::Array(arr) => {
                        arr.iter().filter_map(|x| x.as_object().cloned()).collect()
                    }
                    JsonVal::Object(o) => vec![o.clone()],
                    _ => Vec::new(),
                };
                if !child_objs.is_empty() {
                    let mut child_subs = Vec::with_capacity(child_objs.len());
                    for co in child_objs {
                        child_subs.push(build_subtree_from_json(
                            &co,
                            &child_key,
                            schema,
                            ctx,
                            field_lookup,
                            skip_scalar_arrays,
                            default_year,
                            counter,
                        ));
                    }
                    sub.children.insert(*fid, child_subs);
                }
            }
        }
    }

    sub
}

fn resolve_type_id(
    type_key: &str,
    schema: &Schema,
    field_lookup: &HashMap<(String, String), (FieldId, FieldKind)>,
) -> Option<TypeId> {
    if let Some((parent_key, field_name)) = type_key.rsplit_once(" › ") {
        if let Some((_, FieldKind::List { item_type })) =
            field_lookup.get(&(parent_key.to_string(), field_name.to_string()))
        {
            return Some(*item_type);
        }
    }
    Some(schema.root_type)
}

fn json_to_scalar(
    v: &JsonVal,
    sk: ScalarKind,
    skip_scalar_arrays: bool,
    default_year: i32,
    locale: Locale,
) -> Value {
    match v {
        JsonVal::Null => Value::Null,
        JsonVal::Bool(b) => match sk {
            ScalarKind::Boolean => Value::Boolean(*b),
            ScalarKind::Number => Value::Number(Decimal::from_i64(if *b { 1 } else { 0 })),
            _ => {
                let f = &locale.strings().format;
                Value::Text(if *b { &f.yes_label } else { &f.no_label }.clone())
            }
        },
        JsonVal::Number(n) => {
            let s = n.to_string();
            parse_raw_for_kind(&s, sk, default_year)
        }
        JsonVal::String(s) => parse_raw_for_kind(s, sk, default_year),
        JsonVal::Array(_) => {
            if skip_scalar_arrays {
                Value::Null
            } else {
                Value::Text(v.to_string())
            }
        }
        JsonVal::Object(_) => Value::Text(v.to_string()),
    }
}

fn display_type_name(type_key: &str) -> String {
    type_key
        .rsplit_once(" › ")
        .map(|(_, last)| last.to_string())
        .unwrap_or_else(|| type_key.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn export_workbook_json_preserves_all_sheets_in_visual_order_t28() {
        let (doc_a, _) = nestor_core::synthetic::build_demo_document();
        let (doc_b, _) = nestor_core::synthetic::build_demo_document();
        let mut wb = nestor_core::Workbook::from_single_document(doc_a, "Vendas");
        wb.sheets.push(nestor_core::SheetEntry {
            meta: nestor_core::SheetMeta::new("Estoque"),
            doc: doc_b,
            dashboard: None,
        });
        let raw = export_workbook_json(&wb, None).unwrap();
        let parsed: JsonVal = serde_json::from_str(&raw).unwrap();
        let sheets = parsed["sheets"].as_array().unwrap();
        assert_eq!(sheets.len(), 2);
        assert_eq!(sheets[0]["name"].as_str(), Some("Vendas"));
        assert_eq!(sheets[1]["name"].as_str(), Some("Estoque"));
        assert!(!sheets[0]["records"].as_array().unwrap().is_empty());
        assert!(!sheets[1]["records"].as_array().unwrap().is_empty());
    }
}
