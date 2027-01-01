//! Constraint-graph compaction of a legal placement, with a certificate of
//! what holds each extent of the bounding box open.
//!
//! The formulation is the constraint-graph one of Y.-Z. Liao and C. K. Wong,
//! "An Algorithm to Compact a VLSI Symbolic Layout with Mixed Constraints",
//! Proc. 20th Design Automation Conference, 1983: separations and upper
//! bounds are difference constraints between block positions. The mirror
//! constraints of a symmetric placement (F. Balasa and K. Lampaert, IEEE TCAD
//! 19(7), 2000) tie three variables, so the system is not a longest-path
//! problem and is solved as an exact integer linear program instead.
//!
//! Once every pair of blocks has one side it stays on, x and y share no
//! constraint, so each axis is solved alone and their order does not matter.
//! The certificate is checked by `compact_verify`, which shares no code with
//! this module. `docs/formats.md` defines the report.
//!
//! Routes, when given, add their coordinates and their own rows: see
//! `routes`.
//!
//! A guard ring adds rows of its own: its members stay inside its cavity less
//! the clearance, a symmetry axis of theirs stays across the cavity, and a
//! keep-out the cavity holds stays there. A block the ring does not enclose
//! keeps one side of the whole outer rectangle, as any pair does.

mod ilp;
mod routes;

use std::collections::BTreeMap;
use std::fmt;

use serde::Serialize;

use crate::check::{check, Report as CheckReport};
use crate::error::{Document, InputError};
use crate::geometry::{orient, orient_point};
use crate::model::{
    Axis, AxisPosition, Edge, LayoutPlan, PlacedBlock, Placement, Problem, Rect, Routes,
    MAX_COORDINATE,
};
use crate::pattern::Fraction;
use crate::route::Length;
use crate::route_check::{check_routes, Report as RouteCheckReport};
use crate::validate::{self, resolve, Resolved};
use ilp::{Fail, Frame, Leaf, Rat, Row};
use routes::{mirror_match, Base, Wires};
pub use routes::{RedrawReason, RouteCompaction, RouteNet, RoutePair, MAX_COMPACT_ROUTE_SHAPES};

/// Schema identifier of the report.
pub const COMPACT_SCHEMA: &str = "analog-pcell.compact/1";
/// Most blocks `compact` takes.
pub const MAX_COMPACT_BLOCKS: usize = 64;
/// Most nets `compact` takes.
pub const MAX_COMPACT_NETS: usize = 128;
/// Most pins on all nets together that `compact` takes.
pub const MAX_COMPACT_PINS: usize = 512;
/// Most cases a certificate lists; `case_count` counts all of them.
pub const MAX_CASES: usize = 64;
/// Most terms a case lists; `term_count` counts all of them.
pub const MAX_TERMS: usize = 512;
/// Most per-block slack entries listed; `slack_count` counts all of them.
pub const MAX_SLACK_ENTRIES: usize = MAX_COMPACT_BLOCKS;

/// The source of one inequality. `L` and `R` are the low and high edges of
/// the bounding box on the certificate's axis, `p` a block's low edge on it,
/// `s` its size on it and `t` a symmetry axis's doubled position.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TermKind {
    /// `p - L >= 0`.
    BlockLow,
    /// `R - p >= s`.
    BlockHigh,
    /// `p(b) - p(a) >= s(a) + gap` for `blocks = [a, b]`.
    Clearance,
    /// A block stays on its side of a keep-out.
    KeepOut,
    /// A block stays inside the outline.
    Outline,
    /// A block or axis stays within the document's coordinate range.
    CoordinateRange,
    /// The two blocks of a pair mirror each other.
    SymmetryPair,
    /// A block is centred on its axis.
    SymmetrySelf,
    /// Two blocks share an edge or centre line.
    Alignment,
    /// `p(a) - p(b) >= -(s(a) + max_gap)` for `blocks = [a, b]`.
    Proximity,
    /// A ring keeps a block it encloses inside its cavity, less the
    /// clearance: `blocks = [member]`, `constraint` the ring's id.
    RingMember,
    /// A ring keeps the symmetry axis of its members across its cavity:
    /// `blocks = [ring]`, `constraint` the axis's id.
    RingAxis,
    /// A ring's walls keep a keep-out its cavity holds inside it:
    /// `blocks = [ring]`, `constraint` the keep-out's id.
    RingCavity,
    /// `L` is the input's; only when nothing fixes the placement in the plane.
    Anchor,
    /// A wire or via is inside the box: `low(s) - L >= 0`.
    RouteSpanLow,
    /// `R - high(s) >= 0`.
    RouteSpanHigh,
    /// `low(b) - high(a) >= gap` for `shapes = [a, b]`.
    RouteClearance,
    /// Shapes of one net stay in contact: `high(a) - low(b)` stays.
    RouteContact,
    /// Points of one wire keep their order along it.
    RouteOrder,
    /// A wire or via stays inside the outline.
    RouteOutline,
    /// Two pins joined by a straight wire stay level.
    RouteAttach,
    /// Points of a mirrored pair of routes stay mirrored.
    RouteMirror,
    /// A via that only the exemption at a block's pin lets be so near the
    /// block stays on that pin: `shapes = [via, blocks[i]]`, the block itself
    /// even where it is a ring.
    RouteExempt,
    /// A route coordinate stays within the document's coordinate range.
    RouteRange,
}

/// Which half of an equality a term is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Sense {
    /// The left side is at least the right.
    AtLeast,
    /// The left side is at most the right.
    AtMost,
}

/// Which side of a keep-out, outline or range a term holds a block on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    /// Bounded from below.
    Low,
    /// Bounded from above.
    High,
}

/// One inequality `left >= minimum` and the multiple of it the proof takes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Term {
    /// Where it comes from.
    pub kind: TermKind,
    /// The id of the constraint or axis, where the kind has one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub constraint: Option<String>,
    /// The blocks involved, in the order the kind states.
    pub blocks: Vec<String>,
    /// For a route term, the shapes or points involved, named by their place
    /// in the documents.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub shapes: Vec<String>,
    /// For an equality.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sense: Option<Sense>,
    /// For a bound from one side.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub side: Option<Side>,
    /// The clearance part of a `clearance`'s `minimum`; the rest is `s(a)`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gap: Option<i64>,
    /// The right side, in database units.
    pub minimum: i64,
    /// Positive.
    pub coefficient: Fraction,
}

/// A variable of a term or of a case split. A split bounds a block's
/// `p - L` or an axis's `t - 2L`, which translation does not change.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case", tag = "kind", content = "id")]
pub enum Variable {
    /// A block's low edge, `p`.
    Block(String),
    /// A symmetry axis's doubled position, `t`.
    Axis(String),
    /// A route coordinate on the certificate's axis, named by the first point
    /// that keeps it.
    Route(String),
    /// `L`.
    Low,
    /// `R`.
    High,
}

