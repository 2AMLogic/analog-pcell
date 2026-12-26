//! Symmetry-aware placement by simulated annealing over sequence pairs.
//!
//! A floorplan is a sequence pair: H. Murata, K. Fujiyoshi, S. Nakatake and
//! Y. Kajitani, "VLSI module placement based on rectangle-packing by the
//! sequence-pair", IEEE Transactions on CAD 15(12), 1996. Two orderings of
//! the items say which lies left of which and which below which; the packing
//! in `packing` puts every item at the end of its longest chain, so no two
//! items overlap and every gap is at least the required spacing, whatever
//! the orderings.
//!
//! The blocks of one symmetry axis form an island, after F. Balasa and
//! K. Lampaert, "Symmetry within the sequence-pair representation in the
//! context of placement for analog design", IEEE Transactions on CAD 19(7),
//! 2000, and the symmetry-island formulation of Lin, Chang and Lin (IEEE
//! Transactions on CAD, 2009). The island is one item of the floorplan. The
//! half of it on one side of the axis is a sequence pair of its own, packed
//! toward the axis in doubled units; the other half is the exact mirror. So
//! every pair is mirrored in integer database units and every self-symmetric
//! block is centred to the unit. The half's second sequence is derived from
//! its first so that nothing is ever nearer the axis than a self-symmetric
//! block: the code is symmetric-feasible by construction.
//!
//! Keep-outs, the outline, proximity and alignment are not structural. They
//! are a penalty the search minimises before area and wirelength, and the
//! checker decides at the end whether the best candidate may be returned.
//! Nothing here shares code with the checker, so that it can judge a result.
//!
//! Every number is an integer and the random sequence is generated in the
//! crate, so the same problem, seed and budget give the same report on every
//! platform.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use crate::error::InputError;
use crate::model::{
    Axis, AxisPosition, Edge, LayoutPlan, Orientation, PlacedBlock, Placement, Problem, Rect,
    SymmetryAxis, MAX_COORDINATE, PLACEMENT_SCHEMA,
};
use crate::validate;
use crate::{check, Kind, Report as CheckReport};

use random::{exp_neg, Rng};

mod packing;
mod random;

/// Schema identifier of the report.
pub const PLACE_SCHEMA: &str = "analog-pcell.place/1";
/// Temperature steps; each is three quarters of the one before.
const COOLING_STAGES: u64 = 50;
/// The search stops after this fraction of the budget without a new best.
const STALL_DIVISOR: u64 = 8;

const ORIENTATIONS: [Orientation; 4] = [
    Orientation::None,
    Orientation::MirrorX,
    Orientation::MirrorY,
    Orientation::Rotate180,
];

/// What the search is given.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    /// Seed of the random sequence.
    pub seed: u64,
    /// Most moves the search may make.
    pub moves: u64,
}

/// How the search ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// A placement the checker found satisfied.
    Placed,
    /// Proved that no placement satisfies the problem.
    Infeasible,
    /// The budget ran out before every constraint was met.
    Exhausted,
    /// The problem has a constraint the placer does not model.
    Unsupported,
}

/// Why no placement exists, or why the placer does not try.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Cause {
    /// No orientation of the block fits in the outline without covering a keep-out.
    NoLegalPosition {
        /// The block.
        block: String,
    },
    /// The blocks of the pair differ in width or height, so no placement mirrors one onto the other.
    PairSize {
        /// The symmetry axis.
        axis: String,
        /// One block.
        a: String,
        /// The other.
        b: String,
    },
    /// The self-symmetric blocks of the axis differ in the parity of their extent across it, so no axis position centres all of them.
    Parity {
        /// The symmetry axis.
        axis: String,
    },
    /// The block belongs to two symmetry axes, which the placer does not model.
    TwoAxes {
        /// The block.
        block: String,
        /// The axes, in document order.
        axes: Vec<String>,
    },
    /// The blocks are too large: their packed area could exceed a signed 64-bit integer, or no candidate the search found has every coordinate within [`MAX_COORDINATE`].
    CoordinateRange,
}

/// The result of a search.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Outcome {
    /// A placement the checker found satisfied.
    Placed {
        /// The placement.
        placement: Placement,
        /// Area of the bounding box of every block, in square database units.
        area: i64,
        /// Sum over nets of the half-perimeter of the bounding box of the net's pins.
        wirelength: i64,
        /// `area` less the area of the blocks.
        dead_space: i64,
        /// The checker's verdict on `placement`.
        check: CheckReport,
    },
    /// Proved that no placement satisfies the problem.
    Infeasible {
        /// The proof.
        cause: Cause,
    },
    /// The budget ran out before every constraint was met.
    Exhausted {
        /// Kinds of constraint the best candidate still broke.
        broken: Vec<Kind>,
    },
    /// The problem has a constraint the placer does not model.
    Unsupported {
        /// The constraint.
        cause: Cause,
    },
}

impl Outcome {
    /// How the search ended.
    pub fn status(&self) -> Status {
        match self {
            Outcome::Placed { .. } => Status::Placed,
            Outcome::Infeasible { .. } => Status::Infeasible,
            Outcome::Exhausted { .. } => Status::Exhausted,
            Outcome::Unsupported { .. } => Status::Unsupported,
        }
    }
}

/// The placer's report.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Report {
    /// [`PLACE_SCHEMA`].
    pub schema: &'static str,
    /// The seed the search was given.
    pub seed: u64,
    /// The move budget the search was given.
    pub moves: u64,
    /// Moves the search made, at most `moves`.
    pub moves_used: u64,
    /// What it found.
    pub outcome: Outcome,
}

