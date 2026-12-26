//! The exhaustive search over the ways to place the units.
//!
//! The cells are filled in the order the matrix reads, from the top left,
//! and at each cell the devices are tried in request order, then a cell
//! without a unit. So the ways come in the order their matrices read, and
//! the first that attains the best key is kept: the matrix that reads first
//! among equals. A partial filling is dropped as soon as two devices'
//! centroids are provably too far apart to tie the best key: each device's
//! remaining units can only go to the cells not filled yet, which bounds
//! its finished sums. The bound never exceeds the finished offset, so
//! nothing that could tie or beat the best is dropped, and the result is
//! the best under the key over every way.

use crate::pattern::{doubled, key, Key, Ratio, Sums};

/// Fills the array best under the key: one symbol per cell from the top
/// left, a device index or `counts.len() - 1` for a cell without a unit.
pub(super) fn search(rows: usize, columns: usize, counts: &[usize]) -> Vec<u8> {
    let cells = rows * columns;
    let coords: Vec<(i64, i64)> = (0..cells).map(|i| doubled(rows, columns, i)).collect();
    let mut ranges = vec![[0; 4]; cells + 1];
    for i in (0..cells).rev() {
        let (x, y) = coords[i];
        let [xmin, xmax, ymin, ymax] = ranges[i + 1];
        ranges[i] = if i + 1 == cells {
            [x, x, y, y]
        } else {
            [xmin.min(x), xmax.max(x), ymin.min(y), ymax.max(y)]
        };
    }
    let devices = counts.len() - 1;
    let mut state = State {
        devices,
        counts,
        coords,
        ranges,
        cells: vec![0; cells],
        next: vec![0; cells],
        remaining: counts.to_vec(),
        sums: vec![Sums::default(); devices],
        best: vec![0; cells],
        best_key: None,
    };
    state.run();
    state.best
}

struct State<'a> {
    devices: usize,
    counts: &'a [usize],
    coords: Vec<(i64, i64)>,
    /// Of the cells from each position on, the least and greatest x and y.
    ranges: Vec<[i64; 4]>,
    cells: Vec<u8>,
    /// At each position, the first symbol not yet tried.
    next: Vec<usize>,
    remaining: Vec<usize>,
    sums: Vec<Sums>,
    best: Vec<u8>,
    best_key: Option<Key>,
}

impl State<'_> {
    fn run(&mut self) {
        let cells = self.coords.len();
        let mut i = 0;
        loop {
            if i == cells {
                self.leaf();
                i -= 1;
                self.undo(i);
            }
            let Some(s) = (self.next[i]..=self.devices).find(|&s| self.remaining[s] > 0) else {
                if i == 0 {
                    return;
                }
                self.next[i] = 0;
                i -= 1;
                self.undo(i);
                continue;
            };
            self.next[i] = s + 1;
            self.place(i, s);
            if self.beyond_best(self.ranges[i + 1]) {
                self.undo(i);
            } else {
                i += 1;
                if i < cells {
                    self.next[i] = 0;
                }
            }
        }
    }

    fn place(&mut self, i: usize, s: usize) {
        self.cells[i] = s as u8;
        self.remaining[s] -= 1;
        if let Some(sum) = self.sums.get_mut(s) {
            let (x, y) = self.coords[i];
            *sum = sum.added(x, y);
        }
    }

    fn undo(&mut self, i: usize) {
        let s = self.cells[i] as usize;
        self.remaining[s] += 1;
        if let Some(sum) = self.sums.get_mut(s) {
            let (x, y) = self.coords[i];
            *sum = sum.removed(x, y);
        }
    }

    fn leaf(&mut self) {
        let key = key(&self.sums, &self.counts[..self.devices]);
        if self.best_key.is_none_or(|best| key < best) {
            self.best_key = Some(key);
            self.best.copy_from_slice(&self.cells);
        }
    }

    /// Whether some pair's offset is already greater than the best key's.
    fn beyond_best(&self, [xmin, xmax, ymin, ymax]: [i64; 4]) -> bool {
        let Some(best) = self.best_key else {
            return false;
        };
        (0..self.devices).any(|d| {
            (d + 1..self.devices).any(|e| best.offset < self.bound(d, e, xmin, xmax, ymin, ymax))
        })
    }

    /// The least offset squared of the pair over every way the unfilled
    /// cells can take the devices' remaining units.
    fn bound(&self, d: usize, e: usize, xmin: i64, xmax: i64, ymin: i64, ymax: i64) -> Ratio {
        let (nd, ne) = (self.counts[d] as i128, self.counts[e] as i128);
        let (rd, re) = (self.remaining[d] as i128, self.remaining[e] as i128);
        let (sd, se) = (self.sums[d], self.sums[e]);
        let gap = |ad: i64, ae: i64, lo: i64, hi: i64| {
            let low = (ad as i128 + rd * lo as i128) * ne - (ae as i128 + re * hi as i128) * nd;
            let high = (ad as i128 + rd * hi as i128) * ne - (ae as i128 + re * lo as i128) * nd;
            if low > 0 {
                low
            } else if high < 0 {
                -high
            } else {
                0
            }
        };
        let dx = gap(sd.x, se.x, xmin, xmax);
        let dy = gap(sd.y, se.y, ymin, ymax);
        Ratio::new(dx * dx + dy * dy, 4 * nd * nd * ne * ne)
    }
}
