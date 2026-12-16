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

use serde::{Deserialize, Deserializer, Serialize, Serializer};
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
///
/// Armazena `mantissa` em little-endian `[u8; 16]` para reduzir alinhamento de 16 para 1 byte
/// (`size_of::<Decimal>() == 17` vs 32 bytes e `size_of::<Value>() == 32` vs 48 bytes) (`[E01]`).
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub struct Decimal {
    mantissa_le: [u8; 16],
    scale: u8,
}

#[derive(Serialize, Deserialize)]
struct DecimalSerde {
    mantissa: i128,
    scale: u8,
}

impl Serialize for Decimal {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        DecimalSerde {
            mantissa: self.mantissa(),
            scale: self.scale,
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Decimal {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = DecimalSerde::deserialize(deserializer)?;
        Ok(Self::from_raw(raw.mantissa, raw.scale))
    }
}

impl Decimal {
    pub const ZERO: Self = Self::from_raw(0, 0);

    #[must_use]
    const fn from_raw(mantissa: i128, scale: u8) -> Self {
        Self {
            mantissa_le: mantissa.to_le_bytes(),
            scale,
        }
    }

    /// Cria e normaliza um decimal a partir de mantissa e escala.
    pub fn from_parts(mantissa: i128, scale: u8) -> Result<Self, DecimalError> {
        if scale > MAX_SCALE {
            return Err(DecimalError::Overflow);
        }
        Ok(Self::normalize(mantissa, scale))
    }

    #[must_use]
    pub const fn from_i64(v: i64) -> Self {
        Self::from_raw(v as i128, 0)
    }

    #[must_use]
    pub const fn mantissa(&self) -> i128 {
        i128::from_le_bytes(self.mantissa_le)
    }

    #[must_use]
    pub const fn scale(&self) -> u8 {
        self.scale
    }

    #[must_use]
    pub const fn is_zero(&self) -> bool {
        self.mantissa() == 0
    }

    #[must_use]
    pub const fn is_negative(&self) -> bool {
        self.mantissa() < 0
    }

    fn normalize(mut mantissa: i128, mut scale: u8) -> Self {
        if mantissa == 0 {
            return Self::ZERO;
        }
        while scale > 0 && mantissa % 10 == 0 {
            mantissa /= 10;
            scale -= 1;
        }
        Self::from_raw(mantissa, scale)
    }

    /// Converte para uma escala maior sem perda.
    pub fn rescaled(self, target_scale: u8) -> Result<i128, DecimalError> {
        if target_scale < self.scale {
            return Err(DecimalError::Overflow);
        }
        let diff = (target_scale - self.scale) as u32;
        let factor = 10_i128.checked_pow(diff).ok_or(DecimalError::Overflow)?;
        self.mantissa()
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
            .mantissa()
            .checked_mul(rhs.mantissa())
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
        let lhs_m = self.mantissa();
        let rhs_m = rhs.mantissa();
        if rhs_m == 0 {
            return Err(DecimalError::DivisionByZero);
        }
        if lhs_m == 0 {
            return Ok(Self::ZERO);
        }
        let negative = (lhs_m < 0) ^ (rhs_m < 0);
        let num = lhs_m.unsigned_abs();
        let den = rhs_m.unsigned_abs();
        if num == 0 {
            return Ok(Self::ZERO);
        }

        let target = i32::from(max_scale.min(MAX_SCALE));
        let cur_scale_start = i32::from(self.scale) - i32::from(rhs.scale);

        let (mut q, r, eff_den, used_scale) = if cur_scale_start > target {
            let drop = (cur_scale_start - target) as u32;
            if let Some(div_den) = 10_u128.checked_pow(drop).and_then(|p| den.checked_mul(p)) {
                (num / div_den, num % div_den, div_den, target as u8)
            } else {
                // `num <= i128::MAX < u128::MAX / 2 < den * 10^drop` => quociente e arredondamento são 0.
                return Ok(Self::ZERO);
            }
        } else {
            let mut q = num / den;
            let mut r = num % den;
            let mut cur_scale = cur_scale_start;

            // Obrigatório atingir pelo menos escala 0 (sem perda da parte inteira).
            while cur_scale < 0 {
                let (digit, next_r) = mul10_div_rem(r, den);
                q = q
                    .checked_mul(10)
                    .and_then(|v| v.checked_add(digit))
                    .ok_or(DecimalError::Overflow)?;
                r = next_r;
                cur_scale += 1;
            }

            // Sobe casas decimais até `target` enquanto couber em `i128`.
            while cur_scale < target {
                let (digit, next_r) = mul10_div_rem(r, den);
                let Some(next_q) = q.checked_mul(10).and_then(|v| v.checked_add(digit)) else {
                    break;
                };
                if !fits_signed_i128(next_q, negative) {
                    break;
                }
                q = next_q;
                r = next_r;
                cur_scale += 1;
            }

            (q, r, den, cur_scale as u8)
        };

        let (r2, carry) = r.overflowing_add(r);
        if carry || r2 >= eff_den {
            q = q.checked_add(1).ok_or(DecimalError::Overflow)?;
        }
        let final_m = signed_from_abs(q, negative).ok_or(DecimalError::Overflow)?;
        Ok(Self::normalize(final_m, used_scale))
    }

