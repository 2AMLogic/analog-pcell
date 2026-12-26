//! Sequence-pair packing: the whole floorplan, and the half of a symmetry island.
//!
//! Both packings place every item at the end of the longest chain of items
//! that must precede it, so a pair of items is always separated by at least
//! its gap. They share no code with the checker, which judges the result.

/// Lower-left corner of every item, by item index.
///
/// `x` and `y` are the sequences, each a permutation of `0..n`; `size` is the
/// item's width and height. An item that precedes another in both sequences
/// lies left of it; one that precedes in `x` and follows in `y` lies below it.
pub(crate) fn pack(
    x: &[usize],
    y: &[usize],
    size: &[(i64, i64)],
    gap: &dyn Fn(usize, usize) -> i64,
) -> Vec<(i64, i64)> {
    let mut in_y = vec![0; size.len()];
    for (position, &item) in y.iter().enumerate() {
        in_y[item] = position;
    }
    let mut placed = vec![(0, 0); size.len()];
    for (position, &j) in x.iter().enumerate() {
        let (mut left, mut below) = (0, 0);
        for &i in &x[..position] {
            if in_y[i] < in_y[j] {
                left = left.max(placed[i].0 + size[i].0 + gap(i, j));
            } else {
                below = below.max(placed[i].1 + size[i].1 + gap(i, j));
            }
        }
        placed[j] = (left, below);
    }
    placed
}

/// A packed half of a symmetry island.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Half {
    /// Distance from the axis to the item's edge nearest it, in doubled units across the axis.
    pub near: Vec<i64>,
    /// Position along the axis.
    pub along: Vec<i64>,
    /// Distance from the axis to the farthest edge, in doubled units; the island is twice as wide.
    pub across: i64,
    /// Extent along the axis.
    pub length: i64,
}

/// The half of a symmetry island on one side of its axis.
///
/// Items are pushed toward the axis instead of away from an edge: an item that
/// precedes another in both sequences lies farther from the axis than it, and
/// its `near` is the longest such chain. `size` holds each item's extent
/// across the axis, in doubled units, and along it; `across_gap` is doubled as
/// well. `base` is each item's least distance from the axis. The caller
/// derives `y` from `x` so that nothing is ever beyond a self-symmetric item,
/// whose base of zero then pins it to the axis.
pub(crate) fn half(
    x: &[usize],
    y: &[usize],
    size: &[(i64, i64)],
    base: &[i64],
    across_gap: i64,
    along_gap: i64,
) -> Half {
    let mut in_y = vec![0; size.len()];
    for (position, &item) in y.iter().enumerate() {
        in_y[item] = position;
    }
    let mut near = base.to_vec();
    let mut along = vec![0; size.len()];
    for position in (0..x.len()).rev() {
        let i = x[position];
        for &j in &x[position + 1..] {
            if in_y[j] > in_y[i] {
                near[i] = near[i].max(near[j] + size[j].0 + across_gap);
            }
        }
    }
    for (position, &j) in x.iter().enumerate() {
        for &i in &x[..position] {
            if in_y[i] > in_y[j] {
                along[j] = along[j].max(along[i] + size[i].1 + along_gap);
            }
        }
    }
    let across = (0..size.len())
        .map(|i| near[i] + size[i].0)
        .max()
        .unwrap_or(0);
    let length = (0..size.len())
        .map(|i| along[i] + size[i].1)
        .max()
        .unwrap_or(0);
    Half {
        near,
        along,
        across,
        length,
    }
}

#[cfg(test)]
mod tests {
    use super::{half, pack};

    fn sizes(n: usize) -> Vec<(i64, i64)> {
        vec![(10, 10); n]
    }

    #[test]
    fn a_row_and_a_column_come_from_the_two_plain_sequences() {
        let order = vec![0, 1, 2];
        let row = pack(&order, &order, &sizes(3), &|_, _| 2);
        assert_eq!(row, [(0, 0), (12, 0), (24, 0)]);
        let column = pack(&order, &[2, 1, 0], &sizes(3), &|_, _| 2);
        assert_eq!(column, [(0, 0), (0, 12), (0, 24)]);
    }

    #[test]
    fn every_pair_is_separated_whatever_the_sequences() {
        let orders = [
            [0, 1, 2],
            [0, 2, 1],
            [1, 0, 2],
            [1, 2, 0],
            [2, 0, 1],
            [2, 1, 0],
        ];
        for x in orders {
            for y in orders {
                let size = vec![(10, 30), (20, 10), (10, 10)];
                let placed = pack(&x, &y, &size, &|_, _| 3);
                for i in 0..3 {
                    for j in i + 1..3 {
                        let (ax, ay) = placed[i];
                        let (bx, by) = placed[j];
                        let apart = bx >= ax + size[i].0 + 3
                            || ax >= bx + size[j].0 + 3
                            || by >= ay + size[i].1 + 3
                            || ay >= by + size[j].1 + 3;
                        assert!(apart, "{x:?} {y:?} {placed:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn the_half_pushes_toward_the_axis_and_pins_a_zero_base() {
        // Items 0 and 1 are pairs, item 2 is self-symmetric. The derived y puts
        // both pairs below the self-symmetric block, with item 0 beyond item 1.
        let size = [(20, 10), (20, 10), (8, 6)];
        let packed = half(&[0, 1, 2], &[2, 0, 1], &size, &[4, 4, 0], 4, 2);
        assert_eq!(packed.near, [28, 4, 0]);
        assert_eq!(packed.along, [0, 0, 12]);
        assert_eq!(packed.across, 48);
        assert_eq!(packed.length, 18);
    }
}
