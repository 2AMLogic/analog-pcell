//! A small exact integer linear program solver with dual certificates.
//!
//! The problem is `min c·v` subject to `A v >= b` with `v` free and integer.
//! Relaxations are solved by the simplex method on the dual,
//! `max b·y, Aᵀy = c, y >= 0`, in rational arithmetic with Bland's rule, so
//! the same input always takes the same pivots. The dual solution is a proof:
//! its combination of the rows has `c` on the left and the bound on the right.
//! Integrality is reached by depth-first branch and bound, started from a
//! known integer point.
//!
//! Positions that may slide together make branching on their values drift
//! without end. A [`Frame`] names the variable they are measured from, and
//! the branches are on those differences, which the constraints bound.

use std::cmp::Ordering;

/// Most branch-and-bound nodes one minimisation may solve.
pub(super) const MAX_NODES: usize = 4096;
/// Most pivots one relaxation may take.
const MAX_PIVOTS: usize = 200_000;

/// Why no answer was reached.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Fail {
    /// The arithmetic left 128 bits.
    Overflow,
    /// A node or pivot bound was reached.
    Limit,
}

type Result<T> = std::result::Result<T, Fail>;

fn gcd(mut a: u128, mut b: u128) -> u128 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

/// A rational in lowest terms with a positive denominator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Rat {
    pub n: i128,
    pub d: i128,
}

impl Rat {
    const ZERO: Rat = Rat { n: 0, d: 1 };

    pub fn int(n: i128) -> Rat {
        Rat { n, d: 1 }
    }

    fn new(n: i128, d: i128) -> Result<Rat> {
        if d == 1 {
            return Ok(Rat { n, d: 1 });
        }
        let g = gcd(n.unsigned_abs(), d.unsigned_abs());
        let g = i128::try_from(g).map_err(|_| Fail::Overflow)?;
        let sign = if d < 0 { -1 } else { 1 };
        Ok(Rat {
            n: (n / g).checked_mul(sign).ok_or(Fail::Overflow)?,
            d: (d / g).checked_mul(sign).ok_or(Fail::Overflow)?,
        })
    }

    pub fn is_zero(self) -> bool {
        self.n == 0
    }

    pub fn is_positive(self) -> bool {
        self.n > 0
    }

    pub fn neg(self) -> Rat {
        Rat {
            n: -self.n,
            d: self.d,
        }
    }

    pub fn add(self, o: Rat) -> Result<Rat> {
        let mul = |a: i128, b: i128| a.checked_mul(b).ok_or(Fail::Overflow);
        if self.d == o.d {
            return Rat::new(self.n.checked_add(o.n).ok_or(Fail::Overflow)?, self.d);
        }
        let n = mul(self.n, o.d)?
            .checked_add(mul(o.n, self.d)?)
            .ok_or(Fail::Overflow)?;
        Rat::new(n, mul(self.d, o.d)?)
    }

    pub fn mul(self, o: Rat) -> Result<Rat> {
        let n = self.n.checked_mul(o.n).ok_or(Fail::Overflow)?;
        let d = self.d.checked_mul(o.d).ok_or(Fail::Overflow)?;
        Rat::new(n, d)
    }

    pub fn div(self, o: Rat) -> Result<Rat> {
        debug_assert!(!o.is_zero());
        let n = self.n.checked_mul(o.d).ok_or(Fail::Overflow)?;
        let d = self.d.checked_mul(o.n).ok_or(Fail::Overflow)?;
        Rat::new(n, d)
    }

    pub fn cmp(self, o: Rat) -> Result<Ordering> {
        Ok(self.add(o.neg())?.n.cmp(&0))
    }

    pub fn floor(self) -> i128 {
        self.n.div_euclid(self.d)
    }

    pub fn ceil(self) -> i128 {
        self.floor() + i128::from(self.d != 1)
    }
}

/// `sum(coefficient * v[variable]) >= rhs`.
#[derive(Clone, Debug)]
pub(super) struct Row {
    pub coeffs: Vec<(usize, i64)>,
    pub rhs: i64,
}

/// Multipliers of the rows, the nonzero ones by ascending row.
pub(super) type Dual = Vec<(usize, Rat)>;

enum Relaxation {
    Optimal {
        value: Rat,
        v: Vec<Rat>,
        y: Dual,
    },
    /// `y` combines the rows into `0 >= positive`.
    Infeasible {
        y: Dual,
    },
}

struct Tableau {
    /// Constraint rows of the dual, each `m + n + 1` wide, the last the value.
    t: Vec<Vec<Rat>>,
    reduced: Vec<Rat>,
    basis: Vec<usize>,
}

