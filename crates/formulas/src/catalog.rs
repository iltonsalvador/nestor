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

//! Catálogo completo de funções (PT-BR, EN e forma canônica), assinaturas e ajuda `F1`.
//!
//! Centraliza nomes canônicos, aridade e flags semânticas (`uses_visible_scope`,
//! `uses_sibling_position`, `is_volatile`), obtendo nomes localizados, aliases, parâmetros,
//! descrições e exemplos de `nestor-i18n` (`docs/07-formulas.md`).

use nestor_i18n::{FormulaFuncStrings, Locale};
use std::collections::HashMap;
use std::sync::OnceLock;

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum FuncCategory {
    Aggregation,
    Conditional,
    Logical,
    Lookup,
    Text,
    DateTime,
    Math,
    Statistics,
    Positional,
}

impl FuncCategory {
    #[must_use]
    pub const fn all() -> &'static [Self] {
        &[
            Self::Aggregation,
            Self::Conditional,
            Self::Logical,
            Self::Lookup,
            Self::Text,
            Self::DateTime,
            Self::Math,
            Self::Statistics,
            Self::Positional,
        ]
    }

    #[must_use]
    pub fn label_for_locale(self, locale: Locale) -> &'static str {
        let cats = &locale.strings().formulas.categories;
        match self {
            Self::Aggregation => cats.aggregation.as_str(),
            Self::Conditional => cats.conditional.as_str(),
            Self::Logical => cats.logical.as_str(),
            Self::Lookup => cats.lookup.as_str(),
            Self::Text => cats.text.as_str(),
            Self::DateTime => cats.date_time.as_str(),
            Self::Math => cats.math.as_str(),
            Self::Statistics => cats.statistics.as_str(),
            Self::Positional => cats.positional.as_str(),
        }
    }

    #[must_use]
    pub fn label(self, is_en: bool) -> &'static str {
        self.label_for_locale(if is_en { Locale::En } else { Locale::PtBr })
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum FuncId {
    All,
    SameParent,
    Sum,
    SumVisible,
    Average,
    AverageVisible,
    Min,
    MinVisible,
    Max,
    MaxVisible,
    Count,
    CountVisible,
    CountNum,
    CountNumVisible,
    Distinct,
    DistinctVisible,
    SumIf,
    SumIfs,
    CountIf,
    CountIfs,
    AverageIf,
    AverageIfs,
    MaxIfs,
    MinIfs,
    If,
    And,
    Or,
    Not,
    IfError,
    IsBlank,
    Lookup,
    Filter,
    Concat,
    Left,
    Right,
    Mid,
    Upper,
    Lower,
    Trim,
    Len,
    Text,
    Today,
    Now,
    Date,
    Year,
    Month,
    Day,
    Hour,
    Minute,
    Second,
    Days,
    Edate,
    Round,
    RoundUp,
    RoundDown,
    Abs,
    Mod,
    Power,
    Sqrt,
    Median,
    Mode,
    Stdev,
    Percentile,
    RowNum,
    Siblings,
    RunningSum,
}

#[derive(Copy, Clone, Debug)]
pub struct FuncMeta {
    pub id: FuncId,
    pub canonical: &'static str,
    pub category: FuncCategory,
    pub min_args: usize,
    pub max_args: Option<usize>,
    pub is_volatile: bool,
    pub uses_visible_scope: bool,
    pub uses_sibling_position: bool,
}