/// One branch of the proof: `p - L` of a block, or `t - 2L` of an axis, is at
/// most, or at least, `value`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CaseSplit {
    /// What is bounded.
    pub variable: Variable,
    /// The direction.
    pub sense: Sense,
    /// The integer bound.
    pub value: i64,
    /// The multiple of the split's inequality taken, zero or positive.
    pub coefficient: Fraction,
}

/// What a case's combination shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Proves {
    /// The combination is `R - L >= bound`, so `R - L >= ceil(bound)`.
    Extent,
    /// The combination is `0 >= bound` with `bound > 0`: no placement.
    Empty,
}

/// One leaf of the proof.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Case {
    /// The branches that lead here; none when one combination suffices.
    pub splits: Vec<CaseSplit>,
    /// What the combination shows.
    pub proves: Proves,
    /// The combined right side, before rounding up.
    pub bound: Fraction,
    /// Number of terms, including those not listed.
    pub term_count: u64,
    /// The inequalities combined, at most [`MAX_TERMS`].
    pub terms: Vec<Term>,
}

/// The extent of the bounding box on one axis and why it cannot be less.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Certificate {
    /// The compacted width or height, which is also the least possible.
    pub extent: i64,
    /// Number of cases, including those not listed.
    pub case_count: u64,
    /// True when a case or a term is not listed.
    pub truncated: bool,
    /// The cases, which together cover every integer placement.
    pub cases: Vec<Case>,
}

/// How far one block's low edges can move at the compacted extents.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Slack {
    /// The block.
    pub id: String,
    /// Greatest less least x.
    pub x: i64,
    /// Greatest less least y.
    pub y: i64,
}

/// The result of compacting one placement.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Report {
    /// [`COMPACT_SCHEMA`].
    pub schema: &'static str,
    /// The compacted placement, blocks and axes in problem order.
    pub placement: Placement,
    /// Bounding box of the input's blocks; all zero with no blocks.
    pub bbox_before: Rect,
    /// Bounding box of the output's blocks.
    pub bbox_after: Rect,
    /// `1 - area_after / area_before`, in lowest terms.
    pub area_reduction_fraction: Fraction,
    /// Half-perimeter wirelength of the input.
    pub wirelength_before: i64,
    /// Half-perimeter wirelength of the output.
    pub wirelength_after: i64,
    /// What holds the width.
    pub width: Certificate,
    /// What holds the height.
    pub height: Certificate,
    /// Listing limit of `width.cases` and `height.cases`.
    pub max_cases: usize,
    /// Listing limit of a case's `terms`.
    pub max_terms: usize,
    /// Number of blocks with a slack, including those not listed.
    pub slack_count: u64,
    /// Listing limit of `slack`.
    pub max_slack_entries: usize,
    /// Per block, in problem order.
    pub slack: Vec<Slack>,
    /// What became of the routes; absent when none were given. When they are
    /// compacted, the boxes and certificates include the wires and vias.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub routes: Option<RouteCompaction>,
}

/// Why nothing was compacted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CompactError {
    /// The documents cannot be checked, or are too large to compact.
    Input(InputError),
    /// The input placement breaks a constraint.
    Violations(Box<CheckReport>),
    /// The input routes break a routing rule.
    RouteViolations(Box<RouteCheckReport>),
    /// The exact search reached its bound.
    SearchLimit,
    /// The exact arithmetic left 128 bits.
    Overflow,
}

impl fmt::Display for CompactError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CompactError::Input(e) => e.fmt(f),
            CompactError::Violations(report) => write!(
                f,
                "the placement breaks {} constraints",
                report.violation_count
            ),
            CompactError::RouteViolations(report) => {
                write!(f, "the routes have {} defects", report.defect_count)
            }
            CompactError::SearchLimit => f.write_str("the exact search reached its bound"),
            CompactError::Overflow => f.write_str("the exact arithmetic overflowed"),
        }
    }
}

impl std::error::Error for CompactError {}

impl From<InputError> for CompactError {
    fn from(e: InputError) -> Self {
        CompactError::Input(e)
    }
}

impl From<Fail> for CompactError {
    fn from(e: Fail) -> Self {
        match e {
            Fail::Limit => CompactError::SearchLimit,
            Fail::Overflow => CompactError::Overflow,
        }
    }
}

/// One block in the placed frame.
#[derive(Clone, Copy)]
struct Boxed {
    /// Low edges, x then y.
    low: [i64; 2],
    size: [i64; 2],
    /// Low corner of the oriented box about the block's origin.
    offset: [i64; 2],
}

/// One ring of the plan: the block that draws it, what its walls leave and
/// the blocks it encloses.
struct Ring {
    /// The block that draws the ring.
    block: usize,
    /// Thickness of each of the four walls.
    wall: i64,
    /// `wall + clearance`: how far inside the outer rectangle a member stays.
    kept: i64,
    /// The enclosed blocks, in the plan's `encloses` order.
    members: Vec<usize>,
}

/// The plan's rings and which one each block belongs to.
struct Rings {
    /// In the plan's order.
    rings: Vec<Ring>,
    /// The ring a block belongs to: a member its ring's, a ring its own, and
    /// a block outside every ring none.
    home: Vec<Option<usize>>,
}

impl Rings {
    fn new(problem: &Problem, plan: &LayoutPlan, resolved: &Resolved<'_>) -> Rings {
        let mut rings = Rings {
            rings: Vec::new(),
            home: vec![None; problem.blocks.len()],
        };
        for e in validate::enclosures(plan, &resolved.blocks) {
            let ring = problem.blocks[e.ring]
                .ring
                .as_ref()
                .expect("validated: a ring has its frame");
            let k = rings.rings.len();
            rings.home[e.ring] = Some(k);
            for &m in &e.members {
                rings.home[m] = Some(k);
            }
            rings.rings.push(Ring {
                block: e.ring,
                wall: ring.wall,
                kept: ring.wall + ring.clearance,
                members: e.members,
            });
        }
        rings
    }

    /// The ring `b` draws, when it draws one.
    fn drawn_by(&self, b: usize) -> Option<&Ring> {
        self.home[b]
            .map(|k| &self.rings[k])
            .filter(|ring| ring.block == b)
    }

    /// Whether `ring` draws a ring and `other` is a block it encloses.
    fn encloses(&self, ring: usize, other: usize) -> bool {
        ring != other && self.drawn_by(ring).is_some() && self.home[ring] == self.home[other]
    }
}

