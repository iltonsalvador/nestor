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

//! Aritmética decimal exata sem ponto flutuante binário (`f64`).
//!
//! Valores numéricos são armazenados como `mantissa * 10^-scale` (com `i128` e
//! `scale <= 18`) para evitar desvios de arredondamento em somas e valores financeiros;
//! `f64` é usado apenas pontualmente em funções não lineares de fórmula (`to_f64`).

use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::fmt;
use thiserror::Error;

/// Escala decimal máxima suportada.
pub const MAX_SCALE: u8 = 18;

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum DecimalError {
    #[error("valor numérico inválido: '{0}'")]
    InvalidSyntax(String),
    #[error("estouro numérico na operação decimal")]
    Overflow,
    #[error("divisão por zero")]
    DivisionByZero,
}

/// Número decimal exato normalizado (`mantissa * 10^-scale`).
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
pub struct Decimal {
    mantissa: i128,
    scale: u8,
}

impl Decimal {
    pub const ZERO: Self = Self {
        mantissa: 0,
        scale: 0,
    };

    /// Cria e normaliza um decimal a partir de mantissa e escala.
    pub fn from_parts(mantissa: i128, scale: u8) -> Result<Self, DecimalError> {
        if scale > MAX_SCALE {
            return Err(DecimalError::Overflow);
        }
        Ok(Self::normalize(mantissa, scale))
    }

    #[must_use]
    pub const fn from_i64(v: i64) -> Self {
        Self {
            mantissa: v as i128,
            scale: 0,
        }
    }

    #[must_use]
    pub const fn mantissa(&self) -> i128 {
        self.mantissa
    }

    #[must_use]
    pub const fn scale(&self) -> u8 {
        self.scale
    }

    #[must_use]
    pub const fn is_zero(&self) -> bool {
        self.mantissa == 0
    }

    #[must_use]
    pub const fn is_negative(&self) -> bool {
        self.mantissa < 0
    }

    fn normalize(mut mantissa: i128, mut scale: u8) -> Self {
        if mantissa == 0 {
            return Self::ZERO;
        }
        while scale > 0 && mantissa % 10 == 0 {
            mantissa /= 10;
            scale -= 1;
        }
        Self { mantissa, scale }
    }

    /// Converte para uma escala maior sem perda.
    pub fn rescaled(self, target_scale: u8) -> Result<i128, DecimalError> {
        if target_scale < self.scale {
            return Err(DecimalError::Overflow);
        }
        let diff = (target_scale - self.scale) as u32;
        let factor = 10_i128.checked_pow(diff).ok_or(DecimalError::Overflow)?;
        self.mantissa
            .checked_mul(factor)
            .ok_or(DecimalError::Overflow)
    }

    pub fn checked_add(self, rhs: Self) -> Result<Self, DecimalError> {
        let target = self.scale.max(rhs.scale);
        let a = self.rescaled(target)?;
        let b = rhs.rescaled(target)?;
        let sum = a.checked_add(b).ok_or(DecimalError::Overflow)?;
        Ok(Self::normalize(sum, target))
    }

    pub fn checked_sub(self, rhs: Self) -> Result<Self, DecimalError> {
        let target = self.scale.max(rhs.scale);
        let a = self.rescaled(target)?;
        let b = rhs.rescaled(target)?;
        let diff = a.checked_sub(b).ok_or(DecimalError::Overflow)?;
        Ok(Self::normalize(diff, target))
    }

    pub fn checked_mul(self, rhs: Self) -> Result<Self, DecimalError> {
        let prod = self
            .mantissa
            .checked_mul(rhs.mantissa)
            .ok_or(DecimalError::Overflow)?;
        let mut scale = self.scale as u16 + rhs.scale as u16;
        let mut m = prod;
        while scale > MAX_SCALE as u16 {
            let rem = m % 10;
            m /= 10;
            if rem.abs() >= 5 {
                m += rem.signum();
            }
            scale -= 1;
        }
        Ok(Self::normalize(m, scale as u8))
    }