impl Tableau {
    fn pivot(&mut self, r: usize, j: usize) -> Result<()> {
        let inverse = Rat::int(1).div(self.t[r][j])?;
        let mut support = Vec::new();
        for (k, cell) in self.t[r].iter_mut().enumerate() {
            if !cell.is_zero() {
                *cell = cell.mul(inverse)?;
                support.push((k, *cell));
            }
        }
        let others = self
            .t
            .iter_mut()
            .enumerate()
            .filter(|(i, _)| *i != r)
            .map(|(_, row)| row)
            .chain(std::iter::once(&mut self.reduced));
        for row in others {
            let factor = row[j];
            if factor.is_zero() {
                continue;
            }
            for &(k, value) in &support {
                // The reduced costs have no value column.
                if k < row.len() {
                    row[k] = row[k].add(factor.mul(value)?.neg())?;
                }
            }
        }
        self.basis[r] = j;
        Ok(())
    }

    /// The leaving row for entering column `j`, by least ratio and then least
    /// basic column. A basic artificial at zero leaves at once.
    fn leaving(&self, j: usize, m: usize, pinned: bool) -> Result<Option<usize>> {
        let mut best: Option<(usize, Rat)> = None;
        let rhs = self.t.first().map_or(0, |row| row.len() - 1);
        for (r, row) in self.t.iter().enumerate() {
            let held = pinned && self.basis[r] >= m;
            if row[j].is_zero() || (!held && !row[j].is_positive()) {
                continue;
            }
            let ratio = if held {
                Rat::ZERO
            } else {
                row[rhs].div(row[j])?
            };
            let better = match best {
                None => true,
                Some((other, least)) => match ratio.cmp(least)? {
                    Ordering::Less => true,
                    Ordering::Equal => self.basis[r] < self.basis[other],
                    Ordering::Greater => false,
                },
            };
            if better {
                best = Some((r, ratio));
            }
        }
        Ok(best.map(|(r, _)| r))
    }
}

/// Solves one relaxation of `rows` over `n` variables.
fn relax(n: usize, rows: &[&Row], cost: &[i64]) -> Result<Relaxation> {
    let m = rows.len();
    let width = m + n + 1;
    let mut t = vec![vec![Rat::ZERO; width]; n];
    for (j, row) in rows.iter().enumerate() {
        for &(v, c) in &row.coeffs {
            t[v][j] = t[v][j].add(Rat::int(c.into()))?;
        }
    }
    let mut sign = vec![1i128; n];
    for (i, row) in t.iter_mut().enumerate() {
        if cost[i] < 0 {
            sign[i] = -1;
            for cell in row.iter_mut() {
                *cell = cell.neg();
            }
        }
        row[m + i] = Rat::int(1);
        row[width - 1] = Rat::int(i128::from(cost[i]).abs());
    }
    // Phase 1: maximise minus the sum of the artificials.
    let mut reduced = vec![Rat::ZERO; m + n];
    for row in &t {
        for j in 0..m {
            reduced[j] = reduced[j].add(row[j])?;
        }
    }
    let mut tableau = Tableau {
        t,
        reduced,
        basis: (m..m + n).collect(),
    };
    let mut pivots = 0;
    for phase in [1, 2] {
        if phase == 2 {
            for r in 0..n {
                // A nonzero artificial left over means no dual point exists,
                // so the primal has no finite minimum.
                if tableau.basis[r] >= m && !tableau.t[r][width - 1].is_zero() {
                    return Ok(Relaxation::Infeasible { y: Vec::new() });
                }
            }
            let mut reduced = vec![Rat::ZERO; m + n];
            for (j, row) in rows.iter().enumerate() {
                reduced[j] = Rat::int(row.rhs.into());
            }
            for (r, &b) in tableau.basis.iter().enumerate() {
                if b >= m || rows[b].rhs == 0 {
                    continue;
                }
                let weight = Rat::int(rows[b].rhs.into());
                for (cell, &value) in reduced.iter_mut().zip(&tableau.t[r]) {
                    if !value.is_zero() {
                        *cell = cell.add(weight.mul(value)?.neg())?;
                    }
                }
            }
            tableau.reduced = reduced;
        }
        while let Some(j) = (0..m).find(|&j| tableau.reduced[j].is_positive()) {
            pivots += 1;
            if pivots > MAX_PIVOTS {
                return Err(Fail::Limit);
            }
            match tableau.leaving(j, m, phase == 2)? {
                Some(r) => tableau.pivot(r, j)?,
                None => {
                    let mut y = vec![(j, Rat::int(1))];
                    for (r, &b) in tableau.basis.iter().enumerate() {
                        if b < m && !tableau.t[r][j].is_zero() {
                            y.push((b, tableau.t[r][j].neg()));
                        }
                    }
                    y.sort_by_key(|&(row, _)| row);
                    return Ok(Relaxation::Infeasible { y });
                }
            }
        }
    }
    let mut value = Rat::ZERO;
    let mut y = Vec::new();
    for (r, &b) in tableau.basis.iter().enumerate() {
        let amount = tableau.t[r][width - 1];
        if b < m && !amount.is_zero() {
            value = value.add(amount.mul(Rat::int(rows[b].rhs.into()))?)?;
            y.push((b, amount));
        }
    }
    y.sort_by_key(|&(row, _)| row);
    let v = (0..n)
        .map(|i| tableau.reduced[m + i].neg().mul(Rat::int(sign[i])))
        .collect::<Result<Vec<_>>>()?;
    Ok(Relaxation::Optimal { value, v, y })
}