/// The rows of one axis, and the term of each that may enter a certificate.
struct System {
    rows: Vec<Row>,
    terms: Vec<Option<Term>>,
    variables: Vec<Variable>,
}

impl System {
    fn row(&mut self, coeffs: &[(usize, i64)], rhs: i64) {
        self.rows.push(Row {
            coeffs: coeffs.to_vec(),
            rhs,
        });
        self.terms.push(None);
    }

    fn term(&mut self, coeffs: &[(usize, i64)], rhs: i64, term: Term) {
        self.row(coeffs, rhs);
        *self.terms.last_mut().expect("just pushed") = Some(term);
    }

    /// Both halves of `sum == rhs`.
    fn equality(&mut self, coeffs: &[(usize, i64)], rhs: i64, mut term: Term) {
        term.sense = Some(Sense::AtLeast);
        term.minimum = rhs;
        self.term(coeffs, rhs, term.clone());
        let negated: Vec<_> = coeffs.iter().map(|&(v, c)| (v, -c)).collect();
        term.sense = Some(Sense::AtMost);
        term.minimum = -rhs;
        self.term(&negated, -rhs, term);
    }

    fn fix(&mut self, variable: usize, value: i64) {
        self.row(&[(variable, 1)], value);
        self.row(&[(variable, -1)], -value);
    }
}

fn term(kind: TermKind, constraint: Option<&str>, blocks: &[&str], minimum: i64) -> Term {
    Term {
        kind,
        constraint: constraint.map(str::to_owned),
        blocks: blocks.iter().map(|&b| b.to_owned()).collect(),
        shapes: Vec::new(),
        sense: None,
        side: None,
        gap: None,
        minimum,
        coefficient: Fraction {
            numerator: 0,
            denominator: 1,
        },
    }
}

fn sided(kind: TermKind, side: Side, constraint: Option<&str>, block: &str, minimum: i64) -> Term {
    Term {
        side: Some(side),
        ..term(kind, constraint, &[block], minimum)
    }
}

/// The axis, x (0) or y (1), on which two boxes at least `gap` apart are held
/// apart: the one with more room to spare, x on a tie; and whether `a` is low.
fn relation(a: (&[i64; 2], &[i64; 2]), b: (&[i64; 2], &[i64; 2]), gap: i64) -> (usize, bool) {
    let spare = |k: usize| (b.0[k] - a.0[k] - a.1[k]).max(a.0[k] - b.0[k] - b.1[k]) - gap;
    let k = usize::from(spare(1) > spare(0));
    (k, b.0[k] - a.0[k] - a.1[k] >= gap)
}

/// Everything both axes are built from.
struct Model<'a> {
    problem: &'a Problem,
    resolved: Resolved<'a>,
    boxes: Vec<Boxed>,
    rings: Rings,
    wires: Option<Wires>,
}

/// What one axis solves to.
struct Solved {
    low: Vec<i64>,
    /// Doubled positions of the axes across this one, in problem order.
    axes: Vec<(usize, i64)>,
    slack: Vec<i64>,
    certificate: Certificate,
    /// Values of the free route variables, by the node that names each.
    free: BTreeMap<usize, i64>,
}