/// Searches for a placement of every block that the checker finds satisfied.
///
/// Overlap, spacing and symmetry hold for every candidate by construction.
/// Infeasible is returned only when proved: a pair whose blocks differ in
/// size, self-symmetric blocks that cannot share an exact axis position, or,
/// given an outline, a block that no orientation fits into it clear of every
/// keep-out. Without an outline there is always room farther out, so keep-outs
/// then only raise the cost. A search that runs out of moves is `Exhausted`,
/// never `Infeasible`.
pub fn place(
    problem: &Problem,
    plan: &LayoutPlan,
    options: &Options,
) -> Result<Report, InputError> {
    let index = validate::problem_index(problem, plan)?;
    let model = Model::new(problem, &index);
    let report = |moves_used, outcome| Report {
        schema: PLACE_SCHEMA,
        seed: options.seed,
        moves: options.moves,
        moves_used,
        outcome,
    };
    if let Some(outcome) = model.prove() {
        return Ok(report(0, outcome));
    }

    let mut rng = Rng::new(options.seed);
    let mut current = model.initial_state();
    let mut current_eval = evaluate(&model, &current);
    let mut temperature = current_eval.objective.max(1);
    let mut best = current.clone();
    let mut best_cost = current_eval.cost;
    let stage = (options.moves / COOLING_STAGES).max(1);
    let stall = (options.moves / STALL_DIVISOR).max(1);
    let mut since_best = 0;
    let mut moves_used = 0;
    while moves_used < options.moves {
        if moves_used > 0 && moves_used % stage == 0 {
            temperature = (temperature * 3 / 4).max(1);
        }
        let movement = propose(&model, &mut current, &mut rng);
        let trial = evaluate(&model, &current);
        let delta = trial.cost - current_eval.cost;
        let accepted = delta <= 0 || (rng.next() >> 32) < exp_neg(delta, temperature);
        moves_used += 1;
        if accepted {
            let improved = trial.cost < best_cost;
            best_cost = best_cost.min(trial.cost);
            current_eval = trial;
            if improved {
                best = current.clone();
                since_best = 0;
                continue;
            }
        } else {
            undo(&mut current, movement);
        }
        since_best += 1;
        if since_best >= stall {
            break;
        }
    }

    let found = evaluate(&model, &best);
    if found.out_of_range {
        // Not a placement document, so the checker cannot be asked about it.
        let cause = Cause::CoordinateRange;
        return Ok(report(moves_used, Outcome::Unsupported { cause }));
    }
    let verdict = check(problem, plan, &found.placement)?;
    let outcome = if verdict.satisfied {
        Outcome::Placed {
            placement: found.placement,
            area: found.area,
            wirelength: found.wirelength,
            dead_space: found.dead_space,
            check: verdict,
        }
    } else {
        Outcome::Exhausted {
            broken: broken_kinds(&verdict),
        }
    };
    Ok(report(moves_used, outcome))
}

/// The kinds a report lists, once each, in its order.
fn broken_kinds(report: &CheckReport) -> Vec<Kind> {
    let mut kinds = Vec::new();
    for violation in &report.violations {
        if kinds.last() != Some(&violation.kind) {
            kinds.push(violation.kind);
        }
    }
    kinds
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Item {
    Block(usize),
    Island(usize),
}

/// One symmetry island: the blocks of one axis.
struct Island {
    axis: Axis,
    /// `(a, b)` of every pair; `b` is the mirror of `a`.
    pairs: Vec<(usize, usize)>,
    selfs: Vec<usize>,
    members: Vec<usize>,
    /// Extent of each half-item across the axis, doubled, and along it. The
    /// pair items come first, then the self-symmetric ones.
    sizes: Vec<(i64, i64)>,
    /// Least distance of each half-item from the axis, doubled.
    base: Vec<i64>,
    /// Spacing held between any two members that are not a pair.
    outer: i64,
}

/// The problem as the placer sees it.
struct Model<'a> {
    problem: &'a Problem,
    blocks: Vec<Rect>,
    spacings: BTreeMap<(usize, usize), i64>,
    min_spacing: i64,
    items: Vec<Item>,
    islands: Vec<Island>,
    outline: Option<Rect>,
    keep_outs: Vec<Rect>,
    proximity: Vec<(Vec<usize>, i64)>,
    alignments: Vec<(Edge, Vec<usize>)>,
    /// For each net, its pins as `(block, local x, local y)`.
    nets: Vec<Vec<(usize, i64, i64)>>,
    /// Weight of one unit of wirelength, in square database units.
    wire_weight: i128,
    /// Weight of one unit of penalty; larger than any area and wirelength.
    big: i128,
    /// Largest nudge of the whole placement, in database units.
    nudge: i64,
}

/// The search's state: the sequence pairs and a translation of the whole.
#[derive(Clone, Debug, PartialEq, Eq)]
struct State {
    x: Vec<usize>,
    y: Vec<usize>,
    /// For each island, its sequence across the axis and the rank of each
    /// pair item along it.
    halves: Vec<(Vec<usize>, Vec<usize>)>,
    shift: (i64, i64),
}

struct Evaluation {
    cost: i128,
    objective: i128,
    placement: Placement,
    area: i64,
    wirelength: i64,
    dead_space: i64,
    /// Some coordinate of `placement` is beyond what a document may hold.
    out_of_range: bool,
}

#[derive(Clone, Copy)]
enum Movement {
    Top(usize, usize, bool),
    Island(usize, usize, usize, bool),
    Nudge(i64, i64),
    /// A move with nothing to change.
    Stay,
}

fn width(r: Rect) -> i64 {
    r.x1 - r.x0
}

fn height(r: Rect) -> i64 {
    r.y1 - r.y0
}

