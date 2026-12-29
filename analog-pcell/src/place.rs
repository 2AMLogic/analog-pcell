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
//! block: the code is symmetry-feasible by construction.
//!
//! A block may offer variants, a finite set of caller-supplied shapes in
//! place of the continuous shape curve of the slicing-floorplan literature.
//! Which one it takes is part of the search: a candidate is measured with
//! the shapes it selects, and the two blocks of a pair select the same
//! variant. The domain is every variant choice with every sequence pair of
//! the floorplan and of each island half. When it holds at most
//! [`MAX_EXACT_CANDIDATES`] candidates, all of them are measured and the
//! best is returned, so the random search plays no part. A larger domain is
//! annealed, with a change of variant among the moves. The domain, the
//! objective and the tie-break are stated in `docs/formats.md`.
//!
//! A ring is one item of the floorplan too, of its outer rectangle. Its
//! cavity is a floorplan of its own: the members in no axis and the axes
//! inside it are packed into the rectangle the ring lets them occupy, the
//! cavity less its clearance, so a member never touches a wall. The walls
//! count as the ring's material; the cavity does not, so a member there is
//! counted once.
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

use crate::check::check_with_kinds;
use crate::error::InputError;
use crate::geometry::{orient, orient_point};
use crate::model::{
    Axis, AxisPosition, Block, Edge, LayoutPlan, Orientation, Pin, PlacedBlock, Placement, Problem,
    Rect, SymmetryAxis, MAX_COORDINATE, PLACEMENT_SCHEMA,
};
use crate::pattern::{Fraction, Ratio};
use crate::validate;
use crate::{Kind, Report as CheckReport};

use random::{exp_neg, Rng};

mod packing;
mod random;

/// Schema identifier of the report.
pub const PLACE_SCHEMA: &str = "analog-pcell.place/1";
/// Most candidates the exact search measures, when a block has variants.
/// A candidate is one variant choice with one sequence pair of the floorplan
/// and of each island half. A problem with a larger domain is left to the
/// seeded search.
pub const MAX_EXACT_CANDIDATES: u128 = 1 << 20;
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
    /// Most moves the seeded search may make. It does not bound the exact
    /// search.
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
    /// The problem has an outline, and no orientation of any shape of the
    /// block fits inside it without covering a keep-out; or the block is
    /// enclosed by a ring and no shape of it fits inside the ring's inner
    /// rectangle.
    NoLegalPosition {
        /// The block.
        block: String,
    },
    /// The two blocks of the pair share no variant of one width and height,
    /// so their boxes can never mirror.
    PairSize {
        /// The symmetry axis.
        axis: String,
        /// One block.
        a: String,
        /// The other.
        b: String,
    },
    /// No choice of variants gives the self-symmetric blocks of the axis one
    /// parity of extent across it, so no axis position is exact for all of them.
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
    /// The best candidate exceeds the placement coordinate or report metric limits.
    CoordinateRange,
}

/// The result of a search.
///
/// The `placed` variant carries the whole placement and the checker's report;
/// one is built per run and never held in bulk, so its size over the others
/// is accepted rather than boxed.
#[allow(clippy::large_enum_variant)]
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
        /// `dead_space / area`, in lowest terms. Present when a block has variants.
        #[serde(skip_serializing_if = "Option::is_none")]
        dead_space_fraction: Option<Fraction>,
        /// The area of the selected shapes over `area`, in lowest terms.
        /// Present when a block has variants.
        #[serde(skip_serializing_if = "Option::is_none")]
        packing_efficiency: Option<Fraction>,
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
    /// Moves the seeded search made, at most `moves`. Zero when the exact
    /// search ran, when nothing was searched, or when a proof was returned.
    pub moves_used: u64,
    /// What it found.
    pub outcome: Outcome,
}

/// Searches for a placement of every block that the checker finds satisfied.
///
/// Overlap, spacing and symmetry hold for every candidate by construction.
/// Infeasible is returned only when proved: a pair whose blocks share no
/// variant of one size, self-symmetric blocks that cannot share an exact
/// axis position whatever variants they take, or, given an outline, a block
/// no shape of which fits into it clear of every keep-out. Without an
/// outline there is always room farther out, so keep-outs then only raise
/// the cost. A seeded search that runs out of moves is `Exhausted`, never
/// `Infeasible`. A problem with variants whose domain is within
/// [`MAX_EXACT_CANDIDATES`] is searched exactly, whatever the move budget.
pub fn place(
    problem: &Problem,
    plan: &LayoutPlan,
    options: &Options,
) -> Result<Report, InputError> {
    let index = validate::problem_index(problem, plan)?;
    let model = Model::new(problem, plan, &index);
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

    let (best, moves_used) = if model.exact() {
        (exhaustive(&model), 0)
    } else {
        anneal(&model, options)
    };

    let found = evaluate(&model, &best);
    if found.out_of_range {
        // Not a placement document, so the checker cannot be asked about it.
        let cause = Cause::CoordinateRange;
        return Ok(report(moves_used, Outcome::Unsupported { cause }));
    }
    let placement = document(&model, &best, &found);
    let resolved = validate::resolve_placement(problem, &placement, index)?;
    let (verdict, broken) = check_with_kinds(problem, plan, &resolved);
    let outcome = if verdict.satisfied {
        let (Ok(area), Ok(wirelength), Ok(dead_space)) = (
            i64::try_from(found.area),
            i64::try_from(found.wirelength),
            i64::try_from(found.dead_space),
        ) else {
            let cause = Cause::CoordinateRange;
            return Ok(report(moves_used, Outcome::Unsupported { cause }));
        };
        // The fractions describe a placement that selected its shapes. A
        // rigid problem keeps its report.
        let selected = (!model.groups.is_empty()).then(|| {
            (
                Ratio::new(found.dead_space, found.area).reduced(),
                Ratio::new(found.area - found.dead_space, found.area).reduced(),
            )
        });
        Outcome::Placed {
            placement,
            area,
            wirelength,
            dead_space,
            dead_space_fraction: selected.map(|(dead, _)| dead),
            packing_efficiency: selected.map(|(_, packed)| packed),
            check: verdict,
        }
    } else {
        Outcome::Exhausted { broken }
    };
    Ok(report(moves_used, outcome))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Item {
    Block(usize),
    Island(usize),
    Ring(usize),
}

/// One ring: the block that draws it, the floorplan of its cavity, and the
/// rectangle the members must lie inside, in the ring's local frame.
struct Ring {
    block: usize,
    members: Vec<usize>,
    /// The items packed into the cavity: member blocks in no axis, then the
    /// axes whose every member is enclosed.
    items: Vec<Item>,
    bbox: Rect,
    /// The cavity less the clearance.
    inner: Rect,
    /// The cavity: the part of the bbox that is not material.
    cavity: Rect,
    /// The least distance from the outer rectangle to any member.
    inset: i64,
}

/// One symmetry island: the blocks of one axis.
struct Island {
    axis: Axis,
    /// `(a, b)` of every pair; `b` is the mirror of `a`.
    pairs: Vec<(usize, usize)>,
    selfs: Vec<usize>,
    members: Vec<usize>,
    /// Least distance of each half-item from the axis, doubled. The pair
    /// items come first, then the self-symmetric ones.
    base: Vec<i64>,
    /// Spacing held between any two members that are not a pair.
    outer: i64,
}

/// One shape a block may take.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Footprint {
    bbox: Rect,
    /// The pins, by name in the order of the block's first shape, so that
    /// a net's pin has one index whatever shape is selected.
    pins: Vec<Pin>,
    /// The index of the variant in `block.variants`; absent for a rigid block.
    variant: Option<usize>,
}

