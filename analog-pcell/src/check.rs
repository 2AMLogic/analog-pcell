//! The checker. It shares no code with any placer, so that it can judge one.

use serde::Serialize;

use crate::error::InputError;
use crate::model::{Axis, Edge, LayoutPlan, Orientation, PlacedBlock, Placement, Problem, Rect};
use crate::validate::{resolve, Resolved};

/// Schema identifier of the report.
pub const REPORT_SCHEMA: &str = "analog-pcell.check/1";
/// Most violations a report lists; `violation_count` still counts all of them.
pub const MAX_VIOLATIONS: usize = 100;

/// The kind of constraint that is broken.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// Two blocks share area.
    Overlap,
    /// Two blocks are closer than their minimum spacing.
    Spacing,
    /// A pair or self-symmetric block is off its axis.
    Symmetry,
    /// Two members of a proximity group are too far apart.
    Proximity,
    /// A block is off its alignment line.
    Alignment,
    /// A block covers part of a keep-out.
    KeepOut,
    /// A block lies partly outside the outline.
    Outline,
    /// A ring's member lies outside the rectangle the ring lets it occupy,
    /// a block outside the ring shares area with the ring's outer rectangle,
    /// or a symmetry axis of the ring's members lies outside its cavity.
    Enclosure,
}

/// What `measured` and `required` are. Lengths are in database units.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Quantity {
    /// Shared area, in square database units.
    OverlapArea,
    /// Gap between two bounding boxes.
    Gap,
    /// Sum of the doubled centres of a pair, across the axis.
    TwiceCenterSum,
    /// Difference `b - a` of the doubled centres of a pair, along the axis.
    TwiceCenterOffset,
    /// Difference `b - a` of the widths of a pair.
    WidthDifference,
    /// Difference `b - a` of the heights of a pair.
    HeightDifference,
    /// Orientation of the second block of a pair.
    Orientation,
    /// Doubled centre of a self-symmetric block, across the axis.
    TwiceCenter,
    /// The `variant_id` the second block of a pair selects, which must be the first's.
    Variant,
    /// Coordinate of an aligned edge.
    EdgePosition,
    /// Doubled coordinate of an aligned centre.
    TwiceCenterPosition,
    /// Area of a block outside the outline, or of a ring's member outside
    /// the rectangle the ring lets it occupy, in square database units.
    OutsideArea,
    /// Doubled coordinate of a symmetry axis, against the cavity it must lie in.
    TwiceAxisPosition,
}

/// How `measured` must relate to `required`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Relation {
    /// Must be equal.
    Equal,
    /// Must not be smaller.
    AtLeast,
    /// Must not be larger.
    AtMost,
}

/// A measured or required value.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum Value {
    /// A length, area or coordinate.
    Integer(i64),
    /// An orientation.
    Orientation(Orientation),
    /// A `variant_id`.
    Variant(String),
}

/// One broken constraint.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Violation {
    /// What kind of constraint.
    pub kind: Kind,
    /// Its id: the ring's for `enclosure`. Absent for overlap, spacing and
    /// outline.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub constraint: Option<String>,
    /// The blocks involved.
    pub blocks: Vec<String>,
    /// What was measured.
    pub quantity: Quantity,
    /// The value found.
    pub measured: Value,
    /// How it must relate to `required`.
    pub relation: Relation,
    /// The value the constraint asks for.
    pub required: Value,
}

/// The verdict on one placement.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Report {
    /// [`REPORT_SCHEMA`].
    pub schema: &'static str,
    /// True when no checked constraint is broken.
    pub satisfied: bool,
    /// Number of violations found, including those not listed.
    pub violation_count: u64,
    /// Listing limit, [`MAX_VIOLATIONS`].
    pub max_violations: usize,
    /// The first violations, grouped by kind, then in document order.
    pub violations: Vec<Violation>,
    /// Intent present in the layout plan that was not checked.
    pub unchecked: Vec<&'static str>,
}

#[derive(Default)]
struct Found {
    count: u64,
    kinds: Vec<Kind>,
    listed: Vec<Violation>,
}

impl Found {
    #[allow(clippy::too_many_arguments)]
    fn add(
        &mut self,
        kind: Kind,
        constraint: Option<&str>,
        blocks: &[&str],
        quantity: Quantity,
        measured: Value,
        relation: Relation,
        required: Value,
    ) {
        self.count += 1;
        // Each kind is checked in one pass, including after the detail limit.
        if self.kinds.last() != Some(&kind) {
            self.kinds.push(kind);
        }
        if self.listed.len() < MAX_VIOLATIONS {
            self.listed.push(Violation {
                kind,
                constraint: constraint.map(str::to_owned),
                blocks: blocks.iter().map(|&b| b.to_owned()).collect(),
                quantity,
                measured,
                relation,
                required,
            });
        }
    }