    /// Arredonda para `decimals` casas usando critério *half-up*.
    #[must_use]
    pub fn round_dp(self, decimals: u8) -> Self {
        self.round_dp_signed(i32::from(decimals)).unwrap_or(self)
    }

    /// Arredonda para `digits` casas (aceita negativo) usando critério *half-up* away-from-zero em `i128`.
    pub fn round_dp_signed(self, digits: i32) -> Result<Self, DecimalError> {
        self.round_with_mode(digits, RoundMode::HalfUp)
    }

    /// Arredonda afastando-se de zero (`ARREDONDAR.PARA.CIMA` / `ROUNDUP`) exatamente em `i128`.
    pub fn round_up_dp(self, digits: i32) -> Result<Self, DecimalError> {
        self.round_with_mode(digits, RoundMode::Up)
    }

    /// Arredonda em direção a zero (`ARREDONDAR.PARA.BAIXO` / `ROUNDDOWN`) exatamente em `i128`.
    pub fn round_down_dp(self, digits: i32) -> Result<Self, DecimalError> {
        self.round_with_mode(digits, RoundMode::Truncate)
    }

    fn round_with_mode(self, digits: i32, mode: RoundMode) -> Result<Self, DecimalError> {
        let drop = i64::from(self.scale) - i64::from(digits);
        if drop <= 0 {
            return Ok(self);
        }
        let m = self.mantissa();
        let negative = m < 0;
        let abs_m = m.unsigned_abs();
        let mut q = if let Some(factor) = u32::try_from(drop)
            .ok()
            .and_then(|d| 10_u128.checked_pow(d))
        {
            let q0 = abs_m / factor;
            let rem = abs_m % factor;
            let bump = match mode {
                RoundMode::Truncate => false,
                RoundMode::Up => rem != 0,
                RoundMode::HalfUp => rem >= factor / 2,
            };
            if bump {
                q0.checked_add(1).ok_or(DecimalError::Overflow)?
            } else {
                q0
            }
        } else {
            // `factor >= 10^39 > i128::MAX`, então `abs_m < factor / 2`.
            match mode {
                RoundMode::Up if abs_m != 0 => 1,
                _ => 0,
            }
        };

        let out_scale = if digits >= 0 {
            (digits as u8).min(MAX_SCALE)
        } else {
            if q != 0 {
                let scale_exp =
                    u32::try_from(-i64::from(digits)).map_err(|_| DecimalError::Overflow)?;
                let mult = 10_u128
                    .checked_pow(scale_exp)
                    .ok_or(DecimalError::Overflow)?;
                q = q.checked_mul(mult).ok_or(DecimalError::Overflow)?;
            }
            0
        };
        let signed = signed_from_abs(q, negative).ok_or(DecimalError::Overflow)?;
        Ok(Self::normalize(signed, out_scale))
    }

