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

//! Identificadores globais estáveis e endereçamento de células.
//!
//! Índices visuais de linha e coluna mudam com filtros, ordenação, inserções e
//! recolhimento de blocos; por isso, schema, dados e exceções usam UUIDs encapsulados
//! em newtypes estáveis entre sessões e undo/redo (`docs/03-modelo-e-arquitetura.md`).

use serde::{Deserialize, Serialize};
use std::fmt;
use uuid::Uuid;

macro_rules! define_id {
    ($name:ident, $doc:expr) => {
        #[doc = $doc]
        #[derive(
            Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
        )]
        #[serde(transparent)]
        pub struct $name(pub Uuid);

        impl $name {
            /// Gera um novo identificador global único (UUID v4).
            #[must_use]
            pub fn new() -> Self {
                Self(Uuid::new_v4())
            }

            /// Constrói a partir de um `Uuid` existente.
            #[must_use]
            pub const fn from_uuid(uuid: Uuid) -> Self {
                Self(uuid)
            }

            /// Cria um ID determinístico a partir de um inteiro (útil em testes e benchmarks).
            #[must_use]
            pub const fn from_u128(v: u128) -> Self {
                Self(Uuid::from_u128(v))
            }

            /// Interpreta representação textual UUID.
            pub fn parse_str(s: &str) -> Result<Self, uuid::Error> {
                Uuid::parse_str(s).map(Self)
            }
        }

        impl Default for $name {
            fn default() -> Self {
                Self::new()
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                self.0.fmt(f)
            }
        }
    };
}

define_id!(
    SheetId,
    "Identificador global estável de uma aba do documento (`.eda` v7)."
);
define_id!(TypeId, "Identificador global de um tipo de registro.");
define_id!(
    FieldId,
    "Identificador global de um campo (escalar ou coleção)."
);
define_id!(RecordId, "Identificador global de um registro.");
define_id!(
    OperationId,
    "Identificador global de uma operação serializável."
);
define_id!(
    ColumnGroupId,
    "Identificador global de um grupo hierárquico de colunas."
);
define_id!(
    CustomFormatId,
    "Identificador global de um formato personalizado salvo no schema."
);
define_id!(
    ConditionalFormatId,
    "Identificador global de uma regra de formatação condicional."
);
define_id!(
    ChartId,
    "Identificador global de um gráfico de bloco (ex.: Gantt de irmãos)."
);
define_id!(
    WidgetId,
    "Identificador global de um componente de dashboard vinculado a uma aba de dados."
);

/// Endereço canônico de uma célula na grade, independente de nome ou posição visual.
///
/// Usa `(RecordId, FieldId)` em vez de `(linha, coluna)` para permanecer válido após
/// reordenação de colunas, filtragem, ordenação ou inserção/remoção de registros.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct CellAddress {
    pub record_id: RecordId,
    pub field_id: FieldId,
}

impl CellAddress {
    #[must_use]
    pub const fn new(record_id: RecordId, field_id: FieldId) -> Self {
        Self {
            record_id,
            field_id,
        }
    }
}