    /// Records a violation unless two integers are equal.
    fn equal(
        &mut self,
        kind: Kind,
        constraint: &str,
        blocks: &[&str],
        quantity: Quantity,
        measured: i64,
        required: i64,
    ) {
        if measured != required {
            self.add(
                kind,
                Some(constraint),
                blocks,
                quantity,
                Value::Integer(measured),
                Relation::Equal,
                Value::Integer(required),
            );
        }
    }
}

/// `(negates x, negates y)`.
fn flips(o: Orientation) -> (bool, bool) {
    match o {
        Orientation::None => (false, false),
        Orientation::MirrorX => (true, false),
        Orientation::MirrorY => (false, true),
        Orientation::Rotate180 => (true, true),
    }
}

/// The orientation of the mirror image, across `axis`, of a block at `o`.
fn mirrored(o: Orientation, axis: Axis) -> Orientation {
    let (x, y) = flips(o);
    let (x, y) = match axis {
        Axis::Vertical => (!x, y),
        Axis::Horizontal => (x, !y),
    };
    match (x, y) {
        (false, false) => Orientation::None,
        (true, false) => Orientation::MirrorX,
        (false, true) => Orientation::MirrorY,
        (true, true) => Orientation::Rotate180,
    }
}

/// Orients about the local origin, then translates.
fn place(local: Rect, at: &PlacedBlock) -> Rect {
    let (flip_x, flip_y) = flips(at.orientation);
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

fn overlap_area(a: Rect, b: Rect) -> i64 {
    let w = a.x1.min(b.x1) - a.x0.max(b.x0);
    let h = a.y1.min(b.y1) - a.y0.max(b.y0);
    w.max(0) * h.max(0)
}

/// Larger of the horizontal and vertical separations; 0 when touching.
///
/// Never larger than the Euclidean distance, so a spacing that passes here also
/// passes a Euclidean rule.
fn gap(a: Rect, b: Rect) -> i64 {
    let dx = (b.x0 - a.x1).max(a.x0 - b.x1);
    let dy = (b.y0 - a.y1).max(a.y0 - b.y1);
    dx.max(dy).max(0)
}

/// Judges a placement against every constraint of the problem.
///
/// A block with variants is judged by the shape of the variant its entry
/// selects, and a pair must select the same variant twice. A ring is judged
/// by its frame: each block its plan entry encloses must lie inside the
/// cavity, `clearance` from the inner face of the walls, and no other block
/// may share area with the ring's outer rectangle. Returns an error, not a
/// report, when the documents are inconsistent.
pub fn check(
    problem: &Problem,
    plan: &LayoutPlan,
    placement: &Placement,
) -> Result<Report, InputError> {
    let resolved = resolve(problem, plan, placement)?;
    Ok(check_with_kinds(problem, plan, &resolved).0)
}

/// Also returns every broken kind in checker order for the placer's summary.
pub(crate) fn check_with_kinds(
    problem: &Problem,
    plan: &LayoutPlan,
    resolved: &Resolved<'_>,
) -> (Report, Vec<Kind>) {
    let rects: Vec<Rect> = resolved
        .shapes
        .iter()
        .zip(&resolved.placed)
        .map(|(shape, at)| place(*shape.bbox, at))
        .collect();

    let frames = frames(problem, plan, resolved, &rects);

    let mut found = Found::default();
    pairwise(problem, resolved, &rects, &frames, &mut found);
    symmetry(problem, resolved, &rects, &mut found);
    proximity(problem, resolved, &rects, &mut found);
    alignment(problem, resolved, &rects, &mut found);
    keep_outs(problem, &rects, &frames, &mut found);
    outline(problem, &rects, &mut found);
    enclosure(problem, resolved, &rects, &frames, &mut found);

    let mut unchecked = Vec::new();
    if !plan.rows.is_empty() {
        unchecked.push("layout_plan.rows");
    }
    if !plan.abutment.is_empty() {
        unchecked.push("layout_plan.abutment");
    }
    if plan.device_groups.iter().any(|g| g.orientation.is_some()) {
        unchecked.push("layout_plan.device_groups.orientation");
    }

    let report = Report {
        schema: REPORT_SCHEMA,
        satisfied: found.count == 0,
        violation_count: found.count,
        max_violations: MAX_VIOLATIONS,
        violations: found.listed,
        unchecked,
    };
    (report, found.kinds)
}

/// The placed frame of one ring.
struct Frame<'a> {
    /// The block that draws the ring.
    block: usize,
    /// Its id.
    id: &'a str,
    /// The placed outer rectangle: all of it belongs to the ring and its members.
    outer: Rect,
    /// The cavity the walls leave.
    cavity: Rect,
    /// The cavity less the clearance: where every member must lie.
    inner: Rect,
    /// The enclosed blocks, in the plan's `encloses` order.
    members: Vec<usize>,
}