fn extent(r: Rect, axis: Axis) -> i64 {
    match axis {
        Axis::Vertical => width(r),
        Axis::Horizontal => height(r),
    }
}

fn area_of(r: Rect) -> i64 {
    width(r) * height(r)
}

/// The smallest value at least `bound` with the parity of `parity` (0 or 1).
fn at_parity(bound: i64, parity: i64) -> i64 {
    if (bound + parity) % 2 == 0 {
        bound
    } else {
        bound + 1
    }
}

/// Orients about the local origin.
fn orient(local: Rect, o: Orientation) -> Rect {
    let (a, b) = (
        orient_point(local.x0, local.y0, o),
        orient_point(local.x1, local.y1, o),
    );
    Rect {
        x0: a.0.min(b.0),
        y0: a.1.min(b.1),
        x1: a.0.max(b.0),
        y1: a.1.max(b.1),
    }
}

/// Orients a point about the local origin.
fn orient_point(x: i64, y: i64, o: Orientation) -> (i64, i64) {
    match o {
        Orientation::None => (x, y),
        Orientation::MirrorX => (-x, y),
        Orientation::MirrorY => (x, -y),
        Orientation::Rotate180 => (-x, -y),
    }
}

/// The orientation of the mirror image, across `axis`, of a block at `o`.
fn mirrored(o: Orientation, axis: Axis) -> Orientation {
    let (flip_x, flip_y) = match o {
        Orientation::None => (false, false),
        Orientation::MirrorX => (true, false),
        Orientation::MirrorY => (false, true),
        Orientation::Rotate180 => (true, true),
    };
    let (flip_x, flip_y) = match axis {
        Axis::Vertical => (!flip_x, flip_y),
        Axis::Horizontal => (flip_x, !flip_y),
    };
    match (flip_x, flip_y) {
        (false, false) => Orientation::None,
        (true, false) => Orientation::MirrorX,
        (false, true) => Orientation::MirrorY,
        (true, true) => Orientation::Rotate180,
    }
}

fn moved(r: Rect, dx: i64, dy: i64) -> Rect {
    Rect {
        x0: r.x0 + dx,
        y0: r.y0 + dy,
        x1: r.x1 + dx,
        y1: r.y1 + dy,
    }
}

fn overlap_area(a: Rect, b: Rect) -> i64 {
    let w = a.x1.min(b.x1) - a.x0.max(b.x0);
    let h = a.y1.min(b.y1) - a.y0.max(b.y0);
    w.max(0) * h.max(0)
}

/// The larger of the horizontal and vertical separations; 0 when touching.
fn gap(a: Rect, b: Rect) -> i64 {
    let dx = (b.x0 - a.x1).max(a.x0 - b.x1);
    let dy = (b.y0 - a.y1).max(a.y0 - b.y1);
    dx.max(dy).max(0)
}

/// The second sequence of an island half: the items after each self-symmetric
/// item in `x` come before it in `y`, and the pair items between two of them
/// keep the order of their rank.
fn half_y(x: &[usize], rank: &[usize], pairs: usize) -> Vec<usize> {
    let mut y = Vec::with_capacity(x.len());
    let mut between: Vec<usize> = Vec::new();
    for &item in x.iter().rev() {
        if item < pairs {
            between.push(item);
        } else {
            between.sort_by_key(|&a| rank[a]);
            y.append(&mut between);
            y.push(item);
        }
    }
    between.sort_by_key(|&a| rank[a]);
    y.append(&mut between);
    y
}

/// Whether the axis constrains the block, as a pair or on its own.
fn mentions(axis: &SymmetryAxis, id: &str) -> bool {
    axis.pairs.iter().any(|p| p.a == id || p.b == id) || axis.self_symmetric.iter().any(|s| s == id)
}

