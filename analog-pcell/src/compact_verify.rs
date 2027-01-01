//! Judges the certificate of a compaction report against the problem and the
//! input placement. It shares no code with the compactor or its solver: every
//! inequality is rebuilt here from the documents, and the combinations are
//! summed in integers over a common denominator.

mod routes;

use std::collections::BTreeMap;

use crate::check::check;
use crate::compact::{
    Case, CaseSplit, Certificate, Proves, RedrawReason, Report, RouteCompaction, Sense, Side, Term,
    TermKind, Variable, MAX_COMPACT_ROUTE_SHAPES,
};
use crate::model::{
    Axis, Edge, LayoutPlan, Orientation, Placement, Problem, Rect, Routes, SymmetryAxis,
    MAX_COORDINATE,
};
use crate::pattern::Fraction;
use crate::validate::{self, resolve, Resolved};
use routes::Geometry;

type Outcome<T> = Result<T, String>;

fn require(holds: bool, what: impl Fn() -> String) -> Outcome<()> {
    if holds {
        Ok(())
    } else {
        Err(what())
    }
}

fn gcd(a: i128, b: i128) -> i128 {
    let (mut a, mut b) = (a.unsigned_abs(), b.unsigned_abs());
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a as i128
}

fn overflow() -> String {
    "a certificate number leaves 128 bits".to_owned()
}

/// The box a block covers.
fn footprint(resolved: &Resolved<'_>, placement: &Placement, problem: &Problem, i: usize) -> Rect {
    let at = placement
        .blocks
        .iter()
        .find(|b| b.id == problem.blocks[i].id)
        .expect("validated");
    let local = *resolved.shapes[i].bbox;
    let flip_x = matches!(
        at.orientation,
        Orientation::MirrorX | Orientation::Rotate180
    );
    let flip_y = matches!(
        at.orientation,
        Orientation::MirrorY | Orientation::Rotate180
    );
    let (x0, x1) = if flip_x {
        (-local.x1, -local.x0)
    } else {
        (local.x0, local.x1)
    };
    let (y0, y1) = if flip_y {
        (-local.y1, -local.y0)
    } else {
        (local.y0, local.y1)
    };
    Rect {
        x0: x0 + at.x,
        y0: y0 + at.y,
        x1: x1 + at.x,
        y1: y1 + at.y,
    }
}

/// Shrinks a rectangle by `by` on every side.
fn inset(r: Rect, by: i64) -> Rect {
    Rect {
        x0: r.x0 + by,
        y0: r.y0 + by,
        x1: r.x1 - by,
        y1: r.y1 - by,
    }
}

/// Whether `inner` lies inside `outer`, touching allowed.
fn holds(outer: Rect, inner: Rect) -> bool {
    outer.x0 <= inner.x0 && inner.x1 <= outer.x1 && outer.y0 <= inner.y0 && inner.y1 <= outer.y1
}

/// One ring of the plan, read from the documents by this module.
struct Ring<'a> {
    /// The ring's id.
    id: &'a str,
    /// The block that draws it.
    block: usize,
    /// Thickness of each of the four walls.
    wall: i64,
    /// `wall + clearance`: how far inside the outer rectangle a member stays.
    kept: i64,
    /// The enclosed blocks, in the plan's `encloses` order.
    members: Vec<usize>,
}

/// The plan's rings and which one each block belongs to.
struct Rings<'a> {
    /// In the plan's order.
    rings: Vec<Ring<'a>>,
    /// The ring a block belongs to: a member its ring's, a ring its own.
    home: Vec<Option<usize>>,
}