/// The frames of the plan's rings, placed as their blocks are, and which
/// ring each block lies in.
struct Frames<'a> {
    /// In plan order.
    rings: Vec<Frame<'a>>,
    /// The enclosure a block belongs to, as an index into `rings`: a member
    /// is in its ring's, a ring in its own, and a block outside every ring in none.
    home: Vec<Option<usize>>,
}

impl Frames<'_> {
    /// Whether `ring` is a ring and `other` a block it encloses.
    fn encloses(&self, ring: usize, other: usize) -> bool {
        self.home[ring].is_some() && self.home[ring] == self.home[other] && {
            self.rings[self.home[ring].expect("some, checked above")].block == ring
        }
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

fn area(r: Rect) -> i64 {
    (r.x1 - r.x0) * (r.y1 - r.y0)
}

fn frames<'a>(
    problem: &'a Problem,
    plan: &LayoutPlan,
    resolved: &Resolved<'_>,
    rects: &[Rect],
) -> Frames<'a> {
    let mut frames = Frames {
        rings: Vec::new(),
        home: vec![None; problem.blocks.len()],
    };
    for e in crate::validate::enclosures(plan, &resolved.blocks) {
        let block = &problem.blocks[e.ring];
        let ring = block
            .ring
            .as_ref()
            .expect("validated: a ring has its frame");
        let outer = rects[e.ring];
        let k = frames.rings.len();
        frames.rings.push(Frame {
            block: e.ring,
            id: block.id.as_str(),
            outer,
            cavity: inset(outer, ring.wall),
            inner: inset(outer, ring.wall + ring.clearance),
            members: e.members.clone(),
        });
        frames.home[e.ring] = Some(k);
        for m in &e.members {
            frames.home[*m] = Some(k);
        }
    }
    frames
}

/// Overlap for every pair, then spacing for every pair. The two are separate
/// constraints: an overlapping pair breaks both if it has a positive minimum.
/// A ring and the block it encloses are not a pair: the enclosure pass judges
/// them by the frame.
fn pairwise(
    problem: &Problem,
    resolved: &Resolved<'_>,
    rects: &[Rect],
    frames: &Frames<'_>,
    found: &mut Found,
) {
    let overrides: std::collections::BTreeMap<(usize, usize), i64> = problem
        .spacings
        .iter()
        .map(|s| {
            let a = resolved.blocks[s.a.as_str()];
            let b = resolved.blocks[s.b.as_str()];
            ((a.min(b), a.max(b)), s.min)
        })
        .collect();
    let id = |i: usize| problem.blocks[i].id.as_str();
    // A ring's outer rectangle holds its members on purpose.
    let pairs = || {
        (0..rects.len())
            .flat_map(|i| (i + 1..rects.len()).map(move |j| (i, j)))
            .filter(|&(i, j)| !(frames.encloses(i, j) || frames.encloses(j, i)))
    };

    for (i, j) in pairs() {
        let area = overlap_area(rects[i], rects[j]);
        if area > 0 {
            found.add(
                Kind::Overlap,
                None,
                &[id(i), id(j)],
                Quantity::OverlapArea,
                Value::Integer(area),
                Relation::Equal,
                Value::Integer(0),
            );
        }
    }
    for (i, j) in pairs() {
        let min = *overrides.get(&(i, j)).unwrap_or(&problem.min_spacing);
        let measured = gap(rects[i], rects[j]);
        if measured < min {
            found.add(
                Kind::Spacing,
                None,
                &[id(i), id(j)],
                Quantity::Gap,
                Value::Integer(measured),
                Relation::AtLeast,
                Value::Integer(min),
            );
        }
    }
}

