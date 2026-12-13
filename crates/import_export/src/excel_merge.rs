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

//! Motor transacional do modo **Mesclar com o arquivo atual** (`I48`–`I64`, `I113`–`I114`,
//! `I117`, `I120`–`I123`, `I126`, `E43`).

use crate::excel_import::{
    cell_to_preview_string, convert_calamine_cell, normalize_match_name,
    normalized_link_key_from_cell, reject_legacy_xls_if_needed, row_is_empty, AppendColumnAction,
    ExcelColumnMapping, ExcelColumnTypeChoice, ExcelSourceRef, FormulaImportPolicy, OrphanPolicy,
};
use crate::excel_validation::{
    check_uniqueness_violations, csv_cell, ImportErrorPolicy, ImportValidationError,
    IncomingUniquenessRow, ValidationSeverity,
};
use crate::ImportExportError;
use calamine::{Data, DataType};
use nestor_core::{
    parse_raw_for_kind, CellAddress, CellOverride, DataOp, Document, FieldDef, FieldId, NaiveDate,
    Operation, RecordId, RecordSubtree, ScalarKind, SchemaOp, TypeId, UniquePolicy, Value,
};
use nestor_formulas::{AllRecordsScope, EvalCache};
use nestor_i18n::{fmt1, fmt2, Locale};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

/// Política para registros já existentes no arquivo ao mesclar (`I52`).
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum MergeExistingPolicy {
    OverwriteAll,
    #[default]
    OverwriteNonEmpty,
    FillEmptyOnly,
    DoNotChange,
}

/// Política para linhas da planilha sem correspondência no arquivo (`I53`).
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum MergeNewPolicy {
    #[default]
    Create,
    Ignore,
}

/// Política para registros do arquivo ausentes na planilha (`I61`, `I120`–`I123`).
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum MergeMissingPolicy {
    #[default]
    Keep,
    Delete,
}

/// Política para chaves duplicadas na planilha durante Mesclar (`I55`).
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum MergeDuplicateSheetPolicy {
    #[default]
    UseFirst,
    UseLast,
    Error,
}

/// Política para chaves duplicadas já presentes no documento durante Mesclar (`I56`).
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum MergeDuplicateDocPolicy {
    #[default]
    UpdateFirst,
    UpdateAll,
    Error,
}

/// Coluna usada como chave de correspondência em Mesclar (`I49`–`I51`, `I117`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MergeKeyColumn {
    /// Índice 0-based da coluna na origem da planilha.
    pub source_index: usize,
    /// Campo destino no bloco (`None` significa chave pelo `uid` interno `RecordId`, `I117`).
    pub target_field: Option<FieldId>,
}

/// Configuração por coluna da planilha em Mesclar (`I54`, `I113`, `I118`).
#[derive(Clone, Debug)]
pub struct MergeColumnConfig {
    pub source_index: usize,
    pub source_name: String,
    pub target_name: String,
    pub choice: ExcelColumnTypeChoice,
    pub include: bool,
    /// Permite atualizar este campo em registros existentes (independente de `include`, `I54`).
    pub allow_update: bool,
    pub action: AppendColumnAction,
    pub formula_policy: FormulaImportPolicy,
}

/// Especificação de uma origem (bloco) dentro de uma operação Mesclar (`I48`–`I64`).
#[derive(Clone, Debug)]
pub struct MergeSourceSpec {
    pub source: ExcelSourceRef,
    pub has_header: bool,
    pub header_row_1based: Option<usize>,
    pub target_type: TypeId,
    /// Índice em `specs` da origem pai quando for bloco filho dentro do mesmo lote (`I57`).
    pub parent_source_idx: Option<usize>,
    /// Coluna na planilha filha que identifica o registro pai (`I57`).
    pub link_source_col_idx: Option<usize>,
    /// Campo no bloco pai correspondente à ligação (`None` = `uid` interno `RecordId`, `I117`).
    pub parent_link_target_field: Option<FieldId>,
    pub orphan_policy: OrphanPolicy,
    /// Chave de correspondência obrigatória (`I49`–`I51`).
    pub match_keys: Vec<MergeKeyColumn>,
    pub case_insensitive_keys: bool,
    pub existing_policy: MergeExistingPolicy,
    pub new_policy: MergeNewPolicy,
    pub missing_policy: MergeMissingPolicy,
    pub dup_sheet_policy: MergeDuplicateSheetPolicy,
    pub dup_doc_policy: MergeDuplicateDocPolicy,
    pub replace_all_formulas: bool,
    pub columns: Vec<MergeColumnConfig>,
}

/// Natureza de uma alteração listada na prévia / relatório CSV de Mesclar (`I60`, `I64`).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum MergeDiffKind {
    Insert,
    Update,
    Delete,
    Ignored,
    Error,
}

/// Item individual de diferença atual → novo em Mesclar (`I60`, `I64`).
#[derive(Clone, Debug)]
pub struct MergeDiffItem {
    pub record_id: Option<RecordId>,
    pub block_name: String,
    pub row_1based: usize,
    pub col_name: String,
    pub old_value: String,
    pub new_value: String,
    pub kind: MergeDiffKind,
}

/// Exporta diferenças de Mesclar para CSV UTF-8 no idioma especificado (`I64`).
#[must_use]
pub fn merge_diffs_to_csv_localized(
    diffs: &[MergeDiffItem],
    delimiter: char,
    locale: Locale,
) -> String {
    let ex = &locale.strings().excel;
    let mut out = fmt1(&ex.csv_diff_header, delimiter);
    for d_item in diffs {
        let k = match d_item.kind {
            MergeDiffKind::Insert => &ex.csv_diff_new,
            MergeDiffKind::Update => &ex.csv_diff_updated,
            MergeDiffKind::Delete => &ex.csv_diff_deleted,
            MergeDiffKind::Ignored => &ex.csv_diff_ignored,
            MergeDiffKind::Error => &ex.csv_diff_error,
        };
        let rid_s = d_item
            .record_id
            .map(|r| r.0.to_string())
            .unwrap_or_default();
        let row_fields = [
            csv_cell(&d_item.block_name, delimiter),
            d_item.row_1based.to_string(),
            rid_s,
            csv_cell(&d_item.col_name, delimiter),
            k.clone(),
            csv_cell(&d_item.old_value, delimiter),
            csv_cell(&d_item.new_value, delimiter),
        ];
        out.push_str(&row_fields.join(&delimiter.to_string()));
        out.push('\n');
    }
    out
}

/// Exporta diferenças de Mesclar para CSV UTF-8 (`I64`).
#[must_use]
pub fn merge_diffs_to_csv(diffs: &[MergeDiffItem], delimiter: char) -> String {
    merge_diffs_to_csv_localized(diffs, delimiter, Locale::from_is_en(delimiter == ','))
}

/// Resultado compilado de Mesclar com contadores, salvaguardas, lote atômico e destaques (`I59`–`I64`, `I120`–`I126`).
#[derive(Clone, Debug, Default)]
pub struct MergeOutcome {
    pub operations: Vec<Operation>,
    pub inserted: usize,
    pub updated: usize,
    pub unchanged: usize,
    pub ignored: usize,
    pub deleted: usize,
    pub deleted_children: usize,
    pub error_count: usize,
    pub replaced_formula_cells: usize,
    pub inserted_record_ids: Vec<RecordId>,
    pub changed_cells: Vec<CellAddress>,
    pub diffs: Vec<MergeDiffItem>,
    pub validation_errors: Vec<ImportValidationError>,
    pub warnings: Vec<String>,
    /// Verdadeiro se as chaves de correspondência estão aptas a habilitar exclusão (`I123`).
    pub delete_safeguard_ok: bool,
    /// Aviso reforçado se planilha tiver menos da metade dos registros do bloco (`I123`).
    pub delete_half_count_warning: bool,
    /// Cita registros candidatos a exclusão para confirmação explícita (`I122`).
    pub delete_candidate_samples: Vec<String>,
    /// Verdadeiro se alguma coluna-chave for calculada/fórmula (`I114`).
    pub derived_key_warning: bool,
}

/// Sugere colunas-chave automáticas para Mesclar (`uid`, únicas do schema, `id`, `codigo`, `numero`, `I50`, `I117`).
#[must_use]
pub fn suggest_merge_keys(
    doc: &Document,
    target_type: TypeId,
    preview_cols: &[ExcelColumnMapping],
) -> Vec<MergeKeyColumn> {
    // 1. Reconhecimento imediato de coluna `uid` exportada pelo Nestor (I117).
    if let Some(uid_col) = preview_cols
        .iter()
        .find(|c| normalize_match_name(&c.source_name) == "uid")
    {
        return vec![MergeKeyColumn {
            source_index: uid_col.source_index,
            target_field: None,
        }];
    }

    let Some(td) = doc.schema.type_def(target_type) else {
        return Vec::new();
    };
    // 2. Primeira coluna com regra de unicidade no schema (I50).
    for f in td.scalar_fields() {
        if f.unique_policy != UniquePolicy::None {
            let fnm = normalize_match_name(&f.name);
            if let Some(c) = preview_cols
                .iter()
                .find(|pc| normalize_match_name(&pc.source_name) == fnm)
            {
                return vec![MergeKeyColumn {
                    source_index: c.source_index,
                    target_field: Some(f.id),
                }];
            }
        }
    }
    // 3. Nomes comuns `id`, `codigo`, `numero` (I50).
    for hint in ["id", "codigo", "code", "numero", "number", "cpf", "cnpj"] {
        for f in td.scalar_fields() {
            let fnm = normalize_match_name(&f.name);
            if fnm == hint {
                if let Some(c) = preview_cols
                    .iter()
                    .find(|pc| normalize_match_name(&pc.source_name) == fnm)
                {
                    return vec![MergeKeyColumn {
                        source_index: c.source_index,
                        target_field: Some(f.id),
                    }];
                }
            }
        }
    }
    Vec::new()
}