impl<'a> Rings<'a> {
    fn new(problem: &'a Problem, plan: &LayoutPlan, resolved: &Resolved<'_>) -> Rings<'a> {
        let mut rings = Rings {
            rings: Vec::new(),
            home: vec![None; problem.blocks.len()],
        };
        for e in validate::enclosures(plan, &resolved.blocks) {
            let block = &problem.blocks[e.ring];
            let ring = block
                .ring
                .as_ref()
                .expect("validated: a ring has its frame");
            let k = rings.rings.len();
            rings.home[e.ring] = Some(k);
            for &m in &e.members {
                rings.home[m] = Some(k);
            }
            rings.rings.push(Ring {
                id: block.id.as_str(),
                block: e.ring,
                wall: ring.wall,
                kept: ring.wall + ring.clearance,
                members: e.members,
            });
        }
        rings
    }

    /// The ring `b` draws, when it draws one.
    fn drawn_by(&self, b: usize) -> Option<&Ring<'a>> {
        self.home[b]
            .map(|k| &self.rings[k])
            .filter(|ring| ring.block == b)
    }

    /// Whether `ring` draws a ring and `other` is a block it encloses.
    fn encloses(&self, ring: usize, other: usize) -> bool {
        ring != other && self.drawn_by(ring).is_some() && self.home[ring] == self.home[other]
    }

    fn by_id(&self, id: &str) -> Option<&Ring<'a>> {
        self.rings.iter().find(|ring| ring.id == id)
    }

    /// Whether `ring` encloses the members of `axis`. Validation puts every
    /// member of an axis in the same ring, so the first one settles it.
    fn holds_axis(&self, ring: &Ring<'_>, axis: &SymmetryAxis, blocks: &Resolved<'_>) -> bool {
        let first = match axis.pairs.first() {
            Some(pair) => pair.a.as_str(),
            None => axis.self_symmetric[0].as_str(),
        };
        blocks
            .blocks
            .get(first)
            .is_some_and(|b| ring.members.contains(b))
    }
}

/// The input side on which the first rectangle must stay relative to the second.
#[derive(Clone, Copy, PartialEq, Eq)]
enum RectSide {
    Left,
    Right,
    Below,
    Above,
}

impl RectSide {
    fn low_on(axis: usize) -> Self {
        [Self::Left, Self::Below][axis]
    }

    fn gap(self, a: Rect, b: Rect) -> i64 {
        match self {
            Self::Left => b.x0 - a.x1,
            Self::Right => a.x0 - b.x1,
            Self::Below => b.y0 - a.y1,
            Self::Above => a.y0 - b.y1,
        }
    }

    fn between(a: Rect, b: Rect) -> Self {
        // The required clearance is the same on both axes. Pick the largest
        // gap, ordering x last because max_by_key takes the last equal maximum.
        [Self::Below, Self::Above, Self::Left, Self::Right]
            .into_iter()
            .max_by_key(|side| side.gap(a, b))
            .expect("four sides")
    }
}

/// Pair-specific spacings override the default in either block order.
struct Spacings<'a> {
    default: i64,
    overrides: BTreeMap<(&'a str, &'a str), i64>,
}

impl<'a> Spacings<'a> {
    fn new(problem: &'a Problem) -> Self {
        let overrides = problem
            .spacings
            .iter()
            .map(|s| {
                let (a, b) = (s.a.as_str(), s.b.as_str());
                ((a.min(b), a.max(b)), s.min)
            })
            .collect();
        Self {
            default: problem.min_spacing,
            overrides,
        }
    }

    fn between(&self, a: &str, b: &str) -> i64 {
        *self
            .overrides
            .get(&(a.min(b), a.max(b)))
            .unwrap_or(&self.default)
    }
}

/// Check every chosen side and every enclosure, including those unused by
/// either certificate. A ring and a block it encloses have no side: the ring
/// holds it in. A ring and anything else may not even touch, so their gap is
/// at least 1. A keep-out the ring's cavity holds stays in the cavity.
fn check_block_sides(
    problem: &Problem,
    spacings: &Spacings<'_>,
    rings: &Rings<'_>,
    input: &[Rect],
    out: &[Rect],
) -> Outcome<()> {
    for (i, &a) in input.iter().enumerate() {
        let id = &problem.blocks[i].id;
        for (j, &b) in input.iter().enumerate().skip(i + 1) {
            if rings.encloses(i, j) || rings.encloses(j, i) {
                continue;
            }
            let other = &problem.blocks[j].id;
            let gap = pair_gap(spacings, rings, (i, id), (j, other));
            let side = RectSide::between(a, b);
            require(side.gap(out[i], out[j]) >= gap, || {
                format!("blocks {id} and {other} lost their clearance of {gap} on the chosen side")
            })?;
        }
        for k in &problem.keep_outs {
            let cavity = rings
                .drawn_by(i)
                .filter(|ring| holds(inset(a, ring.wall), k.rect));
            if let Some(ring) = cavity {
                require(holds(inset(out[i], ring.wall), k.rect), || {
                    format!("keep-out {} left the cavity of ring {id}", k.id)
                })?;
                continue;
            }
            let side = RectSide::between(a, k.rect);
            require(side.gap(out[i], k.rect) >= 0, || {
                format!("block {id} changed sides of keep-out {}", k.id)
            })?;
        }
    }
    for ring in &rings.rings {
        let inner = inset(out[ring.block], ring.kept);
        for &m in &ring.members {
            require(holds(inner, out[m]), || {
                format!(
                    "block {} left the ring \"{}\"",
                    problem.blocks[m].id, ring.id
                )
            })?;
        }
    }
    Ok(())
}