impl FuncMeta {
    #[must_use]
    pub fn localized_entry(&self, locale: Locale) -> &'static FormulaFuncStrings {
        locale
            .strings()
            .formulas
            .functions
            .get(self.canonical)
            .unwrap_or_else(|| {
                panic!(
                    "função '{}' ausente no pacote de idioma '{}'",
                    self.canonical,
                    locale.code()
                )
            })
    }

    #[must_use]
    pub fn name_for_locale(&self, locale: Locale) -> &'static str {
        self.localized_entry(locale).name.as_str()
    }

    #[must_use]
    pub fn localized_name(&self, is_en: bool) -> &'static str {
        self.name_for_locale(if is_en { Locale::En } else { Locale::PtBr })
    }

    #[must_use]
    pub fn aliases_for_locale(&self, locale: Locale) -> &'static [String] {
        self.localized_entry(locale).aliases.as_slice()
    }

    #[must_use]
    pub fn aliases(&self, is_en: bool) -> &'static [String] {
        self.aliases_for_locale(if is_en { Locale::En } else { Locale::PtBr })
    }

    #[must_use]
    pub fn params_for_locale(&self, locale: Locale) -> &'static [String] {
        self.localized_entry(locale).params.as_slice()
    }

    #[must_use]
    pub fn params(&self, is_en: bool) -> &'static [String] {
        self.params_for_locale(if is_en { Locale::En } else { Locale::PtBr })
    }

    #[must_use]
    pub fn signature_for_locale(&self, locale: Locale) -> String {
        let name = self.name_for_locale(locale);
        let sep = if locale.uses_decimal_comma() {
            "; "
        } else {
            ", "
        };
        let params = self.params_for_locale(locale);
        format!("{name}({})", params.join(sep))
    }

    #[must_use]
    pub fn signature(&self, is_en: bool) -> String {
        self.signature_for_locale(if is_en { Locale::En } else { Locale::PtBr })
    }

    #[must_use]
    pub fn description_for_locale(&self, locale: Locale) -> &'static str {
        self.localized_entry(locale).description.as_str()
    }

    #[must_use]
    pub fn description(&self, is_en: bool) -> &'static str {
        self.description_for_locale(if is_en { Locale::En } else { Locale::PtBr })
    }

    #[must_use]
    pub fn example_for_locale(&self, locale: Locale) -> &'static str {
        self.localized_entry(locale).example.as_str()
    }

    #[must_use]
    pub fn example(&self, is_en: bool) -> &'static str {
        self.example_for_locale(if is_en { Locale::En } else { Locale::PtBr })
    }
}

macro_rules! fn_meta {
    (
        $id:ident, $canon:expr, $cat:ident, $min:expr, $max:expr
        $(, volatile = $vol:expr)?
        $(, visible = $vis:expr)?
        $(, sibling = $sib:expr)?
    ) => {
        FuncMeta {
            id: FuncId::$id,
            canonical: $canon,
            category: FuncCategory::$cat,
            min_args: $min,
            max_args: $max,
            is_volatile: false $(|| $vol)?,
            uses_visible_scope: false $(|| $vis)?,
            uses_sibling_position: false $(|| $sib)?,
        }
    };
}