fn symmetry(problem: &Problem, resolved: &Resolved<'_>, rects: &[Rect], found: &mut Found) {
    for (axis, &twice_position) in problem.symmetry_axes.iter().zip(&resolved.axes) {
        // Extents as (across the axis, along the axis).
        let split = |r: Rect| match axis.axis {
            Axis::Vertical => ((r.x0, r.x1), (r.y0, r.y1)),
            Axis::Horizontal => ((r.y0, r.y1), (r.x0, r.x1)),
        };
        for pair in &axis.pairs {
            let i = resolved.blocks[pair.a.as_str()];
            let j = resolved.blocks[pair.b.as_str()];
            let blocks = [pair.a.as_str(), pair.b.as_str()];
            // Validation makes both rigid or both of variants: the pair selects one shape.
            if let (Some(a_id), Some(b_id)) = (
                &resolved.placed[i].variant_id,
                &resolved.placed[j].variant_id,
            ) {
                if a_id != b_id {
                    found.add(
                        Kind::Symmetry,
                        Some(&axis.id),
                        &blocks,
                        Quantity::Variant,
                        Value::Variant(b_id.clone()),
                        Relation::Equal,
                        Value::Variant(a_id.clone()),
                    );
                }
            }
            let (a_across, a_along) = split(rects[i]);
            let (b_across, b_along) = split(rects[j]);
            let size = |r: Rect| (r.x1 - r.x0, r.y1 - r.y0);
            let ((a_w, a_h), (b_w, b_h)) = (size(rects[i]), size(rects[j]));
            for (quantity, measured, required) in [
                (
                    Quantity::TwiceCenterSum,
                    a_across.0 + a_across.1 + b_across.0 + b_across.1,
                    2 * twice_position,
                ),
                (
                    Quantity::TwiceCenterOffset,
                    (b_along.0 + b_along.1) - (a_along.0 + a_along.1),
                    0,
                ),
                (Quantity::WidthDifference, b_w - a_w, 0),
                (Quantity::HeightDifference, b_h - a_h, 0),
            ] {
                found.equal(
                    Kind::Symmetry,
                    &axis.id,
                    &blocks,
                    quantity,
                    measured,
                    required,
                );
            }
            let expected = mirrored(resolved.placed[i].orientation, axis.axis);
            let actual = resolved.placed[j].orientation;
            if actual != expected {
                found.add(
                    Kind::Symmetry,
                    Some(&axis.id),
                    &blocks,
                    Quantity::Orientation,
                    Value::Orientation(actual),
                    Relation::Equal,
                    Value::Orientation(expected),
                );
            }
        }
        for id in &axis.self_symmetric {
            let (across, _) = split(rects[resolved.blocks[id.as_str()]]);
            found.equal(
                Kind::Symmetry,
                &axis.id,
                &[id],
                Quantity::TwiceCenter,
                across.0 + across.1,
                twice_position,
            );
        }
    }
}

fn proximity(problem: &Problem, resolved: &Resolved<'_>, rects: &[Rect], found: &mut Found) {
    for group in &problem.proximity_groups {
        for (n, a) in group.blocks.iter().enumerate() {
            for b in &group.blocks[n + 1..] {
                let measured = gap(
                    rects[resolved.blocks[a.as_str()]],
                    rects[resolved.blocks[b.as_str()]],
                );
                if measured > group.max_gap {
                    found.add(
                        Kind::Proximity,
                        Some(&group.id),
                        &[a, b],
                        Quantity::Gap,
                        Value::Integer(measured),
                        Relation::AtMost,
                        Value::Integer(group.max_gap),
                    );
                }
            }
        }
    }
}

fn alignment(problem: &Problem, resolved: &Resolved<'_>, rects: &[Rect], found: &mut Found) {
    for alignment in &problem.alignments {
        let line = |id: &str| {
            let r = rects[resolved.blocks[id]];
            match alignment.edge {
                Edge::Left => r.x0,
                Edge::Right => r.x1,
                Edge::Bottom => r.y0,
                Edge::Top => r.y1,
                Edge::CenterX => r.x0 + r.x1,
                Edge::CenterY => r.y0 + r.y1,
            }
        };
        let quantity = match alignment.edge {
            Edge::CenterX | Edge::CenterY => Quantity::TwiceCenterPosition,
            _ => Quantity::EdgePosition,
        };
        // Validation guarantees at least two members.
        let reference = &alignment.blocks[0];
        for other in &alignment.blocks[1..] {
            found.equal(
                Kind::Alignment,
                &alignment.id,
                &[reference, other],
                quantity,
                line(other),
                line(reference),
            );
        }
    }
}