/// The gap a pair of blocks keeps: at least 1 where one of them is a ring,
/// which may not even touch a block it does not enclose.
fn pair_gap(
    spacings: &Spacings<'_>,
    rings: &Rings<'_>,
    (i, a): (usize, &str),
    (j, b): (usize, &str),
) -> i64 {
    let gap = spacings.between(a, b);
    if rings.drawn_by(i).is_some() || rings.drawn_by(j).is_some() {
        gap.max(1)
    } else {
        gap
    }
}

/// Every symmetry axis a ring encloses lies across its cavity, in doubled
/// coordinates.
fn check_ring_axes(
    problem: &Problem,
    rings: &Rings<'_>,
    resolved: &Resolved<'_>,
    out: &[Rect],
    placement: &Placement,
) -> Outcome<()> {
    for ring in &rings.rings {
        let cavity = inset(out[ring.block], ring.wall);
        for axis in &problem.symmetry_axes {
            if !rings.holds_axis(ring, axis, resolved) {
                continue;
            }
            let at = placement
                .axes
                .iter()
                .find(|x| x.id == axis.id)
                .ok_or_else(|| format!("no position for symmetry axis \"{}\"", axis.id))?;
            let (low, high) = match axis.axis {
                Axis::Vertical => (2 * cavity.x0, 2 * cavity.x1),
                Axis::Horizontal => (2 * cavity.y0, 2 * cavity.y1),
            };
            require((low..=high).contains(&at.twice_position), || {
                format!(
                    "symmetry axis \"{}\" left the cavity of ring \"{}\"",
                    axis.id, ring.id
                )
            })?;
        }
    }
    Ok(())
}

/// What one axis's inequalities are rebuilt from.
struct View<'a> {
    problem: &'a Problem,
    resolved: Resolved<'a>,
    spacings: &'a Spacings<'a>,
    /// Boxes of the input placement.
    boxes: Vec<Rect>,
    /// 0 for x, 1 for y.
    axis: usize,
    /// The plan's rings.
    rings: &'a Rings<'a>,
    /// The input routes, when they were compacted.
    wires: Option<&'a Geometry<'a>>,
}

/// `sum(coefficient * variable) >= minimum`.
struct Inequality {
    coefficients: Vec<(Variable, i64)>,
    minimum: i128,
}

