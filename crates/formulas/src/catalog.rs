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
//! Centraliza nomes localizados, aridade e flags semânticas (`uses_visible_scope`,
//! `uses_sibling_position`, `is_volatile`) para que compilador, DAG, autocompletar e
//! avaliador compartilhem uma única fonte de verdade (`docs/07-formulas.md`).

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
    pub const fn label(self, is_en: bool) -> &'static str {
        if is_en {
            match self {
                Self::Aggregation => "Aggregation",
                Self::Conditional => "Conditional",
                Self::Logical => "Logical",
                Self::Lookup => "Lookup & Filter",
                Self::Text => "Text",
                Self::DateTime => "Date & Time",
                Self::Math => "Math",
                Self::Statistics => "Statistics",
                Self::Positional => "Positional",
            }
        } else {
            match self {
                Self::Aggregation => "Agregação",
                Self::Conditional => "Com critério",
                Self::Logical => "Lógicas",
                Self::Lookup => "Relacionar",
                Self::Text => "Texto",
                Self::DateTime => "Data e Hora",
                Self::Math => "Matemáticas",
                Self::Statistics => "Estatísticas",
                Self::Positional => "Posicionais",
            }
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum FuncId {
    All,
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
    pub pt_br: &'static str,
    pub en: &'static str,
    pub aliases_pt: &'static [&'static str],
    pub aliases_en: &'static [&'static str],
    pub category: FuncCategory,
    pub min_args: usize,
    pub max_args: Option<usize>,
    pub params_pt: &'static [&'static str],
    pub params_en: &'static [&'static str],
    pub desc_pt: &'static str,
    pub desc_en: &'static str,
    pub example_pt: &'static str,
    pub example_en: &'static str,
    pub is_volatile: bool,
    pub uses_visible_scope: bool,
    pub uses_sibling_position: bool,
}

impl FuncMeta {
    #[must_use]
    pub fn localized_name(&self, is_en: bool) -> &'static str {
        if is_en {
            self.en
        } else {
            self.pt_br
        }
    }

    #[must_use]
    pub fn signature(&self, is_en: bool) -> String {
        let name = self.localized_name(is_en);
        let sep = if is_en { ", " } else { "; " };
        let params = if is_en {
            self.params_en
        } else {
            self.params_pt
        };
        format!("{name}({})", params.join(sep))
    }

    #[must_use]
    pub const fn description(&self, is_en: bool) -> &'static str {
        if is_en {
            self.desc_en
        } else {
            self.desc_pt
        }
    }

    #[must_use]
    pub const fn example(&self, is_en: bool) -> &'static str {
        if is_en {
            self.example_en
        } else {
            self.example_pt
        }
    }
}

macro_rules! fn_meta {
    (
        $id:ident, $canon:expr, $pt:expr, $en:expr,
        $apt:expr, $aen:expr, $cat:ident, $min:expr, $max:expr,
        $ppt:expr, $pen:expr, $dpt:expr, $den:expr, $ept:expr, $een:expr
        $(, volatile = $vol:expr)?
        $(, visible = $vis:expr)?
        $(, sibling = $sib:expr)?
    ) => {
        FuncMeta {
            id: FuncId::$id,
            canonical: $canon,
            pt_br: $pt,
            en: $en,
            aliases_pt: $apt,
            aliases_en: $aen,
            category: FuncCategory::$cat,
            min_args: $min,
            max_args: $max,
            params_pt: $ppt,
            params_en: $pen,
            desc_pt: $dpt,
            desc_en: $den,
            example_pt: $ept,
            example_en: $een,
            is_volatile: false $(|| $vol)?,
            uses_visible_scope: false $(|| $vis)?,
            uses_sibling_position: false $(|| $sib)?,
        }
    };
}