/// A ring is judged by its walls: a keep-out inside its cavity touches no
/// material, and the members are judged on their own.
fn keep_outs(problem: &Problem, rects: &[Rect], frames: &Frames<'_>, found: &mut Found) {
    for keep_out in &problem.keep_outs {
        for (b, &rect) in rects.iter().enumerate() {
            let mut shared = overlap_area(rect, keep_out.rect);
            if let Some(k) = frames.home[b].filter(|&k| frames.rings[k].block == b) {
                shared -= overlap_area(frames.rings[k].cavity, keep_out.rect);
            }
            if shared > 0 {
                found.add(
                    Kind::KeepOut,
                    Some(&keep_out.id),
                    &[problem.blocks[b].id.as_str()],
                    Quantity::OverlapArea,
                    Value::Integer(shared),
                    Relation::Equal,
                    Value::Integer(0),
                );
            }
        }
    }
}

fn outline(problem: &Problem, rects: &[Rect], found: &mut Found) {
    let Some(outline) = &problem.outline else {
        return;
    };
    for (block, &rect) in problem.blocks.iter().zip(rects) {
        let outside = area(rect) - overlap_area(rect, *outline);
        if outside > 0 {
            found.add(
                Kind::Outline,
                None,
                &[&block.id],
                Quantity::OutsideArea,
                Value::Integer(outside),
                Relation::Equal,
                Value::Integer(0),
            );
        }
    }
}

/// Every ring, in plan order: its members in `encloses` order, then the other
/// blocks in problem order, then each symmetry axis of its members.
fn enclosure(
    problem: &Problem,
    resolved: &Resolved<'_>,
    rects: &[Rect],
    frames: &Frames<'_>,
    found: &mut Found,
) {
    for (k, frame) in frames.rings.iter().enumerate() {
        let in_ring = |b: usize| frames.home[b] == Some(k);
        for &m in &frame.members {
            let outside = area(rects[m]) - overlap_area(rects[m], frame.inner);
            if outside > 0 {
                found.add(
                    Kind::Enclosure,
                    Some(frame.id),
                    &[problem.blocks[m].id.as_str()],
                    Quantity::OutsideArea,
                    Value::Integer(outside),
                    Relation::Equal,
                    Value::Integer(0),
                );
            }
        }
        for (b, block) in problem.blocks.iter().enumerate() {
            if in_ring(b) {
                continue;
            }
            let shared = overlap_area(rects[b], frame.outer);
            if shared > 0 {
                found.add(
                    Kind::Enclosure,
                    Some(frame.id),
                    &[block.id.as_str()],
                    Quantity::OverlapArea,
                    Value::Integer(shared),
                    Relation::Equal,
                    Value::Integer(0),
                );
            } else if gap(rects[b], frame.outer) == 0 {
                // Edge or corner contact reaches the reserved region too.
                found.add(
                    Kind::Enclosure,
                    Some(frame.id),
                    &[block.id.as_str()],
                    Quantity::Gap,
                    Value::Integer(0),
                    Relation::AtLeast,
                    Value::Integer(1),
                );
            }
        }
        for (axis, &twice) in problem.symmetry_axes.iter().zip(&resolved.axes) {
            let first = match axis.pairs.first() {
                Some(pair) => pair.a.as_str(),
                None => axis.self_symmetric[0].as_str(),
            };
            if frames.home[resolved.blocks[first]] != Some(k) {
                continue;
            }
            // Validation puts every member of the axis in this ring.
            let (low, high) = match axis.axis {
                Axis::Vertical => (2 * frame.cavity.x0, 2 * frame.cavity.x1),
                Axis::Horizontal => (2 * frame.cavity.y0, 2 * frame.cavity.y1),
            };
            if (low..=high).contains(&twice) {
                continue;
            }
            let (relation, bound) = if twice < low {
                (Relation::AtLeast, low)
            } else {
                (Relation::AtMost, high)
            };
            let blocks: Vec<&str> = axis
                .pairs
                .iter()
                .flat_map(|p| [p.a.as_str(), p.b.as_str()])
                .chain(axis.self_symmetric.iter().map(String::as_str))
                .collect();
            found.add(
                Kind::Enclosure,
                Some(frame.id),
                &blocks,
                Quantity::TwiceAxisPosition,
                Value::Integer(twice),
                relation,
                Value::Integer(bound),
            );
        }
    }
}