/// Constrói mapeamentos de coluna iniciais para o modo Mesclar (`I54`, `I113`, `I118`).
#[must_use]
pub fn build_merge_column_configs(
    doc: &Document,
    target_type: TypeId,
    preview_cols: &[ExcelColumnMapping],
    link_source_col_idx: Option<usize>,
) -> Vec<MergeColumnConfig> {
    let mut existing_norm: Vec<(String, FieldId, bool)> = Vec::new();
    if let Some(td) = doc.schema.type_def(target_type) {
        for f in td.scalar_fields() {
            existing_norm.push((normalize_match_name(&f.name), f.id, f.is_calculated()));
        }
    }

    preview_cols
        .iter()
        .map(|col| {
            let norm = normalize_match_name(&col.source_name);
            if link_source_col_idx == Some(col.source_index) || norm == "uid" {
                return MergeColumnConfig {
                    source_index: col.source_index,
                    source_name: col.source_name.clone(),
                    target_name: col.target_name.clone(),
                    choice: col.choice,
                    include: false,
                    allow_update: false,
                    action: AppendColumnAction::Ignore,
                    formula_policy: FormulaImportPolicy::KeepFormula,
                };
            }
            if let Some((_, fid, is_calc)) = existing_norm.iter().find(|(n, _, _)| n == &norm) {
                MergeColumnConfig {
                    source_index: col.source_index,
                    source_name: col.source_name.clone(),
                    target_name: col.target_name.clone(),
                    choice: col.choice,
                    include: true,
                    allow_update: !*is_calc,
                    action: AppendColumnAction::MapToExisting(*fid),
                    formula_policy: FormulaImportPolicy::KeepFormula,
                }
            } else {
                MergeColumnConfig {
                    source_index: col.source_index,
                    source_name: col.source_name.clone(),
                    target_name: col.target_name.clone(),
                    choice: col.choice,
                    include: true,
                    allow_update: true,
                    action: AppendColumnAction::CreateNewColumn,
                    formula_policy: FormulaImportPolicy::KeepFormula,
                }
            }
        })
        .collect()
}

fn normalize_value_key_part(val: &Value, case_insensitive: bool) -> String {
    let s = match val {
        Value::Null => String::new(),
        Value::Number(d) => d.to_string(),
        Value::Boolean(b) => if *b { "true" } else { "false" }.to_string(),
        other => other.to_raw_string().trim().to_string(),
    };
    if case_insensitive {
        s.to_lowercase()
    } else {
        s
    }
}

fn normalize_cell_key_part(
    cell: &Data,
    choice: ExcelColumnTypeChoice,
    default_year: i32,
    case_insensitive: bool,
) -> String {
    let v = convert_calamine_cell(cell, choice, default_year);
    if v.is_invalid() {
        let raw = normalized_link_key_from_cell(cell);
        return if case_insensitive {
            raw.to_lowercase()
        } else {
            raw
        };
    }
    normalize_value_key_part(&v, case_insensitive)
}

fn format_composite_key(parts: &[String]) -> Option<String> {
    if parts.is_empty() || parts.iter().any(|p| p.is_empty()) {
        return None;
    }
    Some(parts.join("\x1F"))
}

fn eval_existing_record_value(
    doc: &Document,
    eval_cache: &EvalCache,
    rid: RecordId,
    fid: FieldId,
    is_calc: bool,
    is_en: bool,
) -> Value {
    if !is_calc && !doc.cell_overrides.contains_key(&CellAddress::new(rid, fid)) {
        return doc
            .record(rid)
            .map(|r| r.get_scalar(fid).clone())
            .unwrap_or(Value::Null);
    }
    eval_cache
        .eval_cell(doc, &AllRecordsScope, CellAddress::new(rid, fid), is_en)
        .to_core_value_locale(is_en)
}