    /// Resto no padrão Excel (`MOD(a, b) = a - b * FLOOR(a / b)`), com sinal do divisor.
    pub fn rem_euclid_excel(self, rhs: Self) -> Result<Self, DecimalError> {
        if rhs.is_zero() {
            return Err(DecimalError::DivisionByZero);
        }
        if self.is_zero() {
            return Ok(Self::ZERO);
        }
        let lhs_m = self.mantissa();
        let rhs_m = rhs.mantissa();
        let common_scale = self.scale.max(rhs.scale);
        let scale_a = 10_i128.checked_pow(u32::from(common_scale - self.scale));
        let scale_b = 10_i128.checked_pow(u32::from(common_scale - rhs.scale));
        if let (Some(a), Some(b)) = (
            scale_a.and_then(|s| lhs_m.checked_mul(s)),
            scale_b.and_then(|s| rhs_m.checked_mul(s)),
        ) {
            let b_abs = b.abs();
            let mut r = a.rem_euclid(b_abs);
            if r != 0 && b < 0 {
                r -= b_abs;
            }
            return Ok(Self::normalize(r, common_scale));
        }

        // Fallback exato sem f64 para escalas extremas.
        if self.scale < rhs.scale {
            // `|self|` grande multiplicado por 10^(sb - sa) módulo `|b|`, na escala `rhs.scale`.
            let b_abs = rhs_m.unsigned_abs();
            let diff = rhs.scale - self.scale;
            let mut rem = lhs_m.unsigned_abs() % b_abs;
            for _ in 0..diff {
                rem = mul10_div_rem(rem, b_abs).1;
            }
            let r_pos = if rem == 0 {
                0
            } else if lhs_m < 0 {
                b_abs - rem
            } else {
                rem
            };
            let mut signed = i128::try_from(r_pos).map_err(|_| DecimalError::Overflow)?;
            if signed != 0 && rhs_m < 0 {
                let b_signed = rhs_m.abs();
                signed -= b_signed;
            }
            Ok(Self::normalize(signed, rhs.scale))
        } else {
            // `|rhs| * 10^(sa - sb) > i128::MAX >= |self|`, logo `|self| < |rhs|`.
            if (lhs_m < 0) == (rhs_m < 0) {
                Ok(self)
            } else {
                self.checked_add(rhs)
            }
        }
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
        let m = self.mantissa();
        if m == 0 {
            return "0".to_string();
        }
        let neg = m < 0;
        let abs = m.unsigned_abs().to_string();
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
        let base = self.mantissa() as f64;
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
        let lhs_m = self.mantissa();
        let rhs_m = other.mantissa();
        if lhs_m == rhs_m && self.scale == other.scale {
            return Ordering::Equal;
        }
        let target = self.scale.max(other.scale);
        if let (Ok(a), Ok(b)) = (self.rescaled(target), other.rescaled(target)) {
            return a.cmp(&b);
        }
        // Fallback sem overflow comparando parte inteira e fração normalizada:
        // diferenças extremas de escala (ex.: 1e30 vs 1e-18) podem estourar `i128` ao reescalar.
        let sign = (lhs_m.signum()).cmp(&rhs_m.signum());
        if sign != Ordering::Equal {
            return sign;
        }
        let (a_int, a_frac) = split_int_frac(lhs_m, self.scale);
        let (b_int, b_frac) = split_int_frac(rhs_m, other.scale);
        let frac_ord = if lhs_m < 0 {
            cmp_trimmed_frac(&b_frac, &a_frac)
        } else {
            cmp_trimmed_frac(&a_frac, &b_frac)
        };
        a_int.cmp(&b_int).then(frac_ord)
    }
}

#[derive(Copy, Clone)]
enum RoundMode {
    Truncate,
    Up,
    HalfUp,
}

fn mul10_div_rem(rem: u128, den: u128) -> (u128, u128) {
    if let Some(scaled) = rem.checked_mul(10) {
        return (scaled / den, scaled % den);
    }
    let mut acc = 0_u128;
    let mut digit = 0_u128;
    for _ in 0..10 {
        let (sum, carry) = acc.overflowing_add(rem);
        if carry || sum >= den {
            acc = sum.wrapping_sub(den);
            digit += 1;
        } else {
            acc = sum;
        }
    }
    (digit, acc)
}

const fn fits_signed_i128(abs_val: u128, negative: bool) -> bool {
    if negative {
        abs_val <= (i128::MAX as u128) + 1
    } else {
        abs_val <= i128::MAX as u128
    }
}

fn signed_from_abs(abs_val: u128, negative: bool) -> Option<i128> {
    if !negative {
        return i128::try_from(abs_val).ok();
    }
    if abs_val == (i128::MAX as u128) + 1 {
        Some(i128::MIN)
    } else {
        i128::try_from(abs_val).ok().map(|v| -v)
    }
}

fn cmp_trimmed_frac(a: &str, b: &str) -> Ordering {
    a.trim_end_matches('0').cmp(b.trim_end_matches('0'))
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