impl Model<'_> {
    fn id(&self, i: usize) -> &str {
        &self.problem.blocks[i].id
    }

    /// The input's box on axis `k`, of the blocks and any wires and vias.
    fn hull(&self, k: usize) -> (i64, i64) {
        let low = self.boxes.iter().map(|b| b.low[k]).min().unwrap_or(0);
        let high = self.boxes.iter().map(|b| b.low[k] + b.size[k]).max();
        let high = high.unwrap_or(0);
        let wires = self
            .wires
            .as_ref()
            .and_then(|w| w.hull(k, &|b| self.boxes[b].low[k], &|n| w.value(n, k)));
        wires.map_or((low, high), |w| (low.min(w.0), high.max(w.1)))
    }

    /// The free route variables of axis `k`.
    fn free(&self, k: usize) -> &[usize] {
        self.wires.as_ref().map_or(&[], |w| &w.free[k])
    }

    /// The symmetry axes whose position is a coordinate on axis `k`.
    fn across(&self, k: usize) -> impl Iterator<Item = usize> + '_ {
        self.problem
            .symmetry_axes
            .iter()
            .enumerate()
            .filter(move |(_, a)| usize::from(a.axis == Axis::Horizontal) == k)
            .map(|(i, _)| i)
    }

    /// Whether anything fixes positions on the plane, so that the placement
    /// may not simply be held at the input's low edge.
    fn pinned(&self, k: usize) -> bool {
        let (low, high) = self.hull(k);
        !self.problem.keep_outs.is_empty()
            || self.problem.outline.is_some()
            || low < -MAX_COORDINATE
            || high > MAX_COORDINATE
            || self.boxes.iter().any(|b| {
                low - b.offset[k] < -MAX_COORDINATE
                    || high - b.size[k] - b.offset[k] > MAX_COORDINATE
            })
    }

    /// The rows that every legal placement of this topology obeys on axis
    /// `k`, over the axes across it, then the blocks, then `L` and `R`.
    fn system(&self, k: usize) -> System {
        let n = self.boxes.len();
        let across: Vec<usize> = self.across(k).collect();
        let first = across.len();
        let free = self.free(k);
        let l = first + n + free.len();
        let r = l + 1;
        let var = |i: usize| first + i;
        let mut variables: Vec<Variable> = across
            .iter()
            .map(|&a| Variable::Axis(self.problem.symmetry_axes[a].id.clone()))
            .collect();
        variables.extend((0..n).map(|i| Variable::Block(self.id(i).to_owned())));
        if let Some(w) = &self.wires {
            variables.extend(free.iter().map(|&f| Variable::Route(w.name(f).to_owned())));
        }
        variables.extend([Variable::Low, Variable::High]);
        let mut s = System {
            rows: Vec::new(),
            terms: Vec::new(),
            variables,
        };
        let size = |i: usize| self.boxes[i].size[k];

        for i in 0..n {
            s.term(
                &[(var(i), 1), (l, -1)],
                0,
                term(TermKind::BlockLow, None, &[self.id(i)], 0),
            );
            s.term(
                &[(r, 1), (var(i), -1)],
                size(i),
                term(TermKind::BlockHigh, None, &[self.id(i)], size(i)),
            );
        }
        self.clearances(k, &mut s, first);
        self.symmetry(k, &mut s, &across);
        self.enclosure(k, &mut s, &across);

        let index = |id: &str| self.resolved.blocks[id];
        for group in &self.problem.proximity_groups {
            for (m, a) in group.blocks.iter().enumerate() {
                for b in &group.blocks[m + 1..] {
                    for (low, high) in [(a, b), (b, a)] {
                        let (i, j) = (index(low), index(high));
                        let minimum = -(size(i) + group.max_gap);
                        s.term(
                            &[(var(i), 1), (var(j), -1)],
                            minimum,
                            term(TermKind::Proximity, Some(&group.id), &[low, high], minimum),
                        );
                    }
                }
            }
        }
        for alignment in &self.problem.alignments {
            let horizontal = matches!(alignment.edge, Edge::Left | Edge::Right | Edge::CenterX);
            if usize::from(!horizontal) != k {
                continue;
            }
            // Twice the distance from a block's low edge to the shared line.
            let line = |i: usize| match alignment.edge {
                Edge::Left | Edge::Bottom => 0,
                Edge::Right | Edge::Top => 2 * size(i),
                Edge::CenterX | Edge::CenterY => size(i),
            };
            let reference = &alignment.blocks[0];
            let i = index(reference);
            for other in &alignment.blocks[1..] {
                let j = index(other);
                // Exact, because the input satisfies the alignment.
                s.equality(
                    &[(var(j), 1), (var(i), -1)],
                    (line(i) - line(j)) / 2,
                    term(
                        TermKind::Alignment,
                        Some(&alignment.id),
                        &[reference, other],
                        0,
                    ),
                );
            }
        }
        self.bounds(k, &mut s, &across);
        if let Some(w) = &self.wires {
            let of = |base: Base| match base {
                Base::Block(b) => first + b,
                Base::Free(node) => first + n + free.binary_search(&node).expect("a free node"),
                Base::Fixed => unreachable!("a constant has no variable"),
            };
            w.rows(k, &mut s, &of, (l, r), &across, self.pinned(k));
        }
        s
    }

    /// Separations between blocks, without those a chain of others implies.
    fn clearances(&self, k: usize, s: &mut System, first: usize) {
        let n = self.boxes.len();
        let mut spacing = vec![self.problem.min_spacing; n * n];
        for o in &self.problem.spacings {
            let a = self.resolved.blocks[o.a.as_str()];
            let b = self.resolved.blocks[o.b.as_str()];
            spacing[a * n + b] = o.min;
            spacing[b * n + a] = o.min;
        }
        // `least[a * n + b]`: `b` stays at least this far above `a`.
        let mut least: Vec<Option<i64>> = vec![None; n * n];
        for i in 0..n {
            for j in i + 1..n {
                // A ring and the block it encloses are held by the frame.
                if self.rings.encloses(i, j) || self.rings.encloses(j, i) {
                    continue;
                }
                let (a, b) = (&self.boxes[i], &self.boxes[j]);
                let gap = self.least_gap(&spacing, i, j);
                let (axis, i_low) = relation((&a.low, &a.size), (&b.low, &b.size), gap);
                if axis == k {
                    let (low, high) = if i_low { (i, j) } else { (j, i) };
                    least[low * n + high] = Some(self.boxes[low].size[k] + gap);
                }
            }
        }
        for a in 0..n {
            for b in 0..n {
                let Some(minimum) = least[a * n + b] else {
                    continue;
                };
                let implied = (0..n).any(|c| {
                    matches!(
                        (least[a * n + c], least[c * n + b]),
                        (Some(x), Some(y)) if x + y >= minimum
                    )
                });
                if !implied {
                    let mut t = term(
                        TermKind::Clearance,
                        None,
                        &[self.id(a), self.id(b)],
                        minimum,
                    );
                    t.gap = Some(self.least_gap(&spacing, a, b));
                    s.term(&[(first + b, 1), (first + a, -1)], minimum, t);
                }
            }
        }
    }

    /// The gap a pair of blocks keeps. A ring and a block it does not
    /// enclose may not even touch, so theirs is at least 1.
    fn least_gap(&self, spacing: &[i64], a: usize, b: usize) -> i64 {
        let n = self.boxes.len();
        let gap = spacing[a * n + b];
        if self.rings.drawn_by(a).is_some() || self.rings.drawn_by(b).is_some() {
            gap.max(1)
        } else {
            gap
        }
    }

    /// Whether `ring` encloses the members of `axis`. Validation puts every
    /// member of an axis in the same ring, so the first one settles it.
    fn holds_axis(&self, ring: &Ring, axis: &crate::model::SymmetryAxis) -> bool {
        let first = match axis.pairs.first() {
            Some(pair) => pair.a.as_str(),
            None => axis.self_symmetric[0].as_str(),
        };
        ring.members.contains(&self.resolved.blocks[first])
    }

    /// Whether the ring's cavity holds the rectangle in the input, so that
    /// its walls keep it there instead of staying on one side of it.
    fn in_cavity(&self, ring: &Ring, rect: Rect) -> bool {
        let g = self.boxes[ring.block];
        (0..2).all(|k| {
            let low = [rect.x0, rect.y0][k];
            let high = [rect.x1, rect.y1][k];
            g.low[k] + ring.wall <= low && high <= g.low[k] + g.size[k] - ring.wall
        })
    }

    /// A ring's members stay inside its cavity less the clearance, and a
    /// symmetry axis of theirs stays across the cavity.
    fn enclosure(&self, k: usize, s: &mut System, across: &[usize]) {
        let first = across.len();
        let size = |i: usize| self.boxes[i].size[k];
        for ring in &self.rings.rings {
            let g = ring.block;
            let id = self.id(g);
            for &m in &ring.members {
                // p(m) - p(g) >= kept, and p(g) - p(m) >= s(m) + kept - s(g).
                for (side, sign, minimum) in [
                    (Side::Low, 1, ring.kept),
                    (Side::High, -1, size(m) + ring.kept - size(g)),
                ] {
                    let t = sided(TermKind::RingMember, side, Some(id), self.id(m), minimum);
                    s.term(&[(first + m, sign), (first + g, -sign)], minimum, t);
                }
            }
            for (p, &a) in across.iter().enumerate() {
                let axis = &self.problem.symmetry_axes[a];
                if !self.holds_axis(ring, axis) {
                    continue;
                }
                // t - 2 p(g) >= 2 wall, and 2 p(g) - t >= 2 wall - 2 s(g).
                for (side, sign, minimum) in [
                    (Side::Low, 1, 2 * ring.wall),
                    (Side::High, -1, 2 * (ring.wall - size(g))),
                ] {
                    let t = sided(TermKind::RingAxis, side, Some(&axis.id), id, minimum);
                    s.term(&[(p, sign), (first + g, -2 * sign)], minimum, t);
                }
            }
        }
    }

    fn symmetry(&self, k: usize, s: &mut System, across: &[usize]) {
        let first = across.len();
        for (n, axis) in self.problem.symmetry_axes.iter().enumerate() {
            let position = across.iter().position(|&a| a == n);
            for pair in &axis.pairs {
                let i = self.resolved.blocks[pair.a.as_str()];
                let j = self.resolved.blocks[pair.b.as_str()];
                let t = term(
                    TermKind::SymmetryPair,
                    Some(&axis.id),
                    &[&pair.a, &pair.b],
                    0,
                );
                match position {
                    // p(a) + p(b) + s = t
                    Some(p) => s.equality(
                        &[(first + i, 1), (first + j, 1), (p, -1)],
                        -self.boxes[i].size[k],
                        t,
                    ),
                    // Equal sizes, so equal centres are equal low edges.
                    None => s.equality(&[(first + j, 1), (first + i, -1)], 0, t),
                }
            }
            if let Some(p) = position {
                for id in &axis.self_symmetric {
                    let i = self.resolved.blocks[id.as_str()];
                    s.equality(
                        &[(first + i, 2), (p, -1)],
                        -self.boxes[i].size[k],
                        term(TermKind::SymmetrySelf, Some(&axis.id), &[id], 0),
                    );
                }
            }
        }
    }

    /// Keep-outs, the outline, and what holds the placement in the plane.
    fn bounds(&self, k: usize, s: &mut System, across: &[usize]) {
        let first = across.len();
        let l = first + self.boxes.len() + self.free(k).len();
        for keep_out in &self.problem.keep_outs {
            let rect = keep_out.rect;
            let low = [rect.x0, rect.y0];
            let size = [rect.x1 - rect.x0, rect.y1 - rect.y0];
            for (i, b) in self.boxes.iter().enumerate() {
                if let Some(ring) = self.rings.drawn_by(i).filter(|r| self.in_cavity(r, rect)) {
                    // p(g) + wall <= k0, and p(g) + s(g) - wall >= k1.
                    let (k0, k1) = ([rect.x0, rect.y0][k], [rect.x1, rect.y1][k]);
                    for (side, sign, minimum) in [
                        (Side::High, -1, ring.wall - k0),
                        (Side::Low, 1, k1 + ring.wall - b.size[k]),
                    ] {
                        let t = sided(
                            TermKind::RingCavity,
                            side,
                            Some(&keep_out.id),
                            self.id(i),
                            minimum,
                        );
                        s.term(&[(first + i, sign)], minimum, t);
                    }
                    continue;
                }
                let (axis, block_low) = relation((&b.low, &b.size), (&low, &size), 0);
                if axis != k {
                    continue;
                }
                let (side, sign, minimum) = if block_low {
                    (Side::High, -1, b.size[k] - low[k])
                } else {
                    (Side::Low, 1, low[k] + size[k])
                };
                let t = sided(
                    TermKind::KeepOut,
                    side,
                    Some(&keep_out.id),
                    self.id(i),
                    minimum,
                );
                s.term(&[(first + i, sign)], minimum, t);
            }
        }
        if let Some(o) = self.problem.outline {
            let (low, high) = if k == 0 { (o.x0, o.x1) } else { (o.y0, o.y1) };
            for (i, b) in self.boxes.iter().enumerate() {
                for (side, sign, minimum) in
                    [(Side::Low, 1, low), (Side::High, -1, b.size[k] - high)]
                {
                    let t = sided(TermKind::Outline, side, None, self.id(i), minimum);
                    s.term(&[(first + i, sign)], minimum, t);
                }
            }
        }
        if !self.pinned(k) {
            let low = self.hull(k).0;
            s.equality(&[(l, 1)], low, term(TermKind::Anchor, None, &[], 0));
            return;
        }
        for (i, b) in self.boxes.iter().enumerate() {
            for (side, sign, minimum) in [
                (Side::Low, 1, b.offset[k] - MAX_COORDINATE),
                (Side::High, -1, -(b.offset[k] + MAX_COORDINATE)),
            ] {
                let t = sided(TermKind::CoordinateRange, side, None, self.id(i), minimum);
                s.term(&[(first + i, sign)], minimum, t);
            }
        }
        for (p, &a) in across.iter().enumerate() {
            for (side, sign) in [(Side::Low, 1), (Side::High, -1)] {
                let minimum = -2 * MAX_COORDINATE;
                let mut t = term(
                    TermKind::CoordinateRange,
                    Some(&self.problem.symmetry_axes[a].id),
                    &[],
                    minimum,
                );
                t.side = Some(side);
                s.term(&[(p, sign)], minimum, t);
            }
        }
    }

    fn solve(&self, k: usize) -> Result<Solved, CompactError> {
        let n = self.boxes.len();
        if n == 0 {
            // No box, and so nothing to prove: an axis or net needs a block.
            return Ok(Solved {
                low: Vec::new(),
                axes: Vec::new(),
                slack: Vec::new(),
                certificate: Certificate {
                    extent: 0,
                    case_count: 0,
                    truncated: false,
                    cases: Vec::new(),
                },
                free: BTreeMap::new(),
            });
        }
        let across: Vec<usize> = self.across(k).collect();
        let first = across.len();
        let free_nodes = self.free(k);
        let l = first + n + free_nodes.len();
        let r = l + 1;
        let nets = self.problem.nets.len();
        let high_of_net = |m: usize| r + 1 + 2 * m;
        // The distance of `L` from the input's, last.
        let moved = r + 1 + 2 * nets;
        let count = moved + 1;
        let (input_low, input_high) = self.hull(k);

        let mut s = self.system(k);
        let mut x = vec![0i64; count];
        for (p, &a) in across.iter().enumerate() {
            x[p] = self.resolved.axes[a];
        }
        for (i, b) in self.boxes.iter().enumerate() {
            x[first + i] = b.low[k];
        }
        if let Some(w) = &self.wires {
            for (i, &node) in free_nodes.iter().enumerate() {
                x[first + n + i] = w.value(node, k);
            }
        }
        x[l] = input_low;
        x[r] = input_high;

        let mut cost = vec![0i64; count];
        cost[r] = 1;
        cost[l] = -1;
        let mut frame = Frame {
            origin: l,
            weight: vec![1; count],
            ceil: Some(moved),
        };
        frame.weight[..first].fill(2);
        frame.weight[moved] = 0;
        let width = ilp::minimize(&s.rows, &cost, &x, &frame)?;
        let extent = width.value;
        let certificate = certificate(&s, extent, &width.leaves)?;
        x = width.x;
        s.row(&[(l, 1), (r, -1)], -extent);
        // What slack is measured on: every legal placement of this extent.
        let geometry = s.rows.len();

        if nets > 0 {
            let mut cost = vec![0i64; count];
            for (m, net) in self.problem.nets.iter().enumerate() {
                let (high, low) = (high_of_net(m), high_of_net(m) + 1);
                cost[high] = 1;
                cost[low] = -1;
                let mut ends = (i64::MIN, i64::MAX);
                for pin in &net.pins {
                    let i = self.resolved.blocks[pin.block.as_str()];
                    let at = self.pin(i, &pin.pin, k);
                    s.row(&[(high, 1), (first + i, -1)], at);
                    s.row(&[(first + i, 1), (low, -1)], -at);
                    ends = (ends.0.max(x[first + i] + at), ends.1.min(x[first + i] + at));
                }
                (x[high], x[low]) = ends;
            }
            let shortest = ilp::minimize(&s.rows, &cost, &x, &frame)?;
            x = shortest.x;
            let bound: Vec<_> = (r + 1..moved).map(|v| (v, -cost[v])).collect();
            s.row(&bound, -shortest.value);
        }

        // Then the shortest wires.
        if let Some(w) = &self.wires {
            let of = |base: Base| match base {
                Base::Block(b) => Some(first + b),
                Base::Free(node) => free_nodes.binary_search(&node).ok().map(|i| first + n + i),
                Base::Fixed => None,
            };
            let mut cost = vec![0i64; count];
            for (from, to) in w.lengths(k) {
                if let (Some(from), Some(to)) = (of(from), of(to)) {
                    cost[to] += 1;
                    cost[from] -= 1;
                }
            }
            if cost.iter().any(|&c| c != 0) {
                let shortest = ilp::minimize(&s.rows, &cost, &x, &frame)?;
                x = shortest.x;
                let bound: Vec<_> = (0..count)
                    .filter(|&v| cost[v] != 0)
                    .map(|v| (v, -cost[v]))
                    .collect();
                s.row(&bound, -shortest.value);
            }
        }

        if self.pinned(k) {
            x[moved] = (x[l] - input_low).abs();
            s.row(&[(moved, 1), (l, -1)], -input_low);
            s.row(&[(moved, 1), (l, 1)], input_low);
            let mut cost = vec![0i64; count];
            cost[moved] = 1;
            x = ilp::minimize(&s.rows, &cost, &x, &frame)?.x;
            // Two positions may be equally near: take the lower.
            s.row(&[(moved, -1)], -x[moved]);
            let mut cost = vec![0i64; count];
            cost[l] = 1;
            x = ilp::minimize(&s.rows, &cost, &x, &frame)?.x;
        }
        let anchor = x[l];
        s.fix(l, anchor);

        // Rows of net variables hold them only when the length is bounded.
        let free: Vec<Row> = s.rows[..geometry]
            .iter()
            .cloned()
            .chain(s.rows[s.rows.len() - 2..].iter().cloned())
            .collect();
        let mut slack = Vec::with_capacity(n);
        let mut least = Vec::with_capacity(n);
        for i in 0..n {
            let mut cost = vec![0i64; count];
            cost[first + i] = 1;
            let low = ilp::minimize(&free, &cost, &x, &frame)?.value;
            cost[first + i] = -1;
            let high = -ilp::minimize(&free, &cost, &x, &frame)?.value;
            slack.push(high - low);
            least.push(low);
        }
        // Ties: each block in problem order takes its least low edge.
        for (i, &floor) in least.iter().enumerate() {
            if x[first + i] != floor {
                let mut cost = vec![0i64; count];
                cost[first + i] = 1;
                x = ilp::minimize(&s.rows, &cost, &x, &frame)?.x;
            }
            let value = x[first + i];
            s.fix(first + i, value);
        }
        // Then each route coordinate in turn, likewise. An axis with a
        // block on it is settled by now.
        let mut settled = vec![false; count];
        settled[first..first + n].fill(true);
        settled[l] = true;
        for (p, &a) in across.iter().enumerate() {
            let axis = &self.problem.symmetry_axes[a];
            settled[p] = !axis.pairs.is_empty() || !axis.self_symmetric.is_empty();
        }
        for v in first + n..l {
            if !held_low(&s.rows, v, &x, &settled) {
                let mut cost = vec![0i64; count];
                cost[v] = 1;
                x = ilp::minimize(&s.rows, &cost, &x, &frame)?.x;
            }
            let value = x[v];
            s.fix(v, value);
            settled[v] = true;
        }

        Ok(Solved {
            low: x[first..first + n].to_vec(),
            axes: across.iter().copied().zip(x[..first].to_vec()).collect(),
            slack,
            certificate,
            free: free_nodes
                .iter()
                .copied()
                .zip(x[first + n..l].to_vec())
                .collect(),
        })
    }

    /// A pin's offset from its block's low edge on axis `k`.
    fn pin(&self, i: usize, name: &str, k: usize) -> i64 {
        let pin = self.resolved.shapes[i]
            .pins
            .iter()
            .find(|p| p.name == name)
            .expect("validated");
        let (x, y) = orient_point(pin.x, pin.y, self.resolved.placed[i].orientation);
        [x, y][k] - self.boxes[i].offset[k]
    }

    fn wirelength(&self, low: [&[i64]; 2]) -> Result<i64, CompactError> {
        let mut total = 0i128;
        for net in &self.problem.nets {
            for (k, low) in low.into_iter().enumerate() {
                let at = net.pins.iter().map(|pin| {
                    let i = self.resolved.blocks[pin.block.as_str()];
                    low[i] + self.pin(i, &pin.pin, k)
                });
                let (min, max) = at.fold((i64::MAX, i64::MIN), |e, v| (e.0.min(v), e.1.max(v)));
                total += i128::from(max - min);
            }
        }
        i64::try_from(total).map_err(|_| CompactError::Overflow)
    }
}