/// Compila plano atômico de Mesclar multi-bloco com validação completa, diffs e salvaguardas (`I48`–`I69`, `I113`–`I126`, `E43`).
#[allow(clippy::too_many_arguments)]
pub fn build_merge_import_plan(
    doc: &Document,
    path: &Path,
    specs: &[MergeSourceSpec],
    error_policy: ImportErrorPolicy,
    currency_symbol: &str,
    is_en: bool,
    progress: &dyn Fn(usize, usize),
    cancel: &AtomicBool,
) -> Result<MergeOutcome, ImportExportError> {
    let loc = Locale::from_is_en(is_en);
    let loc_s = loc.strings();
    let ex = &loc_s.excel;

    reject_legacy_xls_if_needed(path)?;
    if cancel.load(Ordering::Relaxed) {
        return Err(ImportExportError::Cancelled);
    }

    let mut outcome = MergeOutcome {
        delete_safeguard_ok: true,
        ..Default::default()
    };

    if specs.is_empty() {
        return Ok(outcome);
    }

    // Ordena pais antes dos filhos (I57).
    let mut order = Vec::with_capacity(specs.len());
    let mut visited = vec![0u8; specs.len()];
    fn visit_s(i: usize, specs: &[MergeSourceSpec], vis: &mut [u8], out: &mut Vec<usize>) {
        if vis[i] != 0 {
            return;
        }
        vis[i] = 1;
        if let Some(p) = specs[i].parent_source_idx {
            if p < specs.len() {
                visit_s(p, specs, vis, out);
            }
        }
        vis[i] = 2;
        out.push(i);
    }
    for i in 0..specs.len() {
        visit_s(i, specs, &mut visited, &mut order);
    }

    let eval_cache = EvalCache::new(doc);
    let default_year = NaiveDate::current_system_year();
    let total_sources = order.len().max(1);

    // Registros planejados (inseridos ou atualizados) por origem em ordem topológica para resolver filhos.
    let mut planned_inserted_by_source: Vec<Vec<(RecordId, HashMap<FieldId, Value>)>> =
        vec![Vec::new(); specs.len()];
    let mut planned_updated_by_source: Vec<HashMap<RecordId, HashMap<FieldId, Value>>> =
        vec![HashMap::new(); specs.len()];
    let mut global_root_insert_pos = doc.root_records.len();
    let mut child_insert_pos: HashMap<RecordId, usize> = HashMap::new();
    // Subconjunto de pais que apareceram na planilha (necessário para I121 ao excluir filhos ausentes).
    let mut touched_parents_by_source: Vec<HashSet<RecordId>> = vec![HashSet::new(); specs.len()];
    // Subárvores já marcadas para exclusão em etapas anteriores da mesclagem (pais excluídos).
    let mut deleted_rids: HashSet<RecordId> = HashSet::new();

    let source_refs: Vec<_> = specs.iter().map(|s| s.source.clone()).collect();
    let mut grids = crate::excel_import::load_grids_single_pass(path, &source_refs)?;

    for (step_idx, &src_idx) in order.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            return Err(ImportExportError::Cancelled);
        }
        progress(step_idx, total_sources);
        let sp = &specs[src_idx];
        let Some(td) = doc.schema.type_def(sp.target_type) else {
            return Err(ImportExportError::TypeNotFound);
        };
        let block_name = td.name.clone();

        if sp.match_keys.is_empty() {
            return Err(ImportExportError::Excel(fmt1(
                &ex.err_merge_needs_key,
                &block_name,
            )));
        }

        // I114: avisa se alguma chave de correspondência for calculada/derivada.
        for mk in &sp.match_keys {
            if let Some(fid) = mk.target_field {
                if let Some(f) = td.field(fid) {
                    let has_cell_formula = doc
                        .cell_overrides
                        .iter()
                        .any(|(a, o)| a.field_id == fid && matches!(o, CellOverride::Formula(_)));
                    if f.is_calculated() || has_cell_formula {
                        outcome.derived_key_warning = true;
                        outcome.warnings.push(fmt2(
                            &ex.err_merge_key_formula,
                            &block_name,
                            &f.name,
                        ));
                    }
                }
            }
        }

        let Some(grid) = grids[src_idx].take() else {
            continue;
        };
        if grid.range.height() == 0 {
            continue;
        }
        let (data_start, _, _) = grid.data_start_and_headers(
            sp.has_header,
            sp.header_row_1based,
            loc_s.schema_defaults.fallback_column_prefix.as_str(),
        );
        let rel_c0 = grid.c0.saturating_sub(grid.sc);
        let rel_c1 = grid.c1.saturating_sub(grid.sc);
        let max_rel_r = grid
            .r1
            .saturating_sub(grid.sr)
            .min(grid.range.height().saturating_sub(1));

        // Criação eventual de colunas novas antes da inserção/atualização.
        let mut used_names: HashSet<String> = td
            .fields
            .iter()
            .map(|f| f.name.trim().to_lowercase())
            .collect();
        let mut new_field_index = td.fields.len();
        struct MappedCol {
            source_index: usize,
            col_name: String,
            field_id: FieldId,
            choice: ExcelColumnTypeChoice,
            allow_update: bool,
            is_col_calc: bool,
            replace_formula: bool,
        }
        let mut mapped_cols = Vec::new();
        for mc in &sp.columns {
            if !mc.include || sp.link_source_col_idx == Some(mc.source_index) {
                continue;
            }
            match mc.action {
                AppendColumnAction::Ignore => {}
                AppendColumnAction::MapToExisting(fid) => {
                    if let Some(f) = td.field(fid) {
                        let effective_choice =
                            align_choice_to_scalar_kind(mc.choice, f.scalar_kind());
                        mapped_cols.push(MappedCol {
                            source_index: mc.source_index,
                            col_name: f.name.clone(),
                            field_id: fid,
                            choice: effective_choice,
                            allow_update: mc.allow_update,
                            is_col_calc: f.is_calculated(),
                            replace_formula: sp.replace_all_formulas
                                || mc.formula_policy == FormulaImportPolicy::ReplaceWithValue,
                        });
                    }
                }
                AppendColumnAction::CreateNewColumn => {
                    let base = if mc.target_name.trim().is_empty() {
                        mc.source_name.trim()
                    } else {
                        mc.target_name.trim()
                    };
                    let base = if base.is_empty() {
                        loc_s.schema_defaults.fallback_column_prefix.as_str()
                    } else {
                        base
                    };
                    let mut final_name = base.to_string();
                    let mut n = 2usize;
                    while !used_names.insert(final_name.to_lowercase()) {
                        final_name = format!("{base} {n}");
                        n += 1;
                    }
                    let mut fdef = FieldDef::scalar(final_name.clone(), mc.choice.scalar_kind());
                    fdef.format = mc.choice.default_format(currency_symbol, is_en);
                    let fid = fdef.id;
                    outcome
                        .operations
                        .push(Operation::Schema(SchemaOp::AddField {
                            type_id: sp.target_type,
                            field: fdef,
                            index: new_field_index,
                        }));
                    new_field_index += 1;
                    mapped_cols.push(MappedCol {
                        source_index: mc.source_index,
                        col_name: final_name,
                        field_id: fid,
                        choice: mc.choice,
                        allow_update: true,
                        is_col_calc: false,
                        replace_formula: false,
                    });
                }
            }
        }

        // Determina escolha de tipo para cada coluna-chave da planilha.
        let key_choices: Vec<ExcelColumnTypeChoice> = sp
            .match_keys
            .iter()
            .map(|mk| {
                sp.columns
                    .iter()
                    .find(|c| c.source_index == mk.source_index)
                    .map(|c| c.choice)
                    .unwrap_or(ExcelColumnTypeChoice::GeneralText)
            })
            .collect();

        // Indexa registros existentes neste bloco (`(parent_opt, composite_key) -> Vec<RecordId>`).
        let mut doc_index: HashMap<(Option<RecordId>, String), Vec<RecordId>> = HashMap::new();
        let mut existing_block_rids: Vec<RecordId> = Vec::new();
        for rec in doc
            .iter_records()
            .filter(|r| r.type_id == sp.target_type && !deleted_rids.contains(&r.id))
        {
            existing_block_rids.push(rec.id);
            let parent_opt = if sp.parent_source_idx.is_some() {
                rec.parent.map(|(pid, _)| pid)
            } else {
                None
            };
            let mut key_parts = Vec::with_capacity(sp.match_keys.len());
            for mk in &sp.match_keys {
                let part = match mk.target_field {
                    None => {
                        let s = rec.id.0.to_string();
                        if sp.case_insensitive_keys {
                            s.to_lowercase()
                        } else {
                            s
                        }
                    }
                    Some(fid) => {
                        let is_calc = td.field(fid).is_some_and(|f| f.is_calculated());
                        let v = eval_existing_record_value(
                            doc,
                            &eval_cache,
                            rec.id,
                            fid,
                            is_calc,
                            is_en,
                        );
                        normalize_value_key_part(&v, sp.case_insensitive_keys)
                    }
                };
                key_parts.push(part);
            }
            if let Some(full_key) = format_composite_key(&key_parts) {
                doc_index
                    .entry((parent_opt, full_key))
                    .or_default()
                    .push(rec.id);
            }
        }

        // Indexa também todos os possíveis registros pais no documento e pais planejados para resolução de filhos (I57/I07).
        let mut parent_lookup: HashMap<String, RecordId> = HashMap::new();
        if let Some(p_src_idx) = sp.parent_source_idx {
            let p_type = specs[p_src_idx].target_type;
            for prec in doc
                .iter_records()
                .filter(|r| r.type_id == p_type && !deleted_rids.contains(&r.id))
            {
                parent_lookup
                    .entry(prec.id.0.to_string().to_lowercase())
                    .or_insert(prec.id);
                if let Some(p_fid) = sp.parent_link_target_field {
                    let v = planned_updated_by_source[p_src_idx]
                        .get(&prec.id)
                        .and_then(|upd| upd.get(&p_fid))
                        .cloned()
                        .unwrap_or_else(|| {
                            let is_calc = doc
                                .schema
                                .find_field(p_fid)
                                .is_some_and(|(_, f)| f.is_calculated());
                            eval_existing_record_value(
                                doc,
                                &eval_cache,
                                prec.id,
                                p_fid,
                                is_calc,
                                is_en,
                            )
                        });
                    let pk = normalize_value_key_part(&v, sp.case_insensitive_keys);
                    if !pk.is_empty() {
                        parent_lookup.entry(pk).or_insert(prec.id);
                    }
                }
            }
            for (new_pid, new_vals) in &planned_inserted_by_source[p_src_idx] {
                parent_lookup
                    .entry(new_pid.0.to_string().to_lowercase())
                    .or_insert(*new_pid);
                if let Some(p_fid) = sp.parent_link_target_field {
                    if let Some(v) = new_vals.get(&p_fid) {
                        let pk = normalize_value_key_part(v, sp.case_insensitive_keys);
                        if !pk.is_empty() {
                            parent_lookup.entry(pk).or_insert(*new_pid);
                        }
                    }
                }
            }
        }

        // Coleta linhas válidas da planilha e resolve duplicados na planilha (I55) + unicidade (I126).
        struct SheetRow {
            row_1based: usize,
            parent_id: Option<RecordId>,
            key: Option<String>,
            values: Vec<(usize, Value)>, // índice em `mapped_cols` -> Value
        }
        let mut raw_rows: Vec<SheetRow> = Vec::new();
        let mut seen_sheet_keys: HashMap<(Option<RecordId>, String), usize> = HashMap::new();
        let mut duplicate_sheet_rows = false;
        let mut empty_sheet_keys = false;

        for rr in data_start..=max_rel_r {
            if row_is_empty(&grid.range, rr, rel_c0, rel_c1) {
                continue;
            }
            let row_1based = grid.sr + rr + 1;

            // Resolve pai se for filho (I57, I58, I07).
            let parent_id = if let Some(p_src_idx) = sp.parent_source_idx {
                let link_case_insensitive =
                    sp.parent_link_target_field.is_none() || sp.case_insensitive_keys;
                let (raw_link_val, pkey) = sp
                    .link_source_col_idx
                    .and_then(|lci| grid.range.get((rr, rel_c0 + lci)))
                    .map(|c| {
                        (
                            cell_to_preview_string(c),
                            normalized_link_key_with_case(c, link_case_insensitive),
                        )
                    })
                    .unwrap_or_default();
                if let Some(&pid) = (!pkey.is_empty())
                    .then(|| parent_lookup.get(&pkey))
                    .flatten()
                {
                    touched_parents_by_source[p_src_idx].insert(pid);
                    Some(pid)
                } else {
                    let p_type = specs[p_src_idx].target_type;
                    match sp.orphan_policy {
                        OrphanPolicy::CreateEmptyParent
                            if !pkey.is_empty() && p_type == doc.schema.root_type =>
                        {
                            let new_pid = RecordId::new();
                            let mut p_sub = RecordSubtree::new_empty(new_pid, p_type);
                            let mut p_vals = HashMap::new();
                            if let Some(p_fid) = sp.parent_link_target_field {
                                if !raw_link_val.trim().is_empty() {
                                    let kind = doc
                                        .schema
                                        .find_field(p_fid)
                                        .and_then(|(_, f)| f.scalar_kind())
                                        .unwrap_or(ScalarKind::Text);
                                    let parsed =
                                        parse_raw_for_kind(raw_link_val.trim(), kind, default_year);
                                    if !parsed.is_null() && !parsed.is_invalid() {
                                        p_sub.scalar_values.insert(p_fid, parsed.clone());
                                        p_vals.insert(p_fid, parsed);
                                    }
                                }
                            }
                            let p_block_name = doc
                                .schema
                                .type_def(p_type)
                                .map(|t| t.name.clone())
                                .unwrap_or_else(|| sp.source.display_name.clone());
                            outcome
                                .operations
                                .push(Operation::Data(DataOp::InsertRecord {
                                    record: p_sub,
                                    index: global_root_insert_pos,
                                }));
                            global_root_insert_pos += 1;
                            outcome.inserted += 1;
                            outcome.inserted_record_ids.push(new_pid);
                            outcome.diffs.push(MergeDiffItem {
                                record_id: Some(new_pid),
                                block_name: p_block_name,
                                row_1based,
                                col_name: "*".to_string(),
                                old_value: String::new(),
                                new_value: "+1".to_string(),
                                kind: MergeDiffKind::Insert,
                            });
                            planned_inserted_by_source[p_src_idx].push((new_pid, p_vals));
                            parent_lookup.insert(pkey, new_pid);
                            parent_lookup.insert(new_pid.0.to_string().to_lowercase(), new_pid);
                            touched_parents_by_source[p_src_idx].insert(new_pid);
                            Some(new_pid)
                        }
                        OrphanPolicy::Error | OrphanPolicy::CreateEmptyParent => {
                            outcome.error_count += 1;
                            outcome.validation_errors.push(ImportValidationError {
                                source: sp.source.display_name.clone(),
                                row_1based,
                                col_name: ex.fallback_parent_col.clone(),
                                raw_value: pkey,
                                reason: ex.err_merge_parent_missing.clone(),
                                severity: ValidationSeverity::Error,
                            });
                            continue;
                        }
                        OrphanPolicy::Ignore => {
                            outcome.ignored += 1;
                            continue;
                        }
                    }
                }
            } else {
                None
            };

            // Monta chave de correspondência desta linha.
            let mut key_parts = Vec::with_capacity(sp.match_keys.len());
            for (ki, mk) in sp.match_keys.iter().enumerate() {
                let part = grid
                    .range
                    .get((rr, rel_c0 + mk.source_index))
                    .map(|c| {
                        normalize_cell_key_part(
                            c,
                            key_choices[ki],
                            default_year,
                            sp.case_insensitive_keys,
                        )
                    })
                    .unwrap_or_default();
                key_parts.push(part);
            }
            let row_key = format_composite_key(&key_parts);
            if row_key.is_none() {
                empty_sheet_keys = true;
            }

            let mut row_vals = Vec::with_capacity(mapped_cols.len());
            let mut row_has_type_error = false;
            for (mi, mc) in mapped_cols.iter().enumerate() {
                let cell_opt = grid.range.get((rr, rel_c0 + mc.source_index));
                let val = match cell_opt {
                    None | Some(Data::Empty) => Value::Null,
                    Some(c) if c.is_error() => Value::Null,
                    Some(c) => convert_calamine_cell(c, mc.choice, default_year),
                };
                if val.is_invalid() {
                    row_has_type_error = true;
                    outcome.error_count += 1;
                    outcome.validation_errors.push(ImportValidationError {
                        source: sp.source.display_name.clone(),
                        row_1based,
                        col_name: mc.col_name.clone(),
                        raw_value: val.to_raw_string(),
                        reason: ex.err_merge_type_mismatch.clone(),
                        severity: ValidationSeverity::Error,
                    });
                }
                row_vals.push((mi, val));
            }
            if row_has_type_error {
                if error_policy == ImportErrorPolicy::ImportValidOnly {
                    outcome.ignored += 1;
                }
                continue;
            }

            if let Some(ref k) = row_key {
                if let Some(&prev_idx) = seen_sheet_keys.get(&(parent_id, k.clone())) {
                    duplicate_sheet_rows = true;
                    match sp.dup_sheet_policy {
                        MergeDuplicateSheetPolicy::UseFirst => {
                            outcome.ignored += 1;
                            continue;
                        }
                        MergeDuplicateSheetPolicy::UseLast => {
                            raw_rows[prev_idx] = SheetRow {
                                row_1based,
                                parent_id,
                                key: Some(k.clone()),
                                values: row_vals,
                            };
                            continue;
                        }
                        MergeDuplicateSheetPolicy::Error => {
                            outcome.error_count += 1;
                            outcome.validation_errors.push(ImportValidationError {
                                source: sp.source.display_name.clone(),
                                row_1based,
                                col_name: ex.label_key_col.clone(),
                                raw_value: k.clone(),
                                reason: ex.err_merge_dup_key_sheet.clone(),
                                severity: ValidationSeverity::Error,
                            });
                            continue;
                        }
                    }
                }
                seen_sheet_keys.insert((parent_id, k.clone()), raw_rows.len());
            }

            raw_rows.push(SheetRow {
                row_1based,
                parent_id,
                key: row_key,
                values: row_vals,
            });
        }

        // Valida unicidade do schema nos registros novos (I126).
        let incoming_for_uniq: Vec<IncomingUniquenessRow> = raw_rows
            .iter()
            .filter(|r| {
                r.key
                    .as_ref()
                    .is_none_or(|k| !doc_index.contains_key(&(r.parent_id, k.clone())))
            })
            .map(|r| {
                let pairs = r
                    .values
                    .iter()
                    .map(|(mi, v)| (mapped_cols[*mi].field_id, v.clone()))
                    .collect();
                (r.row_1based, r.parent_id, pairs)
            })
            .collect();
        let uniq_errs = check_uniqueness_violations(
            doc,
            sp.target_type,
            &incoming_for_uniq,
            &sp.source.display_name,
        );
        for ue in uniq_errs {
            if ue.severity == ValidationSeverity::Error {
                outcome.error_count += 1;
            } else {
                outcome.warnings.push(format!(
                    "{} ({}:L{}): {}",
                    ue.col_name, ue.source, ue.row_1based, ue.reason
                ));
            }
            outcome.validation_errors.push(ue);
        }

        // Atualiza salvaguardas de exclusão (`I123`).
        if empty_sheet_keys || duplicate_sheet_rows {
            outcome.delete_safeguard_ok = false;
        }
        if !existing_block_rids.is_empty() && raw_rows.len() * 2 < existing_block_rids.len() {
            outcome.delete_half_count_warning = true;
        }

        let parent_cfid = doc.schema.parent_of_type(sp.target_type).map(|(_, cf)| cf);
        let mut matched_doc_rids: HashSet<RecordId> = HashSet::new();

        for row in raw_rows {
            let matched_rids: Vec<RecordId> = row
                .key
                .as_ref()
                .and_then(|k| doc_index.get(&(row.parent_id, k.clone())))
                .cloned()
                .unwrap_or_default();

            if matched_rids.is_empty() {
                if sp.new_policy == MergeNewPolicy::Ignore {
                    outcome.ignored += 1;
                    continue;
                }
                if sp.target_type != doc.schema.root_type
                    && (parent_cfid.is_none() || row.parent_id.is_none())
                {
                    outcome.error_count += 1;
                    outcome.validation_errors.push(ImportValidationError {
                        source: sp.source.display_name.clone(),
                        row_1based: row.row_1based,
                        col_name: ex.fallback_parent_col.clone(),
                        raw_value: String::new(),
                        reason: ex.err_merge_parent_missing.clone(),
                        severity: ValidationSeverity::Error,
                    });
                    continue;
                }
                let new_rid = RecordId::new();
                let mut sub = RecordSubtree::new_empty(new_rid, sp.target_type);
                let mut inserted_vals_map = HashMap::new();
                let mut pending_override_ops = Vec::new();
                for (mi, val) in &row.values {
                    let mc = &mapped_cols[*mi];
                    if val.is_null() {
                        continue;
                    }
                    if mc.is_col_calc {
                        if mc.replace_formula {
                            outcome.replaced_formula_cells += 1;
                            inserted_vals_map.insert(mc.field_id, val.clone());
                            pending_override_ops.push(Operation::Data(DataOp::SetCellOverride {
                                address: CellAddress::new(new_rid, mc.field_id),
                                override_val: CellOverride::Literal(val.clone()),
                            }));
                        }
                    } else {
                        inserted_vals_map.insert(mc.field_id, val.clone());
                        sub.scalar_values.insert(mc.field_id, val.clone());
                    }
                }
                if let (Some(cfid), Some(pid)) = (parent_cfid, row.parent_id) {
                    let idx = child_insert_pos.entry(pid).or_insert_with(|| {
                        doc.record(pid).map(|r| r.children(cfid).len()).unwrap_or(0)
                    });
                    let pos = *idx;
                    *idx += 1;
                    outcome
                        .operations
                        .push(Operation::Data(DataOp::InsertChildRecord {
                            parent_id: pid,
                            collection_field: cfid,
                            record: sub,
                            index: pos,
                        }));
                } else {
                    outcome
                        .operations
                        .push(Operation::Data(DataOp::InsertRecord {
                            record: sub,
                            index: global_root_insert_pos,
                        }));
                    global_root_insert_pos += 1;
                }
                outcome.operations.extend(pending_override_ops);
                planned_inserted_by_source[src_idx].push((new_rid, inserted_vals_map));
                outcome.inserted += 1;
                outcome.inserted_record_ids.push(new_rid);
                outcome.diffs.push(MergeDiffItem {
                    record_id: Some(new_rid),
                    block_name: block_name.clone(),
                    row_1based: row.row_1based,
                    col_name: "*".to_string(),
                    old_value: String::new(),
                    new_value: "+1".to_string(),
                    kind: MergeDiffKind::Insert,
                });
                continue;
            }

            if matched_rids.len() > 1 && sp.dup_doc_policy == MergeDuplicateDocPolicy::Error {
                outcome.error_count += 1;
                outcome.validation_errors.push(ImportValidationError {
                    source: sp.source.display_name.clone(),
                    row_1based: row.row_1based,
                    col_name: ex.label_key_col.clone(),
                    raw_value: row.key.clone().unwrap_or_default(),
                    reason: ex.err_merge_multi_match_doc.clone(),
                    severity: ValidationSeverity::Error,
                });
                continue;
            }

            let target_rids: Vec<RecordId> = match sp.dup_doc_policy {
                MergeDuplicateDocPolicy::UpdateFirst => vec![matched_rids[0]],
                MergeDuplicateDocPolicy::UpdateAll => matched_rids,
                MergeDuplicateDocPolicy::Error => Vec::new(),
            };

            for target_rid in target_rids {
                matched_doc_rids.insert(target_rid);

                if sp.existing_policy == MergeExistingPolicy::DoNotChange {
                    outcome.unchanged += 1;
                    continue;
                }

                let mut any_cell_changed = false;
                for (mi, incoming_val) in &row.values {
                    let mc = &mapped_cols[*mi];
                    if !mc.allow_update {
                        continue;
                    }
                    let addr = CellAddress::new(target_rid, mc.field_id);
                    let has_cell_formula = matches!(
                        doc.cell_overrides.get(&addr),
                        Some(CellOverride::Formula(_))
                    );
                    let protected_by_formula =
                        (mc.is_col_calc || has_cell_formula) && !mc.replace_formula;
                    if protected_by_formula {
                        // I113: preserva fórmula de coluna ou exceção de fórmula da célula.
                        continue;
                    }

                    let current_val = eval_existing_record_value(
                        doc,
                        &eval_cache,
                        target_rid,
                        mc.field_id,
                        mc.is_col_calc,
                        is_en,
                    );

                    match sp.existing_policy {
                        MergeExistingPolicy::DoNotChange => continue,
                        MergeExistingPolicy::OverwriteNonEmpty if incoming_val.is_null() => {
                            continue
                        }
                        MergeExistingPolicy::FillEmptyOnly
                            if !current_val.is_null() || incoming_val.is_null() =>
                        {
                            continue
                        }
                        _ => {}
                    }

                    // Comparação normalizada evita falsas alterações em ida e volta (E43).
                    if values_semantically_equal(&current_val, incoming_val) {
                        continue;
                    }

                    any_cell_changed = true;
                    outcome.changed_cells.push(addr);
                    outcome.diffs.push(MergeDiffItem {
                        record_id: Some(target_rid),
                        block_name: block_name.clone(),
                        row_1based: row.row_1based,
                        col_name: mc.col_name.clone(),
                        old_value: current_val.to_raw_string(),
                        new_value: incoming_val.to_raw_string(),
                        kind: MergeDiffKind::Update,
                    });
                    if mc.is_col_calc {
                        outcome.replaced_formula_cells += 1;
                        planned_updated_by_source[src_idx]
                            .entry(target_rid)
                            .or_default()
                            .insert(mc.field_id, incoming_val.clone());
                        outcome
                            .operations
                            .push(Operation::Data(DataOp::SetCellOverride {
                                address: addr,
                                override_val: CellOverride::Literal(incoming_val.clone()),
                            }));
                    } else if incoming_val.is_null() {
                        planned_updated_by_source[src_idx]
                            .entry(target_rid)
                            .or_default()
                            .insert(mc.field_id, Value::Null);
                        outcome
                            .operations
                            .push(Operation::Data(DataOp::ClearCellValue { address: addr }));
                    } else {
                        planned_updated_by_source[src_idx]
                            .entry(target_rid)
                            .or_default()
                            .insert(mc.field_id, incoming_val.clone());
                        outcome
                            .operations
                            .push(Operation::Data(DataOp::SetCellValue {
                                address: addr,
                                value: incoming_val.clone(),
                            }));
                    }
                }
                if any_cell_changed {
                    outcome.updated += 1;
                } else {
                    outcome.unchanged += 1;
                }
            }
        }

        // Registros ausentes na planilha (`I61`, `I120`–`I123`).
        if sp.missing_policy == MergeMissingPolicy::Delete && outcome.delete_safeguard_ok {
            let candidates: Vec<RecordId> = existing_block_rids
                .into_iter()
                .filter(|rid| {
                    if matched_doc_rids.contains(rid) {
                        return false;
                    }
                    // I121: para filhos, só considera pais que apareceram na planilha.
                    if let Some(p_src_idx) = sp.parent_source_idx {
                        doc.record(*rid)
                            .and_then(|r| r.parent.map(|(p, _)| p))
                            .is_some_and(|p| touched_parents_by_source[p_src_idx].contains(&p))
                    } else {
                        true
                    }
                })
                .collect();
            for del_rid in candidates {
                mark_subtree_deleted(doc, del_rid, &mut deleted_rids);
                let desc = count_descendants(doc, del_rid);
                outcome.deleted += 1;
                outcome.deleted_children += desc;
                if outcome.delete_candidate_samples.len() < 10 {
                    outcome
                        .delete_candidate_samples
                        .push(doc.readable_record_address(del_rid));
                }
                if let (Some(cfid), Some((pid, _))) =
                    (parent_cfid, doc.record(del_rid).and_then(|r| r.parent))
                {
                    outcome
                        .operations
                        .push(Operation::Data(DataOp::DeleteChildRecord {
                            parent_id: pid,
                            collection_field: cfid,
                            record_id: del_rid,
                        }));
                } else {
                    outcome
                        .operations
                        .push(Operation::Data(DataOp::DeleteRecord { record_id: del_rid }));
                }
                outcome.diffs.push(MergeDiffItem {
                    record_id: Some(del_rid),
                    block_name: block_name.clone(),
                    row_1based: 0,
                    col_name: "*".to_string(),
                    old_value: doc.readable_record_address(del_rid),
                    new_value: String::new(),
                    kind: MergeDiffKind::Delete,
                });
            }
        }
    }

    if error_policy == ImportErrorPolicy::AbortAll && outcome.error_count > 0 {
        outcome.operations.clear();
    }

    progress(total_sources, total_sources);
    Ok(outcome)
}