impl<'a> Model<'a> {
    fn new(problem: &'a Problem, index: &BTreeMap<&str, usize>) -> Self {
        let of = |id: &str| index[id];
        let blocks: Vec<Rect> = problem.blocks.iter().map(|b| b.bbox).collect();
        let spacings: BTreeMap<(usize, usize), i64> = problem
            .spacings
            .iter()
            .map(|s| {
                let (a, b) = (of(&s.a), of(&s.b));
                ((a.min(b), a.max(b)), s.min)
            })
            .collect();
        let min_spacing = problem.min_spacing;

        let mut island_of = vec![None; blocks.len()];
        let islands: Vec<Island> = problem
            .symmetry_axes
            .iter()
            .enumerate()
            .map(|(k, axis)| {
                let pairs: Vec<(usize, usize)> =
                    axis.pairs.iter().map(|p| (of(&p.a), of(&p.b))).collect();
                let selfs: Vec<usize> = axis.self_symmetric.iter().map(|s| of(s)).collect();
                for &(a, b) in &pairs {
                    island_of[a] = Some(k);
                    island_of[b] = Some(k);
                }
                for &s in &selfs {
                    island_of[s] = Some(k);
                }
                let members: Vec<usize> = pairs
                    .iter()
                    .flat_map(|&(a, b)| [a, b])
                    .chain(selfs.iter().copied())
                    .collect();
                let partners: BTreeSet<(usize, usize)> =
                    pairs.iter().map(|&(a, b)| (a.min(b), a.max(b))).collect();
                let mut outer = 0;
                for (i, &a) in members.iter().enumerate() {
                    for &b in &members[i + 1..] {
                        if !partners.contains(&(a.min(b), a.max(b))) {
                            outer = outer.max(Self::pair_spacing(&spacings, min_spacing, a, b));
                        }
                    }
                }
                let parity = selfs
                    .first()
                    .map(|&s| extent(blocks[s], axis.axis) % 2)
                    .unwrap_or(0);
                let base: Vec<i64> = pairs
                    .iter()
                    .map(|&(a, b)| {
                        let own = Self::pair_spacing(&spacings, min_spacing, a, b);
                        at_parity(
                            own.max(if selfs.is_empty() { outer } else { 2 * outer }),
                            parity,
                        )
                    })
                    .chain(selfs.iter().map(|_| 0))
                    .collect();
                let size = |b: usize, doubled: bool| {
                    let (w, h) = (width(blocks[b]), height(blocks[b]));
                    match (axis.axis, doubled) {
                        (Axis::Vertical, true) => (2 * w, h),
                        (Axis::Vertical, false) => (w, h),
                        (Axis::Horizontal, true) => (2 * h, w),
                        (Axis::Horizontal, false) => (h, w),
                    }
                };
                let sizes = pairs
                    .iter()
                    .map(|&(a, _)| size(a, true))
                    .chain(selfs.iter().map(|&s| size(s, false)))
                    .collect();
                Island {
                    axis: axis.axis,
                    pairs,
                    selfs,
                    members,
                    sizes,
                    base,
                    outer,
                }
            })
            .collect();
        let items: Vec<Item> = (0..blocks.len())
            .filter(|b| island_of[*b].is_none())
            .map(Item::Block)
            .chain((0..islands.len()).map(Item::Island))
            .collect();

        let proximity: Vec<(Vec<usize>, i64)> = problem
            .proximity_groups
            .iter()
            .map(|g| (g.blocks.iter().map(|id| of(id)).collect(), g.max_gap))
            .collect();
        let alignments: Vec<(Edge, Vec<usize>)> = problem
            .alignments
            .iter()
            .map(|a| (a.edge, a.blocks.iter().map(|id| of(id)).collect()))
            .collect();
        let nets: Vec<Vec<(usize, i64, i64)>> = problem
            .nets
            .iter()
            .map(|net| {
                net.pins
                    .iter()
                    .filter_map(|p| {
                        let b = of(&p.block);
                        problem.blocks[b]
                            .pins
                            .iter()
                            .find(|q| q.name == p.pin)
                            .map(|pin| (b, pin.x, pin.y))
                    })
                    .collect()
            })
            .collect();

        let count = blocks.len() as i128;
        let max_spacing = spacings
            .values()
            .copied()
            .chain([min_spacing])
            .max()
            .unwrap_or(0);
        let span: i128 = blocks
            .iter()
            .map(|r| (width(*r) + max_spacing) as i128)
            .sum();
        let rise: i128 = blocks
            .iter()
            .map(|r| (height(*r) + max_spacing) as i128)
            .sum();
        let mean_extent = if count == 0 {
            0
        } else {
            blocks
                .iter()
                .map(|r| (width(*r) + height(*r)) as i128)
                .sum::<i128>()
                / (2 * count)
        };
        let wire_weight = (mean_extent).max(1);
        let pins: i128 = nets.iter().map(|net| net.len() as i128).sum();
        let big = 4i128
            .saturating_mul(span)
            .saturating_mul(rise)
            .saturating_add(
                wire_weight
                    .saturating_mul(4)
                    .saturating_mul(span.saturating_add(rise))
                    .saturating_mul(pins.saturating_add(1)),
            )
            .saturating_add(1);
        let nudge = blocks
            .iter()
            .map(|r| width(*r).max(height(*r)))
            .max()
            .unwrap_or(1)
            .max(1);

        Model {
            problem,
            blocks,
            spacings,
            min_spacing,
            items,
            islands,
            outline: problem.outline,
            keep_outs: problem.keep_outs.iter().map(|k| k.rect).collect(),
            proximity,
            alignments,
            nets,
            wire_weight,
            big,
            nudge,
        }
    }

    fn pair_spacing(
        spacings: &BTreeMap<(usize, usize), i64>,
        min_spacing: i64,
        a: usize,
        b: usize,
    ) -> i64 {
        spacings
            .get(&(a.min(b), a.max(b)))
            .copied()
            .unwrap_or(min_spacing)
    }

    fn spacing(&self, a: usize, b: usize) -> i64 {
        Self::pair_spacing(&self.spacings, self.min_spacing, a, b)
    }

    fn item_gap(&self, i: usize, j: usize) -> i64 {
        let to_block = |members: &[usize], b: usize| {
            members
                .iter()
                .map(|&m| self.spacing(m, b))
                .max()
                .unwrap_or(0)
        };
        match (self.items[i], self.items[j]) {
            (Item::Block(a), Item::Block(b)) => self.spacing(a, b),
            (Item::Island(k), Item::Block(b)) => to_block(&self.islands[k].members, b),
            (Item::Block(a), Item::Island(k)) => to_block(&self.islands[k].members, a),
            (Item::Island(k), Item::Island(l)) => self.islands[k]
                .members
                .iter()
                .flat_map(|a| self.islands[l].members.iter().map(move |b| (*a, *b)))
                .map(|(a, b)| self.spacing(a, b))
                .max()
                .unwrap_or(0),
        }
    }

    fn initial_state(&self) -> State {
        State {
            x: (0..self.items.len()).collect(),
            y: (0..self.items.len()).collect(),
            halves: self
                .islands
                .iter()
                .map(|island| {
                    (
                        (0..island.sizes.len()).collect(),
                        (0..island.pairs.len()).collect(),
                    )
                })
                .collect(),
            shift: (0, 0),
        }
    }

