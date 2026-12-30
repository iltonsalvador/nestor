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

//! Compilação localizada → canônica, tradução canônica → exibição, inferência de tipo/formato,
//! colorização de referências (F22) e contexto de autocompletar/assinatura (F21/F42).
//!
//! Fórmulas são salvas no `.eda` em forma canônica baseada em UUIDs para permanecerem
//! imunes a renomeações de colunas/blocos e troca de idioma entre `PT-BR` e `EN`
//! (`docs/07-formulas.md`).

use crate::ast::{
    BinaryOp, CompiledExpr, FieldRef, FormulaLocale, ParsedExprKind, ParsedLiteral, ParsedNode,
    Span, UnaryOp,
};
use crate::catalog::{func_meta, lookup_func_by_name, FuncId, FuncMeta, FUNCTION_CATALOG};
use crate::dag::{analyze_expr, DependencyGraph, WorkbookDependencyGraph};
use crate::error::FormulaError;
use crate::lexer::{tokenize, TokenKind};
use crate::parser::parse_formula;
use nestor_core::{
    CrossSheetDep, FieldId, Format, NumberFormat, ScalarKind, Schema, SheetId, TypeId,
};
use nestor_i18n::{fmt1, fmt2, fmt4};
use std::collections::HashSet;

/// Referência leve a uma aba (id, nome atual e schema) para compilação e tradução de
/// fórmulas entre abas (`T37`, `T38`).
#[derive(Clone, Debug)]
pub struct SheetSchemaRef<'a> {
    pub id: SheetId,
    pub name: &'a str,
    pub schema: &'a Schema,
}

/// Contexto multi-abas leve usado na compilação, tradução e validação de ciclos (`T37`–`T40`).
#[derive(Clone, Debug, Default)]
pub struct WorkbookFormulaContext<'a> {
    pub active_sheet_id: Option<SheetId>,
    pub sheets: Vec<SheetSchemaRef<'a>>,
}

impl<'a> WorkbookFormulaContext<'a> {
    #[must_use]
    pub fn sheet_by_id(&self, id: SheetId) -> Option<&SheetSchemaRef<'a>> {
        self.sheets.iter().find(|s| s.id == id)
    }

    #[must_use]
    pub fn sheet_by_name(&self, name: &str) -> Option<&SheetSchemaRef<'a>> {
        let norm = name.trim().to_lowercase();
        self.sheets
            .iter()
            .find(|s| s.name.trim().to_lowercase() == norm)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FormulaCompileError {
    pub span: Span,
    pub message: String,
    pub code: Option<FormulaError>,
}

