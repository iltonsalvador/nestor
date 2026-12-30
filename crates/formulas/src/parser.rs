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
use nestor_i18n::{FormulaSyntaxStrings, Locale};

pub fn parse_formula(input: &str, locale: FormulaLocale) -> Result<ParsedNode, SyntaxError> {
    let syn = &locale.i18n_locale().strings().formulas.syntax;
    let trimmed = input.trim();
    if trimmed.is_empty() || trimmed == "=" {
        return Err(SyntaxError {
            span: Span::new(0, input.len()),
            message: syn.empty_formula.clone(),
        });
    }
    let tokens = tokenize(input, locale)?;
    if tokens.is_empty() {
        return Err(SyntaxError {
            span: Span::new(0, input.len()),
            message: syn.empty_formula.clone(),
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
            message: syn.unexpected_trailing_token.clone(),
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

    fn syn(&self) -> &'static FormulaSyntaxStrings {
        &self.locale.i18n_locale().strings().formulas.syntax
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
        let syn = self.syn();
        let Some(tok) = self.peek().cloned() else {
            return Err(SyntaxError {
                span: self.eof_span(),
                message: syn.unexpected_end.clone(),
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
                    message: syn.missing_closing_paren.clone(),
                })?;
                if end_tok.kind != TokenKind::RParen {
                    return Err(SyntaxError {
                        span: end_tok.span,
                        message: syn.expected_closing_paren.clone(),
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
            TokenKind::CanonicalCrossSheet {
                sheet_id,
                type_id,
                field_id,
            } => {
                let (sheet_id, type_id, field_id) = (*sheet_id, *type_id, *field_id);
                self.next();
                Ok(ParsedNode {
                    span: tok.span,
                    kind: ParsedExprKind::CanonicalCrossSheet {
                        sheet_id,
                        type_id,
                        field_id,
                    },
                })
            }
            TokenKind::Ident(name) => {
                if self.peek_n(1).is_some_and(|n| n.kind == TokenKind::Bang) {
                    return self.parse_cross_sheet_ref();
                }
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
                if self.peek_n(1).is_some_and(|n| n.kind == TokenKind::Bang) {
                    return self.parse_cross_sheet_ref();
                }
                if self.has_block_col_continuation() {
                    return self.parse_scoped_ref();
                }
                Err(SyntaxError {
                    span: tok.span,
                    message: syn.expected_column_after_block.clone(),
                })
            }
            _ => Err(SyntaxError {
                span: tok.span,
                message: syn.expected_primary.clone(),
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
        let syn = self.syn();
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
                message: syn.incomplete_block_path.clone(),
            })?;
            match &seg.kind {
                TokenKind::Ident(s) | TokenKind::QuotedBlock(s) => block_path.push(s.clone()),
                _ => {
                    return Err(SyntaxError {
                        span: seg.span,
                        message: syn.invalid_block_segment.clone(),
                    })
                }
            }
        }
        let col_tok = self.next().ok_or_else(|| SyntaxError {
            span: self.eof_span(),
            message: syn.expected_column.clone(),
        })?;
        let TokenKind::BracketRef(col) = &col_tok.kind else {
            return Err(SyntaxError {
                span: col_tok.span,
                message: syn.expected_column.clone(),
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

    fn parse_cross_sheet_ref(&mut self) -> Result<ParsedNode, SyntaxError> {
        let syn = self.syn();
        let sheet_tok = self.next().unwrap();
        let start = sheet_tok.span.start;
        let sheet_name = match &sheet_tok.kind {
            TokenKind::Ident(s) | TokenKind::QuotedBlock(s) => s.clone(),
            _ => unreachable!(),
        };
        let bang = self.next();
        debug_assert!(bang.is_some_and(|t| t.kind == TokenKind::Bang));

        let first_blk = self.next().ok_or_else(|| SyntaxError {
            span: self.eof_span(),
            message: syn.incomplete_block_path.clone(),
        })?;
        let mut block_path = Vec::new();
        match &first_blk.kind {
            TokenKind::Ident(s) | TokenKind::QuotedBlock(s) => block_path.push(s.clone()),
            _ => {
                return Err(SyntaxError {
                    span: first_blk.span,
                    message: syn.invalid_block_segment.clone(),
                });
            }
        }
        while self.peek().is_some_and(|t| t.kind == TokenKind::PathSep) {
            self.next();
            let seg = self.next().ok_or_else(|| SyntaxError {
                span: self.eof_span(),
                message: syn.incomplete_block_path.clone(),
            })?;
            match &seg.kind {
                TokenKind::Ident(s) | TokenKind::QuotedBlock(s) => block_path.push(s.clone()),
                _ => {
                    return Err(SyntaxError {
                        span: seg.span,
                        message: syn.invalid_block_segment.clone(),
                    })
                }
            }
        }
        let col_tok = self.next().ok_or_else(|| SyntaxError {
            span: self.eof_span(),
            message: syn.expected_column.clone(),
        })?;
        let TokenKind::BracketRef(col) = &col_tok.kind else {
            return Err(SyntaxError {
                span: col_tok.span,
                message: syn.expected_column.clone(),
            });
        };
        Ok(ParsedNode {
            span: Span::new(start, col_tok.span.end),
            kind: ParsedExprKind::CrossSheetField {
                sheet_name,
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
        let syn = self.syn();
        self.next(); // ident
        self.next(); // LParen
        let mut args = Vec::new();
        if !self.peek().is_some_and(|t| t.kind == TokenKind::RParen) {
            loop {
                args.push(self.parse_comparison()?);
                let Some(sep) = self.peek().cloned() else {
                    return Err(SyntaxError {
                        span: Span::new(name_span.start, self.input_len),
                        message: syn.unclosed_func_call.clone(),
                    });
                };
                let uses_semi = self.locale.uses_decimal_comma();
                match sep.kind {
                    TokenKind::RParen => break,
                    TokenKind::Semi if uses_semi => {
                        self.next();
                    }
                    TokenKind::Comma if !uses_semi => {
                        self.next();
                    }
                    TokenKind::Comma if uses_semi => {
                        return Err(SyntaxError {
                            span: sep.span,
                            message: syn.wrong_arg_separator.clone(),
                        });
                    }
                    TokenKind::Semi if !uses_semi => {
                        return Err(SyntaxError {
                            span: sep.span,
                            message: syn.wrong_arg_separator.clone(),
                        });
                    }
                    _ => {
                        return Err(SyntaxError {
                            span: sep.span,
                            message: syn.expected_arg_sep_or_paren.clone(),
                        });
                    }
                }
            }
        }
        let close = self.next().ok_or_else(|| SyntaxError {
            span: Span::new(name_span.start, self.input_len),
            message: syn.expected_closing_paren.clone(),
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
    let up = name.trim().to_uppercase();
    let check_locale = |loc: Locale| -> Option<bool> {
        let kw = &loc.strings().formulas.keywords;
        if kw.bool_true.trim().to_uppercase() == up {
            return Some(true);
        }
        if kw.bool_false.trim().to_uppercase() == up {
            return Some(false);
        }
        None
    };
    check_locale(locale.i18n_locale()).or_else(|| {
        if locale != FormulaLocale::En && locale != FormulaLocale::Canonical {
            check_locale(Locale::En)
        } else {
            None
        }
    })
}
