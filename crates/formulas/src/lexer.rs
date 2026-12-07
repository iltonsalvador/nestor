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

//! Lexer com preservação de spans em bytes para editor, parser e tradutor.
//!
//! Os `Span` em bytes permitem destacar erros e colorir referências diretamente no
//! `TextEdit` da barra de fórmulas sem re-tokenizar por caractere. Reconhece tanto
//! referências localizadas (`[Coluna]`) quanto tokens canônicos (`@F(uuid)`, `@B(uuid)`).

use crate::ast::{FormulaLocale, Span};
use crate::error::FormulaError;
use nestor_core::{Decimal, FieldId, TypeId};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TokenKind {
    Number(Decimal),
    Text(String),
    BracketRef(String),
    QuotedBlock(String),
    Ident(String),
    CanonicalField(FieldId),
    CanonicalCollection(FieldId),
    CanonicalScoped { type_id: TypeId, field_id: FieldId },
    ErrorLit(FormulaError),
    PathSep,
    LParen,
    RParen,
    Comma,
    Semi,
    Plus,
    Minus,
    Star,
    Slash,
    Caret,
    Percent,
    Amp,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Token {
    pub kind: TokenKind,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SyntaxError {
    pub span: Span,
    pub message: String,
}

pub fn tokenize(input: &str, locale: FormulaLocale) -> Result<Vec<Token>, SyntaxError> {
    let mut tokens = Vec::new();
    let bytes = input.as_bytes();
    let mut i = 0usize;

    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    if i < bytes.len() && bytes[i] == b'=' {
        i += 1;
    }

    let dec_sep = match locale {
        FormulaLocale::PtBr => ',',
        FormulaLocale::En | FormulaLocale::Canonical => '.',
    };

    while i < input.len() {
        let ch = input[i..].chars().next().unwrap();
        if ch.is_whitespace() {
            i += ch.len_utf8();
            continue;
        }
        let start = i;
        match ch {
            '(' => {
                i += 1;
                tokens.push(Token {
                    kind: TokenKind::LParen,
                    span: Span::new(start, i),
                });
            }
            ')' => {
                i += 1;
                tokens.push(Token {
                    kind: TokenKind::RParen,
                    span: Span::new(start, i),
                });
            }
            ',' => {
                i += 1;
                tokens.push(Token {
                    kind: TokenKind::Comma,
                    span: Span::new(start, i),
                });
            }
            ';' => {
                i += 1;
                tokens.push(Token {
                    kind: TokenKind::Semi,
                    span: Span::new(start, i),
                });
            }
            '+' => {
                i += 1;
                tokens.push(Token {
                    kind: TokenKind::Plus,
                    span: Span::new(start, i),
                });
            }
            '-' | '−' => {
                i += ch.len_utf8();
                tokens.push(Token {
                    kind: TokenKind::Minus,
                    span: Span::new(start, i),
                });
            }
            '*' => {
                i += 1;
                tokens.push(Token {
                    kind: TokenKind::Star,
                    span: Span::new(start, i),
                });
            }
            '/' => {
                i += 1;
                tokens.push(Token {
                    kind: TokenKind::Slash,
                    span: Span::new(start, i),
                });
            }
            '^' => {
                i += 1;
                tokens.push(Token {
                    kind: TokenKind::Caret,
                    span: Span::new(start, i),
                });
            }
            '%' => {
                i += 1;
                tokens.push(Token {
                    kind: TokenKind::Percent,
                    span: Span::new(start, i),
                });
            }
            '&' => {
                i += 1;
                tokens.push(Token {
                    kind: TokenKind::Amp,
                    span: Span::new(start, i),
                });
            }
            '=' => {
                i += 1;
                tokens.push(Token {
                    kind: TokenKind::Eq,
                    span: Span::new(start, i),
                });
            }
            '<' => {
                i += 1;
                let next = input[i..].chars().next();
                match next {
                    Some('>') => {
                        i += 1;
                        tokens.push(Token {
                            kind: TokenKind::Ne,
                            span: Span::new(start, i),
                        });
                    }
                    Some('=') => {
                        i += 1;
                        tokens.push(Token {
                            kind: TokenKind::Le,
                            span: Span::new(start, i),
                        });
                    }
                    _ => {
                        tokens.push(Token {
                            kind: TokenKind::Lt,
                            span: Span::new(start, i),
                        });
                    }
                }
            }
            '>' => {
                i += 1;
                if input[i..].starts_with('=') {
                    i += 1;
                    tokens.push(Token {
                        kind: TokenKind::Ge,
                        span: Span::new(start, i),
                    });
                } else {
                    tokens.push(Token {
                        kind: TokenKind::Gt,
                        span: Span::new(start, i),
                    });
                }
            }
            '›' => {
                i += ch.len_utf8();
                tokens.push(Token {
                    kind: TokenKind::PathSep,
                    span: Span::new(start, i),
                });
            }
            '"' => {
                i += 1;
                let mut text = String::new();
                let mut closed = false;
                while i < input.len() {
                    let c = input[i..].chars().next().unwrap();
                    i += c.len_utf8();
                    if c == '"' {
                        if input[i..].starts_with('"') {
                            i += 1;
                            text.push('"');
                        } else {
                            closed = true;
                            break;
                        }
                    } else {
                        text.push(c);
                    }
                }
                if !closed {
                    return Err(SyntaxError {
                        span: Span::new(start, i),
                        message: msg_unclosed_quote(locale),
                    });
                }
                tokens.push(Token {
                    kind: TokenKind::Text(text),
                    span: Span::new(start, i),
                });
            }
            '[' => {
                i += 1;
                let mut name = String::new();
                let mut closed = false;
                while i < input.len() {
                    let c = input[i..].chars().next().unwrap();
                    i += c.len_utf8();
                    if c == ']' {
                        closed = true;
                        break;
                    }
                    name.push(c);
                }
                if !closed || name.trim().is_empty() {
                    return Err(SyntaxError {
                        span: Span::new(start, i),
                        message: msg_invalid_bracket(locale),
                    });
                }
                tokens.push(Token {
                    kind: TokenKind::BracketRef(name),
                    span: Span::new(start, i),
                });
            }
            '\'' => {
                i += 1;
                let mut name = String::new();
                let mut closed = false;
                while i < input.len() {
                    let c = input[i..].chars().next().unwrap();
                    i += c.len_utf8();
                    if c == '\'' {
                        if input[i..].starts_with('\'') {
                            i += 1;
                            name.push('\'');
                        } else {
                            closed = true;
                            break;
                        }
                    } else {
                        name.push(c);
                    }
                }
                if !closed || name.trim().is_empty() {
                    return Err(SyntaxError {
                        span: Span::new(start, i),
                        message: msg_invalid_block_quote(locale),
                    });
                }
                tokens.push(Token {
                    kind: TokenKind::QuotedBlock(name),
                    span: Span::new(start, i),
                });
            }
            '@' => {
                i += 1;
                let Some(tag) = input[i..].chars().next() else {
                    return Err(SyntaxError {
                        span: Span::new(start, i),
                        message: msg_unexpected_char(locale, '@'),
                    });
                };
                let tag_up = tag.to_ascii_uppercase();
                i += tag.len_utf8();
                while i < input.len() && input[i..].chars().next().unwrap().is_whitespace() {
                    i += 1;
                }
                if !input[i..].starts_with('(') {
                    return Err(SyntaxError {
                        span: Span::new(start, i),
                        message: "Esperado '(' na referência canônica".to_string(),
                    });
                }
                i += 1;
                let close_rel = input[i..].find(')').ok_or_else(|| SyntaxError {
                    span: Span::new(start, input.len()),
                    message: "Referência canônica sem ')'".to_string(),
                })?;
                let inner = &input[i..i + close_rel];
                i += close_rel + 1;
                let span = Span::new(start, i);
                match tag_up {
                    'F' => {
                        let fid = FieldId::parse_str(inner.trim()).map_err(|_| SyntaxError {
                            span,
                            message: "FieldId inválido em @F(...)".to_string(),
                        })?;
                        tokens.push(Token {
                            kind: TokenKind::CanonicalField(fid),
                            span,
                        });
                    }
                    'C' => {
                        let fid = FieldId::parse_str(inner.trim()).map_err(|_| SyntaxError {
                            span,
                            message: "FieldId inválido em @C(...)".to_string(),
                        })?;
                        tokens.push(Token {
                            kind: TokenKind::CanonicalCollection(fid),
                            span,
                        });
                    }
                    'B' => {
                        let Some((t_s, f_s)) = inner.split_once(',') else {
                            return Err(SyntaxError {
                                span,
                                message: "Esperado '@B(type_id, field_id)'".to_string(),
                            });
                        };
                        let tid = TypeId::parse_str(t_s.trim()).map_err(|_| SyntaxError {
                            span,
                            message: "TypeId inválido em @B(...)".to_string(),
                        })?;
                        let fid = FieldId::parse_str(f_s.trim()).map_err(|_| SyntaxError {
                            span,
                            message: "FieldId inválido em @B(...)".to_string(),
                        })?;
                        tokens.push(Token {
                            kind: TokenKind::CanonicalScoped {
                                type_id: tid,
                                field_id: fid,
                            },
                            span,
                        });
                    }
                    _ => {
                        return Err(SyntaxError {
                            span,
                            message: format!("Tag canônica desconhecida @{tag_up}"),
                        });
                    }
                }
            }
            '#' => {
                i += 1;
                while i < input.len() {
                    let c = input[i..].chars().next().unwrap();
                    if c.is_alphanumeric() || c == '/' || c == '!' || c == '?' {
                        i += c.len_utf8();
                        if c == '!' || c == '?' {
                            break;
                        }
                    } else {
                        break;
                    }
                }
                let raw_err = &input[start..i];
                if let Some(err) = FormulaError::from_code_str(raw_err) {
                    tokens.push(Token {
                        kind: TokenKind::ErrorLit(err),
                        span: Span::new(start, i),
                    });
                } else {
                    return Err(SyntaxError {
                        span: Span::new(start, i),
                        message: format!("erro desconhecido: {raw_err}"),
                    });
                }
            }
            c if c.is_ascii_digit() => {
                let mut saw_dec = false;
                let mut raw = String::new();
                while i < input.len() {
                    let c2 = input[i..].chars().next().unwrap();
                    if c2.is_ascii_digit() {
                        raw.push(c2);
                        i += 1;
                    } else if c2 == dec_sep && !saw_dec {
                        saw_dec = true;
                        raw.push('.');
                        i += c2.len_utf8();
                    } else {
                        break;
                    }
                }
                // Evita número terminando em separador decimal solto sem dígitos depois.
                if raw.ends_with('.') {
                    return Err(SyntaxError {
                        span: Span::new(start, i),
                        message: msg_invalid_number(locale),
                    });
                }
                let dec = Decimal::parse_canonical(&raw).map_err(|_| SyntaxError {
                    span: Span::new(start, i),
                    message: msg_invalid_number(locale),
                })?;
                tokens.push(Token {
                    kind: TokenKind::Number(dec),
                    span: Span::new(start, i),
                });
            }
            c if is_ident_start(c) => {
                while i < input.len() {
                    let c2 = input[i..].chars().next().unwrap();
                    if is_ident_cont(c2) {
                        i += c2.len_utf8();
                    } else {
                        break;
                    }
                }
                tokens.push(Token {
                    kind: TokenKind::Ident(input[start..i].to_string()),
                    span: Span::new(start, i),
                });
            }
            other => {
                return Err(SyntaxError {
                    span: Span::new(start, start + other.len_utf8()),
                    message: msg_unexpected_char(locale, other),
                });
            }
        }
    }

    Ok(tokens)
}

fn is_ident_start(c: char) -> bool {
    c.is_alphabetic() || c == '_'
}

fn is_ident_cont(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '.'
}

fn msg_unclosed_quote(locale: FormulaLocale) -> String {
    if locale == FormulaLocale::En {
        "Unclosed string literal".to_string()
    } else {
        "Aspas duplas não fechadas".to_string()
    }
}

fn msg_invalid_bracket(locale: FormulaLocale) -> String {
    if locale == FormulaLocale::En {
        "Invalid or unclosed column reference [...]".to_string()
    } else {
        "Referência de coluna [...] inválida ou não fechada".to_string()
    }
}

fn msg_invalid_block_quote(locale: FormulaLocale) -> String {
    if locale == FormulaLocale::En {
        "Invalid or unclosed block name '...'".to_string()
    } else {
        "Nome de bloco '...' inválido ou não fechado".to_string()
    }
}

fn msg_invalid_number(locale: FormulaLocale) -> String {
    if locale == FormulaLocale::En {
        "Invalid numeric literal".to_string()
    } else {
        "Número inválido".to_string()
    }
}

fn msg_unexpected_char(locale: FormulaLocale, c: char) -> String {
    if locale == FormulaLocale::En {
        format!("Unexpected character '{c}'")
    } else {
        format!("Caractere inesperado '{c}'")
    }
}