pub static FUNCTION_CATALOG: &[FuncMeta] = &[
    fn_meta!(All, "ALL", Lookup, 1, Some(1)),
    fn_meta!(SameParent, "ALL_PARENT", Lookup, 1, Some(1)),
    fn_meta!(Sum, "SUM", Aggregation, 1, None),
    fn_meta!(
        SumVisible,
        "SUM_VISIBLE",
        Aggregation,
        1,
        None,
        visible = true
    ),
    fn_meta!(Average, "AVERAGE", Aggregation, 1, None),
    fn_meta!(
        AverageVisible,
        "AVERAGE_VISIBLE",
        Aggregation,
        1,
        None,
        visible = true
    ),
    fn_meta!(Min, "MIN", Aggregation, 1, None),
    fn_meta!(
        MinVisible,
        "MIN_VISIBLE",
        Aggregation,
        1,
        None,
        visible = true
    ),
    fn_meta!(Max, "MAX", Aggregation, 1, None),
    fn_meta!(
        MaxVisible,
        "MAX_VISIBLE",
        Aggregation,
        1,
        None,
        visible = true
    ),
    fn_meta!(Count, "COUNT", Aggregation, 1, None),
    fn_meta!(
        CountVisible,
        "COUNT_VISIBLE",
        Aggregation,
        1,
        None,
        visible = true
    ),
    fn_meta!(CountNum, "COUNTNUM", Aggregation, 1, None),
    fn_meta!(
        CountNumVisible,
        "COUNTNUM_VISIBLE",
        Aggregation,
        1,
        None,
        visible = true
    ),
    fn_meta!(Distinct, "DISTINCT", Aggregation, 1, Some(1)),
    fn_meta!(
        DistinctVisible,
        "DISTINCT_VISIBLE",
        Aggregation,
        1,
        Some(1),
        visible = true
    ),
    fn_meta!(SumIf, "SUMIF", Conditional, 2, Some(3)),
    fn_meta!(SumIfs, "SUMIFS", Conditional, 3, None),
    fn_meta!(CountIf, "COUNTIF", Conditional, 2, Some(2)),
    fn_meta!(CountIfs, "COUNTIFS", Conditional, 2, None),
    fn_meta!(AverageIf, "AVERAGEIF", Conditional, 2, Some(3)),
    fn_meta!(AverageIfs, "AVERAGEIFS", Conditional, 3, None),
    fn_meta!(MaxIfs, "MAXIFS", Conditional, 3, None),
    fn_meta!(MinIfs, "MINIFS", Conditional, 3, None),
    fn_meta!(If, "IF", Logical, 2, Some(3)),
    fn_meta!(And, "AND", Logical, 1, None),
    fn_meta!(Or, "OR", Logical, 1, None),
    fn_meta!(Not, "NOT", Logical, 1, Some(1)),
    fn_meta!(IfError, "IFERROR", Logical, 2, Some(2)),
    fn_meta!(IsBlank, "ISBLANK", Logical, 1, Some(1)),
    fn_meta!(Lookup, "LOOKUP", Lookup, 3, Some(3)),
    fn_meta!(Filter, "FILTER", Lookup, 2, Some(2)),
    fn_meta!(Concat, "CONCAT", Text, 1, None),
    fn_meta!(Left, "LEFT", Text, 1, Some(2)),
    fn_meta!(Right, "RIGHT", Text, 1, Some(2)),
    fn_meta!(Mid, "MID", Text, 3, Some(3)),
    fn_meta!(Upper, "UPPER", Text, 1, Some(1)),
    fn_meta!(Lower, "LOWER", Text, 1, Some(1)),
    fn_meta!(Trim, "TRIM", Text, 1, Some(1)),
    fn_meta!(Len, "LEN", Text, 1, Some(1)),
    fn_meta!(Text, "TEXT", Text, 2, Some(2)),
    fn_meta!(Today, "TODAY", DateTime, 0, Some(0), volatile = true),
    fn_meta!(Now, "NOW", DateTime, 0, Some(0), volatile = true),
    fn_meta!(Date, "DATE", DateTime, 3, Some(3)),
    fn_meta!(Year, "YEAR", DateTime, 1, Some(1)),
    fn_meta!(Month, "MONTH", DateTime, 1, Some(1)),
    fn_meta!(Day, "DAY", DateTime, 1, Some(1)),
    fn_meta!(Hour, "HOUR", DateTime, 1, Some(1)),
    fn_meta!(Minute, "MINUTE", DateTime, 1, Some(1)),
    fn_meta!(Second, "SECOND", DateTime, 1, Some(1)),
    fn_meta!(Days, "DAYS", DateTime, 2, Some(2)),
    fn_meta!(Edate, "EDATE", DateTime, 2, Some(2)),
    fn_meta!(Round, "ROUND", Math, 2, Some(2)),
    fn_meta!(RoundUp, "ROUNDUP", Math, 2, Some(2)),
    fn_meta!(RoundDown, "ROUNDDOWN", Math, 2, Some(2)),
    fn_meta!(Abs, "ABS", Math, 1, Some(1)),
    fn_meta!(Mod, "MOD", Math, 2, Some(2)),
    fn_meta!(Power, "POWER", Math, 2, Some(2)),
    fn_meta!(Sqrt, "SQRT", Math, 1, Some(1)),
    fn_meta!(Median, "MEDIAN", Statistics, 1, None),
    fn_meta!(Mode, "MODE", Statistics, 1, None),
    fn_meta!(Stdev, "STDEV", Statistics, 1, None),
    fn_meta!(Percentile, "PERCENTILE", Statistics, 2, Some(2)),
    fn_meta!(RowNum, "ROWNUM", Positional, 0, Some(0), sibling = true),
    fn_meta!(Siblings, "SIBLINGS", Positional, 0, Some(0), sibling = true),
    fn_meta!(
        RunningSum,
        "RUNNINGSUM",
        Positional,
        1,
        Some(1),
        sibling = true
    ),
];

#[must_use]
pub fn func_meta(id: FuncId) -> &'static FuncMeta {
    FUNCTION_CATALOG
        .iter()
        .find(|m| m.id == id)
        .expect("toda FuncId deve estar em FUNCTION_CATALOG")
}

#[must_use]
pub fn lookup_func_by_name(raw: &str) -> Option<&'static FuncMeta> {
    static INDEX: OnceLock<HashMap<String, &'static FuncMeta>> = OnceLock::new();
    let map = INDEX.get_or_init(|| {
        let mut out = HashMap::with_capacity(FUNCTION_CATALOG.len() * 4);
        for meta in FUNCTION_CATALOG {
            out.entry(meta.canonical.trim().to_uppercase())
                .or_insert(meta);
            for &loc in Locale::all() {
                if let Some(entry) = loc.strings().formulas.functions.get(meta.canonical) {
                    out.entry(entry.name.trim().to_uppercase()).or_insert(meta);
                    for alias in &entry.aliases {
                        out.entry(alias.trim().to_uppercase()).or_insert(meta);
                    }
                }
            }
        }
        out
    });
    let norm = raw.trim().to_uppercase();
    map.get(&norm).copied()
}
