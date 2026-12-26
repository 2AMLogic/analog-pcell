//! The constructive method: pairs of cells symmetric about the centre.
//!
//! Every cell is paired with its point reflection about the centre of the
//! array; an array with two odd sides also has the centre cell itself. A
//! pair is symmetric about the centre, so a device made of whole pairs has
//! its centroid exactly at the centre. The pairs are visited from the centre
//! outward.
//!
//! A device with an odd number of units needs one unit on its own. Such
//! units are dealt to the devices with the fewest units first, in request
//! order, then to a cell without a unit, because the fewer units a device
//! has, the further one unit moves its centroid. The centre cell takes the
//! first. The others come in twos from the pairs nearest the centre, each
//! pair split between two of them, one cell each, so each is displaced from
//! the centre by a fraction of a pitch. The parity of every count makes the
//! singles fit exactly.
//!
//! The remaining pairs are dealt nearest first, each to the device with the
//! greatest deficit of pairs against its share of the pairs dealt so far,
//! the devices in request order and the cells without a unit last. That
//! spreads each device's pairs evenly from the centre outward, which
//! interdigitates the devices along every line through the centre. Pairs
//! equally far from the centre form a set that is dealt before the next. A
//! pair lies on one side or the other of a diagonal through the centre, or
//! on an axis; within the set being dealt, a device takes a pair lying the
//! other way from its last pair when it can, so that its units do not all
//! sit on one diagonal.

use crate::pattern::{doubled, index};

/// The pairs of cells that mirror about the centre, nearest first: their
/// squared distance from it in doubled coordinates, then the cell that reads
/// first and its mirror image.
fn symmetric_pairs(rows: usize, columns: usize) -> Vec<(i64, usize, usize)> {
    let mut pairs = Vec::new();
    for row in 0..rows {
        for col in 0..columns {
            let (mirror_row, mirror_col) = (rows - 1 - row, columns - 1 - col);
            if (row, col) >= (mirror_row, mirror_col) {
                continue;
            }
            let near = index(rows, columns, row, col);
            let (x, y) = doubled(rows, columns, near);
            pairs.push((
                x * x + y * y,
                near,
                index(rows, columns, mirror_row, mirror_col),
            ));
        }
    }
    pairs.sort_unstable();
    pairs
}

/// Fills the array from the centre outward: one symbol per cell from the top
/// left, a device index or `counts.len() - 1` for a cell without a unit.
pub(super) fn build(rows: usize, columns: usize, counts: &[usize]) -> Vec<u8> {
    let devices = counts.len() - 1;
    let side = |cell: usize| {
        let (x, y) = doubled(rows, columns, cell);
        (x * y).signum()
    };
    let mut cells = vec![devices as u8; rows * columns];
    let mut pairs = symmetric_pairs(rows, columns);
    let mut remaining = counts.to_vec();

    let mut singles: Vec<usize> = (0..devices).filter(|&s| remaining[s] % 2 == 1).collect();
    singles.sort_unstable_by_key(|&s| (counts[s], s));
    if remaining[devices] % 2 == 1 {
        singles.push(devices);
    }
    if rows % 2 == 1 && columns % 2 == 1 {
        if let Some(s) = singles.first().copied() {
            cells[index(rows, columns, rows / 2, columns / 2)] = s as u8;
            remaining[s] -= 1;
            singles.remove(0);
        }
    }
    for split in singles.chunks(2) {
        if let Some(&(_, near, far)) = pairs.first() {
            for (&s, cell) in split.iter().zip([near, far]) {
                cells[cell] = s as u8;
                remaining[s] -= 1;
            }
            pairs.remove(0);
        }
    }

    let slots: Vec<usize> = remaining.iter().map(|&r| r / 2).collect();
    let total = slots.iter().sum::<usize>() as i64;
    let mut filled = vec![0usize; devices + 1];
    let mut facing = vec![0; devices + 1];
    for dealt in 0..pairs.len() {
        let mut choice = devices;
        let mut deficit = i64::MIN;
        for s in 0..=devices {
            if filled[s] < slots[s] {
                let score = (dealt + 1) as i64 * slots[s] as i64 - filled[s] as i64 * total;
                if score > deficit {
                    deficit = score;
                    choice = s;
                }
            }
        }
        let other = -facing[choice];
        let distance = pairs[0].0;
        let pick = pairs
            .iter()
            .take_while(|pair| pair.0 == distance)
            .position(|&(_, near, _)| other != 0 && side(near) == other)
            .unwrap_or(0);
        let (_, near, far) = pairs.remove(pick);
        cells[near] = choice as u8;
        cells[far] = choice as u8;
        facing[choice] = side(near);
        filled[choice] += 1;
    }
    cells
}
