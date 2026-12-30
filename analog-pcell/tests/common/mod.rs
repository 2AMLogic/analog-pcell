use analog_pcell::{LayoutPlan, Placement, Problem};
use serde_json::{json, Value as Json};

pub(super) struct Case {
    pub(super) problem: Json,
    pub(super) placement: Json,
}

pub(super) fn inputs(case: &Case) -> (Problem, LayoutPlan, Placement) {
    let ids: Vec<Json> = case.problem["blocks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| json!({"id": b["id"]}))
        .collect();
    (
        Problem::from_json(&case.problem.to_string()).unwrap(),
        LayoutPlan::from_json(&json!({"device_groups": ids}).to_string()).unwrap(),
        Placement::from_json(&case.placement.to_string()).unwrap(),
    )
}

/// Looks for narrow gaps in the union of `rects` cell by cell.
pub(super) fn raster(
    rects: &[([i64; 4], bool)],
    near: i64,
    layer: &str,
    breaches: &mut Vec<String>,
) {
    let cuts = |a: usize, b: usize| {
        let mut c: Vec<i64> = rects.iter().flat_map(|r| [r.0[a], r.0[b]]).collect();
        c.sort_unstable();
        c.dedup();
        c
    };
    let (xs, ys) = (cuts(0, 2), cuts(1, 3));
    if xs.is_empty() {
        return;
    }
    // Cell (i, j), with a border of empty cells: 0 empty, 1 pin, 2 drawn.
    let (w, h) = (xs.len() + 1, ys.len() + 1);
    let mut cell = vec![0u8; w * h];
    for &(r, drawn) in rects {
        let at = |c: &[i64], v: i64| c.binary_search(&v).unwrap() + 1;
        for j in at(&ys, r[1])..at(&ys, r[3]) {
            for i in at(&xs, r[0])..at(&xs, r[2]) {
                let v = &mut cell[j * w + i];
                *v = (*v).max(1 + u8::from(drawn));
            }
        }
    }
    let get = |i: usize, j: usize| cell[j * w + i];
    // Runs of empty cells between metal, along rows and then columns.
    for flip in [false, true] {
        let (along, across, c) = if flip { (h, w, &ys) } else { (w, h, &xs) };
        for q in 1..across {
            let read = |p: usize| if flip { get(q, p) } else { get(p, q) };
            let mut last: Option<usize> = None;
            for p in 1..along {
                if read(p) == 0 {
                    continue;
                }
                if let Some(l) = last {
                    if l + 1 < p && c[p - 1] - c[l] < near && read(l).max(read(p)) == 2 {
                        breaches.push(format!("{layer}: gap before {} in line {q}", c[p - 1]));
                    }
                }
                last = Some(p);
            }
        }
    }
    // Facing convex corners with nothing between them.
    let mut corners = Vec::new();
    for (j, &y) in ys.iter().enumerate() {
        for (i, &x) in xs.iter().enumerate() {
            let around = [get(i, j), get(i + 1, j), get(i, j + 1), get(i + 1, j + 1)];
            let filled: Vec<usize> = (0..4).filter(|&k| around[k] != 0).collect();
            if near > 0 && (filled == [0, 3] || filled == [1, 2]) {
                if around.contains(&2) {
                    breaches.push(format!("{layer}: point contact at {x} {y}"));
                }
            } else if filled.len() == 1 {
                corners.push((i, j, filled[0], around[filled[0]]));
            }
        }
    }
    for &(i, j, k, a) in &corners {
        for &(m, n, l, b) in &corners {
            // South-west metal faces north-east, south-east faces north-west.
            let facing =
                (k == 0 && l == 3 && m > i && n > j) || (k == 1 && l == 2 && m < i && n > j);
            if facing
                && a.max(b) == 2
                && (xs[m] - xs[i]).abs() < near
                && ys[n] - ys[j] < near
                && (j + 1..=n).all(|q| (i.min(m) + 1..=i.max(m)).all(|p| get(p, q) == 0))
            {
                breaches.push(format!("{layer}: corners {} {} face", xs[i], ys[j]));
            }
        }
    }
}

/// A linear congruential generator, so the cases are the same everywhere.
pub(super) struct Random(pub(super) u64);

impl Random {
    pub(super) fn below(&mut self, n: i64) -> i64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((self.0 >> 33) % n as u64) as i64
    }
}