/// Which variables move together. Adding `weight[i] * f` to every `v[i]` must
/// leave each row either unchanged or a bound on one variable with an
/// integer right side, apart from rows that hold where `ceil` is rounded up.
pub(super) struct Frame {
    /// The variable of weight 1 the others are measured from.
    pub origin: usize,
    pub weight: Vec<i64>,
    /// A variable at least the distance of `origin` from an integer: it is
    /// rounded up, never branched on.
    pub ceil: Option<usize>,
}

impl Frame {
    /// The frame in which nothing moves.
    #[cfg(test)]
    fn fixed(n: usize) -> Frame {
        Frame {
            origin: 0,
            weight: vec![0; n],
            ceil: None,
        }
    }

    /// `v[i] - weight[i] * v[origin]`.
    fn relative(&self, v: &[Rat], i: usize) -> Result<Rat> {
        match self.weight[i] {
            0 => Ok(v[i]),
            w => v[i].add(v[self.origin].mul(Rat::int(w.into()))?.neg()),
        }
    }

    /// The integer points reached by sliding `v`, whose differences are all
    /// integers, down or up to the next integer origin.
    fn slide(&self, v: &[Rat]) -> Result<Vec<Vec<i64>>> {
        let origin = v[self.origin];
        [origin.floor(), origin.ceil()]
            .into_iter()
            .map(|to| {
                (0..v.len())
                    .map(|i| {
                        let value = if Some(i) == self.ceil {
                            v[i].ceil()
                        } else if self.weight[i] == 0 {
                            v[i].n
                        } else {
                            self.relative(v, i)?.n + i128::from(self.weight[i]) * to
                        };
                        i64::try_from(value).map_err(|_| Fail::Overflow)
                    })
                    .collect()
            })
            .collect()
    }
}

/// A branch: `v[variable] - weight * v[origin]` is at most, or at least,
/// `value`.
#[derive(Clone, Copy, Debug)]
pub(super) struct Split {
    pub variable: usize,
    pub at_most: bool,
    pub value: i64,
    /// The variable's weight, and the origin it multiplies.
    pub weight: i64,
    pub origin: usize,
}

impl Split {
    fn row(self) -> Row {
        let sign = if self.at_most { -1 } else { 1 };
        let mut coeffs = vec![(self.variable, sign)];
        if self.weight != 0 {
            coeffs.push((self.origin, -sign * self.weight));
        }
        Row {
            coeffs,
            rhs: sign * self.value,
        }
    }
}

/// One leaf of the search and the proof that closes it. Dual rows at or past
/// the number of problem rows are the leaf's splits, in order.
#[derive(Clone, Debug)]
pub(super) struct Leaf {
    pub splits: Vec<Split>,
    pub y: Dual,
}

/// A minimum and the proof of it.
pub(super) struct Minimum {
    pub x: Vec<i64>,
    pub value: i64,
    /// A single leaf without splits when rounding the first relaxation up
    /// already reaches the minimum.
    pub leaves: Vec<Leaf>,
}

fn dot(cost: &[i64], x: &[i64]) -> Result<i64> {
    let sum: i128 = cost
        .iter()
        .zip(x)
        .map(|(&c, &v)| i128::from(c) * i128::from(v))
        .sum();
    i64::try_from(sum).map_err(|_| Fail::Overflow)
}

fn satisfies(rows: &[&Row], x: &[i64]) -> bool {
    rows.iter().all(|r| {
        let left: i128 = r
            .coeffs
            .iter()
            .map(|&(i, c)| i128::from(c) * i128::from(x[i]))
            .sum();
        left >= i128::from(r.rhs)
    })
}