    /// Divide com arredondamento *half-up* para `max_scale` casas decimais.
    pub fn div_rounded(self, rhs: Self, max_scale: u8) -> Result<Self, DecimalError> {
        if rhs.mantissa == 0 {
            return Err(DecimalError::DivisionByZero);
        }
        if self.mantissa == 0 {
            return Ok(Self::ZERO);
        }
        let target_scale = max_scale.min(MAX_SCALE);
        let negative = (self.mantissa < 0) ^ (rhs.mantissa < 0);
        let num = self.mantissa.unsigned_abs();
        let den = rhs.mantissa.unsigned_abs();

        // Queremos (num * 10^(target_scale + rhs.scale - self.scale)) / den
        let shift = (target_scale as i32) + (rhs.scale as i32) - (self.scale as i32);
        let (quot, rem, used_scale) = if shift >= 0 {
            let mut s = shift as u32;
            let scaled_num = loop {
                if let Some(pow) = 10_u128.checked_pow(s) {
                    if let Some(v) = num.checked_mul(pow) {
                        break v;
                    }
                }
                if s == 0 {
                    return Err(DecimalError::Overflow);
                }
                s -= 1;
            };
            let actual_scale = (s as i32 + self.scale as i32 - rhs.scale as i32).max(0) as u8;
            (scaled_num / den, scaled_num % den, actual_scale)
        } else {
            let div_pow = 10_u128
                .checked_pow((-shift) as u32)
                .ok_or(DecimalError::Overflow)?;
            let scaled_den = den.checked_mul(div_pow).ok_or(DecimalError::Overflow)?;
            (num / scaled_den, num % scaled_den, target_scale)
        };

        let effective_den = if shift >= 0 {
            den
        } else {
            den * 10_u128.pow((-shift) as u32)
        };
        let rounded = if rem.saturating_mul(2) >= effective_den {
            quot + 1
        } else {
            quot
        };
        let signed = i128::try_from(rounded).map_err(|_| DecimalError::Overflow)?;
        let final_m = if negative { -signed } else { signed };
        Ok(Self::normalize(final_m, used_scale))
    }

    /// Arredonda para `decimals` casas usando critério *half-up*.
    #[must_use]
    pub fn round_dp(self, decimals: u8) -> Self {
        if self.scale <= decimals {
            return self;
        }
        let drop = (self.scale - decimals) as u32;
        let factor = match 10_i128.checked_pow(drop) {
            Some(f) => f,
            None => return Self::ZERO,
        };
        let mut q = self.mantissa / factor;
        let rem = (self.mantissa % factor).abs();
        if rem * 2 >= factor {
            q += self.mantissa.signum();
        }
        Self::normalize(q, decimals)
    }

    /// Interpreta string canônica com `.` decimal (ex.: `"-1234.56"`).
    pub fn parse_canonical(raw: &str) -> Result<Self, DecimalError> {
        let s = raw.trim();
        if s.is_empty() {
            return Err(DecimalError::InvalidSyntax(raw.to_string()));
        }
        Self::parse_with_sep(s, '.')
    }

    /// Interpreta entrada de usuário pt-BR, en-US ou canônica (aceita `R$`, `US$`, `$`, espaços, `.` e `,`).
    ///
    /// Quando `.` e `,` coexistem, o último separador define a casa decimal; com apenas
    /// um tipo de separador repetido (ex.: `1.000.000`), assume-se separador de milhar.
    pub fn parse_user_input(raw: &str) -> Result<Self, DecimalError> {
        let mut s = raw.trim().to_string();
        if s.is_empty() {
            return Err(DecimalError::InvalidSyntax(raw.to_string()));
        }
        for prefix in ["US$", "us$", "R$", "r$", "$"] {
            if let Some(stripped) = s.strip_prefix(prefix) {
                s = stripped.trim().to_string();
                break;
            }
        }
        let s = s.replace([' ', '\u{a0}'], "");
        let has_comma = s.contains(',');
        let has_dot = s.contains('.');
        if has_comma && has_dot {
            // O último separador é o decimal e o outro é separador de milhar.
            let last_comma = s.rfind(',').unwrap_or(0);
            let last_dot = s.rfind('.').unwrap_or(0);
            if last_comma > last_dot {
                let no_thousands = s.replace('.', "");
                Self::parse_with_sep(&no_thousands, ',')
            } else {
                let no_thousands = s.replace(',', "");
                Self::parse_with_sep(&no_thousands, '.')
            }
        } else if has_comma {
            let comma_count = s.matches(',').count();
            if comma_count > 1 {
                // Múltiplas vírgulas sem ponto (ex.: 1,000,000): separador de milhar en-US.
                let no_thousands = s.replace(',', "");
                Self::parse_with_sep(&no_thousands, '.')
            } else {
                // Uma vírgula sem ponto: decimal pt-BR.
                Self::parse_with_sep(&s, ',')
            }
        } else {
            // Sem vírgula: se tiver múltiplos pontos (ex. 1.000.000), são milhares.
            let dot_count = s.matches('.').count();
            if dot_count > 1 {
                let no_thousands = s.replace('.', "");
                Self::parse_with_sep(&no_thousands, '.')
            } else {
                Self::parse_with_sep(&s, '.')
            }
        }
    }