    /// Positions the members of island `k`, whose item is at `at`, and returns
    /// the doubled coordinate of its axis.
    fn fill_island(
        &self,
        k: usize,
        half: &packing::Half,
        at: (i64, i64),
        origins: &mut [(i64, i64)],
        facings: &mut [Orientation],
    ) -> i64 {
        let island = &self.islands[k];
        let (px, py) = at;
        let twice = match island.axis {
            Axis::Vertical => 2 * px + half.across,
            Axis::Horizontal => 2 * py + half.across,
        };
        for (i, &(a, b)) in island.pairs.iter().enumerate() {
            let (near, along) = (half.near[i], half.along[i]);
            match island.axis {
                Axis::Vertical => {
                    let x0 = (twice - near - 2 * width(self.blocks[a])) / 2;
                    origins[a] = (x0 - self.blocks[a].x0, py + along - self.blocks[a].y0);
                    origins[b] = (
                        twice - (x0 + width(self.blocks[a])) + self.blocks[b].x1,
                        py + along - self.blocks[b].y0,
                    );
                    facings[b] = mirrored(facings[a], Axis::Vertical);
                }
                Axis::Horizontal => {
                    let y0 = (twice - near - 2 * height(self.blocks[a])) / 2;
                    origins[a] = (px + along - self.blocks[a].x0, y0 - self.blocks[a].y0);
                    origins[b] = (
                        px + along - self.blocks[b].x0,
                        twice - (y0 + height(self.blocks[a])) + self.blocks[b].y1,
                    );
                    facings[b] = mirrored(facings[a], Axis::Horizontal);
                }
            }
        }
        for (t, &s) in island.selfs.iter().enumerate() {
            let along = half.along[island.pairs.len() + t];
            match island.axis {
                Axis::Vertical => {
                    let x0 = (twice - width(self.blocks[s])) / 2;
                    origins[s] = (x0 - self.blocks[s].x0, py + along - self.blocks[s].y0);
                }
                Axis::Horizontal => {
                    let y0 = (twice - height(self.blocks[s])) / 2;
                    origins[s] = (px + along - self.blocks[s].x0, y0 - self.blocks[s].y0);
                }
            }
        }
        twice
    }

    fn legal_position(&self, b: usize) -> bool {
        let Some(outline) = self.outline else {
            return true;
        };
        let inside = |r: Rect| {
            r.x0 >= outline.x0 && r.y0 >= outline.y0 && r.x1 <= outline.x1 && r.y1 <= outline.y1
        };
        ORIENTATIONS.iter().any(|&o| {
            let local = orient(self.blocks[b], o);
            let xs = std::iter::once(outline.x0 - local.x0)
                .chain(self.keep_outs.iter().map(|k| k.x1 - local.x0));
            let ys = std::iter::once(outline.y0 - local.y0)
                .chain(self.keep_outs.iter().map(|k| k.y1 - local.y0));
            xs.flat_map(|x| ys.clone().map(move |y| (x, y)))
                .any(|(x, y)| {
                    let r = moved(local, x, y);
                    inside(r) && self.keep_outs.iter().all(|k| overlap_area(r, *k) == 0)
                })
        })
    }

    /// Whether every area the placer reports fits in an `i64`, however the
    /// blocks are packed. Each block takes at most its extent and two of the
    /// largest spacing, plus the unit that evens a parity, in each direction.
    fn areas_fit(&self) -> bool {
        let margin = 2 * self
            .spacings
            .values()
            .copied()
            .fold(self.min_spacing, i64::max) as i128
            + 1;
        let total = |extent: fn(Rect) -> i64| -> i128 {
            self.blocks
                .iter()
                .map(|r| extent(*r) as i128 + margin)
                .sum()
        };
        total(width)
            .checked_mul(total(height))
            .is_some_and(|area| area <= i64::MAX as i128)
    }

    /// An outcome the placer can return without searching.
    fn prove(&self) -> Option<Outcome> {
        if !self.areas_fit() {
            return Some(Outcome::Unsupported {
                cause: Cause::CoordinateRange,
            });
        }
        let name = |b: usize| self.problem.blocks[b].id.clone();
        for (k, axis) in self.problem.symmetry_axes.iter().enumerate() {
            let island = &self.islands[k];
            for &(a, b) in &island.pairs {
                if (width(self.blocks[a]), height(self.blocks[a]))
                    != (width(self.blocks[b]), height(self.blocks[b]))
                {
                    return Some(Outcome::Infeasible {
                        cause: Cause::PairSize {
                            axis: axis.id.clone(),
                            a: name(a),
                            b: name(b),
                        },
                    });
                }
            }
            let parities: BTreeSet<i64> = island
                .selfs
                .iter()
                .map(|&s| extent(self.blocks[s], island.axis) % 2)
                .collect();
            if parities.len() > 1 {
                return Some(Outcome::Infeasible {
                    cause: Cause::Parity {
                        axis: axis.id.clone(),
                    },
                });
            }
        }
        if self.outline.is_some() {
            for b in 0..self.blocks.len() {
                if !self.legal_position(b) {
                    return Some(Outcome::Infeasible {
                        cause: Cause::NoLegalPosition { block: name(b) },
                    });
                }
            }
        }
        for b in 0..self.blocks.len() {
            let id = &self.problem.blocks[b].id;
            let axes: Vec<String> = self
                .problem
                .symmetry_axes
                .iter()
                .filter(|axis| mentions(axis, id))
                .map(|axis| axis.id.clone())
                .collect();
            if axes.len() > 1 {
                return Some(Outcome::Unsupported {
                    cause: Cause::TwoAxes {
                        block: name(b),
                        axes,
                    },
                });
            }
        }
        None
    }
}