/// Whether a row that is tight at `x`, over `v` and settled variables only,
/// already keeps `v` from being less.
fn held_low(rows: &[Row], v: usize, x: &[i64], settled: &[bool]) -> bool {
    rows.iter().any(|row| {
        row.coeffs.iter().any(|&(u, c)| u == v && c > 0)
            && row.coeffs.iter().all(|&(u, _)| u == v || settled[u])
            && row
                .coeffs
                .iter()
                .map(|&(u, c)| i128::from(c) * i128::from(x[u]))
                .sum::<i128>()
                == i128::from(row.rhs)
    })
}

fn fraction(r: Rat) -> Fraction {
    Fraction {
        numerator: r.n,
        denominator: r.d,
    }
}

/// The proof the leaves of a minimisation of `R - L` make.
fn certificate(s: &System, extent: i64, leaves: &[Leaf]) -> Result<Certificate, Fail> {
    let mut cases = Vec::new();
    let mut truncated = leaves.len() > MAX_CASES;
    for leaf in leaves.iter().take(MAX_CASES) {
        let mut bound = Rat::int(0);
        let mut terms = Vec::new();
        let mut taken = vec![Rat::int(0); leaf.splits.len()];
        let mut term_count = 0;
        // `R - L` survives in the combination unless the case is empty.
        let mut high = Rat::int(0);
        for &(row, y) in &leaf.y {
            let (rhs, coeffs) = match s.rows.get(row) {
                Some(r) => {
                    term_count += 1;
                    if terms.len() < MAX_TERMS {
                        let mut t = s.terms[row].clone().expect("a constraint row");
                        t.coefficient = fraction(y);
                        terms.push(t);
                    }
                    (r.rhs, r.coeffs.clone())
                }
                None => {
                    let at = row - s.rows.len();
                    taken[at] = y;
                    let split = leaf.splits[at];
                    let sign = if split.at_most { -1 } else { 1 };
                    let low = (split.origin, -sign * split.weight);
                    (sign * split.value, vec![(split.variable, sign), low])
                }
            };
            bound = bound.add(y.mul(Rat::int(rhs.into()))?)?;
            for (v, c) in coeffs {
                if s.variables[v] == Variable::High {
                    high = high.add(y.mul(Rat::int(c.into()))?)?;
                }
            }
        }
        truncated |= term_count > MAX_TERMS;
        cases.push(Case {
            splits: leaf
                .splits
                .iter()
                .zip(taken)
                .map(|(split, y)| CaseSplit {
                    variable: s.variables[split.variable].clone(),
                    sense: if split.at_most {
                        Sense::AtMost
                    } else {
                        Sense::AtLeast
                    },
                    value: split.value,
                    coefficient: fraction(y),
                })
                .collect(),
            proves: if high.is_zero() {
                Proves::Empty
            } else {
                Proves::Extent
            },
            bound: fraction(bound),
            term_count: term_count as u64,
            terms,
        });
    }
    Ok(Certificate {
        extent,
        case_count: leaves.len() as u64,
        truncated,
        cases,
    })
}