fn align_choice_to_scalar_kind(
    choice: ExcelColumnTypeChoice,
    kind: Option<ScalarKind>,
) -> ExcelColumnTypeChoice {
    match kind {
        Some(ScalarKind::Number) => match choice {
            ExcelColumnTypeChoice::Integer
            | ExcelColumnTypeChoice::Decimal
            | ExcelColumnTypeChoice::Currency
            | ExcelColumnTypeChoice::Percent => choice,
            _ => ExcelColumnTypeChoice::Decimal,
        },
        Some(ScalarKind::Date) => ExcelColumnTypeChoice::Date,
        Some(ScalarKind::Boolean) => ExcelColumnTypeChoice::Boolean,
        Some(ScalarKind::Text) => ExcelColumnTypeChoice::GeneralText,
        None => choice,
    }
}

fn normalized_link_key_with_case(cell: &Data, case_insensitive: bool) -> String {
    if case_insensitive {
        normalized_link_key_from_cell(cell)
    } else {
        match cell {
            Data::Int(v) => v.to_string(),
            Data::Float(v) => {
                if v.fract() == 0.0 && v.is_finite() {
                    format!("{v:.0}")
                } else {
                    v.to_string()
                }
            }
            Data::Bool(b) => if *b { "true" } else { "false" }.to_string(),
            _ => cell_to_preview_string(cell).trim().to_string(),
        }
    }
}

