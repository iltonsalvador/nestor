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

//! Modelo de gráficos de bloco (gráficos de irmãos, ex.: Gantt / linha do tempo) (`0.4.0`).
//!
//! Mantém o escopo enxuto: cada `BlockChartDef` é vinculado a um bloco (`TypeId`),
//! renderizado à direita das colunas escalares do bloco e persistido no schema do `.eda`.

use crate::format_model::ColorRgba;
use crate::ids::{ChartId, FieldId, TypeId};
use serde::{Deserialize, Serialize};

fn default_true() -> bool {
    true
}

fn default_chart_width_px() -> u16 {
    BlockChartDef::DEFAULT_WIDTH_PX
}

/// Cores padrão do Gantt conforme referência visual: azul (realizado), laranja (restante), cinza (0%).
pub const GANTT_DEFAULT_DONE_COLOR: ColorRgba = ColorRgba::new(45, 125, 210, 255);
pub const GANTT_DEFAULT_REMAINING_COLOR: ColorRgba = ColorRgba::new(235, 138, 45, 255);
pub const GANTT_DEFAULT_ZERO_COLOR: ColorRgba = ColorRgba::new(150, 158, 168, 255);

/// Escopo usado para calcular a escala horizontal `[menor Início, maior Fim]` do Gantt.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GanttScaleScope {
    /// Compara apenas linhas irmãs do mesmo registro pai (padrão).
    #[default]
    WithinParent,
    /// Compara todas as linhas do bloco em uma escala horizontal comum.
    WholeBlock,
}

/// Configuração de um gráfico de linha do tempo / Gantt entre linhas irmãs do mesmo pai.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GanttChartConfig {
    /// Coluna opcional com o nome da tarefa (usada no tooltip).
    #[serde(default)]
    pub task_field: Option<FieldId>,
    /// Coluna de início (Data, DataHora ou Número).
    pub start_field: FieldId,
    /// Coluna de fim (Data, DataHora ou Número).
    pub end_field: FieldId,
    /// Coluna opcional de percentual realizado (`0..=100`, ou `0..=1` se formato Percentual).
    #[serde(default)]
    pub progress_field: Option<FieldId>,
    /// Escopo da escala horizontal (padrão: entre irmãs do mesmo pai).
    #[serde(default)]
    pub scale_scope: GanttScaleScope,
    /// Cor da fração realizada (padrão: azul).
    #[serde(default)]
    pub done_color: Option<ColorRgba>,
    /// Cor da fração restante (padrão: laranja).
    #[serde(default)]
    pub remaining_color: Option<ColorRgba>,
    /// Cor da barra quando o realizado é 0% (padrão: cinza).
    #[serde(default)]
    pub zero_color: Option<ColorRgba>,
}

impl GanttChartConfig {
    #[must_use]
    pub const fn new(start_field: FieldId, end_field: FieldId) -> Self {
        Self {
            task_field: None,
            start_field,
            end_field,
            progress_field: None,
            scale_scope: GanttScaleScope::WithinParent,
            done_color: None,
            remaining_color: None,
            zero_color: None,
        }
    }

    #[must_use]
    pub const fn has_custom_colors(&self) -> bool {
        self.done_color.is_some() || self.remaining_color.is_some() || self.zero_color.is_some()
    }

    #[must_use]
    pub const fn resolved_done_color(&self) -> ColorRgba {
        match self.done_color {
            Some(c) => c,
            None => GANTT_DEFAULT_DONE_COLOR,
        }
    }

    #[must_use]
    pub const fn resolved_remaining_color(&self) -> ColorRgba {
        match self.remaining_color {
            Some(c) => c,
            None => GANTT_DEFAULT_REMAINING_COLOR,
        }
    }

    #[must_use]
    pub const fn resolved_zero_color(&self) -> ColorRgba {
        match self.zero_color {
            Some(c) => c,
            None => GANTT_DEFAULT_ZERO_COLOR,
        }
    }

    /// Retorna todos os `FieldId`s referenciados por esta configuração de Gantt.
    #[must_use]
    pub fn referenced_fields(&self) -> Vec<FieldId> {
        let mut out = Vec::with_capacity(4);
        if let Some(f) = self.task_field {
            out.push(f);
        }
        out.push(self.start_field);
        out.push(self.end_field);
        if let Some(f) = self.progress_field {
            out.push(f);
        }
        out
    }
}

/// Tipo de gráfico vinculado a um bloco (`Schema::charts`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChartKind {
    Gantt(GanttChartConfig),
}

/// Definição de um gráfico de irmãos anexado à direita de um bloco (`TypeId`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlockChartDef {
    pub id: ChartId,
    pub type_id: TypeId,
    pub title: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_chart_width_px")]
    pub width_px: u16,
    pub kind: ChartKind,
}

impl BlockChartDef {
    pub const MIN_WIDTH_PX: u16 = 100;
    pub const MAX_WIDTH_PX: u16 = 640;
    pub const DEFAULT_WIDTH_PX: u16 = 220;

    #[must_use]
    pub fn new_gantt(type_id: TypeId, title: impl Into<String>, config: GanttChartConfig) -> Self {
        Self {
            id: ChartId::new(),
            type_id,
            title: title.into(),
            enabled: true,
            width_px: Self::DEFAULT_WIDTH_PX,
            kind: ChartKind::Gantt(config),
        }
    }

    #[must_use]
    pub fn clamped_width_f32(&self) -> f32 {
        f32::from(self.width_px.clamp(Self::MIN_WIDTH_PX, Self::MAX_WIDTH_PX))
    }

    #[must_use]
    pub fn clamp_width_px(width: f32) -> u16 {
        if width.is_finite() {
            (width.round() as u16).clamp(Self::MIN_WIDTH_PX, Self::MAX_WIDTH_PX)
        } else {
            Self::DEFAULT_WIDTH_PX
        }
    }

    #[must_use]
    pub fn referenced_fields(&self) -> Vec<FieldId> {
        match &self.kind {
            ChartKind::Gantt(cfg) => cfg.referenced_fields(),
        }
    }
}