impl View<'_> {
    fn low(&self, r: Rect) -> i64 {
        [r.x0, r.y0][self.axis]
    }

    fn size(&self, i: usize) -> i64 {
        let r = self.boxes[i];
        [r.x1 - r.x0, r.y1 - r.y0][self.axis]
    }

    fn block(&self, id: &str) -> Outcome<usize> {
        self.resolved
            .blocks
            .get(id)
            .copied()
            .ok_or_else(|| format!("unknown block \"{id}\""))
    }

    /// Whether the input holds `a` below `b` on this axis.
    fn held(&self, a: Rect, b: Rect) -> bool {
        RectSide::between(a, b) == RectSide::low_on(self.axis)
    }

    /// The input's box on this axis, of the blocks and any wires and vias.
    fn hull(&self) -> (i64, i64) {
        let low = self.boxes.iter().map(|&r| self.low(r)).min().unwrap_or(0);
        let high = (0..self.boxes.len())
            .map(|i| self.low(self.boxes[i]) + self.size(i))
            .max()
            .unwrap_or(0);
        match self.wires.and_then(|w| w.hull(self.axis)) {
            Some(w) => (low.min(w.0), high.max(w.1)),
            None => (low, high),
        }
    }

    /// Whether nothing fixes positions in the plane, so `L` may be held.
    fn free(&self) -> bool {
        let (low, high) = self.hull();
        let range = |v: i64| (-MAX_COORDINATE..=MAX_COORDINATE).contains(&v);
        self.problem.keep_outs.is_empty()
            && self.problem.outline.is_none()
            && range(low)
            && range(high)
            && (0..self.boxes.len()).all(|i| {
                let offset = self.offset(i);
                range(low - offset) && range(high - self.size(i) - offset)
            })
    }

    /// A block's low edge less its origin.
    fn offset(&self, i: usize) -> i64 {
        let at = self.resolved.placed[i];
        self.low(self.boxes[i]) - [at.x, at.y][self.axis]
    }

    /// The inequality a term stands for, or why there is none.
    fn rebuild(&self, t: &Term) -> Outcome<Inequality> {
        use TermKind as K;
        let what = || format!("term {t:?} does not follow from the documents");
        let names: Vec<&str> = t.blocks.iter().map(String::as_str).collect();
        let at = |id: &str| Variable::Block(id.to_owned());
        let named = t.constraint.as_deref();
        let sense = |sum: Vec<(Variable, i64)>, value: i64| match t.sense {
            Some(Sense::AtLeast) => Ok(Inequality {
                coefficients: sum,
                minimum: i128::from(value),
            }),
            Some(Sense::AtMost) => Ok(Inequality {
                coefficients: sum.into_iter().map(|(v, c)| (v, -c)).collect(),
                minimum: -i128::from(value),
            }),
            None => Err(what()),
        };
        let plain = |coefficients: Vec<(Variable, i64)>, minimum: i64| {
            Ok(Inequality {
                coefficients,
                minimum: minimum.into(),
            })
        };
        match (t.kind, names.as_slice()) {
            (K::BlockLow, [a]) => {
                self.block(a)?;
                plain(vec![(at(a), 1), (Variable::Low, -1)], 0)
            }
            (K::BlockHigh, [a]) => {
                let i = self.block(a)?;
                plain(vec![(Variable::High, 1), (at(a), -1)], self.size(i))
            }
            (K::Clearance, [a, b]) => {
                let (i, j) = (self.block(a)?, self.block(b)?);
                let gap = pair_gap(self.spacings, self.rings, (i, a), (j, b));
                require(
                    i != j
                        && !(self.rings.encloses(i, j) || self.rings.encloses(j, i))
                        && t.gap == Some(gap)
                        && self.held(self.boxes[i], self.boxes[j]),
                    what,
                )?;
                plain(vec![(at(b), 1), (at(a), -1)], self.size(i) + gap)
            }
            (K::KeepOut, [a]) => {
                let i = self.block(a)?;
                let keep_out = self
                    .problem
                    .keep_outs
                    .iter()
                    .find(|k| Some(k.id.as_str()) == named)
                    .ok_or_else(what)?;
                let (block, rect) = (self.boxes[i], keep_out.rect);
                require(!self.in_cavity(i, rect), what)?;
                match t.side.ok_or_else(what)? {
                    Side::High => {
                        require(self.held(block, rect), what)?;
                        plain(vec![(at(a), -1)], self.size(i) - self.low(rect))
                    }
                    Side::Low => {
                        require(self.held(rect, block), what)?;
                        let high = [rect.x1, rect.y1][self.axis];
                        plain(vec![(at(a), 1)], high)
                    }
                }
            }
            (K::Outline, [a]) => {
                let i = self.block(a)?;
                let o = self.problem.outline.ok_or_else(what)?;
                match t.side.ok_or_else(what)? {
                    Side::Low => plain(vec![(at(a), 1)], self.low(o)),
                    Side::High => {
                        let high = [o.x1, o.y1][self.axis];
                        plain(vec![(at(a), -1)], self.size(i) - high)
                    }
                }
            }
            (K::CoordinateRange, [a]) => {
                let offset = self.offset(self.block(a)?);
                match t.side.ok_or_else(what)? {
                    Side::Low => plain(vec![(at(a), 1)], offset - MAX_COORDINATE),
                    Side::High => plain(vec![(at(a), -1)], -(offset + MAX_COORDINATE)),
                }
            }
            (K::CoordinateRange, []) => {
                let id = self.across(named.ok_or_else(what)?)?.id.clone();
                let sign = match t.side.ok_or_else(what)? {
                    Side::Low => 1,
                    Side::High => -1,
                };
                plain(vec![(Variable::Axis(id), sign)], -2 * MAX_COORDINATE)
            }
            (K::SymmetryPair, [a, b]) => {
                let (i, j) = (self.block(a)?, self.block(b)?);
                let axis = self
                    .problem
                    .symmetry_axes
                    .iter()
                    .find(|x| Some(x.id.as_str()) == named)
                    .ok_or_else(what)?;
                require(axis.pairs.iter().any(|p| p.a == *a && p.b == *b), what)?;
                require(self.size(i) == self.size(j), what)?;
                if usize::from(axis.axis == Axis::Horizontal) == self.axis {
                    let position = Variable::Axis(axis.id.clone());
                    sense(vec![(at(a), 1), (at(b), 1), (position, -1)], -self.size(i))
                } else {
                    sense(vec![(at(b), 1), (at(a), -1)], 0)
                }
            }
            (K::SymmetrySelf, [a]) => {
                let i = self.block(a)?;
                let axis = self.across(named.ok_or_else(what)?)?;
                require(axis.self_symmetric.iter().any(|b| b == a), what)?;
                let position = Variable::Axis(axis.id.clone());
                sense(vec![(at(a), 2), (position, -1)], -self.size(i))
            }
            (K::Alignment, [a, b]) => {
                let (i, j) = (self.block(a)?, self.block(b)?);
                let alignment = self
                    .problem
                    .alignments
                    .iter()
                    .find(|x| Some(x.id.as_str()) == named)
                    .ok_or_else(what)?;
                require(
                    alignment.blocks.first().is_some_and(|r| r == a)
                        && alignment.blocks.iter().skip(1).any(|o| o == b),
                    what,
                )?;
                let (axis, halves) = match alignment.edge {
                    Edge::Left => (0, 0),
                    Edge::Right => (0, 2),
                    Edge::CenterX => (0, 1),
                    Edge::Bottom => (1, 0),
                    Edge::Top => (1, 2),
                    Edge::CenterY => (1, 1),
                };
                require(axis == self.axis, what)?;
                let twice = halves * (self.size(i) - self.size(j));
                require(twice % 2 == 0, what)?;
                sense(vec![(at(b), 1), (at(a), -1)], twice / 2)
            }
            (K::Proximity, [a, b]) => {
                let (i, j) = (self.block(a)?, self.block(b)?);
                let group = self
                    .problem
                    .proximity_groups
                    .iter()
                    .find(|x| Some(x.id.as_str()) == named)
                    .ok_or_else(what)?;
                require(
                    i != j
                        && group.blocks.iter().any(|x| x == a)
                        && group.blocks.iter().any(|x| x == b),
                    what,
                )?;
                plain(
                    vec![(at(a), 1), (at(b), -1)],
                    -(self.size(i) + group.max_gap),
                )
            }
            (K::RingMember, [m]) => {
                let i = self.block(m)?;
                let ring = self.rings.by_id(named.ok_or_else(what)?).ok_or_else(what)?;
                require(ring.members.contains(&i), what)?;
                let (frame, member) = (at(ring.id), at(m));
                match t.side.ok_or_else(what)? {
                    Side::Low => plain(vec![(member, 1), (frame, -1)], ring.kept),
                    Side::High => plain(
                        vec![(frame, 1), (member, -1)],
                        self.size(i) + ring.kept - self.size(ring.block),
                    ),
                }
            }
            (K::RingAxis, [g]) => {
                let i = self.block(g)?;
                let ring = self.rings.drawn_by(i).ok_or_else(what)?;
                let axis = self.across(named.ok_or_else(what)?)?;
                require(self.rings.holds_axis(ring, axis, &self.resolved), what)?;
                let position = Variable::Axis(axis.id.clone());
                match t.side.ok_or_else(what)? {
                    Side::Low => plain(vec![(position, 1), (at(g), -2)], 2 * ring.wall),
                    Side::High => plain(
                        vec![(at(g), 2), (position, -1)],
                        2 * (ring.wall - self.size(i)),
                    ),
                }
            }
            (K::RingCavity, [g]) => {
                let i = self.block(g)?;
                let ring = self.rings.drawn_by(i).ok_or_else(what)?;
                let keep_out = self
                    .problem
                    .keep_outs
                    .iter()
                    .find(|k| Some(k.id.as_str()) == named)
                    .ok_or_else(what)?;
                let rect = keep_out.rect;
                require(self.in_cavity(i, rect), what)?;
                let high = [rect.x1, rect.y1][self.axis];
                match t.side.ok_or_else(what)? {
                    Side::High => plain(vec![(at(g), -1)], ring.wall - self.low(rect)),
                    Side::Low => plain(vec![(at(g), 1)], high + ring.wall - self.size(i)),
                }
            }
            (
                K::RouteSpanLow
                | K::RouteSpanHigh
                | K::RouteClearance
                | K::RouteContact
                | K::RouteOrder
                | K::RouteOutline
                | K::RouteAttach
                | K::RouteMirror
                | K::RouteExempt
                | K::RouteRange,
                _,
            ) => self.wires.ok_or_else(what)?.rebuild(self.axis, t),
            (K::Anchor, []) => {
                require(self.free(), what)?;
                sense(vec![(Variable::Low, 1)], self.hull().0)
            }
            _ => Err(what()),
        }
    }

    /// Whether block `i` draws a ring whose cavity holds `rect` in the input.
    fn in_cavity(&self, i: usize, rect: Rect) -> bool {
        self.rings
            .drawn_by(i)
            .is_some_and(|ring| holds(inset(self.boxes[i], ring.wall), rect))
    }

    /// The symmetry axis `id`, which must lie across this view's axis.
    fn across(&self, id: &str) -> Outcome<&SymmetryAxis> {
        self.problem
            .symmetry_axes
            .iter()
            .find(|a| a.id == id && usize::from(a.axis == Axis::Horizontal) == self.axis)
            .ok_or_else(|| format!("no symmetry axis \"{id}\" across this axis"))
    }

    /// Sums one case and checks that it shows what it says.
    fn case(&self, case: &Case, extent: i64) -> Outcome<()> {
        require(case.term_count == case.terms.len() as u64, || {
            "a case does not list all of its terms".to_owned()
        })?;
        let mut parts: Vec<(Fraction, Inequality)> = Vec::new();
        for t in &case.terms {
            let inequality = self.rebuild(t)?;
            require(inequality.minimum == i128::from(t.minimum), || {
                format!("term {t:?} should have minimum {}", inequality.minimum)
            })?;
            require(t.coefficient.numerator > 0, || {
                "a term's coefficient must be positive".to_owned()
            })?;
            parts.push((t.coefficient, inequality));
        }
        for split in &case.splits {
            let sign = match split.sense {
                Sense::AtLeast => 1,
                Sense::AtMost => -1,
            };
            require(split.coefficient.numerator >= 0, || {
                "a split's coefficient must not be negative".to_owned()
            })?;
            // A split bounds a block or route coordinate relative to L, or
            // the doubled axis position relative to 2L.
            let weight = match split.variable {
                Variable::Block(_) | Variable::Route(_) => 1,
                Variable::Axis(_) => 2,
                Variable::Low | Variable::High => {
                    return Err("a case must split on a block, route coordinate or axis".to_owned())
                }
            };
            parts.push((
                split.coefficient,
                Inequality {
                    coefficients: vec![
                        (split.variable.clone(), sign),
                        (Variable::Low, -sign * weight),
                    ],
                    minimum: i128::from(sign) * i128::from(split.value),
                },
            ));
        }

        let mut scale = 1i128;
        for (c, _) in &parts {
            require(c.denominator > 0, || {
                "a denominator must be positive".to_owned()
            })?;
            scale = (scale / gcd(scale, c.denominator))
                .checked_mul(c.denominator)
                .ok_or_else(overflow)?;
        }
        let mut left: BTreeMap<String, (Variable, i128)> = BTreeMap::new();
        let mut right = 0i128;
        for (c, inequality) in &parts {
            let weight = c
                .numerator
                .checked_mul(scale / c.denominator)
                .ok_or_else(overflow)?;
            for (variable, k) in &inequality.coefficients {
                let amount = weight.checked_mul((*k).into()).ok_or_else(overflow)?;
                let entry = left
                    .entry(format!("{variable:?}"))
                    .or_insert((variable.clone(), 0));
                entry.1 = entry.1.checked_add(amount).ok_or_else(overflow)?;
            }
            right = weight
                .checked_mul(inequality.minimum)
                .and_then(|v| right.checked_add(v))
                .ok_or_else(overflow)?;
        }
        left.retain(|_, (_, k)| *k != 0);
        // Both products must exist: two overflows would compare equal.
        let stated = case.bound.numerator.checked_mul(scale);
        let summed = right.checked_mul(case.bound.denominator);
        require(
            case.bound.denominator > 0
                && stated.ok_or_else(overflow)? == summed.ok_or_else(overflow)?,
            || format!("the terms sum to {right}/{scale}, not the stated bound"),
        )?;
        match case.proves {
            Proves::Empty => require(left.is_empty() && right > 0, || {
                "an empty case must combine to 0 >= a positive number".to_owned()
            }),
            Proves::Extent => {
                let width: Vec<(&Variable, i128)> = left.values().map(|(v, k)| (v, *k)).collect();
                require(
                    width.len() == 2
                        && width.contains(&(&Variable::High, scale))
                        && width.contains(&(&Variable::Low, -scale)),
                    || format!("the terms do not combine to R - L: {left:?}"),
                )?;
                // Integer positions make R - L an integer, so it rounds up.
                let below = i128::from(extent) - 1;
                require(
                    right > below.checked_mul(scale).ok_or_else(overflow)?,
                    || format!("the terms bound the extent below {extent}"),
                )
            }
        }
    }
}

