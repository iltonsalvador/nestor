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

//! Grafo de dependências por coluna (DAG), detecção de ciclos e metadados de invalidação (F27).
//!
//! Permite rejeitar referências circulares na compilação (`#CICLO!`) e calcular apenas
//! o fecho transitivo de colunas afetadas quando uma célula ou filtro muda (`docs/07-formulas.md`).

use crate::ast::{CompiledExpr, FieldRef, FormulaLocale};
use crate::catalog::func_meta;
use crate::parser::parse_formula;
use crate::translate::{
    compile_parsed_expr, compile_parsed_expr_in_workbook, WorkbookFormulaContext,
};
use nestor_core::{CellOverride, CrossSheetDep, Document, FieldId, Schema, SheetId, TypeId};
use std::collections::{HashMap, HashSet, VecDeque};

#[derive(Clone, Debug, Default)]
pub struct ColumnMeta {
    pub deps: HashSet<FieldId>,
    pub cross_sheet_deps: HashSet<(SheetId, TypeId, FieldId)>,
    pub uses_visible_scope: bool,
    pub uses_sibling_position: bool,
    pub uses_sibling_count: bool,
    pub is_volatile: bool,
    pub all_blocks: HashSet<TypeId>,
    pub same_parent_blocks: HashSet<TypeId>,
}

/// Grafo dirigido global de dependências entre colunas em todas as abas (`T40`),
/// operando sobre `(SheetId, FieldId)` usando apenas schemas (funciona mesmo quando
/// abas intermediárias estão `Unloaded`).
#[derive(Clone, Debug, Default)]
pub struct WorkbookDependencyGraph {
    /// `(sheet_id, field_id) -> conjunto de `(dep_sheet_id, dep_field_id)` dos quais depende`.
    pub dependencies: HashMap<(SheetId, FieldId), HashSet<(SheetId, FieldId)>>,
    /// `(src_sheet_id, src_field_id) -> conjunto de `(dst_sheet_id, dst_field_id)` que dependem dele`.
    pub dependents: HashMap<(SheetId, FieldId), HashSet<(SheetId, FieldId)>>,
}

impl WorkbookDependencyGraph {
    #[must_use]
    pub fn from_context(wb_ctx: &WorkbookFormulaContext<'_>) -> Self {
        let mut graph = Self::default();
        for sheet in &wb_ctx.sheets {
            let sid = sheet.id;
            for (tid, td) in &sheet.schema.types {
                for f in td.scalar_fields() {
                    let Some(canon) = &f.formula else {
                        continue;
                    };
                    let Ok(parsed) = parse_formula(canon, FormulaLocale::Canonical) else {
                        continue;
                    };
                    let Ok(expr) =
                        compile_parsed_expr_in_workbook(&parsed, *tid, sheet.schema, Some(wb_ctx))
                    else {
                        continue;
                    };
                    let m = analyze_expr(&expr, *tid, sheet.schema);
                    let src_node = (sid, f.id);
                    for dep_fid in m.deps {
                        let dep_node = (sid, dep_fid);
                        graph
                            .dependencies
                            .entry(src_node)
                            .or_default()
                            .insert(dep_node);
                        graph
                            .dependents
                            .entry(dep_node)
                            .or_default()
                            .insert(src_node);
                    }
                    for (dep_sid, _dep_tid, dep_fid) in m.cross_sheet_deps {
                        let dep_node = (dep_sid, dep_fid);
                        graph
                            .dependencies
                            .entry(src_node)
                            .or_default()
                            .insert(dep_node);
                        graph
                            .dependents
                            .entry(dep_node)
                            .or_default()
                            .insert(src_node);
                    }
                }
            }
        }
        graph
    }

    /// Detecta se atribuir `new_deps` à coluna `target` criaria ciclo direto ou transitivo
    /// entre 1, 2 ou N abas (`T40`).
    #[must_use]
    pub fn would_cycle(
        &self,
        target: (SheetId, FieldId),
        new_deps: &HashSet<(SheetId, FieldId)>,
    ) -> bool {
        if new_deps.contains(&target) {
            return true;
        }
        let mut visited = HashSet::new();
        let mut queue: VecDeque<(SheetId, FieldId)> = new_deps.iter().copied().collect();
        while let Some(cur) = queue.pop_front() {
            if cur == target {
                return true;
            }
            if !visited.insert(cur) {
                continue;
            }
            if let Some(next_deps) = self.dependencies.get(&cur) {
                for &d in next_deps {
                    if !visited.contains(&d) {
                        queue.push_back(d);
                    }
                }
            }
        }
        false
    }
}

/// Extrai todas as arestas `CrossSheetDep` (`@X(...)`) de uma fórmula canônica (`T38`, `T39`).
#[must_use]
pub fn extract_cross_sheet_deps_from_canonical(
    canonical: &str,
    target_sheet_id: SheetId,
    target_field_id: FieldId,
) -> Vec<CrossSheetDep> {
    let Ok(tokens) = crate::lexer::tokenize(canonical, FormulaLocale::Canonical) else {
        return Vec::new();
    };
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for tok in tokens {
        if let crate::lexer::TokenKind::CanonicalCrossSheet {
            sheet_id,
            type_id,
            field_id,
        } = tok.kind
        {
            let dep = CrossSheetDep {
                target_sheet_id,
                target_field_id,
                source_sheet_id: sheet_id,
                source_type_id: type_id,
                source_field_id: field_id,
            };
            if seen.insert(dep) {
                out.push(dep);
            }
        }
    }
    out
}