pub static FUNCTION_CATALOG: &[FuncMeta] = &[
    fn_meta!(
        All, "ALL", "TUDO", "ALL", &[], &[], Lookup, 1, Some(1),
        &["bloco[coluna]"], &["block[column]"],
        "Retorna todos os valores de uma coluna de qualquer bloco do documento.",
        "Returns all values of a column from any block in the document.",
        "=BUSCAR([Produto]; TUDO(Catálogo[Produto]); TUDO(Catálogo[Preço]))",
        "=LOOKUP([Product], ALL(Catalog[Product]), ALL(Catalog[Price]))"
    ),
    fn_meta!(
        Sum, "SUM", "SOMA", "SUM", &[], &[], Aggregation, 1, None,
        &["valores", "..."], &["values", "..."],
        "Soma os números da lista ou dos argumentos. Células vazias valem 0.",
        "Sums numeric values in the list or arguments. Blank cells count as 0.",
        "=SOMA(Itens[Total])", "=SUM(Items[Total])"
    ),
    fn_meta!(
        SumVisible, "SUM_VISIBLE", "SOMA_VISÍVEIS", "SUM_VISIBLE", &["SOMA_VISIVEIS"], &[], Aggregation, 1, None,
        &["valores", "..."], &["values", "..."],
        "Soma apenas os valores dos registros atualmente visíveis após filtros.",
        "Sums only values from currently visible records after filters.",
        "=SOMA_VISÍVEIS(Itens[Total])", "=SUM_VISIBLE(Items[Total])",
        visible = true
    ),
    fn_meta!(
        Average, "AVERAGE", "MÉDIA", "AVERAGE", &["MEDIA"], &["AVG"], Aggregation, 1, None,
        &["valores", "..."], &["values", "..."],
        "Calcula a média aritmética ignorando células vazias.",
        "Computes arithmetic mean ignoring blank cells.",
        "=MÉDIA(Itens[Unitário])", "=AVERAGE(Items[Unit])"
    ),
    fn_meta!(
        AverageVisible, "AVERAGE_VISIBLE", "MÉDIA_VISÍVEIS", "AVERAGE_VISIBLE", &["MEDIA_VISIVEIS", "MEDIA_VISÍVEIS", "MÉDIA_VISIVEIS"], &["AVG_VISIBLE"], Aggregation, 1, None,
        &["valores", "..."], &["values", "..."],
        "Calcula a média apenas dos registros visíveis após filtros, ignorando vazios.",
        "Computes average over visible records only, ignoring blanks.",
        "=MÉDIA_VISÍVEIS(Itens[Unitário])", "=AVERAGE_VISIBLE(Items[Unit])",
        visible = true
    ),
    fn_meta!(
        Min, "MIN", "MÍN", "MIN", &["MIN"], &[], Aggregation, 1, None,
        &["valores", "..."], &["values", "..."],
        "Retorna o menor valor entre listas ou argumentos avulsos, ignorando vazios.",
        "Returns the minimum value across lists or scalar arguments, ignoring blanks.",
        "=MÍN(Itens[Unitário])", "=MIN(Items[Unit])"
    ),
    fn_meta!(
        MinVisible, "MIN_VISIBLE", "MÍN_VISÍVEIS", "MIN_VISIBLE", &["MIN_VISIVEIS", "MIN_VISÍVEIS", "MÍN_VISIVEIS"], &[], Aggregation, 1, None,
        &["valores", "..."], &["values", "..."],
        "Retorna o menor valor entre registros visíveis.",
        "Returns the minimum value among visible records.",
        "=MÍN_VISÍVEIS(Itens[Unitário])", "=MIN_VISIBLE(Items[Unit])",
        visible = true
    ),
    fn_meta!(
        Max, "MAX", "MÁX", "MAX", &["MAX"], &[], Aggregation, 1, None,
        &["valores", "..."], &["values", "..."],
        "Retorna o maior valor entre listas ou argumentos avulsos, ignorando vazios.",
        "Returns the maximum value across lists or scalar arguments, ignoring blanks.",
        "=MÁX(Itens[Unitário])", "=MAX(Items[Unit])"
    ),
    fn_meta!(
        MaxVisible, "MAX_VISIBLE", "MÁX_VISÍVEIS", "MAX_VISIBLE", &["MAX_VISIVEIS", "MAX_VISÍVEIS", "MÁX_VISIVEIS"], &[], Aggregation, 1, None,
        &["valores", "..."], &["values", "..."],
        "Retorna o maior valor entre registros visíveis.",
        "Returns the maximum value among visible records.",
        "=MÁX_VISÍVEIS(Itens[Unitário])", "=MAX_VISIBLE(Items[Unit])",
        visible = true
    ),
    fn_meta!(
        Count, "COUNT", "CONTAR", "COUNT", &["CONT.VALORES"], &["COUNTA"], Aggregation, 1, None,
        &["coleção_ou_valores", "..."], &["collection_or_values", "..."],
        "Conta registros de uma coleção filha ou células não vazias.",
        "Counts records in a child collection or non-blank cells.",
        "=CONTAR(Itens)", "=COUNT(Items)"
    ),
    fn_meta!(
        CountVisible, "COUNT_VISIBLE", "CONTAR_VISÍVEIS", "COUNT_VISIBLE", &["CONTAR_VISIVEIS"], &["COUNTA_VISIBLE"], Aggregation, 1, None,
        &["coleção_ou_valores", "..."], &["collection_or_values", "..."],
        "Conta registros visíveis de uma coleção ou células visíveis não vazias.",
        "Counts visible records in a collection or non-blank visible cells.",
        "=CONTAR_VISÍVEIS(Itens)", "=COUNT_VISIBLE(Items)",
        visible = true
    ),
    fn_meta!(
        CountNum, "COUNTNUM", "CONT.NÚM", "COUNTNUM", &["CONT.NUM"], &[], Aggregation, 1, None,
        &["valores", "..."], &["values", "..."],
        "Conta quantos valores numéricos existem na lista, ignorando vazios e textos.",
        "Counts numeric values in the list, ignoring blanks and text.",
        "=CONT.NÚM(Itens[Qtde])", "=COUNTNUM(Items[Qty])"
    ),
    fn_meta!(
        CountNumVisible, "COUNTNUM_VISIBLE", "CONT.NÚM_VISÍVEIS", "COUNTNUM_VISIBLE", &["CONT.NUM_VISIVEIS", "CONT.NÚM_VISIVEIS"], &[], Aggregation, 1, None,
        &["valores", "..."], &["values", "..."],
        "Conta valores numéricos apenas nos registros visíveis.",
        "Counts numeric values in visible records only.",
        "=CONT.NÚM_VISÍVEIS(Itens[Qtde])", "=COUNTNUM_VISIBLE(Items[Qty])",
        visible = true
    ),
    fn_meta!(
        Distinct, "DISTINCT", "DISTINTOS", "DISTINCT", &[], &[], Aggregation, 1, Some(1),
        &["lista"], &["list"],
        "Conta quantos valores distintos não vazios existem na lista.",
        "Counts distinct non-blank values in the list.",
        "=DISTINTOS(Itens[Produto])", "=DISTINCT(Items[Product])"
    ),
    fn_meta!(
        DistinctVisible, "DISTINCT_VISIBLE", "DISTINTOS_VISÍVEIS", "DISTINCT_VISIBLE", &["DISTINTOS_VISIVEIS"], &[], Aggregation, 1, Some(1),
        &["lista"], &["list"],
        "Conta valores distintos não vazios entre registros visíveis.",
        "Counts distinct non-blank values among visible records.",
        "=DISTINTOS_VISÍVEIS(Itens[Produto])", "=DISTINCT_VISIBLE(Items[Product])",
        visible = true
    ),
    fn_meta!(
        SumIf, "SUMIF", "SOMASE", "SUMIF", &[], &[], Conditional, 2, Some(3),
        &["lista_soma", "lista_critério", "critério"], &["sum_list", "criteria_list", "criteria"],
        "Soma os valores cujo critério correspondente é satisfeito.",
        "Sums values that match the given condition.",
        "=SOMASE(Itens[Total]; Itens[Produto]; \"Mouse*\")", "=SUMIF(Items[Total], Items[Product], \"Mouse*\")"
    ),
    fn_meta!(
        SumIfs, "SUMIFS", "SOMASES", "SUMIFS", &[], &[], Conditional, 3, None,
        &["lista_soma", "lista_critério1", "critério1", "..."], &["sum_list", "criteria_list1", "criteria1", "..."],
        "Soma valores que atendem a todos os pares (lista; critério) simultaneamente.",
        "Sums values matching all (criteria_list, criteria) pairs.",
        "=SOMASES(Itens[Total]; Itens[Produto]; \"Mouse*\"; Itens[Qtde]; \">2\")",
        "=SUMIFS(Items[Total], Items[Product], \"Mouse*\", Items[Qty], \">2\")"
    ),
    fn_meta!(
        CountIf, "COUNTIF", "CONT.SE", "COUNTIF", &[], &[], Conditional, 2, Some(2),
        &["lista", "critério"], &["list", "criteria"],
        "Conta itens da lista que satisfazem o critério informado.",
        "Counts items in the list matching the criteria.",
        "=CONT.SE(Itens[Qtde]; \">3\")", "=COUNTIF(Items[Qty], \">3\")"
    ),
    fn_meta!(
        CountIfs, "COUNTIFS", "CONT.SES", "COUNTIFS", &[], &[], Conditional, 2, None,
        &["lista_critério1", "critério1", "..."], &["criteria_list1", "criteria1", "..."],
        "Conta registros que atendem a todos os critérios informados.",
        "Counts records matching all given criteria pairs.",
        "=CONT.SES(Itens[Produto]; \"Mouse*\"; Itens[Qtde]; \">1\")",
        "=COUNTIFS(Items[Product], \"Mouse*\", Items[Qty], \">1\")"
    ),
    fn_meta!(
        AverageIf, "AVERAGEIF", "MÉDIASE", "AVERAGEIF", &["MEDIASE"], &[], Conditional, 2, Some(3),
        &["lista_média", "lista_critério", "critério"], &["avg_list", "criteria_list", "criteria"],
        "Calcula a média dos valores que atendem ao critério.",
        "Averages values matching the given criteria.",
        "=MÉDIASE(Itens[Unitário]; Itens[Qtde]; \">=2\")", "=AVERAGEIF(Items[Unit], Items[Qty], \">=2\")"
    ),
    fn_meta!(
        AverageIfs, "AVERAGEIFS", "MÉDIASES", "AVERAGEIFS", &["MEDIASES"], &[], Conditional, 3, None,
        &["lista_média", "lista_critério1", "critério1", "..."], &["avg_list", "criteria_list1", "criteria1", "..."],
        "Calcula a média dos valores que atendem a todos os critérios.",
        "Averages values matching all criteria pairs.",
        "=MÉDIASES(Itens[Unitário]; Itens[Produto]; \"Mouse*\"; Itens[Qtde]; \">1\")",
        "=AVERAGEIFS(Items[Unit], Items[Product], \"Mouse*\", Items[Qty], \">1\")"
    ),
    fn_meta!(
        MaxIfs, "MAXIFS", "MÁXIMOSE", "MAXIFS", &["MAXIMOSE", "MÁXIMOSES", "MAXIMOSES"], &[], Conditional, 3, None,
        &["lista_máx", "lista_critério1", "critério1", "..."], &["max_list", "criteria_list1", "criteria1", "..."],
        "Retorna o maior valor entre os itens que satisfazem todos os critérios.",
        "Returns the maximum value matching all criteria pairs.",
        "=MÁXIMOSE(Itens[Unitário]; Itens[Qtde]; \">1\")", "=MAXIFS(Items[Unit], Items[Qty], \">1\")"
    ),
    fn_meta!(
        MinIfs, "MINIFS", "MÍNIMOSE", "MINIFS", &["MINIMOSE", "MÍNIMOSES", "MINIMOSES"], &[], Conditional, 3, None,
        &["lista_mín", "lista_critério1", "critério1", "..."], &["min_list", "criteria_list1", "criteria1", "..."],
        "Retorna o menor valor entre os itens que satisfazem todos os critérios.",
        "Returns the minimum value matching all criteria pairs.",
        "=MÍNIMOSE(Itens[Unitário]; Itens[Qtde]; \">1\")", "=MINIFS(Items[Unit], Items[Qty], \">1\")"
    ),
    fn_meta!(
        If, "IF", "SE", "IF", &[], &[], Logical, 2, Some(3),
        &["condição", "valor_se_verdadeiro", "[valor_se_falso]"], &["condition", "value_if_true", "[value_if_false]"],
        "Avalia uma condição lógica com curto-circuito e retorna um dos ramos.",
        "Evaluates a condition with short-circuiting and returns one branch.",
        "=SE([Qtde] > 5; \"Atacado\"; \"Varejo\")", "=IF([Qty] > 5, \"Wholesale\", \"Retail\")"
    ),
    fn_meta!(
        And, "AND", "E", "AND", &[], &[], Logical, 1, None,
        &["condição1", "..."], &["condition1", "..."],
        "Retorna VERDADEIRO se todas as condições forem verdadeiras.",
        "Returns TRUE if all conditions evaluate to true.",
        "=E([Qtde] > 0; [Unitário] > 0)", "=AND([Qty] > 0, [Unit] > 0)"
    ),
    fn_meta!(
        Or, "OR", "OU", "OR", &[], &[], Logical, 1, None,
        &["condição1", "..."], &["condition1", "..."],
        "Retorna VERDADEIRO se pelo menos uma condição for verdadeira.",
        "Returns TRUE if at least one condition evaluates to true.",
        "=OU([Qtde] = 0; ÉVAZIO([Produto]))", "=OR([Qty] = 0, ISBLANK([Product]))"
    ),
    fn_meta!(
        Not, "NOT", "NÃO", "NOT", &["NAO"], &[], Logical, 1, Some(1),
        &["lógico"], &["logical"],
        "Inverte o valor lógico (VERDADEIRO ↔ FALSO).",
        "Inverts a boolean value (TRUE ↔ FALSE).",
        "=NÃO(ÉVAZIO([Cliente]))", "=NOT(ISBLANK([Client]))"
    ),
    fn_meta!(
        IfError, "IFERROR", "SEERRO", "IFERROR", &[], &[], Logical, 2, Some(2),
        &["valor", "valor_se_erro"], &["value", "value_if_error"],
        "Retorna o segundo argumento caso o primeiro resulte em erro.",
        "Returns the fallback value if the first expression produces an error.",
        "=SEERRO([Total] / [Qtde]; 0)", "=IFERROR([Total] / [Qty], 0)"
    ),
    fn_meta!(
        IsBlank, "ISBLANK", "ÉVAZIO", "ISBLANK", &["EVAZIO"], &[], Logical, 1, Some(1),
        &["valor"], &["value"],
        "Retorna VERDADEIRO se o valor for vazio.",
        "Returns TRUE if the value is blank.",
        "=ÉVAZIO([Desconto])", "=ISBLANK([Discount])"
    ),
    fn_meta!(
        Lookup, "LOOKUP", "BUSCAR", "LOOKUP", &["PROCX"], &["XLOOKUP"], Lookup, 3, Some(3),
        &["valor", "coluna_chave", "coluna_resultado"], &["lookup_value", "key_column", "result_column"],
        "Busca correspondência exata na coluna chave e devolve a primeira ocorrência na coluna resultado (ou #N/D).",
        "Finds an exact match in the key column and returns the first match from the result column (or #N/A).",
        "=BUSCAR([Produto]; TUDO(Catálogo[Produto]); TUDO(Catálogo[Preço]))",
        "=LOOKUP([Product], ALL(Catalog[Product]), ALL(Catalog[Price]))"
    ),
    fn_meta!(
        Filter, "FILTER", "FILTRAR", "FILTER", &[], &[], Lookup, 2, Some(2),
        &["lista", "condições"], &["list", "conditions"],
        "Filtra os elementos da lista onde o critério/condição é verdadeiro.",
        "Filters list elements where the criteria/condition holds.",
        "=SOMA(FILTRAR(Itens[Total]; Itens[Total] > 100))", "=SUM(FILTER(Items[Total], Items[Total] > 100))"
    ),
    fn_meta!(
        Concat, "CONCAT", "CONCATENAR", "CONCAT", &[], &["CONCATENATE"], Text, 1, None,
        &["texto1", "..."], &["text1", "..."],
        "Une textos e valores em uma única cadeia de texto.",
        "Joins text and values into a single string.",
        "=CONCATENAR([Produto]; \" (x\"; [Qtde]; \")\")", "=CONCAT([Product], \" (x\", [Qty], \")\")"
    ),
    fn_meta!(
        Left, "LEFT", "ESQUERDA", "LEFT", &[], &[], Text, 1, Some(2),
        &["texto", "[núm_caract]"], &["text", "[num_chars]"],
        "Extrai os primeiros caracteres à esquerda do texto.",
        "Extracts the leftmost characters from text.",
        "=ESQUERDA([Produto]; 5)", "=LEFT([Product], 5)"
    ),
    fn_meta!(
        Right, "RIGHT", "DIREITA", "RIGHT", &[], &[], Text, 1, Some(2),
        &["texto", "[núm_caract]"], &["text", "[num_chars]"],
        "Extrai os últimos caracteres à direita do texto.",
        "Extracts the rightmost characters from text.",
        "=DIREITA([Código]; 4)", "=RIGHT([Code], 4)"
    ),
    fn_meta!(
        Mid, "MID", "EXT.TEXTO", "MID", &[], &[], Text, 3, Some(3),
        &["texto", "pos_inicial", "núm_caract"], &["text", "start_num", "num_chars"],
        "Extrai trecho de texto a partir da posição 1-based.",
        "Extracts substring starting at 1-based position.",
        "=EXT.TEXTO([Código]; 2; 3)", "=MID([Code], 2, 3)"
    ),
    fn_meta!(
        Upper, "UPPER", "MAIÚSCULA", "UPPER", &["MAIUSCULA"], &[], Text, 1, Some(1),
        &["texto"], &["text"],
        "Converte o texto para letras maiúsculas.",
        "Converts text to uppercase.",
        "=MAIÚSCULA([Cliente])", "=UPPER([Client])"
    ),
    fn_meta!(
        Lower, "LOWER", "MINÚSCULA", "LOWER", &["MINUSCULA"], &[], Text, 1, Some(1),
        &["texto"], &["text"],
        "Converte o texto para letras minúsculas.",
        "Converts text to lowercase.",
        "=MINÚSCULA([Email])", "=LOWER([Email])"
    ),
    fn_meta!(
        Trim, "TRIM", "ARRUMAR", "TRIM", &[], &[], Text, 1, Some(1),
        &["texto"], &["text"],
        "Remove espaços extras no início, fim e entre palavras.",
        "Removes extra leading, trailing, and repeated internal spaces.",
        "=ARRUMAR([Cliente])", "=TRIM([Client])"
    ),
    fn_meta!(
        Len, "LEN", "NÚM.CARACT", "LEN", &["NUM.CARACT"], &[], Text, 1, Some(1),
        &["texto"], &["text"],
        "Retorna o número de caracteres do texto.",
        "Returns the character length of text.",
        "=NÚM.CARACT([Produto])", "=LEN([Product])"
    ),
    fn_meta!(
        Text, "TEXT", "TEXTO", "TEXT", &[], &[], Text, 2, Some(2),
        &["valor", "formato"], &["value", "format_text"],
        "Formata um valor usando a sintaxe de formatos do Nestor (R108).",
        "Formats a value using Nestor format syntax (R108).",
        "=TEXTO([Total]; \"R$ #.##0,00\")", "=TEXT([Total], \"$#,##0.00\")"
    ),
    fn_meta!(
        Today, "TODAY", "HOJE", "TODAY", &[], &[], DateTime, 0, Some(0),
        &[], &[],
        "Retorna a data atual (volátil: atualiza ao abrir ou recalcular).",
        "Returns today's date (volatile: updates on open or recalculate).",
        "=DIAS(HOJE(); [Data])", "=DAYS(TODAY(), [Date])",
        volatile = true
    ),
    fn_meta!(
        Now, "NOW", "AGORA", "NOW", &[], &[], DateTime, 0, Some(0),
        &[], &[],
        "Retorna a data e hora atuais (volátil: atualiza ao abrir ou recalcular).",
        "Returns current date and time (volatile: updates on open or recalculate).",
        "=AGORA()", "=NOW()",
        volatile = true
    ),
    fn_meta!(
        Date, "DATE", "DATA", "DATE", &[], &[], DateTime, 3, Some(3),
        &["ano", "mês", "dia"], &["year", "month", "day"],
        "Constrói uma data a partir de ano, mês e dia.",
        "Constructs a date from year, month, and day.",
        "=DATA(2026; 12; 25)", "=DATE(2026, 12, 25)"
    ),
    fn_meta!(
        Year, "YEAR", "ANO", "YEAR", &[], &[], DateTime, 1, Some(1),
        &["data"], &["date"],
        "Extrai o ano de uma data ou data/hora.",
        "Extracts the year from a date or datetime.",
        "=ANO([Data])", "=YEAR([Date])"
    ),
    fn_meta!(
        Month, "MONTH", "MÊS", "MONTH", &["MES"], &[], DateTime, 1, Some(1),
        &["data"], &["date"],
        "Extrai o mês (1 a 12) de uma data ou data/hora.",
        "Extracts the month (1 to 12) from a date or datetime.",
        "=MÊS([Data])", "=MONTH([Date])"
    ),
    fn_meta!(
        Day, "DAY", "DIA", "DAY", &[], &[], DateTime, 1, Some(1),
        &["data"], &["date"],
        "Extrai o dia do mês (1 a 31) de uma data ou data/hora.",
        "Extracts the day of month (1 to 31) from a date or datetime.",
        "=DIA([Data])", "=DAY([Date])"
    ),
    fn_meta!(
        Hour, "HOUR", "HORA", "HOUR", &[], &[], DateTime, 1, Some(1),
        &["hora_ou_datahora"], &["time_or_datetime"],
        "Extrai a hora (0 a 23) de um horário, data/hora ou duração.",
        "Extracts the hour from a time, datetime, or duration.",
        "=HORA([Horário])", "=HOUR([Time])"
    ),
    fn_meta!(
        Minute, "MINUTE", "MINUTO", "MINUTE", &[], &[], DateTime, 1, Some(1),
        &["hora_ou_datahora"], &["time_or_datetime"],
        "Extrai o minuto (0 a 59) de um horário, data/hora ou duração.",
        "Extracts the minute from a time, datetime, or duration.",
        "=MINUTO([Horário])", "=MINUTE([Time])"
    ),
    fn_meta!(
        Second, "SECOND", "SEGUNDO", "SECOND", &[], &[], DateTime, 1, Some(1),
        &["hora_ou_datahora"], &["time_or_datetime"],
        "Extrai o segundo (0 a 59) de um horário, data/hora ou duração.",
        "Extracts the second from a time, datetime, or duration.",
        "=SEGUNDO([Horário])", "=SECOND([Time])"
    ),
    fn_meta!(
        Days, "DAYS", "DIAS", "DAYS", &[], &[], DateTime, 2, Some(2),
        &["data_final", "data_inicial"], &["end_date", "start_date"],
        "Retorna a diferença em dias entre duas datas.",
        "Returns the difference in days between two dates.",
        "=DIAS([Entrega]; [Data])", "=DAYS([Delivery], [Date])"
    ),
    fn_meta!(
        Edate, "EDATE", "DATAM", "EDATE", &[], &[], DateTime, 2, Some(2),
        &["data_inicial", "meses"], &["start_date", "months"],
        "Soma ou subtrai meses inteiros a uma data.",
        "Adds or subtracts whole months to a date.",
        "=DATAM([Data]; 1)", "=EDATE([Date], 1)"
    ),
    fn_meta!(
        Round, "ROUND", "ARRED", "ROUND", &[], &[], Math, 2, Some(2),
        &["número", "casas_decimais"], &["number", "num_digits"],
        "Arredonda o número para a quantidade de casas decimais especificada.",
        "Rounds a number to the specified decimal places.",
        "=ARRED([Unitário] * 1,15; 2)", "=ROUND([Unit] * 1.15, 2)"
    ),
    fn_meta!(
        RoundUp, "ROUNDUP", "ARREDONDAR.PARA.CIMA", "ROUNDUP", &["ARRED.CIMA"], &[], Math, 2, Some(2),
        &["número", "casas_decimais"], &["number", "num_digits"],
        "Arredonda afastando de zero.",
        "Rounds away from zero.",
        "=ARREDONDAR.PARA.CIMA([Taxa]; 2)", "=ROUNDUP([Rate], 2)"
    ),
    fn_meta!(
        RoundDown, "ROUNDDOWN", "ARREDONDAR.PARA.BAIXO", "ROUNDDOWN", &["ARRED.BAIXO"], &[], Math, 2, Some(2),
        &["número", "casas_decimais"], &["number", "num_digits"],
        "Arredonda aproximando de zero (trunca).",
        "Rounds toward zero (truncates).",
        "=ARREDONDAR.PARA.BAIXO([Taxa]; 2)", "=ROUNDDOWN([Rate], 2)"
    ),
    fn_meta!(
        Abs, "ABS", "ABS", "ABS", &[], &[], Math, 1, Some(1),
        &["número"], &["number"],
        "Retorna o valor absoluto do número.",
        "Returns the absolute value of a number.",
        "=ABS([Saldo])", "=ABS([Balance])"
    ),
    fn_meta!(
        Mod, "MOD", "MOD", "MOD", &[], &[], Math, 2, Some(2),
        &["dividendo", "divisor"], &["number", "divisor"],
        "Retorna o resto da divisão com o sinal do divisor.",
        "Returns the remainder after division with the divisor's sign.",
        "=MOD([Número]; 2)", "=MOD([Number], 2)"
    ),
    fn_meta!(
        Power, "POWER", "POTÊNCIA", "POWER", &["POTENCIA"], &[], Math, 2, Some(2),
        &["base", "expoente"], &["base", "exponent"],
        "Eleva a base ao expoente informado.",
        "Raises base to the given exponent.",
        "=POTÊNCIA([Lado]; 2)", "=POWER([Side], 2)"
    ),
    fn_meta!(
        Sqrt, "SQRT", "RAIZ", "SQRT", &[], &[], Math, 1, Some(1),
        &["número"], &["number"],
        "Retorna a raiz quadrada de um número não negativo.",
        "Returns the square root of a non-negative number.",
        "=RAIZ([Área])", "=SQRT([Area])"
    ),
    fn_meta!(
        Median, "MEDIAN", "MEDIANA", "MEDIAN", &[], &[], Statistics, 1, None,
        &["valores", "..."], &["values", "..."],
        "Retorna a mediana dos valores numéricos, ignorando vazios.",
        "Returns the median of numeric values, ignoring blanks.",
        "=MEDIANA(Itens[Unitário])", "=MEDIAN(Items[Unit])"
    ),
    fn_meta!(
        Mode, "MODE", "MODO", "MODE", &[], &["MODE.SNGL"], Statistics, 1, None,
        &["valores", "..."], &["values", "..."],
        "Retorna o número mais frequente da lista (ou #N/D se todos forem únicos).",
        "Returns the most frequent number in the list (or #N/A if all unique).",
        "=MODO(Itens[Qtde])", "=MODE(Items[Qty])"
    ),
    fn_meta!(
        Stdev, "STDEV", "DESVPAD", "STDEV", &["DESVPAD.A"], &["STDEV.S"], Statistics, 1, None,
        &["valores", "..."], &["values", "..."],
        "Calcula o desvio padrão amostral (N-1), ignorando vazios.",
        "Computes sample standard deviation (N-1), ignoring blanks.",
        "=DESVPAD(Itens[Unitário])", "=STDEV(Items[Unit])"
    ),
    fn_meta!(
        Percentile, "PERCENTILE", "PERCENTIL", "PERCENTILE", &["PERCENTIL.INC"], &["PERCENTILE.INC"], Statistics, 2, Some(2),
        &["lista", "k (0..1)"], &["list", "k (0..1)"],
        "Retorna o k-ésimo percentil inclusivo (k entre 0 e 1).",
        "Returns the inclusive k-th percentile (k between 0 and 1).",
        "=PERCENTIL(Itens[Unitário]; 0,9)", "=PERCENTILE(Items[Unit], 0.9)"
    ),
    fn_meta!(
        RowNum, "ROWNUM", "NUM.REG", "ROWNUM", &[], &[], Positional, 0, Some(0),
        &[], &[],
        "Retorna a posição (1-based) do registro entre seus irmãos na ordem física.",
        "Returns the 1-based position of the record among its siblings.",
        "=NUM.REG()", "=ROWNUM()",
        sibling = true
    ),
    fn_meta!(
        Siblings, "SIBLINGS", "QTD.IRMÃOS", "SIBLINGS", &["QTD.IRMAOS"], &[], Positional, 0, Some(0),
        &[], &[],
        "Retorna a quantidade total de registros irmãos no mesmo pai (ou na raiz).",
        "Returns the total count of sibling records under the same parent (or root).",
        "=QTD.IRMÃOS()", "=SIBLINGS()",
        sibling = true
    ),
    fn_meta!(
        RunningSum, "RUNNINGSUM", "ACUMULADO", "RUNNINGSUM", &[], &[], Positional, 1, Some(1),
        &["[coluna]"], &["[column]"],
        "Retorna a soma acumulada da coluna desde o primeiro irmão até o registro atual.",
        "Returns the running sum of the column from the first sibling through the current record.",
        "=ACUMULADO([Valor])", "=RUNNINGSUM([Amount])",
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
    let norm = raw.trim().to_uppercase();
    FUNCTION_CATALOG.iter().find(|m| {
        m.canonical == norm
            || m.pt_br == norm
            || m.en == norm
            || m.aliases_pt.contains(&norm.as_str())
            || m.aliases_en.contains(&norm.as_str())
    })
}