/// Whether the splits from `depth` on cover every integer value: the cases
/// that share a path divide on one variable into `<= v` and `>= v + 1`.
fn covers(cases: &[&[CaseSplit]], depth: usize) -> bool {
    if cases.len() == 1 && cases[0].len() == depth {
        return true;
    }
    let Some(first) = cases.first().and_then(|c| c.get(depth)) else {
        return false;
    };
    let value = match first.sense {
        Sense::AtMost => i128::from(first.value),
        Sense::AtLeast => i128::from(first.value) - 1,
    };
    let (mut low, mut high) = (Vec::new(), Vec::new());
    for &case in cases {
        let Some(split) = case.get(depth) else {
            return false;
        };
        if split.variable != first.variable {
            return false;
        }
        match split.sense {
            Sense::AtMost if i128::from(split.value) == value => low.push(case),
            Sense::AtLeast if i128::from(split.value) == value + 1 => high.push(case),
            _ => return false,
        }
    }
    covers(&low, depth + 1) && covers(&high, depth + 1)
}

fn certificate(view: &View<'_>, certificate: &Certificate) -> Outcome<()> {
    require(
        !certificate.truncated && certificate.case_count == certificate.cases.len() as u64,
        || "the certificate is truncated, so it proves nothing".to_owned(),
    )?;
    let paths: Vec<&[CaseSplit]> = certificate
        .cases
        .iter()
        .map(|c| c.splits.as_slice())
        .collect();
    require(covers(&paths, 0), || {
        "the cases do not cover every placement".to_owned()
    })?;
    for case in &certificate.cases {
        view.case(case, certificate.extent)?;
    }
    Ok(())
}