/// The problem as the placer sees it.
struct Model<'a> {
    problem: &'a Problem,
    /// Each block's shapes: its `bbox` alone when rigid; for a block with
    /// variants, each of them; for a pair, only the shapes both blocks offer
    /// at one width and height, in the order of `a`'s variants. A pair's two
    /// lists are parallel, so one index selects a shape of each.
    shapes: Vec<Vec<Footprint>>,
    /// Each pair with variants, in axis then pair order, then each other
    /// block with variants in block order. Its blocks share one index into
    /// their shapes. Empty for a rigid problem.
    groups: Vec<Vec<usize>>,
    /// The entries of `groups` with more than one shape.
    movable: Vec<usize>,
    /// The first pair whose blocks share no shape of one size, as
    /// `(axis, a, b)` by index.
    mismatched: Option<(usize, usize, usize)>,
    spacings: BTreeMap<(usize, usize), i64>,
    min_spacing: i64,
    items: Vec<Item>,
    islands: Vec<Island>,
    /// In plan order.
    rings: Vec<Ring>,
    /// The ring each block is enclosed by, in problem order; absent outside
    /// every ring, and for a ring itself.
    ring_of: Vec<Option<usize>>,
    /// The cavity of each ring block in its local frame, in problem order;
    /// absent for every other block.
    holes: Vec<Option<Rect>>,
    outline: Option<Rect>,
    keep_outs: Vec<Rect>,
    proximity: Vec<(Vec<usize>, i64)>,
    alignments: Vec<(Edge, Vec<usize>)>,
    /// For each net, its pins as `(block, index into the block's shape pins)`.
    nets: Vec<Vec<(usize, usize)>>,
    /// Weight of one unit of wirelength, in square database units.
    wire_weight: i128,
    /// Annealing weight of one unit of penalty; larger than any area and
    /// wirelength of any selection. Candidates are ranked by [`Cost`], which
    /// does not use it.
    big: i128,
    /// Largest nudge of the whole placement, in database units.
    nudge: i64,
}

/// The search's state: the sequence pairs, the selected shapes and a
/// translation of the whole.
#[derive(Clone, Debug, PartialEq, Eq)]
struct State {
    x: Vec<usize>,
    y: Vec<usize>,
    /// For each island, its sequence across the axis and the rank of each
    /// pair item along it.
    halves: Vec<(Vec<usize>, Vec<usize>)>,
    /// For each ring, the sequence pair of the floorplan of its cavity.
    rooms: Vec<(Vec<usize>, Vec<usize>)>,
    /// The shape each block takes, as an index into its entry in `shapes`.
    /// A pair's two blocks share one.
    chosen: Vec<usize>,
    shift: (i64, i64),
}

/// What the search minimises, compared in field order: any lower penalty beats
/// any objective. Kept apart so that no weighting can saturate and lose that.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Cost {
    penalty: i128,
    objective: i128,
}

impl Cost {
    /// How much worse than `from`, as the one number annealing needs.
    fn rise(self, from: Cost, big: i128) -> i128 {
        (self.penalty - from.penalty)
            .saturating_mul(big)
            .saturating_add(self.objective - from.objective)
    }
}

/// One candidate, measured. Its placement document is written once, for the
/// best.
struct Evaluation {
    cost: Cost,
    origins: Vec<(i64, i64)>,
    facings: Vec<Orientation>,
    /// Doubled coordinate of each axis, before the translation.
    twice: Vec<i64>,
    /// The translation added to every origin and axis.
    at: (i64, i64),
    area: i128,
    wirelength: i128,
    dead_space: i128,
    /// Some coordinate of the placement is beyond what a document may hold.
    out_of_range: bool,
}

#[derive(Clone, Copy)]
enum Movement {
    Top(usize, usize, bool),
    Island(usize, usize, usize, bool),
    /// Two items of a ring's cavity changed order.
    Room(usize, usize, usize, bool),
    /// A group took another shape; the index is its shape before the move.
    Shape(usize, usize),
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

/// `n!`, saturating.
fn factorial(n: usize) -> u128 {
    (1..=n).fold(1u128, |a, k| a.saturating_mul(k as u128))
}

/// Every permutation of `0..n`, in lexicographic order; the first is `0..n`.
fn permutations(n: usize) -> Vec<Vec<usize>> {
    let mut all = vec![(0..n).collect::<Vec<usize>>()];
    while let Some(mut next) = all.last().cloned() {
        if !next_permutation(&mut next) {
            break;
        }
        all.push(next);
    }
    all
}

/// Rewrites `p` as the next permutation in lexicographic order, and says
/// whether there was one.
fn next_permutation(p: &mut [usize]) -> bool {
    let Some(k) = (0..p.len().saturating_sub(1))
        .rev()
        .find(|&k| p[k] < p[k + 1])
    else {
        return false;
    };
    let l = (k + 1..p.len())
        .rev()
        .find(|&l| p[k] < p[l])
        .expect("p[k + 1] qualifies");
    p.swap(k, l);
    p[k + 1..].reverse();
    true
}

/// The shapes of a block, each with the index of the variant it is. The pins
/// follow the first shape's order by name: a pin the first shape has and
/// another lacks is on no net, and keeps the first's coordinates, which are
/// never read.
fn footprints(block: &Block) -> Vec<Footprint> {
    if let Some(bbox) = block.bbox {
        return vec![Footprint {
            bbox,
            pins: block.pins.clone(),
            variant: None,
        }];
    }
    let first = &block.variants[0].pins;
    block
        .variants
        .iter()
        .enumerate()
        .map(|(v, variant)| Footprint {
            bbox: variant.bbox,
            pins: first
                .iter()
                .map(|pin| {
                    variant
                        .pins
                        .iter()
                        .find(|q| q.name == pin.name)
                        .unwrap_or(pin)
                        .clone()
                })
                .collect(),
            variant: Some(v),
        })
        .collect()
}

/// The variant a shape selects, by id; equal for two rigid shapes.
fn variant_of<'a>(problem: &'a Problem, block: usize, shape: &Footprint) -> Option<&'a str> {
    shape
        .variant
        .map(|v| problem.blocks[block].variants[v].variant_id.as_str())
}

