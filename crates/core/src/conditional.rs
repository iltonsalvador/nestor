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

//! Modelo de regras de formatação condicional por coluna (`0.4.0` / `.eda` v6).
//!
//! Suporta destaque de célula/texto (incluindo fórmulas personalizadas), escalas de 2 e 3
//! cores, barras de dados sólidas/gradiente e conjuntos de ícones/semáforos, com escopo
//! estatístico configurável no bloco inteiro (`Block`) ou dentro do registro pai (`WithinParent`).

use crate::decimal::Decimal;
use crate::format_model::{ColorRgba, Format};
use crate::ids::{ConditionalFormatId, FieldId};
use crate::schema::UniqueScope;
use serde::{Deserialize, Serialize};

fn default_true() -> bool {
    true
}

/// Filtro temporal relativo usado em regras de destaque condicional.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RelativeDateKind {
    Today,
    Yesterday,
    Tomorrow,
    Last7Days,
    ThisMonth,
    LastMonth,
    Overdue,
}

/// Condição avaliada em regras do tipo `Highlight`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HighlightCondition {
    GreaterThan(String),
    GreaterOrEqual(String),
    LessThan(String),
    LessOrEqual(String),
    Equal(String),
    NotEqual(String),
    Between {
        min: String,
        max: String,
    },
    NotBetween {
        min: String,
        max: String,
    },
    Contains(String),
    NotContains(String),
    StartsWith(String),
    EndsWith(String),
    DateRelative(RelativeDateKind),
    IsBlank,
    IsNotBlank,
    IsError,
    AboveAverage,
    BelowAverage,
    TopN(u32),
    BottomN(u32),
    TopPercent(u16),
    BottomPercent(u16),
    Duplicate,
    Unique,
    /// Fórmula canônica invariante de idioma (mesmo formato de `FieldDef::formula`).
    Formula(String),
}

/// Limite usado em escalas de cores, barras de dados e conjuntos de ícones.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThresholdValue {
    AutoMin,
    AutoMax,
    Number(Decimal),
    /// Percentual da amplitude `[min..max]` (`0..=100`).
    Percent(Decimal),
    /// Percentil estatístico (`0..=100`, ex.: `50` = mediana).
    Percentile(Decimal),
}

/// Ponto de parada de uma escala de cores.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ColorScaleStop {
    pub value: ThresholdValue,
    pub color: ColorRgba,
}

/// Estilo de preenchimento de uma barra de dados.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DataBarFill {
    Solid,
    #[default]
    Gradient,
}

/// Conjuntos de ícones vetoriais (semáforos, setas, indicadores, bandeiras, estrelas, sinal e quadrantes).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IconSetStyle {
    TrafficLights3,
    TrafficLights3Rimmed,
    TrafficLights4,
    Arrows3,
    Arrows4,
    Arrows5,
    Symbols3,
    Flags3,
    Stars3,
    Ratings4,
    Quarters5,
}

impl IconSetStyle {
    pub const ALL: &'static [Self] = &[
        Self::TrafficLights3,
        Self::TrafficLights3Rimmed,
        Self::TrafficLights4,
        Self::Arrows3,
        Self::Arrows4,
        Self::Arrows5,
        Self::Symbols3,
        Self::Flags3,
        Self::Stars3,
        Self::Ratings4,
        Self::Quarters5,
    ];

    /// Quantidade de níveis visuais (3, 4 ou 5) do conjunto.
    #[must_use]
    pub const fn level_count(self) -> usize {
        match self {
            Self::TrafficLights3
            | Self::TrafficLights3Rimmed
            | Self::Arrows3
            | Self::Symbols3
            | Self::Flags3
            | Self::Stars3 => 3,
            Self::TrafficLights4 | Self::Arrows4 | Self::Ratings4 => 4,
            Self::Arrows5 | Self::Quarters5 => 5,
        }
    }

    /// Limiares percentuais padrão em ordem crescente (`level_count() - 1` entradas).
    #[must_use]
    pub fn default_thresholds(self) -> Vec<IconThreshold> {
        let levels: &[i64] = match self.level_count() {
            3 => &[33, 67],
            4 => &[25, 50, 75],
            _ => &[20, 40, 60, 80],
        };
        levels
            .iter()
            .map(|&p| IconThreshold {
                value: ThresholdValue::Percent(Decimal::from_i64(p)),
                inclusive: true,
            })
            .collect()
    }
}

