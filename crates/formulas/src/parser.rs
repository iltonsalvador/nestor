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

//! Parser descendente recursivo com precedência padrão de planilhas.
//!
//! Mantém precedência `comparações < & < +/- < */÷ < ^ < % < unário` e registra
//! o `Span` completo de cada nó composto para mensagens de erro precisas no editor.

use crate::ast::{
    BinaryOp, FormulaLocale, ParsedExprKind, ParsedLiteral, ParsedNode, Span, UnaryOp,
};
use crate::lexer::{tokenize, SyntaxError, Token, TokenKind};

pub fn parse_formula(input: &str, locale: FormulaLocale) -> Result<ParsedNode, SyntaxError> {
    let trimmed = input.trim();
    if trimmed.is_empty() || trimmed == "=" {
        return Err(SyntaxError {
            span: Span::new(0, input.len()),
            message: if locale == FormulaLocale::En {
                "Empty formula".to_string()
            } else {
                "Fórmula vazia".to_string()
            },
        });
    }
    let tokens = tokenize(input, locale)?;
    if tokens.is_empty() {
        return Err(SyntaxError {
            span: Span::new(0, input.len()),
            message: if locale == FormulaLocale::En {
                "Empty formula".to_string()
            } else {
                "Fórmula vazia".to_string()
            },
        });
    }
    let mut parser = Parser {
        tokens: &tokens,
        pos: 0,
        locale,
        input_len: input.len(),
    };
    let node = parser.parse_comparison()?;
    if let Some(tok) = parser.peek() {
        return Err(SyntaxError {
            span: tok.span,
            message: if locale == FormulaLocale::En {
                "Unexpected token after expression".to_string()
            } else {
                "Trecho inesperado após a expressão".to_string()
            },
        });
    }
    Ok(node)
}