fn within_limits(problem: &Problem) -> Result<(), InputError> {
    let fail = |path: &str, message: String| {
        Err(InputError::new(Document::Problem, path.to_owned(), message))
    };
    if problem.blocks.len() > MAX_COMPACT_BLOCKS {
        return fail("blocks", format!("compact takes {MAX_COMPACT_BLOCKS}"));
    }
    if problem.nets.len() > MAX_COMPACT_NETS {
        return fail("nets", format!("compact takes {MAX_COMPACT_NETS}"));
    }
    if problem.nets.iter().map(|n| n.pins.len()).sum::<usize>() > MAX_COMPACT_PINS {
        return fail(
            "nets",
            format!("compact takes {MAX_COMPACT_PINS} pins on nets"),
        );
    }
    Ok(())
}

fn reduction(before: Rect, after: Rect) -> Result<Fraction, CompactError> {
    let area = |r: Rect| i128::from(r.x1 - r.x0) * i128::from(r.y1 - r.y0);
    let (before, after) = (area(before), area(after));
    if before == 0 {
        return Ok(fraction(Rat::int(0)));
    }
    // `div` returns lowest terms.
    Ok(fraction(Rat::int(before - after).div(Rat::int(before))?))
}

/// Shrinks the bounding box of a legal placement to the least width and
/// height its topology allows, then shortens its nets within that box.
///
/// Orientations, variants and the side of every other block and keep-out
/// that each block is on are kept, as is every enclosure of a guard ring.
/// The result satisfies [`check`].
pub fn compact(
    problem: &Problem,
    plan: &LayoutPlan,
    placement: &Placement,
) -> Result<Report, CompactError> {
    judge(problem, plan, placement)?;
    run(problem, plan, placement, None)
}