#[derive(Clone, Debug)]
pub struct CompiledFormula {
    pub canonical: String,
    pub expr: CompiledExpr,
    pub deps: HashSet<FieldId>,
    pub cross_sheet_deps: Vec<CrossSheetDep>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HighlightedRef {
    pub span: Span,
    pub field_id: Option<FieldId>,
    pub target_type: TypeId,
    pub color_index: usize,
}

#[derive(Clone, Debug)]
pub enum CompletionItemKind {
    Function(&'static FuncMeta),
    SameRowField {
        field_id: FieldId,
        name: String,
        insert_text: String,
    },
    ScopedField {
        type_id: TypeId,
        field_id: FieldId,
        label: String,
        insert_text: String,
    },
    Collection {
        field_id: FieldId,
        name: String,
        insert_text: String,
    },
}

#[derive(Clone, Debug)]
pub struct CompletionContext {
    pub active_func: Option<(&'static FuncMeta, usize)>,
    pub cursor_func: Option<&'static FuncMeta>,
    pub replace_span: Span,
    pub items: Vec<CompletionItemKind>,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum BlockRelation {
    Same,
    Descendant,
    Ancestor,
    Unrelated,
}

/// Determina a relação hierárquica de `target_type` em relação a `context_type` na árvore estrita.
///
/// Usado para aplicar a regra F08: colunas do mesmo bloco, ancestrais ou descendentes
/// podem ser referenciadas diretamente; blocos não relacionados exigem `TUDO(...)` ou `TUDO.PAI(...)`.
#[must_use]
pub fn block_relation(schema: &Schema, context_type: TypeId, target_type: TypeId) -> BlockRelation {
    if context_type == target_type {
        return BlockRelation::Same;
    }
    // Descendente?
    let sub = schema.subtree_types(context_type);
    if sub.contains(&target_type) {
        return BlockRelation::Descendant;
    }
    // Ancestral?
    let mut cur = context_type;
    let mut guard = 0usize;
    while let Some((parent_tid, _)) = schema.parent_of_type(cur) {
        if parent_tid == target_type {
            return BlockRelation::Ancestor;
        }
        cur = parent_tid;
        guard += 1;
        if guard > 64 {
            break;
        }
    }
    BlockRelation::Unrelated
}

/// Compila fórmula digitada pelo usuário (`=…`), validando sintaxe, referências, F08 e `#CICLO!`.
pub fn compile_user_formula(
    raw: &str,
    context_type: TypeId,
    target_field: Option<FieldId>,
    schema: &Schema,
    dag: &DependencyGraph,
    locale: FormulaLocale,
) -> Result<CompiledFormula, FormulaCompileError> {
    let parsed = parse_formula(raw, locale).map_err(|e| FormulaCompileError {
        span: e.span,
        message: e.message,
        code: None,
    })?;
    let expr = compile_user_node(&parsed, context_type, schema, None, locale, false)?;
    let meta = analyze_expr(&expr, context_type, schema);

    if let Some(fid) = target_field {
        if dag.would_cycle(fid, &meta.deps) {
            return Err(FormulaCompileError {
                span: Span::new(0, raw.len()),
                message: locale
                    .i18n_locale()
                    .strings()
                    .formulas
                    .compile
                    .circular_reference
                    .clone(),
                code: Some(FormulaError::Cycle),
            });
        }
    }

    let canonical =
        format_compiled_in_workbook(&expr, context_type, schema, None, FormulaLocale::Canonical);
    Ok(CompiledFormula {
        canonical,
        expr,
        deps: meta.deps,
        cross_sheet_deps: Vec::new(),
    })
}

/// Compila fórmula digitada pelo usuário em um workbook multi-abas (`T37`, `T38`, `T40`),
/// resolvendo `TUDO(Aba!Bloco[Col])` para `@X(sheet_uuid, type_uuid, field_uuid)` e
/// detectando ciclos de 1, 2 ou N abas via [`WorkbookDependencyGraph`].
pub fn compile_user_formula_in_workbook(
    raw: &str,
    active_sheet_id: SheetId,
    context_type: TypeId,
    target_field: Option<FieldId>,
    wb_ctx: &WorkbookFormulaContext<'_>,
    wb_dag: &WorkbookDependencyGraph,
    locale: FormulaLocale,
) -> Result<CompiledFormula, FormulaCompileError> {
    let schema = wb_ctx
        .sheet_by_id(active_sheet_id)
        .map(|s| s.schema)
        .ok_or_else(|| FormulaCompileError {
            span: Span::new(0, raw.len()),
            message: locale
                .i18n_locale()
                .strings()
                .formulas
                .compile
                .block_not_found
                .clone(),
            code: Some(FormulaError::Ref),
        })?;
    let parsed = parse_formula(raw, locale).map_err(|e| FormulaCompileError {
        span: e.span,
        message: e.message,
        code: None,
    })?;
    let expr = compile_user_node(&parsed, context_type, schema, Some(wb_ctx), locale, false)?;
    let meta = analyze_expr(&expr, context_type, schema);

    if let Some(fid) = target_field {
        let mut all_deps: HashSet<(SheetId, FieldId)> =
            meta.deps.iter().map(|&d| (active_sheet_id, d)).collect();
        for &(src_sid, _, src_fid) in &meta.cross_sheet_deps {
            all_deps.insert((src_sid, src_fid));
        }
        if wb_dag.would_cycle((active_sheet_id, fid), &all_deps) {
            return Err(FormulaCompileError {
                span: Span::new(0, raw.len()),
                message: locale
                    .i18n_locale()
                    .strings()
                    .formulas
                    .compile
                    .circular_reference
                    .clone(),
                code: Some(FormulaError::Cycle),
            });
        }
    }

    let canonical = format_compiled_in_workbook(
        &expr,
        context_type,
        schema,
        Some(wb_ctx),
        FormulaLocale::Canonical,
    );
    let cross_sheet_deps = target_field
        .map(|tfid| {
            meta.cross_sheet_deps
                .iter()
                .map(
                    |&(source_sheet_id, source_type_id, source_field_id)| CrossSheetDep {
                        target_sheet_id: active_sheet_id,
                        target_field_id: tfid,
                        source_sheet_id,
                        source_type_id,
                        source_field_id,
                    },
                )
                .collect()
        })
        .unwrap_or_default();

    Ok(CompiledFormula {
        canonical,
        expr,
        deps: meta.deps,
        cross_sheet_deps,
    })
}

/// Compila AST já parseado em modo canônico (aceitando `@F`/`@B`/`@C`/`@X` mesmo para IDs excluídos).
pub fn compile_parsed_expr(
    node: &ParsedNode,
    context_type: TypeId,
    schema: &Schema,
) -> Result<CompiledExpr, FormulaCompileError> {
    compile_user_node(
        node,
        context_type,
        schema,
        None,
        FormulaLocale::Canonical,
        true,
    )
}

/// Compila AST já parseado em modo canônico com contexto multi-abas (`T38`).
pub fn compile_parsed_expr_in_workbook(
    node: &ParsedNode,
    context_type: TypeId,
    schema: &Schema,
    wb_ctx: Option<&WorkbookFormulaContext<'_>>,
) -> Result<CompiledExpr, FormulaCompileError> {
    compile_user_node(
        node,
        context_type,
        schema,
        wb_ctx,
        FormulaLocale::Canonical,
        true,
    )
}

fn compile_user_node(
    node: &ParsedNode,
    context_type: TypeId,
    schema: &Schema,
    wb_ctx: Option<&WorkbookFormulaContext<'_>>,
    locale: FormulaLocale,
    allow_unresolved_canonical: bool,
) -> Result<CompiledExpr, FormulaCompileError> {
    let i18n_loc = locale.i18n_locale();
    let cmp = &i18n_loc.strings().formulas.compile;
    match &node.kind {
        ParsedExprKind::Literal(lit) => Ok(match lit {
            ParsedLiteral::Number(d) => CompiledExpr::Number(*d),
            ParsedLiteral::Text(s) => CompiledExpr::Text(s.clone()),
            ParsedLiteral::Boolean(b) => CompiledExpr::Boolean(*b),
            ParsedLiteral::Error(e) => CompiledExpr::Error(*e),
        }),
        ParsedExprKind::CanonicalField(fid) => {
            if schema
                .type_def(context_type)
                .and_then(|td| td.field(*fid))
                .is_some_and(|f| f.is_scalar())
            {
                Ok(CompiledExpr::Ref(FieldRef::SameRow(*fid)))
            } else if allow_unresolved_canonical {
                Ok(CompiledExpr::Ref(FieldRef::UnresolvedRef))
            } else {
                Err(FormulaCompileError {
                    span: node.span,
                    message: cmp.invalid_column_ref.clone(),
                    code: Some(FormulaError::Ref),
                })
            }
        }
        ParsedExprKind::CanonicalCollection(fid) => {
            if schema
                .type_def(context_type)
                .and_then(|td| td.field(*fid))
                .is_some_and(|f| !f.is_scalar())
            {
                Ok(CompiledExpr::Ref(FieldRef::Collection(*fid)))
            } else if allow_unresolved_canonical {
                Ok(CompiledExpr::Ref(FieldRef::UnresolvedRef))
            } else {
                Err(FormulaCompileError {
                    span: node.span,
                    message: cmp.invalid_collection_ref.clone(),
                    code: Some(FormulaError::Ref),
                })
            }
        }
        ParsedExprKind::CanonicalScoped { type_id, field_id } => {
            if schema
                .type_def(*type_id)
                .and_then(|td| td.field(*field_id))
                .is_some_and(|f| f.is_scalar())
            {
                Ok(CompiledExpr::Ref(FieldRef::Scoped {
                    target_type: *type_id,
                    field_id: *field_id,
                }))
            } else if allow_unresolved_canonical {
                Ok(CompiledExpr::Ref(FieldRef::UnresolvedRef))
            } else {
                Err(FormulaCompileError {
                    span: node.span,
                    message: cmp.invalid_block_ref.clone(),
                    code: Some(FormulaError::Ref),
                })
            }
        }
        ParsedExprKind::CanonicalCrossSheet {
            sheet_id,
            type_id,
            field_id,
        } => {
            if allow_unresolved_canonical {
                if let Some(ctx) = wb_ctx {
                    if ctx
                        .sheet_by_id(*sheet_id)
                        .and_then(|s| s.schema.type_def(*type_id))
                        .and_then(|td| td.field(*field_id))
                        .is_some_and(|f| f.is_scalar())
                    {
                        Ok(CompiledExpr::AllCrossSheet {
                            sheet_id: *sheet_id,
                            target_type: *type_id,
                            field_id: *field_id,
                        })
                    } else {
                        Ok(CompiledExpr::AllCrossSheetUnresolved)
                    }
                } else {
                    Ok(CompiledExpr::AllCrossSheet {
                        sheet_id: *sheet_id,
                        target_type: *type_id,
                        field_id: *field_id,
                    })
                }
            } else {
                Err(FormulaCompileError {
                    span: node.span,
                    message: cmp.invalid_block_ref.clone(),
                    code: Some(FormulaError::Ref),
                })
            }
        }
        ParsedExprKind::CrossSheetField {
            sheet_name,
            block_path,
            column,
        } => {
            // Decisão #6 / T37: referências a outra aba exigem TUDO(Aba!Bloco[Col]) explicitamente.
            let all_name = func_meta(FuncId::All).name_for_locale(i18n_loc);
            let blk = block_path.join(" › ");
            let sh = format_block_segment(sheet_name);
            Err(FormulaCompileError {
                span: node.span,
                message: fmt4(
                    &cmp.unrelated_block_use_scope,
                    sheet_name,
                    all_name,
                    format!("{sh}!{blk}"),
                    column,
                ),
                code: Some(FormulaError::Ref),
            })
        }
        ParsedExprKind::SameRowField(col_name) => {
            let norm = col_name.trim().to_lowercase();
            let found = schema
                .type_def(context_type)
                .and_then(|td| {
                    td.scalar_fields()
                        .find(|f| f.name.trim().to_lowercase() == norm)
                })
                .map(|f| f.id);
            match found {
                Some(fid) => Ok(CompiledExpr::Ref(FieldRef::SameRow(fid))),
                None => Err(FormulaCompileError {
                    span: node.span,
                    message: fmt1(&cmp.unknown_column_in_this_block, col_name),
                    code: Some(FormulaError::Name),
                }),
            }
        }
        ParsedExprKind::ScopedField { block_path, column } => resolve_scoped_node(
            block_path,
            column,
            node.span,
            context_type,
            schema,
            locale,
            false,
        ),
        ParsedExprKind::BareIdent(name) => {
            let norm = name.trim().to_lowercase();
            if let Some(td) = schema.type_def(context_type) {
                if let Some(f) = td
                    .list_fields()
                    .find(|f| f.name.trim().to_lowercase() == norm)
                {
                    return Ok(CompiledExpr::Ref(FieldRef::Collection(f.id)));
                }
            }
            Err(FormulaCompileError {
                span: node.span,
                message: fmt1(&cmp.unknown_name, name),
                code: Some(FormulaError::Name),
            })
        }
        ParsedExprKind::Unary { op, expr } => Ok(CompiledExpr::Unary {
            op: *op,
            expr: Box::new(compile_user_node(
                expr,
                context_type,
                schema,
                wb_ctx,
                locale,
                allow_unresolved_canonical,
            )?),
        }),
        ParsedExprKind::Percent(inner) => Ok(CompiledExpr::Percent(Box::new(compile_user_node(
            inner,
            context_type,
            schema,
            wb_ctx,
            locale,
            allow_unresolved_canonical,
        )?))),
        ParsedExprKind::Group(inner) => compile_user_node(
            inner,
            context_type,
            schema,
            wb_ctx,
            locale,
            allow_unresolved_canonical,
        ),
        ParsedExprKind::Binary { op, left, right } => Ok(CompiledExpr::Binary {
            op: *op,
            left: Box::new(compile_user_node(
                left,
                context_type,
                schema,
                wb_ctx,
                locale,
                allow_unresolved_canonical,
            )?),
            right: Box::new(compile_user_node(
                right,
                context_type,
                schema,
                wb_ctx,
                locale,
                allow_unresolved_canonical,
            )?),
        }),
        ParsedExprKind::Call {
            name,
            name_span,
            args,
        } => {
            let Some(meta) = lookup_func_by_name(name) else {
                return Err(FormulaCompileError {
                    span: *name_span,
                    message: fmt1(&cmp.unknown_function, name),
                    code: Some(FormulaError::Name),
                });
            };

            let loc_fn_name = meta.name_for_locale(i18n_loc);
            if args.len() < meta.min_args {
                return Err(FormulaCompileError {
                    span: node.span,
                    message: fmt2(&cmp.func_min_args, loc_fn_name, meta.min_args),
                    code: None,
                });
            }
            if let Some(max) = meta.max_args {
                if args.len() > max {
                    return Err(FormulaCompileError {
                        span: node.span,
                        message: fmt2(&cmp.func_max_args, loc_fn_name, max),
                        code: None,
                    });
                }
            }

            if matches!(meta.id, FuncId::All | FuncId::SameParent) {
                let arg = &args[0];
                return compile_scope_wrapper_arg(
                    arg,
                    context_type,
                    schema,
                    wb_ctx,
                    locale,
                    allow_unresolved_canonical,
                    meta.id == FuncId::SameParent,
                );
            }

            let mut compiled_args = Vec::with_capacity(args.len());
            for a in args {
                compiled_args.push(compile_user_node(
                    a,
                    context_type,
                    schema,
                    wb_ctx,
                    locale,
                    allow_unresolved_canonical,
                )?);
            }
            Ok(CompiledExpr::Call {
                func: meta.id,
                args: compiled_args,
            })
        }
    }
}

fn compile_scope_wrapper_arg(
    arg: &ParsedNode,
    context_type: TypeId,
    schema: &Schema,
    wb_ctx: Option<&WorkbookFormulaContext<'_>>,
    locale: FormulaLocale,
    allow_unresolved_canonical: bool,
    is_same_parent: bool,
) -> Result<CompiledExpr, FormulaCompileError> {
    let i18n_loc = locale.i18n_locale();
    let cmp = &i18n_loc.strings().formulas.compile;
    let wrapper_id = if is_same_parent {
        FuncId::SameParent
    } else {
        FuncId::All
    };
    let fn_label = func_meta(wrapper_id).name_for_locale(i18n_loc);
    let make_ok = |target_type: TypeId, field_id: FieldId| {
        if is_same_parent {
            CompiledExpr::SameParent {
                target_type,
                field_id,
            }
        } else {
            CompiledExpr::All {
                target_type,
                field_id,
            }
        }
    };
    let make_unresolved = || {
        if is_same_parent {
            CompiledExpr::SameParentUnresolved
        } else {
            CompiledExpr::AllUnresolved
        }
    };
    let invalid_ref_err = |span: Span| FormulaCompileError {
        span,
        message: fmt1(&cmp.invalid_scope_ref, fn_label),
        code: Some(FormulaError::Ref),
    };

    match &arg.kind {
        ParsedExprKind::CanonicalCrossSheet {
            sheet_id,
            type_id,
            field_id,
        } => {
            if is_same_parent {
                return Err(invalid_ref_err(arg.span));
            }
            if let Some(ctx) = wb_ctx {
                if ctx
                    .sheet_by_id(*sheet_id)
                    .and_then(|s| s.schema.type_def(*type_id))
                    .and_then(|td| td.field(*field_id))
                    .is_some_and(|f| f.is_scalar())
                {
                    Ok(CompiledExpr::AllCrossSheet {
                        sheet_id: *sheet_id,
                        target_type: *type_id,
                        field_id: *field_id,
                    })
                } else if allow_unresolved_canonical {
                    Ok(CompiledExpr::AllCrossSheetUnresolved)
                } else {
                    Err(invalid_ref_err(arg.span))
                }
            } else {
                // Sem contexto multi-abas: preserva IDs canônicos para roundtrip/avaliação posterior.
                Ok(CompiledExpr::AllCrossSheet {
                    sheet_id: *sheet_id,
                    target_type: *type_id,
                    field_id: *field_id,
                })
            }
        }
        ParsedExprKind::CrossSheetField {
            sheet_name,
            block_path,
            column,
        } => {
            if is_same_parent {
                return Err(FormulaCompileError {
                    span: arg.span,
                    message: fmt1(&cmp.invalid_scope_ref, fn_label),
                    code: Some(FormulaError::Ref),
                });
            }
            let Some(ctx) = wb_ctx else {
                return Err(FormulaCompileError {
                    span: arg.span,
                    message: fmt1(&cmp.unknown_block, sheet_name),
                    code: Some(FormulaError::Ref),
                });
            };
            let Some(target_sheet) = ctx.sheet_by_name(sheet_name) else {
                return Err(FormulaCompileError {
                    span: arg.span,
                    message: fmt1(&cmp.unknown_block, sheet_name),
                    code: Some(FormulaError::Ref),
                });
            };
            let target_tid = resolve_block_path(
                block_path,
                target_sheet.schema.root_type,
                target_sheet.schema,
                true,
                arg.span,
                locale,
            )?;
            let col_norm = column.trim().to_lowercase();
            let Some(td) = target_sheet.schema.type_def(target_tid) else {
                return Err(FormulaCompileError {
                    span: arg.span,
                    message: cmp.block_not_found.clone(),
                    code: Some(FormulaError::Ref),
                });
            };
            let Some(field) = td
                .scalar_fields()
                .find(|f| f.name.trim().to_lowercase() == col_norm)
            else {
                return Err(FormulaCompileError {
                    span: arg.span,
                    message: fmt2(&cmp.column_not_found_in_block, column, &td.name),
                    code: Some(FormulaError::Name),
                });
            };
            if ctx.active_sheet_id == Some(target_sheet.id) {
                Ok(CompiledExpr::All {
                    target_type: target_tid,
                    field_id: field.id,
                })
            } else {
                Ok(CompiledExpr::AllCrossSheet {
                    sheet_id: target_sheet.id,
                    target_type: target_tid,
                    field_id: field.id,
                })
            }
        }
        ParsedExprKind::CanonicalScoped { type_id, field_id } => {
            if schema
                .type_def(*type_id)
                .and_then(|td| td.field(*field_id))
                .is_some_and(|f| f.is_scalar())
            {
                Ok(make_ok(*type_id, *field_id))
            } else if allow_unresolved_canonical {
                Ok(make_unresolved())
            } else {
                Err(invalid_ref_err(arg.span))
            }
        }
        ParsedExprKind::CanonicalField(fid) => {
            if schema
                .type_def(context_type)
                .and_then(|td| td.field(*fid))
                .is_some_and(|f| f.is_scalar())
            {
                Ok(make_ok(context_type, *fid))
            } else if allow_unresolved_canonical {
                Ok(make_unresolved())
            } else {
                Err(invalid_ref_err(arg.span))
            }
        }
        ParsedExprKind::ScopedField { block_path, column } => {
            let compiled = resolve_scoped_node(
                block_path,
                column,
                arg.span,
                context_type,
                schema,
                locale,
                true,
            )?;
            match compiled {
                CompiledExpr::Ref(FieldRef::Scoped {
                    target_type,
                    field_id,
                }) => Ok(make_ok(target_type, field_id)),
                _ => unreachable!(),
            }
        }
        ParsedExprKind::SameRowField(col_name) => {
            let norm = col_name.trim().to_lowercase();
            let fid = schema
                .type_def(context_type)
                .and_then(|td| {
                    td.scalar_fields()
                        .find(|f| f.name.trim().to_lowercase() == norm)
                })
                .map(|f| f.id);
            match fid {
                Some(field_id) => Ok(make_ok(context_type, field_id)),
                None => Err(FormulaCompileError {
                    span: arg.span,
                    message: fmt1(&cmp.unknown_column, col_name),
                    code: Some(FormulaError::Name),
                }),
            }
        }
        _ => Err(FormulaCompileError {
            span: arg.span,
            message: fmt1(&cmp.scope_expects_block_col, fn_label),
            code: None,
        }),
    }
}

fn resolve_scoped_node(
    block_path: &[String],
    column: &str,
    span: Span,
    context_type: TypeId,
    schema: &Schema,
    locale: FormulaLocale,
    inside_all: bool,
) -> Result<CompiledExpr, FormulaCompileError> {
    let i18n_loc = locale.i18n_locale();
    let cmp = &i18n_loc.strings().formulas.compile;
    let target_tid =
        resolve_block_path(block_path, context_type, schema, inside_all, span, locale)?;
    let col_norm = column.trim().to_lowercase();
    let Some(td) = schema.type_def(target_tid) else {
        return Err(FormulaCompileError {
            span,
            message: cmp.block_not_found.clone(),
            code: Some(FormulaError::Ref),
        });
    };
    let Some(field) = td
        .scalar_fields()
        .find(|f| f.name.trim().to_lowercase() == col_norm)
    else {
        return Err(FormulaCompileError {
            span,
            message: fmt2(&cmp.column_not_found_in_block, column, &td.name),
            code: Some(FormulaError::Name),
        });
    };

    if !inside_all {
        let rel = block_relation(schema, context_type, target_tid);
        if rel == BlockRelation::Unrelated {
            let blk_disp = minimal_unique_block_display(target_tid, schema);
            let same_parent_name = func_meta(FuncId::SameParent).name_for_locale(i18n_loc);
            return Err(FormulaCompileError {
                span,
                message: fmt4(
                    &cmp.unrelated_block_use_scope,
                    &td.name,
                    same_parent_name,
                    &blk_disp,
                    &field.name,
                ),
                code: Some(FormulaError::Ref),
            });
        }
    }

    Ok(CompiledExpr::Ref(FieldRef::Scoped {
        target_type: target_tid,
        field_id: field.id,
    }))
}

fn resolve_block_path(
    block_path: &[String],
    context_type: TypeId,
    schema: &Schema,
    inside_all: bool,
    span: Span,
    locale: FormulaLocale,
) -> Result<TypeId, FormulaCompileError> {
    let cmp = &locale.i18n_locale().strings().formulas.compile;
    // Suporta também `Pai.Filho[Col]` caso digitado com ponto em bloco simples.
    let expanded: Vec<String> = if block_path.len() == 1 && block_path[0].contains('.') {
        let exact_exists = schema
            .types
            .values()
            .any(|td| td.name.trim().eq_ignore_ascii_case(block_path[0].trim()));
        if exact_exists {
            vec![block_path[0].clone()]
        } else {
            block_path[0]
                .split('.')
                .map(|s| s.trim().to_string())
                .collect()
        }
    } else {
        block_path.to_vec()
    };

    let norm_segs: Vec<String> = expanded.iter().map(|s| s.trim().to_lowercase()).collect();
    let mut matches: Vec<(TypeId, BlockRelation)> = Vec::new();
    for (tid, _) in schema.preorder_types() {
        let full_path: Vec<String> = schema
            .block_path(tid)
            .into_iter()
            .map(|s| s.trim().to_lowercase())
            .collect();
        if full_path.len() >= norm_segs.len()
            && full_path[full_path.len() - norm_segs.len()..] == norm_segs[..]
        {
            matches.push((tid, block_relation(schema, context_type, tid)));
        }
    }

    if matches.is_empty() {
        let joined = expanded.join(" › ");
        return Err(FormulaCompileError {
            span,
            message: fmt1(&cmp.unknown_block, joined),
            code: Some(FormulaError::Name),
        });
    }

    if matches.len() == 1 {
        return Ok(matches[0].0);
    }

    // Se houver colisão de nomes entre ramos, prioriza ancestral/descendente quando não está em TUDO(...).
    if !inside_all {
        let related: Vec<TypeId> = matches
            .iter()
            .filter(|(_, r)| *r != BlockRelation::Unrelated)
            .map(|(tid, _)| *tid)
            .collect();
        if related.len() == 1 {
            return Ok(related[0]);
        }
    }

    let joined = expanded.join(" › ");
    Err(FormulaCompileError {
        span,
        message: fmt1(&cmp.ambiguous_block, joined),
        code: Some(FormulaError::Name),
    })
}

/// Converte uma fórmula canônica armazenada no `.eda` para exibição localizada (`PT-BR`..`ZH-CN`).
#[must_use]
pub fn canonical_to_display(
    canonical: &str,
    context_type: TypeId,
    schema: &Schema,
    locale: FormulaLocale,
) -> String {
    canonical_to_display_in_workbook(canonical, context_type, schema, None, locale)
}

/// Converte fórmula canônica (incluindo `@X(sheet, type, field)`) para exibição localizada
/// usando os nomes vivos das abas, blocos e colunas (`T38`).
#[must_use]
pub fn canonical_to_display_in_workbook(
    canonical: &str,
    context_type: TypeId,
    schema: &Schema,
    wb_ctx: Option<&WorkbookFormulaContext<'_>>,
    locale: FormulaLocale,
) -> String {
    let Ok(parsed) = parse_formula(canonical, FormulaLocale::Canonical) else {
        return canonical.to_string();
    };
    let Ok(expr) = compile_parsed_expr_in_workbook(&parsed, context_type, schema, wb_ctx) else {
        return canonical.to_string();
    };
    format_compiled_in_workbook(&expr, context_type, schema, wb_ctx, locale)
}

#[must_use]
pub fn format_compiled(
    expr: &CompiledExpr,
    context_type: TypeId,
    schema: &Schema,
    locale: FormulaLocale,
) -> String {
    format_compiled_in_workbook(expr, context_type, schema, None, locale)
}

#[must_use]
pub fn format_compiled_in_workbook(
    expr: &CompiledExpr,
    context_type: TypeId,
    schema: &Schema,
    wb_ctx: Option<&WorkbookFormulaContext<'_>>,
    locale: FormulaLocale,
) -> String {
    format!(
        "={}",
        format_inner(expr, context_type, schema, wb_ctx, locale, 0)
    )
}

fn precedence(expr: &CompiledExpr) -> u8 {
    match expr {
        CompiledExpr::Binary { op, .. } => match op {
            BinaryOp::Eq
            | BinaryOp::Ne
            | BinaryOp::Lt
            | BinaryOp::Le
            | BinaryOp::Gt
            | BinaryOp::Ge => 1,
            BinaryOp::Concat => 2,
            BinaryOp::Add | BinaryOp::Sub => 3,
            BinaryOp::Mul | BinaryOp::Div => 4,
            BinaryOp::Pow => 6,
        },
        CompiledExpr::Unary { .. } => 5,
        CompiledExpr::Percent(_) => 7,
        _ => 8,
    }
}

fn format_inner(
    expr: &CompiledExpr,
    context_type: TypeId,
    schema: &Schema,
    wb_ctx: Option<&WorkbookFormulaContext<'_>>,
    locale: FormulaLocale,
    parent_prec: u8,
) -> String {
    let i18n_loc = locale.i18n_locale();
    let fn_name_for = |fm: &'static FuncMeta| -> &'static str {
        if locale == FormulaLocale::Canonical {
            fm.canonical
        } else {
            fm.name_for_locale(i18n_loc)
        }
    };
    let prec = precedence(expr);
    let body = match expr {
        CompiledExpr::Number(d) => {
            let s = d.to_string_canonical();
            if locale.uses_decimal_comma() {
                s.replace('.', ",")
            } else {
                s
            }
        }
        CompiledExpr::Text(s) => format!("\"{}\"", s.replace('"', "\"\"")),
        CompiledExpr::Boolean(b) => {
            let kw = &i18n_loc.strings().formulas.keywords;
            if *b {
                kw.bool_true.clone()
            } else {
                kw.bool_false.clone()
            }
        }
        CompiledExpr::Error(e) => e.code_for_locale(i18n_loc).to_string(),
        CompiledExpr::Ref(r) => format_field_ref(r, context_type, schema, locale),
        CompiledExpr::All {
            target_type,
            field_id,
        } => {
            let fn_name = fn_name_for(func_meta(FuncId::All));
            let inner = format_field_ref(
                &FieldRef::Scoped {
                    target_type: *target_type,
                    field_id: *field_id,
                },
                context_type,
                schema,
                locale,
            );
            format!("{fn_name}({inner})")
        }
        CompiledExpr::AllUnresolved | CompiledExpr::AllCrossSheetUnresolved => {
            let fn_name = fn_name_for(func_meta(FuncId::All));
            let ref_err = FormulaError::Ref.code_for_locale(i18n_loc);
            format!("{fn_name}({ref_err})")
        }
        CompiledExpr::AllCrossSheet {
            sheet_id,
            target_type,
            field_id,
        } => {
            let fn_name = fn_name_for(func_meta(FuncId::All));
            if locale == FormulaLocale::Canonical {
                format!(
                    "{fn_name}(@X({}, {}, {}))",
                    sheet_id.0, target_type.0, field_id.0
                )
            } else {
                let ref_err = FormulaError::Ref.code_for_locale(i18n_loc);
                if let Some(sheet) = wb_ctx.and_then(|c| c.sheet_by_id(*sheet_id)) {
                    if let Some(f) = sheet
                        .schema
                        .type_def(*target_type)
                        .and_then(|td| td.field(*field_id))
                    {
                        let sh = format_block_segment(sheet.name);
                        let blk = minimal_unique_block_display(*target_type, sheet.schema);
                        format!("{fn_name}({sh}!{blk}[{}])", f.name)
                    } else {
                        format!("{fn_name}({ref_err})")
                    }
                } else {
                    format!("{fn_name}({ref_err})")
                }
            }
        }
        CompiledExpr::SameParent {
            target_type,
            field_id,
        } => {
            let fn_name = fn_name_for(func_meta(FuncId::SameParent));
            let inner = format_field_ref(
                &FieldRef::Scoped {
                    target_type: *target_type,
                    field_id: *field_id,
                },
                context_type,
                schema,
                locale,
            );
            format!("{fn_name}({inner})")
        }
        CompiledExpr::SameParentUnresolved => {
            let fn_name = fn_name_for(func_meta(FuncId::SameParent));
            let ref_err = FormulaError::Ref.code_for_locale(i18n_loc);
            format!("{fn_name}({ref_err})")
        }
        CompiledExpr::Unary { op, expr } => {
            let sym = match op {
                UnaryOp::Plus => "+",
                UnaryOp::Minus => "-",
            };
            format!(
                "{sym}{}",
                format_inner(expr, context_type, schema, wb_ctx, locale, prec)
            )
        }
        CompiledExpr::Percent(inner) => {
            format!(
                "{}%",
                format_inner(inner, context_type, schema, wb_ctx, locale, prec)
            )
        }
        CompiledExpr::Binary { op, left, right } => {
            let sym = match op {
                BinaryOp::Add => "+",
                BinaryOp::Sub => "-",
                BinaryOp::Mul => "*",
                BinaryOp::Div => "/",
                BinaryOp::Pow => "^",
                BinaryOp::Concat => "&",
                BinaryOp::Eq => "=",
                BinaryOp::Ne => "<>",
                BinaryOp::Lt => "<",
                BinaryOp::Le => "<=",
                BinaryOp::Gt => ">",
                BinaryOp::Ge => ">=",
            };
            let l = format_inner(left, context_type, schema, wb_ctx, locale, prec);
            let r_prec = if matches!(op, BinaryOp::Sub | BinaryOp::Div | BinaryOp::Pow) {
                prec + 1
            } else {
                prec
            };
            let r = format_inner(right, context_type, schema, wb_ctx, locale, r_prec);
            if *op == BinaryOp::Pow {
                format!("{l}^{r}")
            } else {
                format!("{l} {sym} {r}")
            }
        }
        CompiledExpr::Call { func, args } => {
            let fn_name = fn_name_for(func_meta(*func));
            let sep = if locale == FormulaLocale::Canonical {
                ","
            } else if locale.uses_decimal_comma() {
                "; "
            } else {
                ", "
            };
            let formatted_args: Vec<String> = args
                .iter()
                .map(|a| format_inner(a, context_type, schema, wb_ctx, locale, 0))
                .collect();
            format!("{fn_name}({})", formatted_args.join(sep))
        }
    };
    if prec < parent_prec {
        format!("({body})")
    } else {
        body
    }
}

fn format_field_ref(
    r: &FieldRef,
    _context_type: TypeId,
    schema: &Schema,
    locale: FormulaLocale,
) -> String {
    let ref_err = FormulaError::Ref.code_for_locale(locale.i18n_locale());
    match r {
        FieldRef::UnresolvedRef => ref_err.to_string(),
        FieldRef::SameRow(fid) => {
            if locale == FormulaLocale::Canonical {
                format!("@F({})", fid.0)
            } else if let Some((_, f)) = schema.find_field(*fid) {
                format!("[{}]", f.name)
            } else {
                ref_err.to_string()
            }
        }
        FieldRef::Collection(fid) => {
            if locale == FormulaLocale::Canonical {
                format!("@C({})", fid.0)
            } else if let Some((_, f)) = schema.find_field(*fid) {
                format_block_segment(&f.name)
            } else {
                ref_err.to_string()
            }
        }
        FieldRef::Scoped {
            target_type,
            field_id,
        } => {
            if locale == FormulaLocale::Canonical {
                format!("@B({}, {})", target_type.0, field_id.0)
            } else {
                let Some(td) = schema.type_def(*target_type) else {
                    return ref_err.to_string();
                };
                let Some(f) = td.field(*field_id) else {
                    return ref_err.to_string();
                };
                let block_str = minimal_unique_block_display(*target_type, schema);
                format!("{block_str}[{}]", f.name)
            }
        }
    }
}

/// Qualifica um bloco pelo nome simples quando único, ou pelo caminho mínimo único (`Pedido › Itens`) se houver homônimo (F10).
#[must_use]
pub fn minimal_unique_block_display(target_type: TypeId, schema: &Schema) -> String {
    let full = schema.block_path(target_type);
    if full.is_empty() {
        return FormulaError::Ref.code(true).to_string();
    }
    let all_paths: Vec<(TypeId, Vec<String>)> = schema
        .preorder_types()
        .into_iter()
        .map(|(tid, _)| {
            (
                tid,
                schema
                    .block_path(tid)
                    .into_iter()
                    .map(|s| s.trim().to_lowercase())
                    .collect(),
            )
        })
        .collect();

    for suffix_len in 1..=full.len() {
        let tail_norm: Vec<String> = full[full.len() - suffix_len..]
            .iter()
            .map(|s| s.trim().to_lowercase())
            .collect();
        let count = all_paths
            .iter()
            .filter(|(_, p)| p.len() >= suffix_len && p[p.len() - suffix_len..] == tail_norm[..])
            .count();
        if count <= 1 {
            return full[full.len() - suffix_len..]
                .iter()
                .map(|s| format_block_segment(s))
                .collect::<Vec<_>>()
                .join(" › ");
        }
    }

    full.iter()
        .map(|s| format_block_segment(s))
        .collect::<Vec<_>>()
        .join(" › ")
}

fn format_block_segment(name: &str) -> String {
    let simple = !name.is_empty()
        && name.chars().enumerate().all(|(i, c)| {
            if i == 0 {
                c.is_alphabetic() || c == '_'
            } else {
                c.is_alphanumeric() || c == '_'
            }
        });
    if simple {
        name.to_string()
    } else {
        format!("'{}'", name.replace('\'', "''"))
    }
}

/// Gera referência contextual para inserção ao clicar em um cabeçalho de coluna durante edição (F22).
#[must_use]
pub fn format_click_reference(
    context_type: TypeId,
    clicked_type: TypeId,
    clicked_field: FieldId,
    schema: &Schema,
    locale: FormulaLocale,
) -> Option<String> {
    let td = schema.type_def(clicked_type)?;
    let f = td.field(clicked_field)?;
    if !f.is_scalar() {
        return None;
    }
    let rel = block_relation(schema, context_type, clicked_type);
    Some(match rel {
        BlockRelation::Same => format!("[{}]", f.name),
        BlockRelation::Ancestor | BlockRelation::Descendant => {
            let blk = minimal_unique_block_display(clicked_type, schema);
            format!("{blk}[{}]", f.name)
        }
        BlockRelation::Unrelated => {
            let blk = minimal_unique_block_display(clicked_type, schema);
            let fm = func_meta(FuncId::SameParent);
            let fn_name = if locale == FormulaLocale::Canonical {
                fm.canonical
            } else {
                fm.name_for_locale(locale.i18n_locale())
            };
            format!("{fn_name}({blk}[{}])", f.name)
        }
    })
}

/// Gera referência entre abas (`TUDO(Aba!Bloco[Col])`) ao clicar em uma coluna de outra aba
/// durante edição de fórmula (`T43`).
#[must_use]
pub fn format_cross_sheet_click_reference(
    sheet_name: &str,
    clicked_type: TypeId,
    clicked_field: FieldId,
    target_schema: &Schema,
    locale: FormulaLocale,
) -> Option<String> {
    let td = target_schema.type_def(clicked_type)?;
    let f = td.field(clicked_field)?;
    if !f.is_scalar() {
        return None;
    }
    let sh = format_block_segment(sheet_name);
    let blk = minimal_unique_block_display(clicked_type, target_schema);
    let fm = func_meta(FuncId::All);
    let fn_name = if locale == FormulaLocale::Canonical {
        fm.canonical
    } else {
        fm.name_for_locale(locale.i18n_locale())
    };
    Some(format!("{fn_name}({sh}!{blk}[{}])", f.name))
}

/// Atualiza o campo `formula` de todas as colunas caso uma operação de schema renomeou não quebre IDs,
/// e também ajuda a construir referência para ajuste em duplicação de coluna (F38).
#[must_use]
pub fn remap_formula_field_id(
    canonical: &str,
    context_type: TypeId,
    old_field: FieldId,
    new_field: FieldId,
    schema: &Schema,
) -> String {
    let Ok(parsed) = parse_formula(canonical, FormulaLocale::Canonical) else {
        return canonical.to_string();
    };
    let Ok(mut expr) = compile_parsed_expr(&parsed, context_type, schema) else {
        return canonical.to_string();
    };
    remap_expr(&mut expr, old_field, new_field);
    format_compiled(&expr, context_type, schema, FormulaLocale::Canonical)
}

fn remap_expr(expr: &mut CompiledExpr, old_fid: FieldId, new_fid: FieldId) {
    match expr {
        CompiledExpr::Ref(FieldRef::SameRow(fid)) if *fid == old_fid => *fid = new_fid,
        CompiledExpr::Ref(FieldRef::Scoped { field_id, .. }) if *field_id == old_fid => {
            *field_id = new_fid;
        }
        CompiledExpr::All { field_id, .. } | CompiledExpr::SameParent { field_id, .. }
            if *field_id == old_fid =>
        {
            *field_id = new_fid;
        }
        CompiledExpr::Unary { expr, .. } | CompiledExpr::Percent(expr) => {
            remap_expr(expr, old_fid, new_fid);
        }
        CompiledExpr::Binary { left, right, .. } => {
            remap_expr(left, old_fid, new_fid);
            remap_expr(right, old_fid, new_fid);
        }
        CompiledExpr::Call { args, .. } => {
            for a in args {
                remap_expr(a, old_fid, new_fid);
            }
        }
        _ => {}
    }
}

/// Infere `ScalarKind` e sugestão de `Format` inicial para uma coluna recém-calculada (F36).
#[must_use]
pub fn infer_formula_kind_and_format(
    expr: &CompiledExpr,
    _context_type: TypeId,
    schema: &Schema,
) -> (ScalarKind, Option<Format>) {
    match expr {
        CompiledExpr::Number(_) | CompiledExpr::Percent(_) | CompiledExpr::Unary { .. } => {
            (ScalarKind::Number, None)
        }
        CompiledExpr::Text(_) => (ScalarKind::Text, None),
        CompiledExpr::Boolean(_) => (ScalarKind::Boolean, None),
        CompiledExpr::Error(_)
        | CompiledExpr::AllUnresolved
        | CompiledExpr::AllCrossSheetUnresolved
        | CompiledExpr::SameParentUnresolved => (ScalarKind::Text, None),
        CompiledExpr::Ref(r) => match r {
            FieldRef::SameRow(fid) | FieldRef::Scoped { field_id: fid, .. } => {
                if let Some((_, f)) = schema.find_field(*fid) {
                    (
                        f.scalar_kind().unwrap_or(ScalarKind::Text),
                        Some(f.format.clone()),
                    )
                } else {
                    (ScalarKind::Text, None)
                }
            }
            FieldRef::Collection(_) | FieldRef::UnresolvedRef => (ScalarKind::Number, None),
        },
        CompiledExpr::All { field_id, .. } | CompiledExpr::SameParent { field_id, .. } => {
            if let Some((_, f)) = schema.find_field(*field_id) {
                (
                    f.scalar_kind().unwrap_or(ScalarKind::Text),
                    Some(f.format.clone()),
                )
            } else {
                (ScalarKind::Text, None)
            }
        }
        CompiledExpr::AllCrossSheet { .. } => (ScalarKind::Number, None),
        CompiledExpr::Binary { op, left, right } => match op {
            BinaryOp::Eq
            | BinaryOp::Ne
            | BinaryOp::Lt
            | BinaryOp::Le
            | BinaryOp::Gt
            | BinaryOp::Ge => (ScalarKind::Boolean, None),
            BinaryOp::Concat => (ScalarKind::Text, None),
            BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div | BinaryOp::Pow => {
                let (lk, lf) = infer_formula_kind_and_format(left, _context_type, schema);
                let (rk, rf) = infer_formula_kind_and_format(right, _context_type, schema);
                if matches!(op, BinaryOp::Add | BinaryOp::Sub)
                    && (lk == ScalarKind::Date || rk == ScalarKind::Date)
                {
                    if lk == ScalarKind::Date && rk == ScalarKind::Date {
                        return (ScalarKind::Number, None);
                    }
                    return (ScalarKind::Date, lf.or(rf));
                }
                let currency = [lf, rf]
                    .into_iter()
                    .flatten()
                    .find(|fmt| matches!(fmt.number_format, Some(NumberFormat::Currency { .. })));
                (ScalarKind::Number, currency)
            }
        },
        CompiledExpr::Call { func, args } => match func {
            FuncId::Sum
            | FuncId::SumVisible
            | FuncId::Average
            | FuncId::AverageVisible
            | FuncId::Min
            | FuncId::MinVisible
            | FuncId::Max
            | FuncId::MaxVisible
            | FuncId::SumIf
            | FuncId::SumIfs
            | FuncId::AverageIf
            | FuncId::AverageIfs
            | FuncId::MaxIfs
            | FuncId::MinIfs
            | FuncId::Median
            | FuncId::Mode
            | FuncId::Stdev
            | FuncId::Percentile
            | FuncId::RunningSum => {
                let fmt = args
                    .first()
                    .and_then(|a| infer_formula_kind_and_format(a, _context_type, schema).1)
                    .filter(|f| matches!(f.number_format, Some(NumberFormat::Currency { .. })));
                (ScalarKind::Number, fmt)
            }
            FuncId::Count
            | FuncId::CountVisible
            | FuncId::CountNum
            | FuncId::CountNumVisible
            | FuncId::Distinct
            | FuncId::DistinctVisible
            | FuncId::CountIf
            | FuncId::CountIfs
            | FuncId::Len
            | FuncId::Year
            | FuncId::Month
            | FuncId::Day
            | FuncId::Hour
            | FuncId::Minute
            | FuncId::Second
            | FuncId::Days
            | FuncId::Round
            | FuncId::RoundUp
            | FuncId::RoundDown
            | FuncId::Abs
            | FuncId::Mod
            | FuncId::Power
            | FuncId::Sqrt
            | FuncId::RowNum
            | FuncId::Siblings => (ScalarKind::Number, None),
            FuncId::And | FuncId::Or | FuncId::Not | FuncId::IsBlank => (ScalarKind::Boolean, None),
            FuncId::Today | FuncId::Now | FuncId::Date | FuncId::Edate => (ScalarKind::Date, None),
            FuncId::Concat
            | FuncId::Left
            | FuncId::Right
            | FuncId::Mid
            | FuncId::Upper
            | FuncId::Lower
            | FuncId::Trim
            | FuncId::Text => (ScalarKind::Text, None),
            FuncId::If => args
                .get(1)
                .map(|a| infer_formula_kind_and_format(a, _context_type, schema))
                .unwrap_or((ScalarKind::Text, None)),
            FuncId::IfError => args
                .first()
                .map(|a| infer_formula_kind_and_format(a, _context_type, schema))
                .unwrap_or((ScalarKind::Text, None)),
            FuncId::Lookup => args
                .get(2)
                .map(|a| infer_formula_kind_and_format(a, _context_type, schema))
                .unwrap_or((ScalarKind::Text, None)),
            FuncId::Filter | FuncId::All | FuncId::SameParent => args
                .first()
                .map(|a| infer_formula_kind_and_format(a, _context_type, schema))
                .unwrap_or((ScalarKind::Text, None)),
        },
    }
}

/// Extrai todas as referências e spans da fórmula digitada para colorização na barra e na grade (F22).
#[must_use]
pub fn extract_formula_references(
    raw: &str,
    context_type: TypeId,
    schema: &Schema,
    locale: FormulaLocale,
) -> Vec<HighlightedRef> {
    let mut refs = Vec::new();
    let Ok(tokens) = tokenize(raw, locale) else {
        return refs;
    };
    let mut color_map: Vec<(Option<FieldId>, TypeId, usize)> = Vec::new();
    let mut alloc_color = |fid: Option<FieldId>, tid: TypeId| -> usize {
        if let Some((_, _, idx)) = color_map.iter().find(|(f, t, _)| *f == fid && *t == tid) {
            *idx
        } else {
            let idx = color_map.len() % 6;
            color_map.push((fid, tid, idx));
            idx
        }
    };

    let mut i = 0usize;
    while i < tokens.len() {
        match &tokens[i].kind {
            TokenKind::BracketRef(col) => {
                let col_low = col.trim().to_lowercase();
                let fid = schema.type_def(context_type).and_then(|td| {
                    td.scalar_fields()
                        .find(|f| f.name.trim().to_lowercase() == col_low)
                        .map(|f| f.id)
                });
                let cidx = alloc_color(fid, context_type);
                refs.push(HighlightedRef {
                    span: tokens[i].span,
                    field_id: fid,
                    target_type: context_type,
                    color_index: cidx,
                });
                i += 1;
            }
            TokenKind::Ident(_) | TokenKind::QuotedBlock(_) => {
                let start = tokens[i].span.start;
                let mut segs = Vec::new();
                match &tokens[i].kind {
                    TokenKind::Ident(s) | TokenKind::QuotedBlock(s) => segs.push(s.clone()),
                    _ => {}
                }
                let mut j = i + 1;
                let mut valid_chain = true;
                while j < tokens.len() && tokens[j].kind == TokenKind::PathSep {
                    j += 1;
                    if j < tokens.len() {
                        match &tokens[j].kind {
                            TokenKind::Ident(s) | TokenKind::QuotedBlock(s) => {
                                segs.push(s.clone());
                                j += 1;
                            }
                            _ => {
                                valid_chain = false;
                                break;
                            }
                        }
                    } else {
                        valid_chain = false;
                        break;
                    }
                }
                if valid_chain && j < tokens.len() {
                    if let TokenKind::BracketRef(col) = &tokens[j].kind {
                        let span = Span::new(start, tokens[j].span.end);
                        if let Ok(tid) = resolve_block_path(
                            &segs,
                            context_type,
                            schema,
                            true,
                            span,
                            FormulaLocale::PtBr,
                        ) {
                            let col_low = col.trim().to_lowercase();
                            let fid = schema.type_def(tid).and_then(|td| {
                                td.scalar_fields()
                                    .find(|f| f.name.trim().to_lowercase() == col_low)
                                    .map(|f| f.id)
                            });
                            let cidx = alloc_color(fid, tid);
                            refs.push(HighlightedRef {
                                span,
                                field_id: fid,
                                target_type: tid,
                                color_index: cidx,
                            });
                        }
                        i = j + 1;
                        continue;
                    }
                }
                i += 1;
            }
            _ => {
                i += 1;
            }
        }
    }
    refs
}

/// Calcula sugestões de autocompletar e assinatura ativa no cursor (F21 / F42).
#[must_use]
pub fn completion_context(
    raw: &str,
    cursor_byte: usize,
    context_type: TypeId,
    schema: &Schema,
    locale: FormulaLocale,
) -> CompletionContext {
    let cursor = cursor_byte.min(raw.len());
    let prefix = &raw[..cursor];
    let i18n_loc = locale.i18n_locale();
    let sep_char = if locale.uses_decimal_comma() {
        ';'
    } else {
        ','
    };

    // Determinar função ativa (parêntese aberto mais interno) e índice do argumento.
    let active_func = find_active_func_at_cursor(prefix, sep_char);
    let cursor_func = find_func_under_cursor(raw, cursor).or(active_func.map(|(m, _)| m));

    // Identificar fragmento sendo digitado antes do cursor.
    let mut frag_start = cursor;
    let mut in_bracket = false;
    while frag_start > 0 {
        let ch = prefix[..frag_start].chars().next_back().unwrap();
        if ch == '[' {
            in_bracket = true;
            frag_start -= ch.len_utf8();
            break;
        }
        if ch.is_alphanumeric() || ch == '_' || ch == '.' {
            frag_start -= ch.len_utf8();
        } else {
            break;
        }
    }
    let frag = &prefix[frag_start..cursor];
    let norm_frag = frag.trim_start_matches('[').to_lowercase();
    let replace_span = Span::new(frag_start, cursor);
    let mut items = Vec::new();

    let inside_scope_wrapper = active_func.is_some_and(|(m, arg_idx)| {
        arg_idx == 0 && matches!(m.id, FuncId::All | FuncId::SameParent)
    });

    if in_bracket {
        if let Some(td) = schema.type_def(context_type) {
            for f in td.scalar_fields() {
                if norm_frag.is_empty() || f.name.to_lowercase().contains(&norm_frag) {
                    items.push(CompletionItemKind::SameRowField {
                        field_id: f.id,
                        name: f.name.clone(),
                        insert_text: format!("[{}]", f.name),
                    });
                }
            }
        }
    } else if !norm_frag.is_empty() || inside_scope_wrapper {
        if !norm_frag.is_empty() {
            for m in FUNCTION_CATALOG {
                let fname = m.name_for_locale(i18n_loc);
                let matched = fname.to_lowercase().starts_with(&norm_frag)
                    || m.aliases_for_locale(i18n_loc)
                        .iter()
                        .any(|a| a.to_lowercase().starts_with(&norm_frag));
                if matched {
                    items.push(CompletionItemKind::Function(m));
                }
            }
            if let Some(td) = schema.type_def(context_type) {
                for f in td.scalar_fields() {
                    if f.name.to_lowercase().contains(&norm_frag) {
                        items.push(CompletionItemKind::SameRowField {
                            field_id: f.id,
                            name: f.name.clone(),
                            insert_text: format!("[{}]", f.name),
                        });
                    }
                }
                for f in td.list_fields() {
                    if f.name.to_lowercase().contains(&norm_frag) {
                        items.push(CompletionItemKind::Collection {
                            field_id: f.id,
                            name: f.name.clone(),
                            insert_text: format_block_segment(&f.name),
                        });
                    }
                }
            }
        }
        for (tid, _) in schema.preorder_types() {
            if tid == context_type {
                continue;
            }
            let rel = block_relation(schema, context_type, tid);
            if !inside_scope_wrapper && rel == BlockRelation::Unrelated {
                continue;
            }
            let blk = minimal_unique_block_display(tid, schema);
            if let Some(td) = schema.type_def(tid) {
                for f in td.scalar_fields() {
                    let label = format!("{blk}[{}]", f.name);
                    if norm_frag.is_empty() || label.to_lowercase().contains(&norm_frag) {
                        items.push(CompletionItemKind::ScopedField {
                            type_id: tid,
                            field_id: f.id,
                            label: label.clone(),
                            insert_text: label,
                        });
                    }
                }
            }
        }
    }

    CompletionContext {
        active_func,
        cursor_func,
        replace_span,
        items,
    }
}

fn find_active_func_at_cursor(prefix: &str, sep_char: char) -> Option<(&'static FuncMeta, usize)> {
    let mut stack: Vec<(usize, usize)> = Vec::new(); // (open_paren_byte, arg_idx)
    let mut in_quotes = false;
    let mut in_brackets = false;
    let mut iter = prefix.char_indices().peekable();
    while let Some((idx, ch)) = iter.next() {
        if in_quotes {
            if ch == '"' {
                if iter.peek().is_some_and(|(_, c2)| *c2 == '"') {
                    iter.next();
                } else {
                    in_quotes = false;
                }
            }
            continue;
        }
        if in_brackets {
            if ch == ']' {
                in_brackets = false;
            }
            continue;
        }
        match ch {
            '"' => in_quotes = true,
            '[' => in_brackets = true,
            '(' => stack.push((idx, 0)),
            ')' => {
                stack.pop();
            }
            c if c == sep_char => {
                if let Some(top) = stack.last_mut() {
                    top.1 += 1;
                }
            }
            _ => {}
        }
    }
    while let Some((paren_idx, arg_idx)) = stack.pop() {
        let before = prefix[..paren_idx].trim_end();
        let mut start = before.len();
        while start > 0 {
            let c = before[..start].chars().next_back().unwrap();
            if c.is_alphanumeric() || c == '_' || c == '.' {
                start -= c.len_utf8();
            } else {
                break;
            }
        }
        let name = &before[start..];
        if let Some(meta) = lookup_func_by_name(name) {
            return Some((meta, arg_idx));
        }
    }
    None
}

fn find_func_under_cursor(raw: &str, cursor: usize) -> Option<&'static FuncMeta> {
    let cur = cursor.min(raw.len());
    let mut start = cur;
    while start > 0 {
        let c = raw[..start].chars().next_back().unwrap();
        if c.is_alphanumeric() || c == '_' || c == '.' {
            start -= c.len_utf8();
        } else {
            break;
        }
    }
    let mut end = cur;
    while end < raw.len() {
        let c = raw[end..].chars().next().unwrap();
        if c.is_alphanumeric() || c == '_' || c == '.' {
            end += c.len_utf8();
        } else {
            break;
        }
    }
    if start < end {
        lookup_func_by_name(&raw[start..end])
    } else {
        None
    }
}