struct Parser<'a> {
    tokens: &'a [Token],
    pos: usize,
    locale: FormulaLocale,
    input_len: usize,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<&'a Token> {
        self.tokens.get(self.pos)
    }

    fn peek_n(&self, offset: usize) -> Option<&'a Token> {
        self.tokens.get(self.pos + offset)
    }

    fn next(&mut self) -> Option<&'a Token> {
        let tok = self.tokens.get(self.pos)?;
        self.pos += 1;
        Some(tok)
    }

    fn eof_span(&self) -> Span {
        Span::new(self.input_len.saturating_sub(1), self.input_len)
    }

    fn parse_comparison(&mut self) -> Result<ParsedNode, SyntaxError> {
        let mut left = self.parse_concat()?;
        while let Some(tok) = self.peek() {
            let op = match tok.kind {
                TokenKind::Eq => BinaryOp::Eq,
                TokenKind::Ne => BinaryOp::Ne,
                TokenKind::Lt => BinaryOp::Lt,
                TokenKind::Le => BinaryOp::Le,
                TokenKind::Gt => BinaryOp::Gt,
                TokenKind::Ge => BinaryOp::Ge,
                _ => break,
            };
            self.next();
            let right = self.parse_concat()?;
            let span = Span::new(left.span.start, right.span.end);
            left = ParsedNode {
                span,
                kind: ParsedExprKind::Binary {
                    op,
                    left: Box::new(left),
                    right: Box::new(right),
                },
            };
        }
        Ok(left)
    }

    fn parse_concat(&mut self) -> Result<ParsedNode, SyntaxError> {
        let mut left = self.parse_add_sub()?;
        while let Some(tok) = self.peek() {
            if tok.kind != TokenKind::Amp {
                break;
            }
            self.next();
            let right = self.parse_add_sub()?;
            let span = Span::new(left.span.start, right.span.end);
            left = ParsedNode {
                span,
                kind: ParsedExprKind::Binary {
                    op: BinaryOp::Concat,
                    left: Box::new(left),
                    right: Box::new(right),
                },
            };
        }
        Ok(left)
    }

    fn parse_add_sub(&mut self) -> Result<ParsedNode, SyntaxError> {
        let mut left = self.parse_mul_div()?;
        while let Some(tok) = self.peek() {
            let op = match tok.kind {
                TokenKind::Plus => BinaryOp::Add,
                TokenKind::Minus => BinaryOp::Sub,
                _ => break,
            };
            self.next();
            let right = self.parse_mul_div()?;
            let span = Span::new(left.span.start, right.span.end);
            left = ParsedNode {
                span,
                kind: ParsedExprKind::Binary {
                    op,
                    left: Box::new(left),
                    right: Box::new(right),
                },
            };
        }
        Ok(left)
    }

    fn parse_mul_div(&mut self) -> Result<ParsedNode, SyntaxError> {
        let mut left = self.parse_unary()?;
        while let Some(tok) = self.peek() {
            let op = match tok.kind {
                TokenKind::Star => BinaryOp::Mul,
                TokenKind::Slash => BinaryOp::Div,
                _ => break,
            };
            self.next();
            let right = self.parse_unary()?;
            let span = Span::new(left.span.start, right.span.end);
            left = ParsedNode {
                span,
                kind: ParsedExprKind::Binary {
                    op,
                    left: Box::new(left),
                    right: Box::new(right),
                },
            };
        }
        Ok(left)
    }

    fn parse_unary(&mut self) -> Result<ParsedNode, SyntaxError> {
        if let Some(tok) = self.peek() {
            let op = match tok.kind {
                TokenKind::Plus => Some(UnaryOp::Plus),
                TokenKind::Minus => Some(UnaryOp::Minus),
                _ => None,
            };
            if let Some(op) = op {
                let start = tok.span.start;
                self.next();
                let inner = self.parse_unary()?;
                let span = Span::new(start, inner.span.end);
                return Ok(ParsedNode {
                    span,
                    kind: ParsedExprKind::Unary {
                        op,
                        expr: Box::new(inner),
                    },
                });
            }
        }
        self.parse_power()
    }

    fn parse_power(&mut self) -> Result<ParsedNode, SyntaxError> {
        let base = self.parse_postfix()?;
        if let Some(tok) = self.peek() {
            if tok.kind == TokenKind::Caret {
                self.next();
                let exp = self.parse_unary()?;
                let span = Span::new(base.span.start, exp.span.end);
                return Ok(ParsedNode {
                    span,
                    kind: ParsedExprKind::Binary {
                        op: BinaryOp::Pow,
                        left: Box::new(base),
                        right: Box::new(exp),
                    },
                });
            }
        }
        Ok(base)
    }

    fn parse_postfix(&mut self) -> Result<ParsedNode, SyntaxError> {
        let mut node = self.parse_primary()?;
        while let Some(tok) = self.peek() {
            if tok.kind == TokenKind::Percent {
                let end = tok.span.end;
                self.next();
                node = ParsedNode {
                    span: Span::new(node.span.start, end),
                    kind: ParsedExprKind::Percent(Box::new(node)),
                };
            } else {
                break;
            }
        }
        Ok(node)
    }

    fn parse_primary(&mut self) -> Result<ParsedNode, SyntaxError> {
        let Some(tok) = self.peek().cloned() else {
            return Err(SyntaxError {
                span: self.eof_span(),
                message: if self.locale == FormulaLocale::En {
                    "Unexpected end of formula".to_string()
                } else {
                    "Fim inesperado da fórmula".to_string()
                },
            });
        };

        match &tok.kind {
            TokenKind::Number(d) => {
                self.next();
                Ok(ParsedNode {
                    span: tok.span,
                    kind: ParsedExprKind::Literal(ParsedLiteral::Number(*d)),
                })
            }
            TokenKind::Text(s) => {
                self.next();
                Ok(ParsedNode {
                    span: tok.span,
                    kind: ParsedExprKind::Literal(ParsedLiteral::Text(s.clone())),
                })
            }
            TokenKind::ErrorLit(e) => {
                self.next();
                Ok(ParsedNode {
                    span: tok.span,
                    kind: ParsedExprKind::Literal(ParsedLiteral::Error(*e)),
                })
            }
            TokenKind::BracketRef(col) => {
                self.next();
                Ok(ParsedNode {
                    span: tok.span,
                    kind: ParsedExprKind::SameRowField(col.clone()),
                })
            }
            TokenKind::LParen => {
                let start = tok.span.start;
                self.next();
                let inner = self.parse_comparison()?;
                let end_tok = self.next().ok_or_else(|| SyntaxError {
                    span: Span::new(start, self.input_len),
                    message: if self.locale == FormulaLocale::En {
                        "Missing closing ')'".to_string()
                    } else {
                        "Parêntese ')' não fechado".to_string()
                    },
                })?;
                if end_tok.kind != TokenKind::RParen {
                    return Err(SyntaxError {
                        span: end_tok.span,
                        message: if self.locale == FormulaLocale::En {
                            "Expected ')'".to_string()
                        } else {
                            "Esperado ')'".to_string()
                        },
                    });
                }
                Ok(ParsedNode {
                    span: Span::new(start, end_tok.span.end),
                    kind: ParsedExprKind::Group(Box::new(inner)),
                })
            }
            TokenKind::CanonicalField(fid) => {
                let fid = *fid;
                self.next();
                Ok(ParsedNode {
                    span: tok.span,
                    kind: ParsedExprKind::CanonicalField(fid),
                })
            }
            TokenKind::CanonicalCollection(fid) => {
                let fid = *fid;
                self.next();
                Ok(ParsedNode {
                    span: tok.span,
                    kind: ParsedExprKind::CanonicalCollection(fid),
                })
            }
            TokenKind::CanonicalScoped { type_id, field_id } => {
                let (type_id, field_id) = (*type_id, *field_id);
                self.next();
                Ok(ParsedNode {
                    span: tok.span,
                    kind: ParsedExprKind::CanonicalScoped { type_id, field_id },
                })
            }
            TokenKind::Ident(name) => {
                if self.peek_n(1).is_some_and(|n| n.kind == TokenKind::LParen) {
                    return self.parse_function_call(name.clone(), tok.span);
                }
                if self.has_block_col_continuation() {
                    return self.parse_scoped_ref();
                }
                self.next();
                if let Some(b) = parse_bool_ident(name, self.locale) {
                    return Ok(ParsedNode {
                        span: tok.span,
                        kind: ParsedExprKind::Literal(ParsedLiteral::Boolean(b)),
                    });
                }
                Ok(ParsedNode {
                    span: tok.span,
                    kind: ParsedExprKind::BareIdent(name.clone()),
                })
            }
            TokenKind::QuotedBlock(_) => {
                if self.has_block_col_continuation() {
                    return self.parse_scoped_ref();
                }
                Err(SyntaxError {
                    span: tok.span,
                    message: if self.locale == FormulaLocale::En {
                        "Expected '[Column]' after block name".to_string()
                    } else {
                        "Esperado '[Coluna]' após o nome do bloco".to_string()
                    },
                })
            }
            _ => Err(SyntaxError {
                span: tok.span,
                message: if self.locale == FormulaLocale::En {
                    "Expected value, reference, or function".to_string()
                } else {
                    "Esperado valor, referência ou função".to_string()
                },
            }),
        }
    }

    fn has_block_col_continuation(&self) -> bool {
        let mut idx = 1usize;
        while let Some(t) = self.peek_n(idx) {
            match &t.kind {
                TokenKind::BracketRef(_) => return true,
                TokenKind::PathSep => {
                    idx += 1;
                    if !matches!(
                        self.peek_n(idx).map(|n| &n.kind),
                        Some(TokenKind::Ident(_) | TokenKind::QuotedBlock(_))
                    ) {
                        return false;
                    }
                    idx += 1;
                }
                _ => return false,
            }
        }
        false
    }

    fn parse_scoped_ref(&mut self) -> Result<ParsedNode, SyntaxError> {
        let first = self.next().unwrap();
        let start = first.span.start;
        let mut block_path = Vec::new();
        match &first.kind {
            TokenKind::Ident(s) | TokenKind::QuotedBlock(s) => block_path.push(s.clone()),
            _ => unreachable!(),
        }
        while self.peek().is_some_and(|t| t.kind == TokenKind::PathSep) {
            self.next();
            let seg = self.next().ok_or_else(|| SyntaxError {
                span: self.eof_span(),
                message: "Caminho de bloco incompleto".to_string(),
            })?;
            match &seg.kind {
                TokenKind::Ident(s) | TokenKind::QuotedBlock(s) => block_path.push(s.clone()),
                _ => {
                    return Err(SyntaxError {
                        span: seg.span,
                        message: "Segmento de bloco inválido".to_string(),
                    })
                }
            }
        }
        let col_tok = self.next().ok_or_else(|| SyntaxError {
            span: self.eof_span(),
            message: "Esperado '[Coluna]'".to_string(),
        })?;
        let TokenKind::BracketRef(col) = &col_tok.kind else {
            return Err(SyntaxError {
                span: col_tok.span,
                message: "Esperado '[Coluna]'".to_string(),
            });
        };
        Ok(ParsedNode {
            span: Span::new(start, col_tok.span.end),
            kind: ParsedExprKind::ScopedField {
                block_path,
                column: col.clone(),
            },
        })
    }

    fn parse_function_call(
        &mut self,
        name: String,
        name_span: Span,
    ) -> Result<ParsedNode, SyntaxError> {
        self.next(); // ident
        self.next(); // LParen
        let mut args = Vec::new();
        if !self.peek().is_some_and(|t| t.kind == TokenKind::RParen) {
            loop {
                args.push(self.parse_comparison()?);
                let Some(sep) = self.peek().cloned() else {
                    return Err(SyntaxError {
                        span: Span::new(name_span.start, self.input_len),
                        message: if self.locale == FormulaLocale::En {
                            "Unclosed function call ')'".to_string()
                        } else {
                            "Chamada de função sem ')' de fechamento".to_string()
                        },
                    });
                };
                match sep.kind {
                    TokenKind::RParen => break,
                    TokenKind::Semi if self.locale == FormulaLocale::PtBr => {
                        self.next();
                    }
                    TokenKind::Comma if self.locale != FormulaLocale::PtBr => {
                        self.next();
                    }
                    TokenKind::Comma if self.locale == FormulaLocale::PtBr => {
                        return Err(SyntaxError {
                            span: sep.span,
                            message: "Use ';' para separar argumentos (',' é separador decimal)"
                                .to_string(),
                        });
                    }
                    TokenKind::Semi if self.locale != FormulaLocale::PtBr => {
                        return Err(SyntaxError {
                            span: sep.span,
                            message: "Use ',' to separate arguments".to_string(),
                        });
                    }
                    _ => {
                        return Err(SyntaxError {
                            span: sep.span,
                            message: if self.locale == FormulaLocale::En {
                                "Expected ',' or ')'".to_string()
                            } else {
                                "Esperado ';' ou ')'".to_string()
                            },
                        });
                    }
                }
            }
        }
        let close = self.next().ok_or_else(|| SyntaxError {
            span: Span::new(name_span.start, self.input_len),
            message: "Esperado ')'".to_string(),
        })?;
        Ok(ParsedNode {
            span: Span::new(name_span.start, close.span.end),
            kind: ParsedExprKind::Call {
                name,
                name_span,
                args,
            },
        })
    }
}

fn parse_bool_ident(name: &str, locale: FormulaLocale) -> Option<bool> {
    let up = name.to_uppercase();
    match locale {
        FormulaLocale::PtBr => match up.as_str() {
            "VERDADEIRO" | "TRUE" => Some(true),
            "FALSO" | "FALSE" => Some(false),
            _ => None,
        },
        FormulaLocale::En | FormulaLocale::Canonical => match up.as_str() {
            "TRUE" => Some(true),
            "FALSE" => Some(false),
            _ => None,
        },
    }
}