    fn parse_with_sep(s: &str, sep: char) -> Result<Self, DecimalError> {
        let (neg, body) = if let Some(rest) = s.strip_prefix('-') {
            (true, rest)
        } else if let Some(rest) = s.strip_prefix('+') {
            (false, rest)
        } else {
            (false, s)
        };
        if body.is_empty() {
            return Err(DecimalError::InvalidSyntax(s.to_string()));
        }

        let (int_part, frac_part) = match body.split_once(sep) {
            Some((a, b)) => {
                if b.contains(sep) || (a.is_empty() && b.is_empty()) {
                    return Err(DecimalError::InvalidSyntax(s.to_string()));
                }
                (a, b)
            }
            None => (body, ""),
        };

        if !int_part.bytes().all(|b| b.is_ascii_digit())
            || !frac_part.bytes().all(|b| b.is_ascii_digit())
        {
            return Err(DecimalError::InvalidSyntax(s.to_string()));
        }
        if frac_part.len() > MAX_SCALE as usize {
            return Err(DecimalError::Overflow);
        }

        let combined = format!("{int_part}{frac_part}");
        let mut mantissa: i128 = if combined.is_empty() {
            0
        } else {
            combined.parse().map_err(|_| DecimalError::Overflow)?
        };
        if neg {
            mantissa = mantissa.checked_neg().ok_or(DecimalError::Overflow)?;
        }
        Ok(Self::normalize(mantissa, frac_part.len() as u8))
    }

    /// Formata em string canônica com `.` decimal sem separador de milhar.
    #[must_use]
    pub fn to_string_canonical(self) -> String {
        if self.mantissa == 0 {
            return "0".to_string();
        }
        let neg = self.mantissa < 0;
        let abs = self.mantissa.unsigned_abs().to_string();
        let body = if self.scale == 0 {
            abs
        } else {
            let s = self.scale as usize;
            if abs.len() <= s {
                let zeros = "0".repeat(s - abs.len());
                format!("0.{zeros}{abs}")
            } else {
                let split = abs.len() - s;
                format!("{}.{}", &abs[..split], &abs[split..])
            }
        };
        if neg {
            format!("-{body}")
        } else {
            body
        }
    }

    /// Converte para `f64` para funções matemáticas não lineares (`RAIZ`, `POTÊNCIA`, estatísticas).
    #[must_use]
    pub fn to_f64(self) -> f64 {
        let base = self.mantissa as f64;
        if self.scale == 0 {
            base
        } else {
            base / 10_f64.powi(i32::from(self.scale))
        }
    }

    /// Converte de `f64` validando finitude, arredondando até 12 casas e evitando overflow.
    pub fn from_f64_checked(v: f64) -> Result<Self, DecimalError> {
        if !v.is_finite() {
            return Err(DecimalError::Overflow);
        }
        if v == 0.0 {
            return Ok(Self::ZERO);
        }
        let abs = v.abs();
        let decimals: u8 = if abs >= 1e18 {
            0
        } else if abs >= 1e12 {
            4
        } else {
            12
        };
        let s = format!("{v:.prec$}", prec = usize::from(decimals));
        Self::parse_canonical(&s)
    }
}

impl Ord for Decimal {
    fn cmp(&self, other: &Self) -> Ordering {
        if self.mantissa == other.mantissa && self.scale == other.scale {
            return Ordering::Equal;
        }
        let target = self.scale.max(other.scale);
        if let (Ok(a), Ok(b)) = (self.rescaled(target), other.rescaled(target)) {
            return a.cmp(&b);
        }
        // Fallback sem overflow comparando parte inteira e fração normalizada:
        // diferenças extremas de escala (ex.: 1e30 vs 1e-18) podem estourar `i128` ao reescalar.
        let sign = (self.mantissa.signum()).cmp(&other.mantissa.signum());
        if sign != Ordering::Equal {
            return sign;
        }
        let (a_int, a_frac) = split_int_frac(self.mantissa, self.scale);
        let (b_int, b_frac) = split_int_frac(other.mantissa, other.scale);
        a_int.cmp(&b_int).then_with(|| a_frac.cmp(&b_frac))
    }
}

fn split_int_frac(mantissa: i128, scale: u8) -> (i128, String) {
    if scale == 0 {
        return (mantissa, String::new());
    }
    let pow = 10_i128.pow(scale as u32);
    let int_part = mantissa / pow;
    let frac_abs = (mantissa % pow).unsigned_abs();
    let frac = format!("{:0width$}", frac_abs, width = scale as usize);
    (int_part, frac)
}

impl PartialOrd for Decimal {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl fmt::Display for Decimal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_string_canonical())
    }
}