fn count_descendants(doc: &Document, rid: RecordId) -> usize {
    let Some(rec) = doc.record(rid) else {
        return 0;
    };
    let mut total = 0usize;
    for children in rec.child_lists.values() {
        for &cid in children {
            total += 1 + count_descendants(doc, cid);
        }
    }
    total
}

fn mark_subtree_deleted(doc: &Document, rid: RecordId, deleted_rids: &mut HashSet<RecordId>) {
    if !deleted_rids.insert(rid) {
        return;
    }
    if let Some(rec) = doc.record(rid) {
        for children in rec.child_lists.values() {
            for &cid in children {
                mark_subtree_deleted(doc, cid, deleted_rids);
            }
        }
    }
}

fn values_semantically_equal(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Null, Value::Null) => true,
        (Value::Number(da), Value::Number(db)) => da == db,
        (Value::Boolean(ba), Value::Boolean(bb)) => ba == bb,
        (Value::Date(da), Value::Date(db)) => da == db,
        (
            Value::DateTime {
                date: da,
                seconds: sa,
            },
            Value::DateTime {
                date: db,
                seconds: sb,
            },
        ) => da == db && sa == sb,
        (Value::Time(ta), Value::Time(tb)) => ta == tb,
        (Value::Duration(da), Value::Duration(db)) => da == db,
        (Value::Text(ta), Value::Text(tb)) => ta.trim() == tb.trim(),
        _ => a == b,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::excel_export::{export_document_to_xlsx, ExcelExportOptions};
    use crate::excel_import::{inspect_excel_sources, preview_excel_source};
    use nestor_core::synthetic::build_demo_document;
    use nestor_core::{Decimal, UndoHistory};
    use nestor_view::{ViewCache, ViewState};

    #[test]
    fn roundtrip_e43_1_2_3_levels_merge_makes_zero_changes() {
        let (doc, _ids) = build_demo_document();
        let view = ViewState::new();
        let cache = ViewCache::build(&doc, &view);

        let path = std::env::temp_dir().join(format!(
            "nestor_xl_e43_rt_{}.xlsx",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let cancel = AtomicBool::new(false);
        export_document_to_xlsx(
            &doc,
            &view,
            Some(&cache),
            &path,
            &ExcelExportOptions {
                export_uid_for_all_blocks: true,
                ..ExcelExportOptions::default()
            },
            &|_, _| {},
            &cancel,
        )
        .unwrap();

        let sources = inspect_excel_sources(&path).unwrap();
        let tables: Vec<_> = sources
            .into_iter()
            .filter(|s| s.source.kind == crate::excel_import::ExcelSourceKind::Table)
            .collect();
        // Pedido (nível 1), Itens (nível 2), Lotes (nível 3), Pagamentos (2), Anexos (2)
        let mut merge_specs: Vec<MergeSourceSpec> = Vec::new();
        let mut type_to_spec_idx: HashMap<TypeId, usize> = HashMap::new();
        for (tid, _) in doc.schema.preorder_types() {
            let td = doc.schema.type_def(tid).unwrap();
            let src = tables
                .iter()
                .find(|t| {
                    normalize_match_name(t.source.table_name.as_deref().unwrap_or(""))
                        == normalize_match_name(&format!("tb{}", td.name))
                        || normalize_match_name(&t.source.sheet_name)
                            == normalize_match_name(&td.name)
                })
                .unwrap();
            let prev = preview_excel_source(&path, &src.source, true, None, "Coluna").unwrap();
            let parent_src_idx = doc
                .schema
                .parent_of_type(tid)
                .and_then(|(ptid, _)| type_to_spec_idx.get(&ptid).copied());
            let link_col = parent_src_idx.and_then(|pi| {
                let p_name = normalize_match_name(&merge_specs[pi].source.sheet_name);
                prev.columns
                    .iter()
                    .find(|c| normalize_match_name(&c.source_name) == p_name)
                    .map(|c| c.source_index)
            });
            let cols = build_merge_column_configs(&doc, tid, &prev.columns, link_col);
            let keys = suggest_merge_keys(&doc, tid, &prev.columns);
            let cur_idx = merge_specs.len();
            type_to_spec_idx.insert(tid, cur_idx);
            merge_specs.push(MergeSourceSpec {
                source: src.source.clone(),
                has_header: true,
                header_row_1based: None,
                target_type: tid,
                parent_source_idx: parent_src_idx,
                link_source_col_idx: link_col,
                parent_link_target_field: None, // uid (I117)
                orphan_policy: OrphanPolicy::Error,
                match_keys: if keys.is_empty() {
                    // Fallback para folhas folha sem `uid` (ex.: Lotes/Pagamentos não têm filhos, então export_document_to_xlsx só gerou uid nos pais!)
                    prev.columns
                        .first()
                        .and_then(|c| {
                            td.scalar_fields()
                                .find(|f| {
                                    normalize_match_name(&f.name)
                                        == normalize_match_name(&c.source_name)
                                })
                                .map(|f| {
                                    vec![MergeKeyColumn {
                                        source_index: c.source_index,
                                        target_field: Some(f.id),
                                    }]
                                })
                        })
                        .unwrap_or_default()
                } else {
                    keys
                },
                case_insensitive_keys: true,
                existing_policy: MergeExistingPolicy::OverwriteNonEmpty,
                new_policy: MergeNewPolicy::Create,
                missing_policy: MergeMissingPolicy::Keep,
                dup_sheet_policy: MergeDuplicateSheetPolicy::UseFirst,
                dup_doc_policy: MergeDuplicateDocPolicy::UpdateFirst,
                replace_all_formulas: false,
                columns: cols,
            });
        }

        let outcome = build_merge_import_plan(
            &doc,
            &path,
            &merge_specs,
            ImportErrorPolicy::AbortAll,
            "R$",
            false,
            &|_, _| {},
            &cancel,
        )
        .unwrap();

        assert_eq!(outcome.inserted, 0, "diffs: {:?}", outcome.diffs);
        assert_eq!(outcome.updated, 0, "diffs: {:?}", outcome.diffs);
        assert_eq!(outcome.deleted, 0);
        assert!(outcome.operations.is_empty());

        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn merge_updates_records_preserves_formulas_and_enforces_uniqueness() {
        let (mut doc, ids) = build_demo_document();
        // Marca Cliente como obrigatório único (I126) + adiciona coluna calculada (I113)
        doc.schema
            .type_def_mut(ids.root_type)
            .unwrap()
            .field_mut(ids.ped_cliente)
            .unwrap()
            .unique_policy = UniquePolicy::Enforce;

        let mut calc = FieldDef::scalar("StatusCalc", nestor_core::ScalarKind::Text);
        let calc_fid = calc.id;
        calc.formula = Some("=\"FIXO\"".to_string());
        doc.schema
            .type_def_mut(ids.root_type)
            .unwrap()
            .fields
            .push(calc);

        let r0 = doc.root_records[0];
        let old_cli = doc
            .record(r0)
            .unwrap()
            .get_scalar(ids.ped_cliente)
            .to_raw_string();

        let path = std::env::temp_dir().join(format!(
            "nestor_xl_merge_upd_{}.xlsx",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut wb = rust_xlsxwriter::Workbook::new();
        let ws = wb.add_worksheet();
        ws.set_name("Pedido").unwrap();
        ws.write_string(0, 0, "uid").unwrap();
        ws.write_string(0, 1, "Cliente").unwrap();
        ws.write_string(0, 2, "StatusCalc").unwrap();
        // Atualiza r0 -> NovoCliente + tenta sobrescrever StatusCalc (deve ser preservada I113)
        ws.write_string(1, 0, r0.0.to_string()).unwrap();
        ws.write_string(1, 1, "Cliente Atualizado").unwrap();
        ws.write_string(1, 2, "TENTATIVA").unwrap();
        // Novo registro duplicando o mesmo cliente "Cliente Atualizado" -> erro de unicidade I126
        ws.write_string(2, 0, "").unwrap();
        ws.write_string(2, 1, old_cli.clone()).unwrap();
        wb.save(&path).unwrap();

        let prev = preview_excel_source(
            &path,
            &ExcelSourceRef::sheet("Pedido"),
            true,
            None,
            "Coluna",
        )
        .unwrap();
        let spec = MergeSourceSpec {
            source: ExcelSourceRef::sheet("Pedido"),
            has_header: true,
            header_row_1based: None,
            target_type: ids.root_type,
            parent_source_idx: None,
            link_source_col_idx: None,
            parent_link_target_field: None,
            orphan_policy: OrphanPolicy::Error,
            match_keys: vec![MergeKeyColumn {
                source_index: 0,
                target_field: None,
            }],
            case_insensitive_keys: true,
            existing_policy: MergeExistingPolicy::OverwriteNonEmpty,
            new_policy: MergeNewPolicy::Create,
            missing_policy: MergeMissingPolicy::Keep,
            dup_sheet_policy: MergeDuplicateSheetPolicy::UseFirst,
            dup_doc_policy: MergeDuplicateDocPolicy::UpdateFirst,
            replace_all_formulas: false,
            columns: build_merge_column_configs(&doc, ids.root_type, &prev.columns, None),
        };
        let cancel = AtomicBool::new(false);
        let outcome = build_merge_import_plan(
            &doc,
            &path,
            &[spec],
            ImportErrorPolicy::ImportValidOnly,
            "R$",
            false,
            &|_, _| {},
            &cancel,
        )
        .unwrap();

        assert_eq!(outcome.updated, 1);
        assert!(outcome.diffs.iter().any(|d| d.col_name == "Cliente"));
        assert!(!outcome.diffs.iter().any(|d| d.col_name == "StatusCalc"));
        // Aplicando o lote atômico + undo (I63)
        let mut hist = UndoHistory::new();
        let _ = Decimal::ZERO;
        hist.apply(&mut doc, Operation::Batch(outcome.operations), "Mesclar")
            .unwrap();
        assert_eq!(
            doc.record(r0).unwrap().get_scalar(ids.ped_cliente),
            &Value::Text("Cliente Atualizado".into())
        );
        assert!(!doc
            .cell_overrides
            .contains_key(&CellAddress::new(r0, calc_fid)));
        hist.undo(&mut doc).unwrap();
        assert_eq!(
            doc.record(r0).unwrap().get_scalar(ids.ped_cliente),
            &Value::Text(old_cli)
        );

        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn merge_new_record_with_formula_override_applies_cleanly() {
        let path = std::env::temp_dir().join(format!(
            "nestor_xl_merge_new_ovr_{}.xlsx",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let (mut doc, ids) = build_demo_document();
        let mut calc_f = nestor_core::FieldDef::scalar("StatusCalc", nestor_core::ScalarKind::Text);
        calc_f.formula = Some("\"AUTO\"".into());
        let calc_fid = calc_f.id;
        doc.schema
            .type_def_mut(ids.root_type)
            .unwrap()
            .fields
            .push(calc_f);

        let mut wb = rust_xlsxwriter::Workbook::new();
        let ws = wb.add_worksheet();
        ws.set_name("Pedido").unwrap();
        ws.write_string(0, 0, "uid").unwrap();
        ws.write_string(0, 1, "Cliente").unwrap();
        ws.write_string(0, 2, "StatusCalc").unwrap();
        // Novo registro (uid vazio) com valor manual para coluna calculada
        ws.write_string(1, 0, "").unwrap();
        ws.write_string(1, 1, "Cliente Override Novo").unwrap();
        ws.write_string(1, 2, "MANUAL").unwrap();
        wb.save(&path).unwrap();

        let prev = preview_excel_source(&path, &ExcelSourceRef::sheet("Pedido"), true, None, "Col")
            .unwrap();
        let mut cols = build_merge_column_configs(&doc, ids.root_type, &prev.columns, None);
        for c in &mut cols {
            if c.source_name == "StatusCalc" {
                c.include = true;
                c.allow_update = true;
                c.formula_policy = FormulaImportPolicy::ReplaceWithValue;
            }
        }
        let spec = MergeSourceSpec {
            source: ExcelSourceRef::sheet("Pedido"),
            has_header: true,
            header_row_1based: None,
            target_type: ids.root_type,
            parent_source_idx: None,
            link_source_col_idx: None,
            parent_link_target_field: None,
            orphan_policy: OrphanPolicy::Error,
            match_keys: vec![MergeKeyColumn {
                source_index: 0,
                target_field: None,
            }],
            case_insensitive_keys: true,
            existing_policy: MergeExistingPolicy::OverwriteNonEmpty,
            new_policy: MergeNewPolicy::Create,
            missing_policy: MergeMissingPolicy::Keep,
            dup_sheet_policy: MergeDuplicateSheetPolicy::UseFirst,
            dup_doc_policy: MergeDuplicateDocPolicy::UpdateFirst,
            replace_all_formulas: true,
            columns: cols,
        };
        let outcome = build_merge_import_plan(
            &doc,
            &path,
            &[spec],
            ImportErrorPolicy::ImportValidOnly,
            "R$",
            false,
            &|_, _| {},
            &AtomicBool::new(false),
        )
        .unwrap();
        let _ = std::fs::remove_file(&path);

        assert_eq!(outcome.inserted, 1);
        let mut hist = UndoHistory::new();
        hist.apply(&mut doc, Operation::Batch(outcome.operations), "Mesclar")
            .expect("SetCellOverride on newly inserted record must succeed");
        let last_root = *doc.root_records.last().unwrap();
        assert_eq!(
            doc.cell_overrides
                .get(&CellAddress::new(last_root, calc_fid)),
            Some(&CellOverride::Literal(Value::Text("MANUAL".into())))
        );
    }

    #[test]
    fn merge_child_block_with_unresolved_parent_preserves_single_root_invariant() {
        let path = std::env::temp_dir().join(format!(
            "nestor_xl_merge_child_root_{}.xlsx",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let (mut doc, ids) = build_demo_document();
        let mut wb = rust_xlsxwriter::Workbook::new();
        let ws = wb.add_worksheet();
        ws.set_name("Itens").unwrap();
        ws.write_string(0, 0, "uid").unwrap();
        ws.write_string(0, 1, "Produto").unwrap();
        ws.write_string(1, 0, "").unwrap();
        ws.write_string(1, 1, "Produto Órfão").unwrap();
        wb.save(&path).unwrap();

        let prev = preview_excel_source(&path, &ExcelSourceRef::sheet("Itens"), true, None, "Col")
            .unwrap();
        let spec = MergeSourceSpec {
            source: ExcelSourceRef::sheet("Itens"),
            has_header: true,
            header_row_1based: None,
            target_type: ids.item_type,
            parent_source_idx: None,
            link_source_col_idx: None,
            parent_link_target_field: None,
            orphan_policy: OrphanPolicy::Ignore,
            match_keys: vec![MergeKeyColumn {
                source_index: 0,
                target_field: None,
            }],
            case_insensitive_keys: true,
            existing_policy: MergeExistingPolicy::OverwriteNonEmpty,
            new_policy: MergeNewPolicy::Create,
            missing_policy: MergeMissingPolicy::Keep,
            dup_sheet_policy: MergeDuplicateSheetPolicy::UseFirst,
            dup_doc_policy: MergeDuplicateDocPolicy::UpdateFirst,
            replace_all_formulas: false,
            columns: build_merge_column_configs(&doc, ids.item_type, &prev.columns, None),
        };
        let outcome = build_merge_import_plan(
            &doc,
            &path,
            &[spec],
            ImportErrorPolicy::ImportValidOnly,
            "R$",
            false,
            &|_, _| {},
            &AtomicBool::new(false),
        )
        .unwrap();
        let _ = std::fs::remove_file(&path);

        let mut hist = UndoHistory::new();
        let _ = hist.apply(&mut doc, Operation::Batch(outcome.operations), "Mesclar");
        assert!(
            doc.root_records
                .iter()
                .all(|rid| doc.record(*rid).unwrap().type_id == doc.schema.root_type),
            "single-root invariant violated: child record inserted in doc.root_records"
        );
    }

    #[test]
    fn merge_delete_parent_excludes_deleted_parents_from_child_resolution() {
        let path = std::env::temp_dir().join(format!(
            "nestor_xl_merge_del_parent_{}.xlsx",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let (mut doc, ids) = build_demo_document();
        // Pedido 0 será ausente da aba Pedido (logo deletado); os outros continuam.
        let deleted_ped_uid = doc.root_records[0].0.to_string();
        let mut wb = rust_xlsxwriter::Workbook::new();
        let ws_p = wb.add_worksheet();
        ws_p.set_name("Pedido").unwrap();
        ws_p.write_string(0, 0, "uid").unwrap();
        ws_p.write_string(0, 1, "Cliente").unwrap();
        for (idx, rid) in doc.root_records.iter().enumerate().skip(1) {
            ws_p.write_string(idx as u32, 0, rid.0.to_string()).unwrap();
            ws_p.write_string(idx as u32, 1, format!("Cli {idx}"))
                .unwrap();
        }
        let ws_i = wb.add_worksheet();
        ws_i.set_name("Itens").unwrap();
        ws_i.write_string(0, 0, "uid").unwrap();
        ws_i.write_string(0, 1, "Pedido_uid").unwrap();
        ws_i.write_string(0, 2, "Produto").unwrap();
        // Filho novo tentando apontar para o pai deletado
        ws_i.write_string(1, 0, "").unwrap();
        ws_i.write_string(1, 1, &deleted_ped_uid).unwrap();
        ws_i.write_string(1, 2, "Item para Pai Excluído").unwrap();
        wb.save(&path).unwrap();

        let prev_p =
            preview_excel_source(&path, &ExcelSourceRef::sheet("Pedido"), true, None, "Col")
                .unwrap();
        let prev_i =
            preview_excel_source(&path, &ExcelSourceRef::sheet("Itens"), true, None, "Col")
                .unwrap();
        let spec_p = MergeSourceSpec {
            source: ExcelSourceRef::sheet("Pedido"),
            has_header: true,
            header_row_1based: None,
            target_type: ids.root_type,
            parent_source_idx: None,
            link_source_col_idx: None,
            parent_link_target_field: None,
            orphan_policy: OrphanPolicy::Error,
            match_keys: vec![MergeKeyColumn {
                source_index: 0,
                target_field: None,
            }],
            case_insensitive_keys: true,
            existing_policy: MergeExistingPolicy::OverwriteNonEmpty,
            new_policy: MergeNewPolicy::Create,
            missing_policy: MergeMissingPolicy::Delete,
            dup_sheet_policy: MergeDuplicateSheetPolicy::UseFirst,
            dup_doc_policy: MergeDuplicateDocPolicy::UpdateFirst,
            replace_all_formulas: false,
            columns: build_merge_column_configs(&doc, ids.root_type, &prev_p.columns, None),
        };
        let mut cols_i = build_merge_column_configs(&doc, ids.item_type, &prev_i.columns, None);
        for c in &mut cols_i {
            if c.source_name == "Pedido_uid" {
                c.include = false;
            }
        }
        let spec_i = MergeSourceSpec {
            source: ExcelSourceRef::sheet("Itens"),
            has_header: true,
            header_row_1based: None,
            target_type: ids.item_type,
            parent_source_idx: Some(0),
            link_source_col_idx: Some(1),
            parent_link_target_field: None,
            orphan_policy: OrphanPolicy::Ignore,
            match_keys: vec![MergeKeyColumn {
                source_index: 0,
                target_field: None,
            }],
            case_insensitive_keys: true,
            existing_policy: MergeExistingPolicy::OverwriteNonEmpty,
            new_policy: MergeNewPolicy::Create,
            missing_policy: MergeMissingPolicy::Keep,
            dup_sheet_policy: MergeDuplicateSheetPolicy::UseFirst,
            dup_doc_policy: MergeDuplicateDocPolicy::UpdateFirst,
            replace_all_formulas: false,
            columns: cols_i,
        };
        let outcome = build_merge_import_plan(
            &doc,
            &path,
            &[spec_p, spec_i],
            ImportErrorPolicy::ImportValidOnly,
            "R$",
            false,
            &|_, _| {},
            &AtomicBool::new(false),
        )
        .unwrap();
        let _ = std::fs::remove_file(&path);

        let mut hist = UndoHistory::new();
        hist.apply(&mut doc, Operation::Batch(outcome.operations), "Mesclar")
            .expect("merge batch must not reference parents deleted earlier in the batch");
    }

    #[test]
    fn merge_import_valid_only_skips_invalid_rows_without_writing_value_invalid_i07() {
        let (mut doc, ids) = build_demo_document();
        let path = std::env::temp_dir().join(format!(
            "nestor_xl_merge_inv_row_{}.xlsx",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut wb = rust_xlsxwriter::Workbook::new();
        let ws = wb.add_worksheet();
        ws.set_name("Itens").unwrap();
        ws.write_string(0, 0, "uid").unwrap();
        ws.write_string(0, 1, "Qtde").unwrap();
        let r0 = doc.root_records[0];
        let item0 = doc.record(r0).unwrap().children(ids.ped_itens)[0];
        let item1 = doc.record(r0).unwrap().children(ids.ped_itens)[1];
        ws.write_string(1, 0, item0.0.to_string()).unwrap();
        ws.write_number(1, 1, 77.0).unwrap();
        ws.write_string(2, 0, item1.0.to_string()).unwrap();
        ws.write_string(2, 1, "INVALIDO").unwrap();
        wb.save(&path).unwrap();

        let prev = preview_excel_source(&path, &ExcelSourceRef::sheet("Itens"), true, None, "Col")
            .unwrap();
        let mut cols = build_merge_column_configs(&doc, ids.item_type, &prev.columns, None);
        for c in &mut cols {
            if c.source_name == "Qtde" {
                c.choice = ExcelColumnTypeChoice::Decimal;
                c.action = AppendColumnAction::MapToExisting(ids.item_qtde);
            }
        }
        let spec = MergeSourceSpec {
            source: ExcelSourceRef::sheet("Itens"),
            has_header: true,
            header_row_1based: None,
            target_type: ids.item_type,
            parent_source_idx: None,
            link_source_col_idx: None,
            parent_link_target_field: None,
            orphan_policy: OrphanPolicy::Error,
            match_keys: vec![MergeKeyColumn {
                source_index: 0,
                target_field: None,
            }],
            case_insensitive_keys: true,
            existing_policy: MergeExistingPolicy::OverwriteNonEmpty,
            new_policy: MergeNewPolicy::Ignore,
            missing_policy: MergeMissingPolicy::Keep,
            dup_sheet_policy: MergeDuplicateSheetPolicy::UseFirst,
            dup_doc_policy: MergeDuplicateDocPolicy::UpdateFirst,
            replace_all_formulas: false,
            columns: cols,
        };
        let outcome = build_merge_import_plan(
            &doc,
            &path,
            &[spec],
            ImportErrorPolicy::ImportValidOnly,
            "R$",
            false,
            &|_, _| {},
            &AtomicBool::new(false),
        )
        .unwrap();
        let _ = std::fs::remove_file(&path);

        assert_eq!(outcome.error_count, 1);
        assert_eq!(outcome.updated, 1);
        let mut hist = UndoHistory::new();
        hist.apply(&mut doc, Operation::Batch(outcome.operations), "Mesclar")
            .unwrap();
        assert_eq!(
            doc.record(item0).unwrap().get_scalar(ids.item_qtde),
            &Value::Number(Decimal::from_i64(77))
        );
        assert!(
            !doc.record(item1)
                .unwrap()
                .get_scalar(ids.item_qtde)
                .is_invalid(),
            "linha com erro não deve gravar Value::Invalid em ImportValidOnly"
        );
    }

    #[test]
    fn merge_create_empty_parent_creates_root_and_links_child_i07() {
        let (mut doc, ids) = build_demo_document();
        let path = std::env::temp_dir().join(format!(
            "nestor_xl_merge_empty_parent_{}.xlsx",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut wb = rust_xlsxwriter::Workbook::new();
        let ws_p = wb.add_worksheet();
        ws_p.set_name("Pedido").unwrap();
        ws_p.write_string(0, 0, "Cliente").unwrap();
        ws_p.write_string(1, 0, "ClienteExistenteX").unwrap();
        let ws_i = wb.add_worksheet();
        ws_i.set_name("Itens").unwrap();
        ws_i.write_string(0, 0, "Pedido").unwrap();
        ws_i.write_string(0, 1, "Produto").unwrap();
        ws_i.write_string(1, 0, "ClienteCriadoPorOrfao").unwrap();
        ws_i.write_string(1, 1, "Webcam").unwrap();
        wb.save(&path).unwrap();

        let prev_p =
            preview_excel_source(&path, &ExcelSourceRef::sheet("Pedido"), true, None, "Col")
                .unwrap();
        let prev_i =
            preview_excel_source(&path, &ExcelSourceRef::sheet("Itens"), true, None, "Col")
                .unwrap();
        let spec_p = MergeSourceSpec {
            source: ExcelSourceRef::sheet("Pedido"),
            has_header: true,
            header_row_1based: None,
            target_type: ids.root_type,
            parent_source_idx: None,
            link_source_col_idx: None,
            parent_link_target_field: None,
            orphan_policy: OrphanPolicy::Error,
            match_keys: vec![MergeKeyColumn {
                source_index: 0,
                target_field: Some(ids.ped_cliente),
            }],
            case_insensitive_keys: true,
            existing_policy: MergeExistingPolicy::DoNotChange,
            new_policy: MergeNewPolicy::Ignore,
            missing_policy: MergeMissingPolicy::Keep,
            dup_sheet_policy: MergeDuplicateSheetPolicy::UseFirst,
            dup_doc_policy: MergeDuplicateDocPolicy::UpdateFirst,
            replace_all_formulas: false,
            columns: build_merge_column_configs(&doc, ids.root_type, &prev_p.columns, None),
        };
        let spec_i = MergeSourceSpec {
            source: ExcelSourceRef::sheet("Itens"),
            has_header: true,
            header_row_1based: None,
            target_type: ids.item_type,
            parent_source_idx: Some(0),
            link_source_col_idx: Some(0),
            parent_link_target_field: Some(ids.ped_cliente),
            orphan_policy: OrphanPolicy::CreateEmptyParent,
            match_keys: vec![MergeKeyColumn {
                source_index: 1,
                target_field: Some(ids.item_prod),
            }],
            case_insensitive_keys: true,
            existing_policy: MergeExistingPolicy::OverwriteNonEmpty,
            new_policy: MergeNewPolicy::Create,
            missing_policy: MergeMissingPolicy::Keep,
            dup_sheet_policy: MergeDuplicateSheetPolicy::UseFirst,
            dup_doc_policy: MergeDuplicateDocPolicy::UpdateFirst,
            replace_all_formulas: false,
            columns: build_merge_column_configs(&doc, ids.item_type, &prev_i.columns, Some(0)),
        };
        let roots_before = doc.root_records.len();
        let outcome = build_merge_import_plan(
            &doc,
            &path,
            &[spec_p, spec_i],
            ImportErrorPolicy::AbortAll,
            "R$",
            false,
            &|_, _| {},
            &AtomicBool::new(false),
        )
        .unwrap();
        let _ = std::fs::remove_file(&path);

        assert_eq!(
            outcome.error_count, 0,
            "CreateEmptyParent não deve falhar: {:?}",
            outcome.validation_errors
        );
        let mut hist = UndoHistory::new();
        hist.apply(&mut doc, Operation::Batch(outcome.operations), "Mesclar")
            .unwrap();
        assert_eq!(doc.root_records.len(), roots_before + 1);
        let created_root = *doc.root_records.last().unwrap();
        assert_eq!(
            doc.record(created_root)
                .unwrap()
                .get_scalar(ids.ped_cliente),
            &Value::Text("ClienteCriadoPorOrfao".into())
        );
        let children = doc.record(created_root).unwrap().children(ids.ped_itens);
        assert_eq!(children.len(), 1);
        assert_eq!(
            doc.record(children[0]).unwrap().get_scalar(ids.item_prod),
            &Value::Text("Webcam".into())
        );
    }

    #[test]
    fn merge_child_resolution_respects_case_sensitive_and_composite_parent_keys_i07() {
        let (mut doc, ids) = build_demo_document();
        let code_f = FieldDef::scalar("Codigo", ScalarKind::Text);
        let code_fid = code_f.id;
        doc.schema
            .type_def_mut(ids.root_type)
            .unwrap()
            .fields
            .push(code_f);
        let path = std::env::temp_dir().join(format!(
            "nestor_xl_merge_case_{}.xlsx",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut wb = rust_xlsxwriter::Workbook::new();
        let ws_p = wb.add_worksheet();
        ws_p.set_name("Pedido").unwrap();
        ws_p.write_string(0, 0, "Codigo").unwrap();
        ws_p.write_string(0, 1, "Cliente").unwrap();
        ws_p.write_string(1, 0, "CASE-1").unwrap();
        ws_p.write_string(1, 1, "Maiuscula").unwrap();
        ws_p.write_string(2, 0, "case-1").unwrap();
        ws_p.write_string(2, 1, "Minuscula").unwrap();

        let ws_i = wb.add_worksheet();
        ws_i.set_name("Itens").unwrap();
        ws_i.write_string(0, 0, "PedidoCod").unwrap();
        ws_i.write_string(0, 1, "Produto").unwrap();
        ws_i.write_string(1, 0, "CASE-1").unwrap();
        ws_i.write_string(1, 1, "ProdUpper").unwrap();
        ws_i.write_string(2, 0, "case-1").unwrap();
        ws_i.write_string(2, 1, "ProdLower").unwrap();
        wb.save(&path).unwrap();

        let prev_p =
            preview_excel_source(&path, &ExcelSourceRef::sheet("Pedido"), true, None, "Col")
                .unwrap();
        let prev_i =
            preview_excel_source(&path, &ExcelSourceRef::sheet("Itens"), true, None, "Col")
                .unwrap();
        let spec_p = MergeSourceSpec {
            source: ExcelSourceRef::sheet("Pedido"),
            has_header: true,
            header_row_1based: None,
            target_type: ids.root_type,
            parent_source_idx: None,
            link_source_col_idx: None,
            parent_link_target_field: None,
            orphan_policy: OrphanPolicy::Error,
            // Chave composta no pai diferente de parent_link_target_field!
            match_keys: vec![
                MergeKeyColumn {
                    source_index: 0,
                    target_field: Some(code_fid),
                },
                MergeKeyColumn {
                    source_index: 1,
                    target_field: Some(ids.ped_cliente),
                },
            ],
            case_insensitive_keys: false,
            existing_policy: MergeExistingPolicy::OverwriteNonEmpty,
            new_policy: MergeNewPolicy::Create,
            missing_policy: MergeMissingPolicy::Keep,
            dup_sheet_policy: MergeDuplicateSheetPolicy::Error,
            dup_doc_policy: MergeDuplicateDocPolicy::Error,
            replace_all_formulas: false,
            columns: build_merge_column_configs(&doc, ids.root_type, &prev_p.columns, None),
        };
        let spec_i = MergeSourceSpec {
            source: ExcelSourceRef::sheet("Itens"),
            has_header: true,
            header_row_1based: None,
            target_type: ids.item_type,
            parent_source_idx: Some(0),
            link_source_col_idx: Some(0),
            parent_link_target_field: Some(code_fid),
            orphan_policy: OrphanPolicy::Error,
            match_keys: vec![MergeKeyColumn {
                source_index: 1,
                target_field: Some(ids.item_prod),
            }],
            case_insensitive_keys: false,
            existing_policy: MergeExistingPolicy::OverwriteNonEmpty,
            new_policy: MergeNewPolicy::Create,
            missing_policy: MergeMissingPolicy::Keep,
            dup_sheet_policy: MergeDuplicateSheetPolicy::Error,
            dup_doc_policy: MergeDuplicateDocPolicy::Error,
            replace_all_formulas: false,
            columns: build_merge_column_configs(&doc, ids.item_type, &prev_i.columns, Some(0)),
        };
        let outcome = build_merge_import_plan(
            &doc,
            &path,
            &[spec_p, spec_i],
            ImportErrorPolicy::AbortAll,
            "R$",
            false,
            &|_, _| {},
            &AtomicBool::new(false),
        )
        .unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(outcome.error_count, 0, "{:?}", outcome.validation_errors);

        let mut hist = UndoHistory::new();
        hist.apply(&mut doc, Operation::Batch(outcome.operations), "Mesclar")
            .unwrap();

        let p_upper = doc
            .iter_records()
            .find(|r| {
                r.type_id == ids.root_type
                    && r.get_scalar(code_fid) == &Value::Text("CASE-1".into())
            })
            .expect("pai CASE-1");
        let p_lower = doc
            .iter_records()
            .find(|r| {
                r.type_id == ids.root_type
                    && r.get_scalar(code_fid) == &Value::Text("case-1".into())
            })
            .expect("pai case-1");
        assert_eq!(
            p_upper
                .children(ids.ped_itens)
                .iter()
                .map(|cid| doc.record(*cid).unwrap().get_scalar(ids.item_prod).clone())
                .collect::<Vec<_>>(),
            vec![Value::Text("ProdUpper".into())]
        );
        assert_eq!(
            p_lower
                .children(ids.ped_itens)
                .iter()
                .map(|cid| doc.record(*cid).unwrap().get_scalar(ids.item_prod).clone())
                .collect::<Vec<_>>(),
            vec![Value::Text("ProdLower".into())]
        );
    }

    #[test]
    fn merge_map_to_existing_uses_target_schema_scalar_kind_i07() {
        let (doc, ids) = build_demo_document();
        let path = std::env::temp_dir().join(format!(
            "nestor_xl_merge_kind_{}.xlsx",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut wb = rust_xlsxwriter::Workbook::new();
        let ws = wb.add_worksheet();
        ws.set_name("Itens").unwrap();
        ws.write_string(0, 0, "uid").unwrap();
        ws.write_string(0, 1, "Qtde").unwrap();
        let r0 = doc.root_records[0];
        let item0 = doc.record(r0).unwrap().children(ids.ped_itens)[0];
        let item1 = doc.record(r0).unwrap().children(ids.ped_itens)[1];
        ws.write_string(1, 0, item0.0.to_string()).unwrap();
        ws.write_string(1, 1, "15").unwrap();
        ws.write_string(2, 0, item1.0.to_string()).unwrap();
        ws.write_string(2, 1, "nao_numero").unwrap();
        wb.save(&path).unwrap();

        let prev = preview_excel_source(&path, &ExcelSourceRef::sheet("Itens"), true, None, "Col")
            .unwrap();
        // Simula coluna inferida/escolhida inicialmente como GeneralText mas mapeada para Qtde (Number)
        let mut cols = build_merge_column_configs(&doc, ids.item_type, &prev.columns, None);
        for c in &mut cols {
            if c.source_name == "Qtde" {
                c.choice = ExcelColumnTypeChoice::GeneralText;
                c.action = AppendColumnAction::MapToExisting(ids.item_qtde);
            }
        }
        let spec = MergeSourceSpec {
            source: ExcelSourceRef::sheet("Itens"),
            has_header: true,
            header_row_1based: None,
            target_type: ids.item_type,
            parent_source_idx: None,
            link_source_col_idx: None,
            parent_link_target_field: None,
            orphan_policy: OrphanPolicy::Error,
            match_keys: vec![MergeKeyColumn {
                source_index: 0,
                target_field: None,
            }],
            case_insensitive_keys: true,
            existing_policy: MergeExistingPolicy::OverwriteNonEmpty,
            new_policy: MergeNewPolicy::Ignore,
            missing_policy: MergeMissingPolicy::Keep,
            dup_sheet_policy: MergeDuplicateSheetPolicy::UseFirst,
            dup_doc_policy: MergeDuplicateDocPolicy::UpdateFirst,
            replace_all_formulas: false,
            columns: cols,
        };
        let outcome = build_merge_import_plan(
            &doc,
            &path,
            &[spec],
            ImportErrorPolicy::ImportValidOnly,
            "R$",
            false,
            &|_, _| {},
            &AtomicBool::new(false),
        )
        .unwrap();
        let _ = std::fs::remove_file(&path);

        assert_eq!(
            outcome.error_count, 1,
            "texto inválido para campo Number deve gerar erro"
        );
        assert!(
            outcome
                .diffs
                .iter()
                .any(|d| d.col_name == "Qtde" && d.new_value == "15"),
            "deveria atualizar item0 com Number(15)"
        );
        let mut doc_applied = doc;
        let mut hist = UndoHistory::new();
        hist.apply(
            &mut doc_applied,
            Operation::Batch(outcome.operations),
            "Mesclar",
        )
        .unwrap();
        assert_eq!(
            doc_applied.record(item0).unwrap().get_scalar(ids.item_qtde),
            &Value::Number(Decimal::from_i64(15))
        );
    }
}