fn wirelength(model: &Model, origins: &[(i64, i64)], facings: &[Orientation]) -> i64 {
    model
        .nets
        .iter()
        .map(|net| {
            let mut box_of = (i64::MAX, i64::MAX, i64::MIN, i64::MIN);
            for &(b, x, y) in net {
                let (ox, oy) = orient_point(x, y, facings[b]);
                let (x, y) = (ox + origins[b].0, oy + origins[b].1);
                box_of = (
                    box_of.0.min(x),
                    box_of.1.min(y),
                    box_of.2.max(x),
                    box_of.3.max(y),
                );
            }
            (box_of.2 - box_of.0) + (box_of.3 - box_of.1)
        })
        .sum()
}

/// What the placement still breaks, in the units the checker measures.
fn penalties(model: &Model, rects: &[Rect], dx: i64, dy: i64) -> i128 {
    let mut total = 0i128;
    for (members, max_gap) in &model.proximity {
        for (i, &a) in members.iter().enumerate() {
            for &b in &members[i + 1..] {
                total += (gap(rects[a], rects[b]) - max_gap).max(0) as i128;
            }
        }
    }
    for (edge, members) in &model.alignments {
        let line = |b: usize| match edge {
            Edge::Left => rects[b].x0,
            Edge::Right => rects[b].x1,
            Edge::Bottom => rects[b].y0,
            Edge::Top => rects[b].y1,
            Edge::CenterX => rects[b].x0 + rects[b].x1,
            Edge::CenterY => rects[b].y0 + rects[b].y1,
        };
        // Centres are compared doubled; halve so every edge weighs the same.
        let scale = match edge {
            Edge::CenterX | Edge::CenterY => 2,
            _ => 1,
        };
        let reference = line(members[0]);
        for &b in &members[1..] {
            // Round up: a centre off by half a unit is still broken.
            total += (((line(b) - reference).abs() + scale - 1) / scale) as i128;
        }
    }
    if model.outline.is_some() || !model.keep_outs.is_empty() {
        for &rect in rects {
            let rect = moved(rect, dx, dy);
            if let Some(outline) = model.outline {
                total += (area_of(rect) - overlap_area(rect, outline)) as i128;
            }
            for keep_out in &model.keep_outs {
                total += overlap_area(rect, *keep_out) as i128;
            }
        }
    }
    total
}

/// The translation nearest `wanted` that keeps every block coordinate within
/// `±MAX_COORDINATE` and every doubled axis within twice that, and by how much
/// the placement is too spread out for any translation to do so.
fn into_range(
    wanted: i64,
    origins: impl Iterator<Item = i64>,
    twice_axes: impl Iterator<Item = i64>,
) -> (i64, i64) {
    let (mut least, mut most) = (i64::MIN, i64::MAX);
    for origin in origins {
        least = least.max(-MAX_COORDINATE - origin);
        most = most.min(MAX_COORDINATE - origin);
    }
    for twice in twice_axes {
        // `-2M <= twice + 2d <= 2M`, rounded inward.
        least = least.max(-MAX_COORDINATE - twice.div_euclid(2));
        most = most.min(MAX_COORDINATE + (-twice).div_euclid(2));
    }
    if least <= most {
        (wanted.clamp(least, most), 0)
    } else {
        (wanted, least - most)
    }
}

/// Packs the state and measures it. The cost is the penalty times its weight,
/// then the bounding-box area and the scaled wirelength.
fn evaluate(model: &Model, state: &State) -> Evaluation {
    let count = model.blocks.len();
    let halves: Vec<packing::Half> = model
        .islands
        .iter()
        .zip(&state.halves)
        .map(|(island, (x, rank))| {
            let y = half_y(x, rank, island.pairs.len());
            packing::half(
                x,
                &y,
                &island.sizes,
                &island.base,
                2 * island.outer,
                island.outer,
            )
        })
        .collect();
    let sizes: Vec<(i64, i64)> = model
        .items
        .iter()
        .map(|item| match item {
            Item::Block(b) => (width(model.blocks[*b]), height(model.blocks[*b])),
            Item::Island(k) => match model.islands[*k].axis {
                Axis::Vertical => (halves[*k].across, halves[*k].length),
                Axis::Horizontal => (halves[*k].length, halves[*k].across),
            },
        })
        .collect();
    let positions = packing::pack(&state.x, &state.y, &sizes, &|i, j| model.item_gap(i, j));

    let mut origins = vec![(0, 0); count];
    let mut facings = vec![Orientation::None; count];
    let mut twice = vec![0; model.islands.len()];
    for (item, &at) in model.items.iter().zip(&positions) {
        match *item {
            Item::Block(b) => origins[b] = (at.0 - model.blocks[b].x0, at.1 - model.blocks[b].y0),
            Item::Island(k) => {
                twice[k] = model.fill_island(k, &halves[k], at, &mut origins, &mut facings)
            }
        }
    }

    let rects: Vec<Rect> = (0..count)
        .map(|b| {
            moved(
                orient(model.blocks[b], facings[b]),
                origins[b].0,
                origins[b].1,
            )
        })
        .collect();
    let bounds = rects
        .iter()
        .fold((i64::MAX, i64::MAX, i64::MIN, i64::MIN), |b, r| {
            (b.0.min(r.x0), b.1.min(r.y0), b.2.max(r.x1), b.3.max(r.y1))
        });
    let (min_x, min_y) = if count == 0 {
        (0, 0)
    } else {
        (bounds.0, bounds.1)
    };
    let area = if count == 0 {
        0
    } else {
        (bounds.2 - bounds.0) * (bounds.3 - bounds.1)
    };
    let block_area: i64 = model.blocks.iter().map(|r| area_of(*r)).sum();
    let wirelength = wirelength(model, &origins, &facings);
    let (to_x, to_y) = model.outline.map(|o| (o.x0, o.y0)).unwrap_or((0, 0));
    let axes_along = |along: Axis| {
        twice
            .iter()
            .zip(&model.problem.symmetry_axes)
            .filter(move |(_, axis)| axis.axis == along)
            .map(|(&t, _)| t)
    };
    let (dx, excess_x) = into_range(
        to_x - min_x + state.shift.0,
        origins.iter().map(|o| o.0),
        axes_along(Axis::Vertical),
    );
    let (dy, excess_y) = into_range(
        to_y - min_y + state.shift.1,
        origins.iter().map(|o| o.1),
        axes_along(Axis::Horizontal),
    );
    let excess = excess_x as i128 + excess_y as i128;

    let blocks: Vec<PlacedBlock> = (0..count)
        .map(|b| PlacedBlock {
            id: model.problem.blocks[b].id.clone(),
            x: origins[b].0 + dx,
            y: origins[b].1 + dy,
            orientation: facings[b],
        })
        .collect();
    let axes: Vec<AxisPosition> = twice
        .iter()
        .zip(&model.problem.symmetry_axes)
        .map(|(&t, axis)| {
            let t = t + match axis.axis {
                Axis::Vertical => 2 * dx,
                Axis::Horizontal => 2 * dy,
            };
            AxisPosition {
                id: axis.id.clone(),
                twice_position: t,
            }
        })
        .collect();
    let placement = Placement {
        schema: PLACEMENT_SCHEMA.to_owned(),
        dbu_nm: model.problem.dbu_nm,
        blocks,
        axes,
    };

    let penalty = penalties(model, &rects, dx, dy) + excess;
    let objective =
        (area as i128).saturating_add(model.wire_weight.saturating_mul(wirelength as i128));
    Evaluation {
        cost: penalty.saturating_mul(model.big).saturating_add(objective),
        objective,
        placement,
        area,
        wirelength,
        dead_space: area - block_area,
        out_of_range: excess > 0,
    }
}