/// Minimises `cost` over the integer points of `rows`, one of which is
/// `start`. The first variable in index order whose difference from the
/// frame's origin is fractional is branched on.
pub(super) fn minimize(
    rows: &[Row],
    cost: &[i64],
    start: &[i64],
    frame: &Frame,
) -> Result<Minimum> {
    let n = start.len();
    let mut x = start.to_vec();
    let mut best = dot(cost, start)?;
    let mut leaves = Vec::new();
    let mut root: Option<(i128, Leaf)> = None;
    let mut stack = vec![Vec::<Split>::new()];
    let mut nodes = 0;
    while let Some(splits) = stack.pop() {
        nodes += 1;
        if nodes > MAX_NODES {
            return Err(Fail::Limit);
        }
        let extra: Vec<Row> = splits.iter().map(|s| s.row()).collect();
        let all: Vec<&Row> = rows.iter().chain(&extra).collect();
        match relax(n, &all, cost)? {
            Relaxation::Infeasible { y } => leaves.push(Leaf { splits, y }),
            Relaxation::Optimal { value, v, y } => {
                let bound = value.ceil();
                let mut fraction = None;
                for i in (0..n).filter(|&i| Some(i) != frame.ceil) {
                    let relative = frame.relative(&v, i)?;
                    if relative.d != 1 {
                        fraction = Some((i, relative));
                        break;
                    }
                }
                if splits.is_empty() {
                    root = Some((
                        bound,
                        Leaf {
                            splits: Vec::new(),
                            y: y.clone(),
                        },
                    ));
                }
                if bound >= i128::from(best) {
                    leaves.push(Leaf { splits, y });
                } else if let Some((i, relative)) = fraction {
                    let low = i64::try_from(relative.floor()).map_err(|_| Fail::Overflow)?;
                    let branch = |at_most: bool, value: i64| {
                        let mut s = splits.clone();
                        s.push(Split {
                            variable: i,
                            at_most,
                            value,
                            weight: frame.weight[i],
                            origin: frame.origin,
                        });
                        s
                    };
                    // The lower branch is explored first.
                    stack.push(branch(false, low + 1));
                    stack.push(branch(true, low));
                } else {
                    let mut found = None;
                    for point in frame.slide(&v)? {
                        if satisfies(&all, &point) {
                            let value = dot(cost, &point)?;
                            if found.as_ref().is_none_or(|(least, _)| value < *least) {
                                found = Some((value, point));
                            }
                        }
                    }
                    // The frame's contract makes one of the two feasible.
                    let (value, point) = found.ok_or(Fail::Limit)?;
                    if value < best {
                        (best, x) = (value, point);
                    }
                    leaves.push(Leaf { splits, y });
                }
            }
        }
        if root.as_ref().is_some_and(|r| r.0 >= i128::from(best)) {
            break;
        }
    }
    if let Some((bound, leaf)) = root {
        if bound >= i128::from(best) {
            leaves = vec![leaf];
        }
    }
    Ok(Minimum {
        x,
        value: best,
        leaves,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(coeffs: &[(usize, i64)], rhs: i64) -> Row {
        Row {
            coeffs: coeffs.to_vec(),
            rhs,
        }
    }

    /// Every integer point of a small box, judged directly.
    fn brute(rows: &[Row], cost: &[i64], n: usize) -> Option<i64> {
        let side = 13i64;
        (0..side.pow(n as u32))
            .filter_map(|mut code| {
                let x: Vec<i64> = (0..n)
                    .map(|_| {
                        let v = code % side - 6;
                        code /= side;
                        v
                    })
                    .collect();
                let holds = rows
                    .iter()
                    .all(|r| r.coeffs.iter().map(|&(i, c)| c * x[i]).sum::<i64>() >= r.rhs);
                holds.then(|| dot(cost, &x).unwrap())
            })
            .min()
    }

    #[test]
    fn the_minimum_matches_enumeration_on_pseudorandom_programs() {
        let mut state = 1u64;
        let mut next = move |range: i64| {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
            ((state >> 33) % range as u64) as i64
        };
        let (mut solved, mut branched) = (0, 0);
        for _ in 0..600 {
            let n = 3;
            let mut rows: Vec<Row> = Vec::new();
            for i in 0..n {
                rows.push(row(&[(i, 1)], -6));
                rows.push(row(&[(i, -1)], -6));
            }
            for _ in 0..5 {
                let coeffs: Vec<(usize, i64)> = (0..n).map(|i| (i, next(5) - 2)).collect();
                rows.push(row(&coeffs, next(9) - 4));
            }
            let cost: Vec<i64> = (0..n).map(|_| next(5) - 2).collect();
            let Some(expected) = brute(&rows, &cost, n) else {
                continue;
            };
            let start = (0..13i64.pow(3))
                .map(|c| vec![c % 13 - 6, c / 13 % 13 - 6, c / 169 - 6])
                .find(|x| {
                    rows.iter()
                        .all(|r| r.coeffs.iter().map(|&(i, c)| c * x[i]).sum::<i64>() >= r.rhs)
                })
                .unwrap();
            let got = minimize(&rows, &cost, &start, &Frame::fixed(n)).unwrap();
            assert_eq!(got.value, expected, "{rows:?} {cost:?}");
            solved += 1;
            branched += usize::from(got.leaves.len() > 1);
        }
        assert!(solved > 100 && branched > 0, "{solved} {branched}");
    }
}