impl<'a> Model<'a> {
    fn new(problem: &'a Problem, plan: &LayoutPlan, index: &BTreeMap<&str, usize>) -> Self {
        let of = |id: &str| index[id];
        let mut shapes: Vec<Vec<Footprint>> = problem.blocks.iter().map(footprints).collect();
        let mut mismatched = None;
        // A pair mirrors one shape onto the other, so it keeps the shapes both
        // blocks offer at one width and height, in the order of `a`'s. None
        // shared is a proof, recorded here and returned by `prove`.
        for (k, axis) in problem.symmetry_axes.iter().enumerate() {
            for pair in &axis.pairs {
                let (a, b) = (of(&pair.a), of(&pair.b));
                let size = |f: &Footprint| (width(f.bbox), height(f.bbox));
                let shared: Vec<(Footprint, Footprint)> = shapes[a]
                    .iter()
                    .filter_map(|fa| {
                        let fb = shapes[b].iter().find(|fb| {
                            variant_of(problem, b, fb) == variant_of(problem, a, fa)
                                && size(fb) == size(fa)
                        })?;
                        Some((fa.clone(), fb.clone()))
                    })
                    .collect();
                if shared.is_empty() {
                    mismatched = mismatched.or(Some((k, a, b)));
                    continue;
                }
                let (mine, yours): (Vec<_>, Vec<_>) = shared.into_iter().unzip();
                shapes[a] = mine;
                shapes[b] = yours;
            }
        }
        let mut grouped = vec![false; shapes.len()];
        let mut groups: Vec<Vec<usize>> = Vec::new();
        for axis in &problem.symmetry_axes {
            for pair in &axis.pairs {
                let (a, b) = (of(&pair.a), of(&pair.b));
                if !problem.blocks[a].variants.is_empty() {
                    groups.push(vec![a, b]);
                    grouped[a] = true;
                    grouped[b] = true;
                }
            }
        }
        for (b, block) in problem.blocks.iter().enumerate() {
            if !block.variants.is_empty() && !grouped[b] {
                groups.push(vec![b]);
            }
        }

        let spacings: BTreeMap<(usize, usize), i64> = problem
            .spacings
            .iter()
            .map(|s| {
                let (a, b) = (of(&s.a), of(&s.b));
                ((a.min(b), a.max(b)), s.min)
            })
            .collect();
        let min_spacing = problem.min_spacing;

        let mut island_of = vec![None; shapes.len()];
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
                let base: Vec<i64> = pairs
                    .iter()
                    .map(|&(a, b)| {
                        let own = Self::pair_spacing(&spacings, min_spacing, a, b);
                        own.max(if selfs.is_empty() { outer } else { 2 * outer })
                    })
                    .chain(selfs.iter().map(|_| 0))
                    .collect();
                Island {
                    axis: axis.axis,
                    pairs,
                    selfs,
                    members,
                    base,
                    outer,
                }
            })
            .collect();
        // Validation makes every member of an axis lie in one ring.
        let mut ring_of = vec![None; shapes.len()];
        let mut rings: Vec<Ring> = Vec::new();
        for e in validate::enclosures(plan, index) {
            let block = &problem.blocks[e.ring];
            let ring = block.ring.as_ref().expect("validated");
            let bbox = block.bbox.expect("a ring is rigid");
            let inset = ring.wall + ring.clearance;
            let k = rings.len();
            for &m in &e.members {
                ring_of[m] = Some(k);
            }
            let items: Vec<Item> = e
                .members
                .iter()
                .copied()
                .filter(|&m| island_of[m].is_none())
                .map(Item::Block)
                .chain(
                    (0..islands.len())
                        .filter(|&l| ring_of[islands[l].members[0]] == Some(k))
                        .map(Item::Island),
                )
                .collect();
            rings.push(Ring {
                block: e.ring,
                members: e.members.clone(),
                items,
                bbox,
                inner: Rect {
                    x0: bbox.x0 + inset,
                    y0: bbox.y0 + inset,
                    x1: bbox.x1 - inset,
                    y1: bbox.y1 - inset,
                },
                cavity: Rect {
                    x0: bbox.x0 + ring.wall,
                    y0: bbox.y0 + ring.wall,
                    x1: bbox.x1 - ring.wall,
                    y1: bbox.y1 - ring.wall,
                },
                inset,
            });
        }
        let items: Vec<Item> = (0..shapes.len())
            .filter(|b| island_of[*b].is_none() && ring_of[*b].is_none())
            .filter(|b| !rings.iter().any(|ring| ring.block == *b))
            .map(Item::Block)
            .chain(
                (0..islands.len())
                    .filter(|&k| ring_of[islands[k].members[0]].is_none())
                    .map(Item::Island),
            )
            .chain((0..rings.len()).map(Item::Ring))
            .collect();
        let holes: Vec<Option<Rect>> = (0..shapes.len())
            .map(|b| {
                rings
                    .iter()
                    .find(|ring| ring.block == b)
                    .map(|ring| ring.cavity)
            })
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
        let nets: Vec<Vec<(usize, usize)>> = problem
            .nets
            .iter()
            .map(|net| {
                net.pins
                    .iter()
                    .map(|p| {
                        let b = of(&p.block);
                        let k = shapes[b][0]
                            .pins
                            .iter()
                            .position(|q| q.name == p.pin)
                            .expect("validated");
                        (b, k)
                    })
                    .collect()
            })
            .collect();

        let max_spacing = spacings
            .values()
            .copied()
            .chain([min_spacing, i64::from(!rings.is_empty())])
            .max()
            .unwrap_or(0);
        // The widest and the tallest shape of each block, so that the bounds
        // below hold whatever the selection.
        let bound = |measure: fn(Rect) -> i64| -> Vec<i64> {
            shapes
                .iter()
                .map(|s| s.iter().map(|f| measure(f.bbox)).max().unwrap_or(0))
                .collect()
        };
        let (widest, tallest) = (bound(width), bound(height));
        let span: i128 = widest.iter().map(|&w| (w + max_spacing) as i128).sum();
        let rise: i128 = tallest.iter().map(|&h| (h + max_spacing) as i128).sum();
        // The mean extent over every shape a block may take, so that the
        // weight is one number for a run and every selection is compared alike.
        let extents: i128 = shapes
            .iter()
            .flatten()
            .map(|f| i128::from(width(f.bbox) + height(f.bbox)))
            .sum();
        let shape_count: i128 = shapes.iter().map(|s| s.len() as i128).sum();
        let mean_extent = if shape_count == 0 {
            0
        } else {
            extents / (2 * shape_count)
        };
        let wire_weight = mean_extent.max(1);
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
        let nudge = widest
            .iter()
            .zip(&tallest)
            .map(|(&w, &h)| w.max(h))
            .max()
            .unwrap_or(1)
            .max(1);

        let movable: Vec<usize> = (0..groups.len())
            .filter(|&g| shapes[groups[g][0]].len() > 1)
            .collect();
        Model {
            problem,
            shapes,
            groups,
            movable,
            mismatched,
            spacings,
            min_spacing,
            items,
            islands,
            rings,
            ring_of,
            holes,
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

    /// The blocks whose rectangles lie inside the item, each with the least
    /// distance from the item's edge to it: a ring's members are behind its
    /// walls and clearance. Borrowed, not collected: packing asks for every
    /// pair of items on every move.
    fn constituents(&self, item: Item) -> impl Iterator<Item = (usize, i64)> + '_ {
        let (frame, members, inset): (Option<usize>, &[usize], i64) = match item {
            Item::Block(b) => (Some(b), &[], 0),
            Item::Island(k) => (None, &self.islands[k].members, 0),
            Item::Ring(k) => {
                let ring = &self.rings[k];
                (Some(ring.block), &ring.members, ring.inset)
            }
        };
        frame
            .map(|b| (b, 0))
            .into_iter()
            .chain(members.iter().map(move |&m| (m, inset)))
    }

    /// The gap two items keep, so that every block inside one is at least
    /// its spacing from every block inside the other. Nothing outside a ring
    /// may touch it, so a ring keeps at least one unit whatever the spacing.
    fn gap_between(&self, a: Item, b: Item) -> i64 {
        // Almost every pair of a large floorplan: one lookup, no iterators.
        if let (Item::Block(c), Item::Block(d)) = (a, b) {
            return self.spacing(c, d).max(0);
        }
        let ringed = matches!(a, Item::Ring(_)) || matches!(b, Item::Ring(_));
        self.constituents(a)
            .flat_map(|(c, ci)| {
                self.constituents(b)
                    .map(move |(d, di)| self.spacing(c, d) - ci - di)
            })
            .fold(i64::from(ringed), i64::max)
    }

    /// Extent of each half-item across the axis, doubled, and along it, for
    /// the selected shapes `blocks`. The pair items come first, then the
    /// self-symmetric ones.
    fn sizes(&self, blocks: &[Rect], island: &Island) -> Vec<(i64, i64)> {
        let size = |b: usize, doubled: bool| {
            let (w, h) = (width(blocks[b]), height(blocks[b]));
            match (island.axis, doubled) {
                (Axis::Vertical, true) => (2 * w, h),
                (Axis::Vertical, false) => (w, h),
                (Axis::Horizontal, true) => (2 * h, w),
                (Axis::Horizontal, false) => (h, w),
            }
        };
        island
            .pairs
            .iter()
            .map(|&(a, _)| size(a, true))
            .chain(island.selfs.iter().map(|&s| size(s, false)))
            .collect()
    }

    /// The parities of extent across the axis that the self-symmetric blocks
    /// of the island can take all at once.
    fn common_parities(&self, island: &Island) -> BTreeSet<i64> {
        let mut common: Option<BTreeSet<i64>> = None;
        for &s in &island.selfs {
            let parities: BTreeSet<i64> = self.shapes[s]
                .iter()
                .map(|f| extent(f.bbox, island.axis) % 2)
                .collect();
            common = Some(match common {
                None => parities,
                Some(c) => c.intersection(&parities).copied().collect(),
            });
        }
        common.unwrap_or_default()
    }

    /// Whether, with these shapes, the self-symmetric blocks of every island
    /// have one parity of extent across its axis, so that one axis position
    /// centres all of them.
    fn centred(&self, state: &State) -> bool {
        self.islands.iter().all(|island| {
            let parity = |&s: &usize| extent(self.shapes[s][state.chosen[s]].bbox, island.axis) % 2;
            let mut parities = island.selfs.iter().map(parity);
            parities
                .next()
                .is_none_or(|first| parities.all(|p| p == first))
        })
    }

    /// The state every search starts from: the plain sequences and each
    /// block's first shape, except that the centred blocks of an island take
    /// the first parity they can share.
    fn initial_state(&self) -> State {
        let mut chosen = vec![0; self.shapes.len()];
        for island in &self.islands {
            let common = self.common_parities(island);
            let Some(&first) = island.selfs.first() else {
                continue;
            };
            let parity = self.shapes[first]
                .iter()
                .map(|f| extent(f.bbox, island.axis) % 2)
                .find(|p| common.contains(p))
                .expect("proved feasible");
            for &s in &island.selfs {
                chosen[s] = self.shapes[s]
                    .iter()
                    .position(|f| extent(f.bbox, island.axis) % 2 == parity)
                    .expect("proved feasible");
            }
        }
        State {
            x: (0..self.items.len()).collect(),
            y: (0..self.items.len()).collect(),
            halves: self
                .islands
                .iter()
                .map(|island| {
                    (
                        (0..island.pairs.len() + island.selfs.len()).collect(),
                        (0..island.pairs.len()).collect(),
                    )
                })
                .collect(),
            rooms: self
                .rings
                .iter()
                .map(|ring| {
                    let plain = (0..ring.items.len()).collect::<Vec<usize>>();
                    (plain.clone(), plain)
                })
                .collect(),
            chosen,
            shift: (0, 0),
        }
    }

    /// Positions the members of island `k`, of selected shapes `blocks`, whose
    /// item is at `at`, and returns the doubled coordinate of its axis.
    fn fill_island(
        &self,
        k: usize,
        half: &packing::Half,
        at: (i64, i64),
        blocks: &[Rect],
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
                    let x0 = (twice - near - 2 * width(blocks[a])) / 2;
                    origins[a] = (x0 - blocks[a].x0, py + along - blocks[a].y0);
                    origins[b] = (
                        twice - (x0 + width(blocks[a])) + blocks[b].x1,
                        py + along - blocks[b].y0,
                    );
                    facings[b] = Orientation::MirrorX;
                }
                Axis::Horizontal => {
                    let y0 = (twice - near - 2 * height(blocks[a])) / 2;
                    origins[a] = (px + along - blocks[a].x0, y0 - blocks[a].y0);
                    origins[b] = (
                        px + along - blocks[b].x0,
                        twice - (y0 + height(blocks[a])) + blocks[b].y1,
                    );
                    facings[b] = Orientation::MirrorY;
                }
            }
        }
        for (t, &s) in island.selfs.iter().enumerate() {
            let along = half.along[island.pairs.len() + t];
            match island.axis {
                Axis::Vertical => {
                    let x0 = (twice - width(blocks[s])) / 2;
                    origins[s] = (x0 - blocks[s].x0, py + along - blocks[s].y0);
                }
                Axis::Horizontal => {
                    let y0 = (twice - height(blocks[s])) / 2;
                    origins[s] = (px + along - blocks[s].x0, y0 - blocks[s].y0);
                }
            }
        }
        twice
    }

    /// Positions ring `k` with the lower-left of its outer rectangle at `at`,
    /// and packs the floorplan of its cavity from the lower-left of the
    /// rectangle its members must lie inside.
    #[allow(clippy::too_many_arguments)]
    fn fill_ring(
        &self,
        k: usize,
        room: &(Vec<usize>, Vec<usize>),
        halves: &[packing::Half],
        at: (i64, i64),
        blocks: &[Rect],
        origins: &mut [(i64, i64)],
        facings: &mut [Orientation],
        twice: &mut [i64],
    ) {
        let ring = &self.rings[k];
        origins[ring.block] = (at.0 - ring.bbox.x0, at.1 - ring.bbox.y0);
        let sizes: Vec<(i64, i64)> = ring
            .items
            .iter()
            .map(|item| match *item {
                Item::Block(b) => (width(blocks[b]), height(blocks[b])),
                Item::Island(l) => match self.islands[l].axis {
                    Axis::Vertical => (halves[l].across, halves[l].length),
                    Axis::Horizontal => (halves[l].length, halves[l].across),
                },
                Item::Ring(_) => unreachable!("validation forbids nested rings"),
            })
            .collect();
        let packed = packing::pack(&room.0, &room.1, &sizes, &|i, j| {
            self.gap_between(ring.items[i], ring.items[j])
        });
        let base = (
            at.0 + ring.inner.x0 - ring.bbox.x0,
            at.1 + ring.inner.y0 - ring.bbox.y0,
        );
        for (item, &p) in ring.items.iter().zip(&packed) {
            let at = (base.0 + p.0, base.1 + p.1);
            match *item {
                Item::Block(b) => origins[b] = (at.0 - blocks[b].x0, at.1 - blocks[b].y0),
                Item::Island(l) => {
                    twice[l] = self.fill_island(l, &halves[l], at, blocks, origins, facings)
                }
                Item::Ring(_) => unreachable!("validation forbids nested rings"),
            }
        }
    }

    /// Whether some orientation of the shape fits inside the outline without
    /// covering a keep-out. A legal position can be slid left and down until
    /// material meets the outline or a keep-out, so those contacts are tried
    /// exhaustively. For a ring, `wall` is its wall's width: its cavity covers
    /// nothing, and the far wall, like the near one, may be what stops it.
    fn legal_position(&self, shape: Rect, wall: Option<i64>) -> bool {
        let Some(outline) = self.outline else {
            return true;
        };
        let inside = |r: Rect| {
            r.x0 >= outline.x0 && r.y0 >= outline.y0 && r.x1 <= outline.x1 && r.y1 <= outline.y1
        };
        let covers = |r: Rect, k: Rect| {
            let mut shared = overlap_area(r, k);
            if let Some(wall) = wall {
                shared -= overlap_area(
                    Rect {
                        x0: r.x0 + wall,
                        y0: r.y0 + wall,
                        x1: r.x1 - wall,
                        y1: r.y1 - wall,
                    },
                    k,
                );
            }
            shared
        };
        ORIENTATIONS.iter().any(|&o| {
            let local = orient(shape, o);
            // The far wall's near edge is the cavity's far edge.
            let far_x = wall.map(|wall| local.x1 - wall);
            let far_y = wall.map(|wall| local.y1 - wall);
            let xs = std::iter::once(outline.x0 - local.x0).chain(self.keep_outs.iter().flat_map(
                move |k| std::iter::once(k.x1 - local.x0).chain(far_x.map(|far| k.x1 - far)),
            ));
            let ys = std::iter::once(outline.y0 - local.y0).chain(self.keep_outs.iter().flat_map(
                move |k| std::iter::once(k.y1 - local.y0).chain(far_y.map(|far| k.y1 - far)),
            ));
            xs.flat_map(|x| ys.clone().map(move |y| (x, y)))
                .any(|(x, y)| {
                    let r = moved(local, x, y);
                    inside(r) && self.keep_outs.iter().all(|k| covers(r, *k) == 0)
                })
        })
    }

    /// An outcome the placer can return without searching.
    fn prove(&self) -> Option<Outcome> {
        let name = |b: usize| self.problem.blocks[b].id.clone();
        for (k, axis) in self.problem.symmetry_axes.iter().enumerate() {
            // A pair whose blocks share no shape of one size was recorded in `new`.
            if let Some((_, a, b)) = self.mismatched.filter(|(j, _, _)| *j == k) {
                return Some(Outcome::Infeasible {
                    cause: Cause::PairSize {
                        axis: axis.id.clone(),
                        a: name(a),
                        b: name(b),
                    },
                });
            }
            // Without a centred block every parity is free.
            if !self.islands[k].selfs.is_empty()
                && self.common_parities(&self.islands[k]).is_empty()
            {
                return Some(Outcome::Infeasible {
                    cause: Cause::Parity {
                        axis: axis.id.clone(),
                    },
                });
            }
        }
        if self.outline.is_some() {
            for b in 0..self.shapes.len() {
                let wall = self.problem.blocks[b].ring.as_ref().map(|ring| ring.wall);
                if !self.shapes[b]
                    .iter()
                    .any(|f| self.legal_position(f.bbox, wall))
                {
                    return Some(Outcome::Infeasible {
                        cause: Cause::NoLegalPosition { block: name(b) },
                    });
                }
            }
        }
        // A member no shape of which fits into its ring's inner rectangle
        // has no legal position either, whatever the ring's own.
        for ring in &self.rings {
            let (w, h) = (width(ring.inner), height(ring.inner));
            if let Some(m) = ring.members.iter().find(|&&m| {
                !self.shapes[m]
                    .iter()
                    .any(|f| width(f.bbox) <= w && height(f.bbox) <= h)
            }) {
                return Some(Outcome::Infeasible {
                    cause: Cause::NoLegalPosition { block: name(*m) },
                });
            }
        }
        for b in 0..self.shapes.len() {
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

    /// The length of every sequence the domain ranges over, in the order the
    /// exact search enumerates them: the floorplan's `x` and `y`, then each
    /// island's sequence across its axis and the ranks of its pair items.
    fn sequences(&self) -> impl Iterator<Item = usize> + '_ {
        [self.items.len(); 2].into_iter().chain(
            self.islands
                .iter()
                .flat_map(|island| [island.pairs.len() + island.selfs.len(), island.pairs.len()])
                .chain(self.rings.iter().flat_map(|ring| [ring.items.len(); 2])),
        )
    }

    /// How many candidates the exact search measures: every variant choice
    /// with every sequence pair of the floorplan and of each island half.
    fn work(&self) -> u128 {
        self.sequences()
            .map(factorial)
            .chain([self.choices()])
            .fold(1, u128::saturating_mul)
    }

    /// How many ways the groups can select their shapes, saturating like `factorial`.
    fn choices(&self) -> u128 {
        self.groups
            .iter()
            .map(|g| self.shapes[g[0]].len() as u128)
            .fold(1, u128::saturating_mul)
    }

    /// Whether the exact search runs: a block has variants, and the domain
    /// is within [`MAX_EXACT_CANDIDATES`].
    fn exact(&self) -> bool {
        !self.groups.is_empty() && self.work() <= MAX_EXACT_CANDIDATES
    }
}