/// Two distinct positions below `len`, or `(0, 0)` when there are not two.
fn two(rng: &mut Rng, len: usize) -> (usize, usize) {
    if len < 2 {
        return (0, 0);
    }
    let i = rng.below(len);
    let j = rng.below(len - 1);
    (i, if j >= i { j + 1 } else { j })
}

fn propose(model: &Model, state: &mut State, rng: &mut Rng) -> Movement {
    let island_moves = if model.islands.is_empty() { 0 } else { 2 };
    let kinds = 2 + island_moves + usize::from(!model.keep_outs.is_empty());
    match rng.below(kinds) {
        0 => {
            let (i, j) = two(rng, state.x.len());
            state.x.swap(i, j);
            Movement::Top(i, j, false)
        }
        1 => {
            let (i, j) = two(rng, state.y.len());
            state.y.swap(i, j);
            Movement::Top(i, j, true)
        }
        kind if kind < 2 + island_moves => {
            let k = rng.below(model.islands.len());
            let (x, rank) = &mut state.halves[k];
            let across = kind == 2;
            // An axis without pairs has no ranks, and one pair has no other.
            if !across && rank.len() < 2 {
                return Movement::Stay;
            }
            let (i, j) = two(rng, if across { x.len() } else { rank.len() });
            if across {
                x.swap(i, j)
            } else {
                rank.swap(i, j)
            }
            Movement::Island(k, i, j, across)
        }
        _ => {
            let span = (2 * model.nudge + 1) as usize;
            let (dx, dy) = (
                rng.below(span) as i64 - model.nudge,
                rng.below(span) as i64 - model.nudge,
            );
            state.shift = (state.shift.0 + dx, state.shift.1 + dy);
            Movement::Nudge(dx, dy)
        }
    }
}

