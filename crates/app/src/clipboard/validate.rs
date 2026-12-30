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

//! Validação estrita de tipos na colagem, compatibilidade estrutural de schemas de linhas
//! e clonagem profunda de subárvores com novos `RecordId`s.

use super::model::{CopiedCell, CopiedSubtree};
use nestor_core::{
    CellAddress, DataOp, Decimal, FieldId, FieldKind, Format, FormatOp, NumberFormat, Operation,
    RecordId, RecordSubtree, ScalarKind, Schema, TypeId, Value,
};
use nestor_format::{
    format_value_with_locale, parse_cell_input, parse_flexible_decimal, resolve_format,
    NumberLocale,
};
use std::collections::HashMap;

/// Mapeamento estrutural entre um `TypeId` de origem e um `TypeId` de destino compatível.
#[derive(Clone, Debug)]
pub struct SchemaMapping {
    pub type_map: HashMap<TypeId, TypeId>,
    pub field_map: HashMap<FieldId, FieldId>,
}

impl SchemaMapping {
    #[must_use]
    pub fn identity_for_subtree(schema: &Schema, root_type: TypeId) -> Self {
        let mut type_map = HashMap::new();
        let mut field_map = HashMap::new();
        for tid in schema.subtree_types(root_type) {
            type_map.insert(tid, tid);
            if let Some(td) = schema.type_def(tid) {
                for f in &td.fields {
                    field_map.insert(f.id, f.id);
                }
            }
        }
        Self {
            type_map,
            field_map,
        }
    }
}

/// Verifica se um bloco de origem pode ser colado no bloco de destino (na mesma aba ou
/// entre abas distintas): mesmo `TypeId` no mesmo schema OU estrutura recursivamente
/// compatível (mesmos nomes e tipos de campos e coleções).
#[must_use]
pub fn match_compatible_schema(
    src_schema: &Schema,
    dst_schema: &Schema,
    src_type: TypeId,
    dst_type: TypeId,
) -> Option<SchemaMapping> {
    if src_type == dst_type && dst_schema.type_def(dst_type).is_some() {
        return Some(SchemaMapping::identity_for_subtree(dst_schema, src_type));
    }
    let mut mapping = SchemaMapping {
        type_map: HashMap::new(),
        field_map: HashMap::new(),
    };
    if match_types_recursive(src_schema, dst_schema, src_type, dst_type, &mut mapping) {
        Some(mapping)
    } else {
        None
    }
}

fn match_types_recursive(
    src_schema: &Schema,
    dst_schema: &Schema,
    src_type: TypeId,
    dst_type: TypeId,
    mapping: &mut SchemaMapping,
) -> bool {
    let (Some(src_td), Some(dst_td)) =
        (src_schema.type_def(src_type), dst_schema.type_def(dst_type))
    else {
        return false;
    };
    if src_td.fields.len() != dst_td.fields.len() {
        return false;
    }
    mapping.type_map.insert(src_type, dst_type);

    for sf in &src_td.fields {
        let matched = dst_td
            .fields
            .iter()
            .find(|df| df.name.eq_ignore_ascii_case(&sf.name));
        let Some(df) = matched else {
            return false;
        };
        match (&sf.kind, &df.kind) {
            (FieldKind::Scalar(sk1), FieldKind::Scalar(sk2)) if sk1 == sk2 => {
                mapping.field_map.insert(sf.id, df.id);
            }
            (FieldKind::List { item_type: child_s }, FieldKind::List { item_type: child_d }) => {
                mapping.field_map.insert(sf.id, df.id);
                if !match_types_recursive(src_schema, dst_schema, *child_s, *child_d, mapping) {
                    return false;
                }
            }
            _ => return false,
        }
    }
    true
}

/// Clona uma subárvore copiada gerando novos `RecordId`s, remapeando tipos/campos pelo `SchemaMapping`
/// e produzindo operações de formatação/exceção correspondentes aos novos registros.
#[must_use]
pub fn clone_subtree_with_fresh_ids(
    copied: &CopiedSubtree,
    mapping: &SchemaMapping,
) -> (RecordSubtree, Vec<Operation>) {
    let mut id_map: HashMap<RecordId, RecordId> = HashMap::new();
    let cloned = clone_node_recursive(&copied.subtree, mapping, &mut id_map);

    let mut extra_ops = Vec::new();
    for (old_addr, fmt) in &copied.cell_formats {
        if let (Some(&new_rid), Some(&new_fid)) = (
            id_map.get(&old_addr.record_id),
            mapping.field_map.get(&old_addr.field_id),
        ) {
            if !fmt.is_empty() {
                extra_ops.push(Operation::Format(FormatOp::SetCellFormat {
                    address: CellAddress::new(new_rid, new_fid),
                    format: fmt.clone(),
                }));
            }
        }
    }
    for (old_addr, ov) in &copied.cell_overrides {
        if let (Some(&new_rid), Some(&new_fid)) = (
            id_map.get(&old_addr.record_id),
            mapping.field_map.get(&old_addr.field_id),
        ) {
            extra_ops.push(Operation::Data(DataOp::SetCellOverride {
                address: CellAddress::new(new_rid, new_fid),
                override_val: ov.clone(),
            }));
        }
    }
    (cloned, extra_ops)
}