fn wirelength(
    model: &Model,
    state: &State,
    origins: &[(i64, i64)],
    facings: &[Orientation],
) -> i128 {
    model
        .nets
        .iter()
        .map(|net| {
            let mut box_of = (i64::MAX, i64::MAX, i64::MIN, i64::MIN);
            for &(b, k) in net {
                let pin = &model.shapes[b][state.chosen[b]].pins[k];
                let (ox, oy) = orient_point(pin.x, pin.y, facings[b]);
                let (x, y) = (ox + origins[b].0, oy + origins[b].1);
                box_of = (
                    box_of.0.min(x),
                    box_of.1.min(y),
                    box_of.2.max(x),
                    box_of.3.max(y),
                );
            }
            i128::from(box_of.2 - box_of.0) + i128::from(box_of.3 - box_of.1)
        })
        .sum()
}

/// What the placement still breaks, in the units the checker measures.
///
/// `holes` is each ring's cavity, placed, and `rooms` the rectangle each
/// member must lie inside, placed; absent for the other blocks.
fn penalties(
    model: &Model,
    rects: &[Rect],
    holes: &[Option<Rect>],
    rooms: &[Option<Rect>],
    dx: i64,
    dy: i64,
) -> i128 {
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
    // A member outside the rectangle its ring lets it occupy.
    for (&rect, room) in rects.iter().zip(rooms) {
        if let Some(room) = room {
            total += (area_of(rect) - overlap_area(rect, *room)) as i128;
        }
    }
    if model.outline.is_some() || !model.keep_outs.is_empty() {
        // A ring's walls alone are material: its cavity covers nothing.
        for (&rect, &hole) in rects.iter().zip(holes) {
            let rect = moved(rect, dx, dy);
            let hole = hole.map(|hole| moved(hole, dx, dy));
            if let Some(outline) = model.outline {
                let mut outside = area_of(rect) - overlap_area(rect, outline);
                if let Some(hole) = hole {
                    outside -= area_of(hole) - overlap_area(hole, outline);
                }
                total += outside as i128;
            }
            for keep_out in &model.keep_outs {
                let mut shared = overlap_area(rect, *keep_out);
                if let Some(hole) = hole {
                    shared -= overlap_area(hole, *keep_out);
                }
                total += shared as i128;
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

/// Packs the state with its selected shapes and measures it. The cost is the
/// penalty, then the bounding-box area and the scaled wirelength.
fn evaluate(model: &Model, state: &State) -> Evaluation {
    let count = model.shapes.len();
    let blocks: Vec<Rect> = (0..count)
        .map(|b| model.shapes[b][state.chosen[b]].bbox)
        .collect();
    let halves: Vec<packing::Half> = model
        .islands
        .iter()
        .zip(&state.halves)
        .map(|(island, (x, rank))| {
            let y = half_y(x, rank, island.pairs.len());
            let mut half = packing::half(
                x,
                &y,
                &model.sizes(&blocks, island),
                &island.base,
                2 * island.outer,
                island.outer,
            );
            // A centred block fixes the parity. Otherwise the farthest edge
            // gives the narrowest island. Rounding up preserves every chain
            // because pair widths and across-axis gaps are doubled.
            let parity = island
                .selfs
                .first()
                .map_or(half.across, |&s| extent(blocks[s], island.axis))
                % 2;
            for near in &mut half.near[..island.pairs.len()] {
                *near += (*near + parity) % 2;
            }
            half.across += (half.across + parity) % 2;
            half
        })
        .collect();
    let sizes: Vec<(i64, i64)> = model
        .items
        .iter()
        .map(|item| match item {
            Item::Block(b) => (width(blocks[*b]), height(blocks[*b])),
            Item::Island(k) => match model.islands[*k].axis {
                Axis::Vertical => (halves[*k].across, halves[*k].length),
                Axis::Horizontal => (halves[*k].length, halves[*k].across),
            },
            Item::Ring(k) => (width(model.rings[*k].bbox), height(model.rings[*k].bbox)),
        })
        .collect();
    let positions = packing::pack(&state.x, &state.y, &sizes, &|i, j| {
        model.gap_between(model.items[i], model.items[j])
    });

    let mut origins = vec![(0, 0); count];
    let mut facings = vec![Orientation::None; count];
    let mut twice = vec![0; model.islands.len()];
    for (item, &at) in model.items.iter().zip(&positions) {
        match *item {
            Item::Block(b) => origins[b] = (at.0 - blocks[b].x0, at.1 - blocks[b].y0),
            Item::Island(k) => {
                twice[k] = model.fill_island(k, &halves[k], at, &blocks, &mut origins, &mut facings)
            }
            Item::Ring(k) => model.fill_ring(
                k,
                &state.rooms[k],
                &halves,
                at,
                &blocks,
                &mut origins,
                &mut facings,
                &mut twice,
            ),
        }
    }

    let rects: Vec<Rect> = (0..count)
        .map(|b| moved(orient(blocks[b], facings[b]), origins[b].0, origins[b].1))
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
        i128::from(bounds.2 - bounds.0) * i128::from(bounds.3 - bounds.1)
    };
    let wirelength = wirelength(model, state, &origins, &facings);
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

    // A ring's walls alone are material: its cavity is left to its members.
    let block_area: i128 = blocks
        .iter()
        .zip(&model.holes)
        .map(|(&r, hole)| i128::from(area_of(r)) - hole.map_or(0, |hole| i128::from(area_of(hole))))
        .sum();
    let holes: Vec<Option<Rect>> = model
        .holes
        .iter()
        .zip(&origins)
        .map(|(hole, o)| hole.map(|hole| moved(hole, o.0, o.1)))
        .collect();
    let rooms: Vec<Option<Rect>> = (0..count)
        .map(|b| {
            model.ring_of[b].map(|k| {
                let ring = &model.rings[k];
                let o = origins[ring.block];
                moved(ring.inner, o.0, o.1)
            })
        })
        .collect();
    let penalty = penalties(model, &rects, &holes, &rooms, dx, dy) + excess;
    let objective = area.saturating_add(model.wire_weight.saturating_mul(wirelength));
    Evaluation {
        cost: Cost { penalty, objective },
        origins,
        facings,
        twice,
        at: (dx, dy),
        area,
        wirelength,
        dead_space: area - block_area,
        out_of_range: excess > 0,
    }
}

/// The placement document of a measured candidate: where each block goes and
/// which variant it takes.
fn document(model: &Model, state: &State, found: &Evaluation) -> Placement {
    let blocks: Vec<PlacedBlock> = (0..model.shapes.len())
        .map(|b| PlacedBlock {
            id: model.problem.blocks[b].id.clone(),
            x: found.origins[b].0 + found.at.0,
            y: found.origins[b].1 + found.at.1,
            orientation: found.facings[b],
            variant_id: model.shapes[b][state.chosen[b]]
                .variant
                .map(|v| model.problem.blocks[b].variants[v].variant_id.clone()),
        })
        .collect();
    let axes: Vec<AxisPosition> = found
        .twice
        .iter()
        .zip(&model.problem.symmetry_axes)
        .map(|(&t, axis)| {
            let t = t + match axis.axis {
                Axis::Vertical => 2 * found.at.0,
                Axis::Horizontal => 2 * found.at.1,
            };
            AxisPosition {
                id: axis.id.clone(),
                twice_position: t,
            }
        })
        .collect();
    Placement {
        schema: PLACEMENT_SCHEMA.to_owned(),
        dbu_nm: model.problem.dbu_nm,
        blocks,
        axes,
    }
}

/// The seeded search: simulated annealing for the move budget. It returns the
/// best state and the moves it made.
fn anneal(model: &Model, options: &Options) -> (State, u64) {
    let mut rng = Rng::new(options.seed);
    let mut current = model.initial_state();
    let mut current_eval = evaluate(model, &current);
    let mut temperature = current_eval.cost.objective.max(1);
    let mut best = current.clone();
    let mut best_cost = current_eval.cost;
    let stage = (options.moves / COOLING_STAGES).max(1);
    let stall = (options.moves / STALL_DIVISOR).max(1);
    let mut since_best = 0;
    let mut moves_used = 0;
    while moves_used < options.moves && !model.items.is_empty() {
        if moves_used > 0 && moves_used % stage == 0 {
            temperature = (temperature * 3 / 4).max(1);
        }
        let movement = propose(model, &mut current, &mut rng);
        let trial = evaluate(model, &current);
        let accepted = trial.cost <= current_eval.cost
            || (rng.next() >> 32)
                < exp_neg(trial.cost.rise(current_eval.cost, model.big), temperature);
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
            undo(model, &mut current, movement);
        }
        since_best += 1;
        if since_best >= stall {
            break;
        }
    }
    (best, moves_used)
}

/// The exact search: every candidate of the domain, in the order stated in
/// `docs/formats.md`. The first with the least cost wins.
fn exhaustive(model: &Model) -> State {
    let mut state = model.initial_state();
    // Every sequence of the domain as the table of its permutations, in the
    // order of `sequences`. Within a variant choice, the last varies fastest.
    let tables: Vec<Vec<Vec<usize>>> = model.sequences().map(permutations).collect();
    let lengths: Vec<usize> = tables.iter().map(Vec::len).collect();
    let counts: Vec<usize> = model
        .groups
        .iter()
        .map(|g| model.shapes[g[0]].len())
        .collect();
    let mut choice = vec![0; counts.len()];
    let mut index = vec![0; tables.len()];
    let mut best: Option<(Cost, State)> = None;
    // The variant choices vary slowest, the last group fastest.
    loop {
        for (group, &c) in model.groups.iter().zip(&choice) {
            for &b in group {
                state.chosen[b] = c;
            }
        }
        // A choice under which no axis position centres every self-symmetric
        // block has no legal candidate, whatever the sequences.
        if model.centred(&state) {
            index.fill(0);
            loop {
                let mut sequence = tables.iter().zip(&index).map(|(t, &i)| &t[i]);
                state
                    .x
                    .clone_from(sequence.next().expect("the floorplan's x"));
                state
                    .y
                    .clone_from(sequence.next().expect("the floorplan's y"));
                for (x, rank) in &mut state.halves {
                    x.clone_from(sequence.next().expect("an island's sequence"));
                    rank.clone_from(sequence.next().expect("its ranks"));
                }
                for (x, y) in &mut state.rooms {
                    x.clone_from(sequence.next().expect("a ring's sequence"));
                    y.clone_from(sequence.next().expect("a ring's other sequence"));
                }
                let cost = evaluate(model, &state).cost;
                if best.as_ref().is_none_or(|(c, _)| cost < *c) {
                    best = Some((cost, state.clone()));
                }
                if !step(&mut index, &lengths) {
                    break;
                }
            }
        }
        if !step(&mut choice, &counts) {
            break;
        }
    }
    best.map_or(state, |(_, best)| best)
}

/// Advances an index for each length in `lengths` to the next position, the
/// last index varying fastest, and says whether any position remains.
fn step(index: &mut [usize], lengths: &[usize]) -> bool {
    for (i, &len) in index.iter_mut().zip(lengths).rev() {
        *i += 1;
        if *i < len {
            return true;
        }
        *i = 0;
    }
    false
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
    let shape_moves = usize::from(!model.movable.is_empty());
    let room_moves = usize::from(!model.rings.is_empty()) * 2;
    let kinds =
        2 + island_moves + shape_moves + room_moves + usize::from(!model.keep_outs.is_empty());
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
        kind if kind < 2 + island_moves + room_moves => {
            // Two items of a ring's cavity change order.
            let k = rng.below(model.rings.len());
            let (x, y) = &mut state.rooms[k];
            let in_y = kind == 2 + island_moves + 1;
            let (i, j) = two(rng, if in_y { y.len() } else { x.len() });
            if in_y {
                y.swap(i, j);
            } else {
                x.swap(i, j);
            }
            Movement::Room(k, i, j, in_y)
        }
        kind if kind < 2 + island_moves + room_moves + shape_moves => {
            // A group with a choice takes another of its shapes at random.
            let g = model.movable[rng.below(model.movable.len())];
            let group = &model.groups[g];
            let count = model.shapes[group[0]].len();
            let from = state.chosen[group[0]];
            let other = rng.below(count - 1);
            let to = if other >= from { other + 1 } else { other };
            for &b in group {
                state.chosen[b] = to;
            }
            // A shape under which no axis position centres every
            // self-symmetric block is never legal: the move has nothing to change.
            if !model.centred(state) {
                for &b in group {
                    state.chosen[b] = from;
                }
                return Movement::Stay;
            }
            Movement::Shape(g, from)
        }
        _ => {
            let span = (2 * model.nudge + 1) as u64;
            let (dx, dy) = (
                rng.below_wide(span) as i64 - model.nudge,
                rng.below_wide(span) as i64 - model.nudge,
            );
            state.shift = (state.shift.0 + dx, state.shift.1 + dy);
            Movement::Nudge(dx, dy)
        }
    }
}

fn undo(model: &Model, state: &mut State, movement: Movement) {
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
        Movement::Room(k, i, j, in_y) => {
            let (x, y) = &mut state.rooms[k];
            if in_y {
                y.swap(i, j)
            } else {
                x.swap(i, j)
            }
        }
        Movement::Shape(g, from) => {
            for &b in &model.groups[g] {
                state.chosen[b] = from;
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

    /// A block of `variants`, each `(id, width, height)` from `(0, 0)`.
    fn varied(id: &str, shapes: &[(&str, i64, i64)]) -> String {
        let shapes: Vec<String> = shapes
            .iter()
            .map(|(v, w, h)| {
                format!(
                    "{{\"variant_id\": \"{v}\", \"bbox\": {{\"x0\": 0, \"y0\": 0, \"x1\": {w}, \"y1\": {h}}}}}"
                )
            })
            .collect();
        format!("{{\"id\": \"{id}\", \"variants\": [{}]}}", shapes.join(","))
    }

    fn model_of<'p>(problem: &'p Problem, plan: &LayoutPlan) -> Model<'p> {
        let index = validate::problem_index(problem, plan).unwrap();
        Model::new(problem, plan, &index)
    }

    #[test]
    fn the_helpers_of_the_exact_search_count_and_order_as_documented() {
        assert_eq!(
            (0..7).map(factorial).collect::<Vec<_>>(),
            [1, 1, 2, 6, 24, 120, 720]
        );
        assert_eq!(factorial(40), u128::MAX);
        assert_eq!(permutations(0), [Vec::<usize>::new()]);
        assert_eq!(permutations(1), [vec![0usize]]);
        assert_eq!(
            permutations(3),
            [
                [0, 1, 2],
                [0, 2, 1],
                [1, 0, 2],
                [1, 2, 0],
                [2, 0, 1],
                [2, 1, 0]
            ]
        );
        assert_eq!(permutations(6).len(), 720);

        let mut index = vec![0, 0, 0];
        let mut seen = vec![index.clone()];
        while step(&mut index, &[2, 1, 3]) {
            seen.push(index.clone());
        }
        assert_eq!(
            seen,
            [
                [0, 0, 0],
                [0, 0, 1],
                [0, 0, 2],
                [1, 0, 0],
                [1, 0, 1],
                [1, 0, 2]
            ]
        );

        let fraction_of = |num, den| Ratio::new(num, den).reduced();
        assert_eq!(
            fraction_of(265, 666),
            Fraction {
                numerator: 265,
                denominator: 666
            }
        );
        assert_eq!(
            fraction_of(240, 240),
            Fraction {
                numerator: 1,
                denominator: 1
            }
        );
        assert_eq!(
            fraction_of(0, 240),
            Fraction {
                numerator: 0,
                denominator: 1
            }
        );
        assert_eq!(
            fraction_of(802, 1332),
            Fraction {
                numerator: 401,
                denominator: 666
            }
        );
    }

    #[test]
    fn a_ring_is_one_item_with_a_floorplan_of_its_cavity() {
        // A ring around a free block and an island, with a block outside it.
        let plan = LayoutPlan::from_json(
            r#"{"device_groups": [
                {"id": "guard", "encloses": ["a", "p", "q"]},
                {"id": "a"}, {"id": "p"}, {"id": "q"}, {"id": "b"}]}"#,
        )
        .unwrap();
        let problem = Problem::from_json(&format!(
            "{{\"schema\": \"analog-pcell.problem/1\", \"dbu_nm\": 1, \"layout_plan\": \"p.json\",
              \"blocks\": [{{\"id\": \"guard\", \"bbox\": {{\"x0\": 0, \"y0\": 0, \"x1\": 100, \"y1\": 80}},
                           \"ring\": {{\"wall\": 5, \"clearance\": 3}}}},
                          {}, {}, {}, {}],
              \"min_spacing\": 2,
              \"spacings\": [{{\"a\": \"a\", \"b\": \"b\", \"min\": 20}}],
              \"symmetry_axes\": [{{\"id\": \"ax\", \"axis\": \"vertical\",
                                   \"pairs\": [{{\"a\": \"p\", \"b\": \"q\"}}]}}]}}",
            block("a", 10, 10),
            block("p", 6, 6),
            block("q", 6, 6),
            block("b", 8, 8)
        ))
        .unwrap();
        let model = model_of(&problem, &plan);
        // The floorplan holds the ring and the foreign block; the cavity's
        // floorplan holds `a` and the island, in that order.
        assert_eq!(model.items, [Item::Block(4), Item::Ring(0)]);
        assert_eq!(model.rings[0].items, [Item::Block(1), Item::Island(0)]);
        assert_eq!(model.rings[0].members, [1, 2, 3]);
        // Walls of 5 and a clearance of 3 leave 8..92 × 8..72 for the members.
        assert_eq!(
            model.rings[0].inner,
            Rect {
                x0: 8,
                y0: 8,
                x1: 92,
                y1: 72
            }
        );
        assert_eq!(model.sequences().collect::<Vec<_>>(), [2, 2, 1, 1, 2, 2]);
        assert_eq!(model.initial_state().rooms, vec![(vec![0, 1], vec![0, 1])]);
        // The foreign block keeps 20 from `a`, which is 8 behind the ring's
        // edge: 12 from the ring itself, and the plain 2 from every other item.
        assert_eq!(model.gap_between(Item::Block(4), Item::Ring(0)), 12);
        assert_eq!(model.gap_between(Item::Block(1), Item::Island(0)), 2);
        assert_eq!(model.gap_between(Item::Island(0), Item::Block(4)), 2);
    }

    #[test]
    fn the_domain_is_every_choice_with_every_sequence_pair() {
        // Two free blocks and an island of one pair and one centred block.
        let plan = layout_plan(&["a", "b", "p", "q", "s"]);
        let pair = [("x", 6, 10), ("y", 10, 6), ("z", 8, 8)];
        let problem = Problem::from_json(&format!(
            "{{\"schema\": \"analog-pcell.problem/1\", \"dbu_nm\": 1, \"layout_plan\": \"p.json\",
              \"blocks\": [{}, {}, {}, {}, {}],
              \"symmetry_axes\": [{{\"id\": \"ax\", \"axis\": \"vertical\",
                                   \"pairs\": [{{\"a\": \"p\", \"b\": \"q\"}}],
                                   \"self_symmetric\": [\"s\"]}}]}}",
            varied("a", &[("a0", 10, 10), ("a1", 6, 12)]),
            block("b", 10, 10),
            varied("p", &pair),
            varied("q", &pair),
            varied("s", &[("even", 8, 6), ("odd", 9, 6)])
        ))
        .unwrap();
        let model = model_of(&problem, &plan);
        assert_eq!(model.sequences().collect::<Vec<_>>(), [3, 3, 2, 1]);
        assert_eq!(model.choices(), 12);
        // The sequence pairs, the two orders of the island half and the choices.
        assert_eq!(model.work(), 36 * 2 * 12);
        assert!(model.exact());
        // The pair is one group, in axis order, then the others by block.
        assert_eq!(model.groups, vec![vec![2, 3], vec![0], vec![4]]);
        assert_eq!(model.movable, [0, 1, 2]);

        // A rigid problem is never the exact search's.
        let rigid = Problem::from_json(&format!(
            "{{\"schema\": \"analog-pcell.problem/1\", \"dbu_nm\": 1, \"layout_plan\": \"p.json\",
              \"blocks\": [{}, {}]}}",
            block("a", 10, 10),
            block("b", 10, 10)
        ))
        .unwrap();
        let rigid = model_of(&rigid, &layout_plan(&["a", "b"]));
        assert_eq!(rigid.work(), 4);
        assert!(!rigid.exact());

        // Four blocks of many shapes: (4!)^2 * shapes^4 candidates. The
        // bound lies between six and seven shapes each.
        let many = |shapes: usize| {
            let names: Vec<String> = (0..shapes).map(|i| format!("v{i}")).collect();
            let sizes: Vec<(&str, i64, i64)> = names
                .iter()
                .enumerate()
                .map(|(i, name)| (name.as_str(), 10 + i as i64, 10))
                .collect();
            let blocks: Vec<String> = ["a", "b", "c", "d"]
                .iter()
                .map(|id| varied(id, &sizes))
                .collect();
            format!(
                "{{\"schema\": \"analog-pcell.problem/1\", \"dbu_nm\": 1, \"layout_plan\": \"p.json\", \"blocks\": [{}]}}",
                blocks.join(",")
            )
        };
        let plan = layout_plan(&["a", "b", "c", "d"]);
        let text = many(6);
        let problem = Problem::from_json(&text).unwrap();
        let within = model_of(&problem, &plan);
        assert_eq!(within.work(), 576 * 1296);
        assert!(within.exact());
        let text = many(7);
        let problem = Problem::from_json(&text).unwrap();
        let beyond = model_of(&problem, &plan);
        assert_eq!(beyond.work(), 576 * 2401);
        assert!(beyond.work() > MAX_EXACT_CANDIDATES);
        assert!(!beyond.exact());
    }

    #[test]
    fn large_variant_products_cannot_enable_exact_search() {
        // 2^65 would wrap to zero in usize. 2^129 also exceeds u128.
        for (count, expected) in [(65, 1u128 << 65), (129, u128::MAX)] {
            let ids: Vec<_> = (0..count).map(|i| format!("b{i}")).collect();
            let ids: Vec<_> = ids.iter().map(String::as_str).collect();
            let plan = layout_plan(&ids);
            let blocks: Vec<_> = ids
                .iter()
                .map(|id| varied(id, &[("a", 10, 6), ("b", 6, 10)]))
                .collect();
            let problem = Problem::from_json(&format!(
                "{{\"schema\": \"analog-pcell.problem/1\", \"dbu_nm\": 1, \"layout_plan\": \"p.json\",
                  \"blocks\": [{}]}}",
                blocks.join(",")
            ))
            .unwrap();
            let model = model_of(&problem, &plan);
            assert!(!model.exact());
            assert_eq!(model.choices(), expected);
        }
    }
}
