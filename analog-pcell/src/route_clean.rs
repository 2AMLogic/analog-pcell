//! The router's same-net rules for close tracks: no gap inside one net
//! narrower than the layer's spacing, and no two via rows that partly overlap.
//! It judges the router's own paths and shares no code with the route checker.
//!
//! On evenly spaced tracks no net can come that close to itself, so only a
//! grid with pin tracks asks.

/// A rectangle in doubled coordinates: `(x0, y0, x1, y1)`.
pub(crate) type Quad = [i64; 4];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Pin,
    Wire,
    Via,
}

/// One rectangle of a net on a layer.
#[derive(Clone, Copy)]
pub(crate) struct Shape {
    layer: usize,
    r: Quad,
    kind: Kind,
}

impl Shape {
    pub(crate) fn pin(layer: usize, r: Quad) -> Self {
        Shape {
            layer,
            r,
            kind: Kind::Pin,
        }
    }

    pub(crate) fn wire(layer: usize, r: Quad) -> Self {
        Shape {
            layer,
            r,
            kind: Kind::Wire,
        }
    }

    pub(crate) fn via(layer: usize, r: Quad) -> Self {
        Shape {
            layer,
            r,
            kind: Kind::Via,
        }
    }
}

/// The first new shape that breaks a rule and a point in the gap (doubled
/// coordinates), so search can forbid the adjacent step of a long wire.
/// Breaches among the old shapes alone are not introduced by this path.
pub(crate) fn first_breach(
    old: &[Shape],
    new: &[Shape],
    spacing: [i64; 2],
) -> Option<(usize, [i64; 2])> {
    new.iter().enumerate().find_map(|(i, a)| {
        old.iter().chain(&new[..i]).find_map(|b| {
            if a.layer != b.layer {
                return None;
            }
            if a.kind == Kind::Via && b.kind == Kind::Via && a.r != b.r && overlap(a.r, b.r) {
                return Some((i, [a.r[0].max(b.r[0]), a.r[1].max(b.r[1])]));
            }
            let others = old
                .iter()
                .chain(new)
                .filter(|s| s.layer == a.layer)
                .map(|s| s.r);
            narrow_gap(a.r, b.r, 2 * spacing[a.layer], others).map(|at| (i, at))
        })
    })
}

/// Whether two rectangles share area.
fn overlap(a: Quad, b: Quad) -> bool {
    a[0] < b[2] && b[0] < a[2] && a[1] < b[3] && b[1] < a[3]
}

/// A point in a gap between `a` and `b` narrower than `near` that the
/// other shapes leave unfilled.
fn narrow_gap(
    a: Quad,
    b: Quad,
    near: i64,
    mut others: impl Iterator<Item = Quad> + Clone,
) -> Option<[i64; 2]> {
    let (x0, x1) = (a[0].max(b[0]), a[2].min(b[2]));
    let (y0, y1) = (a[1].max(b[1]), a[3].min(b[3]));
    let (dx, dy) = (x0 - x1, y0 - y1);
    // Overlap, or a shared edge.
    if (dx <= 0 && dy <= 0) && (dx, dy) != (0, 0) {
        return None;
    }
    if dx >= near || dy >= near {
        return None;
    }
    if dx < 0 {
        // Facing edges above and below: any hole between them is a notch.
        return uncovered([x0, y1, x1, y0], others);
    }
    if dy < 0 {
        return uncovered([x1, y0, x0, y1], others);
    }
    // Corner to corner. Whatever fills part of the box between them is
    // judged against both on its own.
    let pad = |lo: i64, hi: i64| if lo == hi { (lo - 1, hi + 1) } else { (lo, hi) };
    let (bx0, bx1) = pad(x1, x0);
    let (by0, by1) = pad(y1, y0);
    (!others.any(|r| r != a && r != b && overlap(r, [bx0, by0, bx1, by1]))).then_some([x1, y1])
}

/// The lower-left corner of the first uncovered part of `region`.
fn uncovered(region: Quad, mut shapes: impl Iterator<Item = Quad> + Clone) -> Option<[i64; 2]> {
    let Some(s) = shapes.find(|&s| overlap(s, region)) else {
        return Some([region[0], region[1]]);
    };
    let [x0, y0, x1, y1] = region;
    // What of the region lies outside `s`: left, right, below, above.
    let (cx0, cx1) = (x0.max(s[0]), x1.min(s[2]));
    [
        [x0, y0, cx0, y1],
        [cx1, y0, x1, y1],
        [cx0, y0, cx1, y0.max(s[1])],
        [cx0, y1.min(s[3]), cx1, y1],
    ]
    .into_iter()
    .filter(|p| p[0] < p[2] && p[1] < p[3])
    .find_map(|p| uncovered(p, shapes.clone()))
}