/// The box each block covers, in problem order.
fn footprints(problem: &Problem, plan: &LayoutPlan, placement: &Placement) -> Outcome<Vec<Rect>> {
    let resolved = resolve(problem, plan, placement).map_err(|e| e.to_string())?;
    Ok((0..problem.blocks.len())
        .map(|i| footprint(&resolved, placement, problem, i))
        .collect())
}

/// Checks a compaction report against its inputs: the placement satisfies
/// [`check`], is as wide and tall as the report says, and each certificate
/// proves that no placement of the input's topology is narrower or shorter.
///
/// Returns what is wrong. A truncated certificate is not accepted, nor is a
/// report with compacted routes, which needs [`verify_compaction_routes`].
pub fn verify_compaction(
    problem: &Problem,
    plan: &LayoutPlan,
    input: &Placement,
    report: &Report,
) -> Result<(), String> {
    require(
        !matches!(report.routes, Some(RouteCompaction::Compacted { .. })),
        || "the report has routes, so it needs the input routes".to_owned(),
    )?;
    verify(problem, plan, input, None, report)
}

/// [`verify_compaction`] for a report of
/// [`compact_routes`](crate::compact_routes). When the routes were compacted
/// it also checks that the returned routes are the input's wires and vias,
/// pass [`check_routes`](crate::check_routes()) and keep what the report says
/// of them, and that each certificate, with its route terms, proves the least
/// extent of placements that keep the routes' topology.
pub fn verify_compaction_routes(
    problem: &Problem,
    plan: &LayoutPlan,
    input: &Placement,
    routes: &Routes,
    report: &Report,
) -> Result<(), String> {
    let shapes: usize = routes
        .nets
        .iter()
        .map(|r| r.segments.len() + r.vias.len())
        .sum();
    require(shapes <= MAX_COMPACT_ROUTE_SHAPES, || {
        format!("compact takes {MAX_COMPACT_ROUTE_SHAPES} segments and vias")
    })?;
    match &report.routes {
        None => Err("the report says nothing of the routes".to_owned()),
        Some(RouteCompaction::Redraw { reason }) => {
            let boxes = footprints(problem, plan, input)?;
            let wires = Geometry::new(problem, plan, input, routes, &boxes)?;
            // A failed route check cannot be rebuilt without solving, but it
            // is only reached by routes with no corner contact.
            require(
                wires.corner_contact() == (*reason == RedrawReason::CornerContact),
                || "the reason to redraw does not follow from the routes".to_owned(),
            )?;
            verify(problem, plan, input, None, report)
        }
        Some(RouteCompaction::Compacted { .. }) => {
            verify(problem, plan, input, Some(routes), report)
        }
    }
}