/// As [`compact`], stretching the routes of the placement with it. Wires and
/// vias count toward the box and hold it open where they must.
///
/// The routes must pass [`check_routes`]. The report's `routes` holds either
/// routes that pass it for the returned placement, or says that they must be
/// redrawn, and then the rest of the report is that of [`compact`]. A wire
/// keeps one side of each solid stretch of a guard ring's walls, so it may
/// stay in the cavity or pass through an opening.
pub fn compact_routes(
    problem: &Problem,
    plan: &LayoutPlan,
    placement: &Placement,
    routes: &Routes,
) -> Result<Report, CompactError> {
    judge(problem, plan, placement)?;
    // Counted first: the route check expands every via row.
    let shapes: usize = routes
        .nets
        .iter()
        .map(|r| r.segments.len() + r.vias.len())
        .sum();
    if shapes > MAX_COMPACT_ROUTE_SHAPES {
        return Err(CompactError::Input(InputError::new(
            Document::Routes,
            "nets",
            format!("compact takes {MAX_COMPACT_ROUTE_SHAPES} segments and vias"),
        )));
    }
    let judged = check_routes(problem, plan, placement, routes)?;
    if !judged.satisfied {
        return Err(CompactError::RouteViolations(Box::new(judged)));
    }
    run(problem, plan, placement, Some(routes))
}

fn judge(problem: &Problem, plan: &LayoutPlan, placement: &Placement) -> Result<(), CompactError> {
    let judged = check(problem, plan, placement)?;
    if !judged.satisfied {
        return Err(CompactError::Violations(Box::new(judged)));
    }
    Ok(within_limits(problem)?)
}