fn undo(state: &mut State, movement: Movement) {
    match movement {
        Movement::Top(i, j, in_y) => {
            if in_y {
                state.y.swap(i, j)
            } else {
                state.x.swap(i, j)
            }
        }
        Movement::Island(k, i, j, across) => {
            let (x, rank) = &mut state.halves[k];
            if across {
                x.swap(i, j)
            } else {
                rank.swap(i, j)
            }
        }
        Movement::Nudge(dx, dy) => state.shift = (state.shift.0 - dx, state.shift.1 - dy),
        Movement::Stay => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout_plan(ids: &[&str]) -> LayoutPlan {
        let groups: Vec<String> = ids
            .iter()
            .map(|id| format!("{{\"id\": \"{id}\"}}"))
            .collect();
        LayoutPlan::from_json(&format!("{{\"device_groups\": [{}]}}", groups.join(","))).unwrap()
    }

    fn block(id: &str, w: i64, h: i64) -> String {
        format!(
            "{{\"id\": \"{id}\", \"bbox\": {{\"x0\": 0, \"y0\": 0, \"x1\": {w}, \"y1\": {h}}}}}"
        )
    }

    fn search(problem: &str, plan: &LayoutPlan, moves: u64) -> Outcome {
        place(
            &Problem::from_json(problem).unwrap(),
            plan,
            &Options { seed: 1, moves },
        )
        .unwrap()
        .outcome
    }

    #[test]
    fn a_self_symmetric_block_of_odd_width_centres_on_a_half_unit_axis() {
        let plan = layout_plan(&["a", "b", "s"]);
        let problem = format!(
            "{{\"schema\": \"analog-pcell.problem/1\", \"dbu_nm\": 1, \"layout_plan\": \"p.json\",
              \"blocks\": [{}, {}, {}], \"min_spacing\": 3,
              \"symmetry_axes\": [{{\"id\": \"ax\", \"axis\": \"vertical\",
                                   \"pairs\": [{{\"a\": \"a\", \"b\": \"b\"}}],
                                   \"self_symmetric\": [\"s\"]}}]}}",
            block("a", 10, 6),
            block("b", 10, 6),
            block("s", 9, 4),
        );
        let Outcome::Placed {
            placement, check, ..
        } = search(&problem, &plan, 2000)
        else {
            panic!("no placement")
        };
        assert!(check.satisfied, "{check:?}");
        let at = |id: &str| placement.blocks.iter().find(|b| b.id == id).unwrap();
        let (a, b, s) = (at("a"), at("b"), at("s"));
        let axis = placement.axes[0].twice_position;
        assert_eq!(
            (a.orientation, b.orientation),
            (Orientation::None, Orientation::MirrorX)
        );
        assert_eq!(axis % 2, 1);
        assert_eq!(2 * s.x + 9, axis);
        assert_eq!((a.x + a.x + 10) + (b.x - 10 + b.x), 2 * axis);
        assert_eq!(a.y, b.y);
        assert!(b.x - 10 >= a.x + 10 + 3);
        assert!(s.y >= a.y + 6 + 3);
    }

    #[test]
    fn a_derived_second_sequence_never_puts_anything_beyond_a_self_symmetric_item() {
        let x = vec![0, 3, 1, 4, 2];
        let rank = vec![2, 0, 1];
        let y = half_y(&x, &rank, 3);
        assert_eq!(y, [2, 4, 1, 3, 0]);
        let mut sorted = y.clone();
        sorted.sort_unstable();
        assert_eq!(sorted, [0, 1, 2, 3, 4]);
        for s in [3, 4] {
            for other in 0..5 {
                if other != s {
                    assert_eq!(
                        x.iter().position(|&i| i == s) < x.iter().position(|&i| i == other),
                        y.iter().position(|&i| i == s) > y.iter().position(|&i| i == other),
                    );
                }
            }
        }
    }

    #[test]
    fn the_proofs_do_not_search() {
        let size = Cause::PairSize {
            axis: "ax".into(),
            a: "a".into(),
            b: "b".into(),
        };
        let problem = format!(
            "{{\"schema\": \"analog-pcell.problem/1\", \"dbu_nm\": 1, \"layout_plan\": \"p.json\",
              \"blocks\": [{}, {}],
              \"symmetry_axes\": [{{\"id\": \"ax\", \"axis\": \"vertical\",
                                   \"pairs\": [{{\"a\": \"a\", \"b\": \"b\"}}]}}]}}",
            block("a", 10, 6),
            block("b", 10, 7),
        );
        let report = place(
            &Problem::from_json(&problem).unwrap(),
            &layout_plan(&["a", "b"]),
            &Options {
                seed: 1,
                moves: 100,
            },
        )
        .unwrap();
        assert_eq!(report.moves_used, 0);
        assert_eq!(report.outcome, Outcome::Infeasible { cause: size });

        let plan = &layout_plan(&["a", "b", "c"]);
        let problem = format!(
            "{{\"schema\": \"analog-pcell.problem/1\", \"dbu_nm\": 1, \"layout_plan\": \"p.json\",
              \"blocks\": [{}, {}, {}],
              \"symmetry_axes\": [{{\"id\": \"ax\", \"axis\": \"horizontal\",
                                   \"self_symmetric\": [\"a\", \"b\"]}},
                                  {{\"id\": \"ay\", \"axis\": \"vertical\",
                                   \"self_symmetric\": [\"c\"]}}]}}",
            block("a", 10, 7),
            block("b", 10, 8),
            block("c", 5, 5),
        );
        assert_eq!(
            search(&problem, plan, 100),
            Outcome::Infeasible {
                cause: Cause::Parity { axis: "ax".into() }
            }
        );

        let problem = format!(
            "{{\"schema\": \"analog-pcell.problem/1\", \"dbu_nm\": 1, \"layout_plan\": \"p.json\",
              \"blocks\": [{}, {}],
              \"symmetry_axes\": [{{\"id\": \"ax\", \"axis\": \"vertical\",
                                   \"self_symmetric\": [\"a\"]}},
                                  {{\"id\": \"ay\", \"axis\": \"horizontal\",
                                   \"self_symmetric\": [\"a\", \"b\"]}}]}}",
            block("a", 10, 6),
            block("b", 10, 6),
        );
        assert_eq!(
            search(&problem, &layout_plan(&["a", "b"]), 100),
            Outcome::Unsupported {
                cause: Cause::TwoAxes {
                    block: "a".into(),
                    axes: vec!["ax".into(), "ay".into()],
                }
            }
        );
    }

    #[test]
    fn a_block_no_orientation_of_which_clears_the_keep_outs_is_infeasible() {
        let plan = layout_plan(&["a", "b"]);
        let problem = format!(
            "{{\"schema\": \"analog-pcell.problem/1\", \"dbu_nm\": 1, \"layout_plan\": \"p.json\",
              \"blocks\": [{}, {}],
              \"outline\": {{\"x0\": 0, \"y0\": 0, \"x1\": 30, \"y1\": 20}},
              \"keep_outs\": [{{\"id\": \"k\", \"rect\": {{\"x0\": 10, \"y0\": 0, \"x1\": 20, \"y1\": 20}}}}]}}",
            block("a", 15, 6),
            block("b", 8, 6),
        );
        assert_eq!(
            search(&problem, &plan, 500),
            Outcome::Infeasible {
                cause: Cause::NoLegalPosition { block: "a".into() }
            }
        );
    }
}