/// Limiar de transição entre níveis de um conjunto de ícones.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IconThreshold {
    pub value: ThresholdValue,
    /// `true` = `>=`, `false` = `>`.
    #[serde(default = "default_true")]
    pub inclusive: bool,
}

/// Definição específica de uma regra de formatação condicional.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConditionalRuleKind {
    Highlight {
        condition: HighlightCondition,
        style: Format,
    },
    ColorScale {
        min: ColorScaleStop,
        #[serde(default)]
        mid: Option<ColorScaleStop>,
        max: ColorScaleStop,
    },
    DataBar {
        min: ThresholdValue,
        max: ThresholdValue,
        #[serde(default)]
        fill: DataBarFill,
        color: ColorRgba,
        #[serde(default)]
        negative_color: Option<ColorRgba>,
        #[serde(default)]
        border_color: Option<ColorRgba>,
        #[serde(default = "default_true")]
        show_value: bool,
    },
    IconSet {
        style: IconSetStyle,
        /// `level_count() - 1` limiares em ordem crescente (do 2º nível até o maior).
        thresholds: Vec<IconThreshold>,
        #[serde(default)]
        reverse_order: bool,
        #[serde(default)]
        show_icon_only: bool,
    },
}

/// Regra de formatação condicional vinculada a uma coluna escalar (`FieldId`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConditionalFormatRule {
    pub id: ConditionalFormatId,
    pub field_id: FieldId,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub stop_if_true: bool,
    #[serde(default)]
    pub scope: UniqueScope,
    #[serde(default = "default_true")]
    pub respect_filter: bool,
    pub kind: ConditionalRuleKind,
}

impl ConditionalFormatRule {
    /// Cria uma regra habilitada com escopo de bloco inteiro e respeito ao filtro ativo.
    #[must_use]
    pub fn new(field_id: FieldId, kind: ConditionalRuleKind) -> Self {
        Self {
            id: ConditionalFormatId::new(),
            field_id,
            enabled: true,
            stop_if_true: false,
            scope: UniqueScope::Block,
            respect_filter: true,
            kind,
        }
    }

    /// Indica se esta regra requer estatísticas da distribuição da coluna (min/max/média/percentil/duplicados).
    #[must_use]
    pub fn needs_column_stats(&self) -> bool {
        match &self.kind {
            ConditionalRuleKind::ColorScale { .. }
            | ConditionalRuleKind::DataBar { .. }
            | ConditionalRuleKind::IconSet { .. } => true,
            ConditionalRuleKind::Highlight { condition, .. } => matches!(
                condition,
                HighlightCondition::AboveAverage
                    | HighlightCondition::BelowAverage
                    | HighlightCondition::TopN(_)
                    | HighlightCondition::BottomN(_)
                    | HighlightCondition::TopPercent(_)
                    | HighlightCondition::BottomPercent(_)
                    | HighlightCondition::Duplicate
                    | HighlightCondition::Unique
            ),
        }
    }

    /// Indica se esta regra requer frequências de valores (para `Duplicate`/`Unique`).
    #[must_use]
    pub fn needs_value_frequencies(&self) -> bool {
        matches!(
            &self.kind,
            ConditionalRuleKind::Highlight {
                condition: HighlightCondition::Duplicate | HighlightCondition::Unique,
                ..
            }
        )
    }

    /// Indica se esta regra requer os valores numéricos ordenados (percentis ou Top/Bottom N/%).
    #[must_use]
    pub fn needs_sorted_numbers(&self) -> bool {
        match &self.kind {
            ConditionalRuleKind::ColorScale { min, mid, max } => {
                matches!(min.value, ThresholdValue::Percentile(_))
                    || mid
                        .as_ref()
                        .is_some_and(|m| matches!(m.value, ThresholdValue::Percentile(_)))
                    || matches!(max.value, ThresholdValue::Percentile(_))
            }
            ConditionalRuleKind::DataBar { min, max, .. } => {
                matches!(min, ThresholdValue::Percentile(_))
                    || matches!(max, ThresholdValue::Percentile(_))
            }
            ConditionalRuleKind::IconSet { thresholds, .. } => thresholds
                .iter()
                .any(|t| matches!(t.value, ThresholdValue::Percentile(_))),
            ConditionalRuleKind::Highlight { condition, .. } => matches!(
                condition,
                HighlightCondition::TopN(_)
                    | HighlightCondition::BottomN(_)
                    | HighlightCondition::TopPercent(_)
                    | HighlightCondition::BottomPercent(_)
            ),
        }
    }
}