/// Compacts documents already judged.
fn run(
    problem: &Problem,
    plan: &LayoutPlan,
    placement: &Placement,
    routes: Option<&Routes>,
) -> Result<Report, CompactError> {
    let resolved = resolve(problem, plan, placement)?;
    let boxes = resolved
        .shapes
        .iter()
        .zip(&resolved.placed)
        .map(|(shape, at)| {
            let r = orient(*shape.bbox, at.orientation);
            Boxed {
                low: [r.x0 + at.x, r.y0 + at.y],
                size: [r.x1 - r.x0, r.y1 - r.y0],
                offset: [r.x0, r.y0],
            }
        })
        .collect::<Vec<_>>();
    let wires = match routes.map(|r| Wires::new(problem, &resolved, &boxes, r)) {
        Some(Ok(wires)) => Some(wires),
        Some(Err(reason)) => return redraw(problem, plan, placement, reason),
        None => None,
    };
    let rings = Rings::new(problem, plan, &resolved);
    let model = Model {
        problem,
        resolved,
        boxes,
        rings,
        wires,
    };
    let solved = [model.solve(0)?, model.solve(1)?];

    let blocks: Vec<PlacedBlock> = model
        .resolved
        .placed
        .iter()
        .enumerate()
        .map(|(i, at)| PlacedBlock {
            x: solved[0].low[i] - model.boxes[i].offset[0],
            y: solved[1].low[i] - model.boxes[i].offset[1],
            ..(*at).clone()
        })
        .collect();
    let mut axes = model.resolved.axes.clone();
    for &(a, t) in solved.iter().flat_map(|s| &s.axes) {
        axes[a] = t;
    }
    let output = Placement {
        schema: placement.schema.clone(),
        dbu_nm: placement.dbu_nm,
        blocks,
        axes: problem
            .symmetry_axes
            .iter()
            .zip(axes)
            .map(|(a, twice_position)| AxisPosition {
                id: a.id.clone(),
                twice_position,
            })
            .collect(),
    };
    // The rows state every constraint, so anything else is a defect here.
    assert!(
        check(problem, plan, &output).is_ok_and(|r| r.satisfied),
        "compaction broke a constraint"
    );

    // The routes at the solved positions, when there are any.
    let drawn = model.wires.as_ref().zip(routes).map(|(w, input)| {
        let value = |base: Base, k: usize| match base {
            Base::Block(b) => solved[k].low[b],
            Base::Free(n) => solved[k].free[&n],
            Base::Fixed => 0,
        };
        (w, input, w.redraw(input, &value))
    });
    if let Some((_, _, out)) = &drawn {
        let sound = check_routes(problem, plan, &output, out).is_ok_and(|r| r.satisfied);
        if !sound {
            return redraw(problem, plan, placement, RedrawReason::CheckFailed);
        }
    }

    let bbox = |low: [&[i64]; 2], wires: [Option<(i64, i64)>; 2]| {
        let end = |k: usize| {
            let min = low[k].iter().copied().min().unwrap_or(0);
            let max = low[k]
                .iter()
                .zip(&model.boxes)
                .map(|(&p, b)| p + b.size[k])
                .max();
            let max = max.unwrap_or(0);
            wires[k].map_or((min, max), |w| (min.min(w.0), max.max(w.1)))
        };
        let (x, y) = (end(0), end(1));
        Rect {
            x0: x.0,
            y0: y.0,
            x1: x.1,
            y1: y.1,
        }
    };
    let input: [Vec<i64>; 2] = [0, 1].map(|k| model.boxes.iter().map(|b| b.low[k]).collect());
    let before = [input[0].as_slice(), input[1].as_slice()];
    let after = [solved[0].low.as_slice(), solved[1].low.as_slice()];
    let wired = |low: [&[i64]; 2], free: &dyn Fn(&Wires, usize, usize) -> i64| {
        [0, 1].map(|k| {
            let w = model.wires.as_ref()?;
            w.hull(k, &|b| low[k][b], &|n| free(w, n, k))
        })
    };
    let bbox_before = bbox(before, wired(before, &|w, n, k| w.value(n, k)));
    let bbox_after = bbox(after, wired(after, &|_, n, k| solved[k].free[&n]));
    let routes = drawn.map(|(_, input, out)| compacted(problem, placement, &output, input, out));
    let slack: Vec<Slack> = (0..model.boxes.len())
        .take(MAX_SLACK_ENTRIES)
        .map(|i| Slack {
            id: model.id(i).to_owned(),
            x: solved[0].slack[i],
            y: solved[1].slack[i],
        })
        .collect();
    let wirelength_before = model.wirelength(before)?;
    let wirelength_after = model.wirelength(after)?;
    let [width, height] = solved.map(|s| s.certificate);

    Ok(Report {
        schema: COMPACT_SCHEMA,
        placement: output,
        bbox_before,
        bbox_after,
        area_reduction_fraction: reduction(bbox_before, bbox_after)?,
        wirelength_before,
        wirelength_after,
        width,
        height,
        max_cases: MAX_CASES,
        max_terms: MAX_TERMS,
        slack_count: model.boxes.len() as u64,
        max_slack_entries: MAX_SLACK_ENTRIES,
        slack,
        routes,
    })
}

/// The blocks alone, with a report that the routes must be redrawn.
fn redraw(
    problem: &Problem,
    plan: &LayoutPlan,
    placement: &Placement,
    reason: RedrawReason,
) -> Result<Report, CompactError> {
    let mut report = run(problem, plan, placement, None)?;
    report.routes = Some(RouteCompaction::Redraw { reason });
    Ok(report)
}

fn compacted(
    problem: &Problem,
    input: &Placement,
    output: &Placement,
    before: &Routes,
    after: Routes,
) -> RouteCompaction {
    let routing = problem.routing.as_ref().expect("the routes were checked");
    let lengths = |routes: &Routes, i: usize| -> Vec<Length> {
        routing
            .layers
            .iter()
            .map(|layer| Length {
                layer: layer.id.clone(),
                length: routes.nets[i]
                    .segments
                    .iter()
                    .filter(|s| s.layer == layer.id)
                    .map(|s| (s.x1 - s.x0) + (s.y1 - s.y0))
                    .sum(),
            })
            .collect()
    };
    let nets: Vec<RouteNet> = (0..before.nets.len())
        .map(|i| RouteNet {
            name: before.nets[i].name.clone(),
            length_before: lengths(before, i),
            length_after: lengths(&after, i),
        })
        .collect();
    let mirrored = |routes: &Routes, placement: &Placement, a: usize, b: usize, id: &str| {
        let axis = problem.symmetry_axes.iter().find(|x| x.id == id);
        let at = placement.axes.iter().find(|x| x.id == id);
        axis.zip(at).is_some_and(|(axis, at)| {
            let (a, b) = (&routes.nets[a], &routes.nets[b]);
            mirror_match(routing, a, b, axis.axis, at.twice_position).is_some()
        })
    };
    let pairs: Vec<RoutePair> = routing
        .pairs
        .iter()
        .filter_map(|pair| {
            let route = |n: &str| before.nets.iter().position(|r| r.name == n);
            let (a, b) = (route(&pair.a)?, route(&pair.b)?);
            Some(RoutePair {
                a: pair.a.clone(),
                b: pair.b.clone(),
                axis: pair.axis.clone(),
                mirrored_before: mirrored(before, input, a, b, &pair.axis),
                mirrored_after: mirrored(&after, output, a, b, &pair.axis),
            })
        })
        .collect();
    RouteCompaction::Compacted {
        net_count: nets.len() as u64,
        max_nets: MAX_COMPACT_NETS,
        nets,
        pair_count: pairs.len() as u64,
        max_pairs: MAX_COMPACT_NETS / 2,
        pairs,
        routes: after,
    }
}