/// Grafo dirigido acíclico de dependências entre colunas e coleções do schema.
///
/// Mantém arestas nos dois sentidos (`dependencies` e `dependents`) para validar
/// ciclos em `O(V + E)` antes de gravar uma fórmula e propagar invalidação incremental.
#[derive(Clone, Debug, Default)]
pub struct DependencyGraph {
    /// `field_id -> colunas das quais `field_id` depende`.
    pub dependencies: HashMap<FieldId, HashSet<FieldId>>,
    /// `source_field_id -> colunas calculadas que dependem de `source_field_id``.
    pub dependents: HashMap<FieldId, HashSet<FieldId>>,
    /// Metadados estáticos por coluna calculada.
    pub meta: HashMap<FieldId, ColumnMeta>,
}

impl DependencyGraph {
    #[must_use]
    pub fn from_schema(schema: &Schema) -> Self {
        let mut graph = Self::default();
        for (tid, td) in &schema.types {
            for f in td.scalar_fields() {
                if let Some(canon) = &f.formula {
                    if let Ok(parsed) = parse_formula(canon, FormulaLocale::Canonical) {
                        if let Ok(expr) = compile_parsed_expr(&parsed, *tid, schema) {
                            let m = analyze_expr(&expr, *tid, schema);
                            for &dep in &m.deps {
                                graph.dependencies.entry(f.id).or_default().insert(dep);
                                graph.dependents.entry(dep).or_default().insert(f.id);
                            }
                            graph.meta.insert(f.id, m);
                        }
                    }
                }
            }
        }
        graph
    }

    /// Constrói o grafo incluindo dependências originadas em fórmulas por célula (`doc.cell_overrides`).
    #[must_use]
    pub fn from_document(doc: &Document) -> Self {
        let mut graph = Self::from_schema(&doc.schema);
        for (addr, ovr) in &doc.cell_overrides {
            let CellOverride::Formula(canon) = ovr else {
                continue;
            };
            let Some(rec) = doc.record(addr.record_id) else {
                continue;
            };
            if let Ok(parsed) = parse_formula(canon, FormulaLocale::Canonical) {
                if let Ok(expr) = compile_parsed_expr(&parsed, rec.type_id, &doc.schema) {
                    let m = analyze_expr(&expr, rec.type_id, &doc.schema);
                    for &dep in &m.deps {
                        graph
                            .dependencies
                            .entry(addr.field_id)
                            .or_default()
                            .insert(dep);
                        graph
                            .dependents
                            .entry(dep)
                            .or_default()
                            .insert(addr.field_id);
                    }
                    let entry = graph.meta.entry(addr.field_id).or_default();
                    entry.deps.extend(m.deps);
                    entry.uses_visible_scope |= m.uses_visible_scope;
                    entry.uses_sibling_position |= m.uses_sibling_position;
                    entry.uses_sibling_count |= m.uses_sibling_count;
                    entry.is_volatile |= m.is_volatile;
                    entry.all_blocks.extend(m.all_blocks);
                    entry.same_parent_blocks.extend(m.same_parent_blocks);
                }
            }
        }
        graph
    }

    /// Verifica se atribuir `new_deps` à coluna `target_field` criaria ciclo direto ou transitivo.
    #[must_use]
    pub fn would_cycle(&self, target_field: FieldId, new_deps: &HashSet<FieldId>) -> bool {
        if new_deps.contains(&target_field) {
            return true;
        }
        // BFS partindo de cada nova dependência `d` seguindo `self.dependencies`: se alcançar `target_field`, há ciclo.
        let mut visited = HashSet::new();
        let mut queue: VecDeque<FieldId> = new_deps.iter().copied().collect();
        while let Some(cur) = queue.pop_front() {
            if cur == target_field {
                return true;
            }
            if !visited.insert(cur) {
                continue;
            }
            if let Some(next_deps) = self.dependencies.get(&cur) {
                for &d in next_deps {
                    if !visited.contains(&d) {
                        queue.push_back(d);
                    }
                }
            }
        }
        false
    }

    /// Retorna todas as colunas calculadas dependentes transitivas de `changed_fields` (em ordem topológica aproximada BFS).
    #[must_use]
    pub fn transitive_dependents(&self, changed_fields: &[FieldId]) -> Vec<FieldId> {
        let mut visited = HashSet::new();
        let mut queue: VecDeque<FieldId> = VecDeque::new();
        for &fid in changed_fields {
            if let Some(deps) = self.dependents.get(&fid) {
                for &d in deps {
                    if visited.insert(d) {
                        queue.push_back(d);
                    }
                }
            }
        }
        let mut out = Vec::new();
        while let Some(cur) = queue.pop_front() {
            out.push(cur);
            if let Some(deps) = self.dependents.get(&cur) {
                for &d in deps {
                    if visited.insert(d) {
                        queue.push_back(d);
                    }
                }
            }
        }
        out
    }