fn clone_node_recursive(
    node: &RecordSubtree,
    mapping: &SchemaMapping,
    id_map: &mut HashMap<RecordId, RecordId>,
) -> RecordSubtree {
    let new_id = RecordId::new();
    id_map.insert(node.id, new_id);
    let new_type = mapping
        .type_map
        .get(&node.type_id)
        .copied()
        .unwrap_or(node.type_id);

    let mut scalar_values = HashMap::with_capacity(node.scalar_values.len());
    for (&fid, val) in &node.scalar_values {
        if let Some(&new_fid) = mapping.field_map.get(&fid) {
            scalar_values.insert(new_fid, val.clone());
        }
    }

    let mut children = HashMap::with_capacity(node.children.len());
    for (&cfid, list) in &node.children {
        if let Some(&new_cfid) = mapping.field_map.get(&cfid) {
            let new_list = list
                .iter()
                .map(|c| clone_node_recursive(c, mapping, id_map))
                .collect();
            children.insert(new_cfid, new_list);
        }
    }

    RecordSubtree {
        id: new_id,
        type_id: new_type,
        scalar_values,
        children,
    }
}

/// Valida e converte uma string TSV externa para o `ScalarKind` alvo sem criar `Value::Invalid`.
pub fn parse_and_validate_str(
    raw: &str,
    target_kind: ScalarKind,
    target_fmt: Option<&Format>,
    default_year: i32,
) -> Result<Value, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(Value::Null);
    }
    match target_kind {
        ScalarKind::Text => Ok(Value::Text(raw.to_owned())),
        ScalarKind::Number => parse_strict_number(trimmed, target_fmt),
        ScalarKind::Date => parse_strict_temporal(trimmed, default_year),
        ScalarKind::Boolean => parse_strict_boolean(trimmed),
    }
}

fn parse_strict_number(trimmed: &str, target_fmt: Option<&Format>) -> Result<Value, String> {
    let is_pct_col = matches!(
        target_fmt.and_then(|f| f.number_format.as_ref()),
        Some(NumberFormat::Percent { .. })
    );
    let has_pct_suffix = trimmed.ends_with('%');
    let body = trimmed.trim_end_matches('%').trim();
    let d = parse_flexible_decimal(body, NumberLocale::PT_BR).ok_or_else(|| trimmed.to_owned())?;
    if has_pct_suffix {
        let scaled = d.div_rounded(Decimal::from_i64(100), 10).unwrap_or(d);
        Ok(Value::Number(scaled))
    } else if is_pct_col {
        // Valor decimal puro em coluna percentual (ex.: "0,25" vindo do Excel) ou "25":
        // se abs(d) <= 1, preserva fração (0.25 = 25%); se > 1, divide por 100.
        let one = Decimal::from_i64(1);
        let neg_one = Decimal::from_i64(-1);
        if d >= neg_one && d <= one {
            Ok(Value::Number(d))
        } else {
            let scaled = d.div_rounded(Decimal::from_i64(100), 10).unwrap_or(d);
            Ok(Value::Number(scaled))
        }
    } else {
        Ok(Value::Number(d))
    }
}

fn parse_strict_temporal(trimmed: &str, default_year: i32) -> Result<Value, String> {
    let parsed = parse_cell_input(
        trimmed,
        ScalarKind::Date,
        None,
        NumberLocale::PT_BR,
        default_year,
    );
    if parsed.value.is_invalid() {
        Err(trimmed.to_owned())
    } else {
        Ok(parsed.value)
    }
}

fn parse_strict_boolean(trimmed: &str) -> Result<Value, String> {
    match trimmed.to_ascii_lowercase().as_str() {
        "true" | "verdadeiro" | "sim" | "yes" | "1" | "s" | "v" => Ok(Value::Boolean(true)),
        "false" | "falso" | "não" | "nao" | "no" | "0" | "n" | "f" => Ok(Value::Boolean(false)),
        _ => Err(trimmed.to_owned()),
    }
}

/// Valida e converte um `CopiedCell` interno para o `ScalarKind` de destino.
pub fn validate_copied_cell_for_target(
    cell: &CopiedCell,
    target_kind: ScalarKind,
    target_fmt: Option<&Format>,
    default_year: i32,
    locale: NumberLocale,
) -> Result<Value, String> {
    match (&cell.value, target_kind) {
        (Value::Null, _) => Ok(Value::Null),
        (Value::Number(d), ScalarKind::Number) => Ok(Value::Number(*d)),
        (
            v @ (Value::Date(_) | Value::DateTime { .. } | Value::Time(_) | Value::Duration(_)),
            ScalarKind::Date,
        ) => Ok(v.clone()),
        (Value::Boolean(b), ScalarKind::Boolean) => Ok(Value::Boolean(*b)),
        (Value::Text(s), ScalarKind::Text) => Ok(Value::Text(s.clone())),
        (v, ScalarKind::Text) => {
            let res = resolve_format(cell.format.as_ref(), None, ScalarKind::Text);
            Ok(Value::Text(format_value_with_locale(v, &res, locale)))
        }
        (Value::Text(s), _) => parse_and_validate_str(s, target_kind, target_fmt, default_year),
        (Value::Invalid { raw, .. }, _) => {
            parse_and_validate_str(raw, target_kind, target_fmt, default_year)
        }
        (other, _) => {
            let res = resolve_format(None, None, ScalarKind::Text);
            Err(format_value_with_locale(other, &res, locale))
        }
    }
}
