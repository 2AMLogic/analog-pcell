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

/// The index in `new` of the first shape that breaks a rule against `old` or
/// an earlier shape of `new`. Breaches among `old` alone, such as between two
/// pins, are not the router's to report.
pub(crate) fn first_breach(old: &[Shape], new: &[Shape], spacing: [i64; 2]) -> Option<usize> {
    let all = || old.iter().chain(new);
    new.iter().enumerate().find_map(|(i, a)| {
        let breaks = old.iter().chain(&new[..i]).any(|b| {
            if a.layer != b.layer {
                return false;
            }
            if a.kind == Kind::Via && b.kind == Kind::Via && a.r != b.r && overlap(a.r, b.r) {
                return true;
            }
            let near = 2 * spacing[a.layer];
            let others = || all().filter(|s| s.layer == a.layer).map(|s| s.r);
            narrow_gap(a.r, b.r, near, others)
        });
        breaks.then_some(i)
    })
}

/// Whether two rectangles share area.
fn overlap(a: Quad, b: Quad) -> bool {
    a[0] < b[2] && b[0] < a[2] && a[1] < b[3] && b[1] < a[3]
}

/// Whether the space between `a` and `b` is narrower than `near` somewhere
/// that no shape of `others` fills.
fn narrow_gap<I: Iterator<Item = Quad>>(
    a: Quad,
    b: Quad,
    near: i64,
    others: impl Fn() -> I,
) -> bool {
    let (x0, x1) = (a[0].max(b[0]), a[2].min(b[2]));
    let (y0, y1) = (a[1].max(b[1]), a[3].min(b[3]));
    let (dx, dy) = (x0 - x1, y0 - y1);
    // Overlap, or a shared edge.
    if (dx <= 0 && dy <= 0) && (dx, dy) != (0, 0) {
        return false;
    }
    if dx >= near || dy >= near {
        return false;
    }
    if dx < 0 {
        // Facing edges above and below: any hole between them is a notch.
        return !covered([x0, y1, x1, y0], &others().collect::<Vec<_>>());
    }
    if dy < 0 {
        return !covered([x1, y0, x0, y1], &others().collect::<Vec<_>>());
    }
    // Corner to corner. Whatever fills part of the box between them is
    // judged against both on its own.
    let pad = |lo: i64, hi: i64| if lo == hi { (lo - 1, hi + 1) } else { (lo, hi) };
    let (bx0, bx1) = pad(x1, x0);
    let (by0, by1) = pad(y1, y0);
    !others().any(|r| r != a && r != b && overlap(r, [bx0, by0, bx1, by1]))
}

/// Whether the union of `shapes` fills `region`.
fn covered(region: Quad, shapes: &[Quad]) -> bool {
    let Some(at) = shapes.iter().position(|&s| overlap(s, region)) else {
        return false;
    };
    let (s, rest) = (shapes[at], &shapes[at + 1..]);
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
    .all(|p| covered(p, rest))
}