fn verify(
    problem: &Problem,
    plan: &LayoutPlan,
    input: &Placement,
    routes: Option<&Routes>,
    report: &Report,
) -> Result<(), String> {
    for (name, placement) in [("input", input), ("output", &report.placement)] {
        let judged = check(problem, plan, placement).map_err(|e| e.to_string())?;
        require(judged.satisfied, || {
            format!("the {name} placement breaks constraints")
        })?;
    }
    // Pin offsets and box sizes are read from the input, so every block must
    // keep what decides them.
    for out in &report.placement.blocks {
        require(
            input.blocks.iter().any(|b| {
                b.id == out.id && b.orientation == out.orientation && b.variant_id == out.variant_id
            }),
            || format!("block \"{}\" changed its orientation or variant", out.id),
        )?;
    }
    let boxes = footprints(problem, plan, input)?;
    let wires = routes
        .map(|r| Geometry::new(problem, plan, input, r, &boxes))
        .transpose()?;
    let out_boxes = footprints(problem, plan, &report.placement)?;
    let spacings = Spacings::new(problem);
    let resolved = resolve(problem, plan, input).map_err(|e| e.to_string())?;
    let rings = Rings::new(problem, plan, &resolved);
    check_block_sides(problem, &spacings, &rings, &boxes, &out_boxes)?;
    check_ring_axes(problem, &rings, &resolved, &out_boxes, &report.placement)?;
    let drawn = wires
        .as_ref()
        .map(|w| w.returned(plan, report, &out_boxes))
        .transpose()?;
    // The input's and the output's extents, per axis.
    let mut extents = [[(0, 0); 2]; 2];
    for (axis, stated) in [&report.width, &report.height].into_iter().enumerate() {
        let view = View {
            problem,
            resolved: resolve(problem, plan, input).map_err(|e| e.to_string())?,
            spacings: &spacings,
            boxes: boxes.clone(),
            axis,
            rings: &rings,
            wires: wires.as_ref(),
        };
        let (mut low, mut high) = (i64::MAX, i64::MIN);
        for &r in &out_boxes {
            low = low.min(view.low(r));
            high = high.max([r.x1, r.y1][axis]);
        }
        if problem.blocks.is_empty() {
            require(stated.extent == 0, || {
                "no block has a nonzero extent".to_owned()
            })?;
            continue;
        }
        if let Some(w) = drawn.as_ref().and_then(|w| w.hull(axis)) {
            (low, high) = (low.min(w.0), high.max(w.1));
        }
        (extents[0][axis], extents[1][axis]) = (view.hull(), (low, high));
        require(high - low == stated.extent, || {
            format!(
                "the placement's extent is {}, not {}",
                high - low,
                stated.extent
            )
        })?;
        certificate(&view, stated)?;
    }
    boxes_and_area(report, extents)
}

/// Checks the stated boxes against the extents of the input and the output,
/// and the stated reduction against those boxes.
fn boxes_and_area(report: &Report, extents: [[(i64, i64); 2]; 2]) -> Outcome<()> {
    let [before, after] = extents.map(|[x, y]| Rect {
        x0: x.0,
        y0: y.0,
        x1: x.1,
        y1: y.1,
    });
    require(
        report.bbox_before == before && report.bbox_after == after,
        || format!("the boxes are {before:?} and {after:?}, not as stated"),
    )?;
    let area = |r: Rect| i128::from(r.x1 - r.x0) * i128::from(r.y1 - r.y0);
    let (before, after) = (area(before), area(after));
    let (saved, whole) = if before == 0 {
        (0, 1)
    } else {
        (before - after, before)
    };
    // The report states the fraction in lowest terms.
    let common = gcd(saved, whole);
    let stated = report.area_reduction_fraction;
    require(
        (stated.numerator, stated.denominator) == (saved / common, whole / common),
        || "the stated area reduction is wrong".to_owned(),
    )
}
