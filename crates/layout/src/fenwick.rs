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

//! Fenwick Tree (Binary Indexed Tree) em inteiros para localização O(log n) de faixas por Y.
//!
//! Permite encontrar o primeiro registro raiz visível e propagar alterações de altura
//! em O(log n) sem recalcular prefixos de 100k registros (`docs/04-grade-layout-e-desempenho.md`).

#[derive(Clone, Debug, Default)]
pub struct FenwickTree {
    tree: Vec<i64>,
    len: usize,
}

impl FenwickTree {
    #[must_use]
    pub fn new(len: usize) -> Self {
        Self {
            tree: vec![0; len + 1],
            len,
        }
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.len
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Reconstrói em tempo O(n).
    pub fn rebuild(&mut self, values: &[i64]) {
        self.len = values.len();
        self.tree.clear();
        self.tree.resize(self.len + 1, 0);
        for (i, &val) in values.iter().enumerate() {
            let idx = i + 1;
            self.tree[idx] += val;
            let parent = idx + idx.isolate_lowest_one();
            if parent <= self.len {
                self.tree[parent] += self.tree[idx];
            }
        }
    }

    /// Atualiza o índice `idx` (0-based) somando `delta` em O(log n).
    pub fn add(&mut self, idx: usize, delta: i64) {
        if idx >= self.len || delta == 0 {
            return;
        }
        let mut i = idx + 1;
        while i <= self.len {
            self.tree[i] += delta;
            i += i.isolate_lowest_one();
        }
    }

    /// Soma dos primeiros `count` elementos (`[0..count)`) em O(log n).
    #[must_use]
    pub fn prefix_sum(&self, count: usize) -> i64 {
        let mut i = count.min(self.len);
        let mut sum = 0i64;
        while i > 0 {
            sum += self.tree[i];
            i -= i.isolate_lowest_one();
        }
        sum
    }

    #[must_use]
    pub fn total(&self) -> i64 {
        self.prefix_sum(self.len)
    }

    /// Encontra o menor índice `idx` (0-based) cujo `prefix_sum(idx + 1) > target_y` em O(log n).
    /// Retorna `self.len` se `target_y >= self.total()`.
    #[must_use]
    pub fn lower_bound(&self, target_y: i64) -> usize {
        if target_y < 0 {
            return 0;
        }
        if self.len == 0 {
            return 0;
        }
        let mut idx = 0usize;
        let mut acc = 0i64;
        let mut bit = self.len.next_power_of_two();
        while bit > 0 {
            let next = idx + bit;
            if next <= self.len && acc + self.tree[next] <= target_y {
                idx = next;
                acc += self.tree[next];
            }
            bit >>= 1;
        }
        idx
    }
}