    #[must_use]
    pub fn visible_scope_columns(&self) -> Vec<FieldId> {
        self.meta
            .iter()
            .filter(|(_, m)| m.uses_visible_scope)
            .map(|(fid, _)| *fid)
            .collect()
    }

    #[must_use]
    pub fn volatile_columns(&self) -> Vec<FieldId> {
        self.meta
            .iter()
            .filter(|(_, m)| m.is_volatile)
            .map(|(fid, _)| *fid)
            .collect()
    }

    #[must_use]
    pub fn sibling_position_columns_for_type(
        &self,
        schema: &Schema,
        type_id: TypeId,
    ) -> Vec<FieldId> {
        let Some(td) = schema.type_def(type_id) else {
            return Vec::new();
        };
        td.scalar_fields()
            .filter(|f| {
                self.meta
                    .get(&f.id)
                    .is_some_and(|m| m.uses_sibling_position)
            })
            .map(|f| f.id)
            .collect()
    }
}

#[must_use]
pub fn analyze_expr(expr: &CompiledExpr, context_type: TypeId, schema: &Schema) -> ColumnMeta {
    let mut meta = ColumnMeta::default();
    walk_expr(expr, context_type, schema, &mut meta);
    meta
}

fn add_collection_lineage_deps(
    schema: &Schema,
    mut tid: TypeId,
    stop_at: Option<TypeId>,
    deps: &mut HashSet<FieldId>,
) {
    let mut guard = 0usize;
    while Some(tid) != stop_at {
        let Some((parent_tid, coll_fid)) = schema.parent_of_type(tid) else {
            break;
        };
        deps.insert(coll_fid);
        tid = parent_tid;
        guard += 1;
        if guard > 64 {
            break;
        }
    }
}

fn walk_expr(expr: &CompiledExpr, context_type: TypeId, schema: &Schema, meta: &mut ColumnMeta) {
    match expr {
        CompiledExpr::Number(_)
        | CompiledExpr::Text(_)
        | CompiledExpr::Boolean(_)
        | CompiledExpr::Error(_)
        | CompiledExpr::AllUnresolved
        | CompiledExpr::AllCrossSheetUnresolved
        | CompiledExpr::SameParentUnresolved => {}
        CompiledExpr::Ref(r) => match r {
            FieldRef::SameRow(fid) => {
                meta.deps.insert(*fid);
            }
            FieldRef::Scoped {
                target_type,
                field_id,
            } => {
                meta.deps.insert(*field_id);
                if *target_type != context_type
                    && schema.subtree_types(context_type).contains(target_type)
                {
                    add_collection_lineage_deps(
                        schema,
                        *target_type,
                        Some(context_type),
                        &mut meta.deps,
                    );
                }
            }
            FieldRef::Collection(coll_fid) => {
                meta.deps.insert(*coll_fid);
            }
            FieldRef::UnresolvedRef => {}
        },
        CompiledExpr::All {
            target_type,
            field_id,
        } => {
            meta.deps.insert(*field_id);
            meta.all_blocks.insert(*target_type);
            add_collection_lineage_deps(schema, *target_type, None, &mut meta.deps);
        }
        CompiledExpr::AllCrossSheet {
            sheet_id,
            target_type,
            field_id,
        } => {
            meta.cross_sheet_deps
                .insert((*sheet_id, *target_type, *field_id));
        }
        CompiledExpr::SameParent {
            target_type,
            field_id,
        } => {
            meta.deps.insert(*field_id);
            meta.same_parent_blocks.insert(*target_type);
            let stop_at = if *target_type == context_type {
                schema.parent_of_type(context_type).map(|(p, _)| p)
            } else {
                schema.lowest_common_ancestor_type(context_type, *target_type)
            };
            add_collection_lineage_deps(schema, *target_type, stop_at, &mut meta.deps);
        }
        CompiledExpr::Unary { expr, .. } | CompiledExpr::Percent(expr) => {
            walk_expr(expr, context_type, schema, meta);
        }
        CompiledExpr::Binary { left, right, .. } => {
            walk_expr(left, context_type, schema, meta);
            walk_expr(right, context_type, schema, meta);
        }
        CompiledExpr::Call { func, args } => {
            let fm = func_meta(*func);
            meta.uses_visible_scope |= fm.uses_visible_scope;
            meta.uses_sibling_position |= fm.uses_sibling_position;
            meta.uses_sibling_count |= *func == crate::catalog::FuncId::Siblings;
            meta.is_volatile |= fm.is_volatile;
            if *func == crate::catalog::FuncId::RunningSum {
                meta.uses_sibling_position = true;
                // Depende da ordem física dos irmãos do mesmo tipo.
                if let Some(td) = schema.type_def(context_type) {
                    for f in td.scalar_fields() {
                        let _ = f;
                    }
                }
            }
            for a in args {
                walk_expr(a, context_type, schema, meta);
            }
        }
    }
}
