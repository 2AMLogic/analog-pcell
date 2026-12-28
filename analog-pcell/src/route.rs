//! Matched-net routing over a two-layer grid.
//!
//! The grid is a maze in the sense of C. Y. Lee, "An algorithm for path
//! connections and its applications", IRE Transactions on Electronic Computers
//! EC-10(3), 1961: wires run between neighbouring nodes and a via joins the
//! two layers at a node. The search is a uniform-cost search (E. W. Dijkstra,
//! "A note on two problems in connexion with graphs", Numerische Mathematik 1,
//! 1959) whose cost is resistance: a track step costs its layer's sheet
//! resistance times the pitch over the width, and a layer change its via's
//! resistance over the number of via squares in parallel, all held exactly as
//! scaled integers. A net with several pins is routed a pin at a time, each
//! from the tree so far to the next pin, so the result is a tree.
//!
//! A net's width on each layer is chosen from its current: the least width
//! that carries it, the layer's own at least, and wide enough for the row of
//! vias at each layer change. The two nets of a pair take the same widths and
//! via count, those of the larger current. Obstacles, the grid and the
//! resistance all use the chosen widths.
//!
//! For each pair, `a` is routed on its side of the axis against the obstacles
//! and their mirror images, and `b` is the exact mirror image of the result.
//! The symmetrised obstacles make that valid: whatever `a` avoids, `b` avoids
//! too. When `a` has pins on both sides of the axis, when `b`'s pins are not
//! the mirror images of `a`'s, or when no route exists on the half-plane, both
//! nets are routed on their own and the pair is reported as not mirrored.
//!
//! With `routing.route_unpaired`, the nets in no pair are then routed one at a
//! time, in document order, against the real obstacles and every earlier
//! route. They come after the pairs, so they cannot disturb a mirrored one.
//!
//! Nothing here shares code with the route checker, so that it can judge the
//! result. Every number is an integer and ties are broken by node order, so
//! the same inputs give the same bytes on every platform.

use std::cmp::Reverse;
use std::collections::BinaryHeap;

use serde::Serialize;

use crate::error::{Document, InputError};
use crate::geometry::{orient, orient_point};
use crate::model::{
    Axis, LayoutPlan, Pin, PlacedBlock, Placement, Problem, Rect, Route, Routes, Routing, Segment,
    ViaChange, ROUTES_SCHEMA,
};
use crate::route_check::{self, Report as CheckReport};
use crate::validate::{self, Resolved, Widths};

/// Schema identifier of the report.
pub const ROUTE_SCHEMA: &str = "analog-pcell.route/1";
/// Most pairs one problem may declare.
pub const MAX_ROUTE_PAIRS: usize = 128;
/// Most nets a run routes: two per pair allowed by [`MAX_ROUTE_PAIRS`], and
/// with `routing.route_unpaired` the most nets the problem may have.
pub const MAX_ROUTE_NETS: usize = 2 * MAX_ROUTE_PAIRS;
/// Most segments one net's route may have.
pub const MAX_SEGMENTS: usize = 4096;
/// Most vias one net's route may have.
pub const MAX_VIAS: usize = 4096;
/// Most unrouted nets the report names; `not_routed_count` counts all of them.
pub const MAX_NOT_ROUTED: usize = 256;
/// Most grid nodes per layer the outline may hold.
pub const MAX_GRID_NODES: usize = 1 << 18;

/// How the router ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// Every net asked for was routed and checked.
    Routed,
    /// A net had no route when its turn came, or a route exceeded a document limit.
    Failed,
}

/// Why nothing is routed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Cause {
    /// No route was found for the net when its turn came, after these nets
    /// had taken theirs. Another order might have found one.
    NoRoute {
        /// The net.
        net: String,
        /// Nets routed before it, in order.
        after: Vec<String>,
    },
    /// The net's route has more segments or vias than a routes document holds.
    DocumentLimit {
        /// The net.
        net: String,
    },
}

/// Why a pair is not an exact mirror image.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Asymmetry {
    /// `a` has a pin on the axis, or pins on both sides of it, so its exact
    /// mirror image would meet it.
    CrossesAxis,
    /// The pins of `b` are not the mirror images of `a`'s.
    PinsDiffer,
    /// `a` has no route on its side against the obstacles and their mirror images.
    NoSymmetricRoute,
}

/// Wire length on one layer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Length {
    /// The routing layer.
    pub layer: String,
    /// Length in database units.
    pub length: i64,
}

/// Wire width on one layer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Width {
    /// The routing layer.
    pub layer: String,
    /// Width in database units.
    pub width: i64,
}

/// What a net's route weighs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct NetReport {
    /// The net.
    pub name: String,
    /// Length on each routing layer, in layer order.
    pub length: Vec<Length>,
    /// Number of via squares, several at a layer change when the current
    /// asks for them.
    pub vias: usize,
    /// Sum of every wire's resistance and of every layer change's, its vias
    /// in parallel, in microhms, rounded half up from the exact value. A
    /// tree has no single path resistance; this is the whole tree's.
    pub resistance_uohm: u128,
    /// Width on each routing layer, in layer order. Present when the net or
    /// its partner declares a `current`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub width: Option<Vec<Width>>,
    /// Via squares at each layer change. Present with `width`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vias_per_change: Option<usize>,
}

/// How a pair came out.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PairReport {
    /// The net routed first.
    pub a: String,
    /// Its partner.
    pub b: String,
    /// The symmetry axis.
    pub axis: String,
    /// True when `b` is the exact mirror image of `a`.
    pub mirrored: bool,
    /// Why not, when `mirrored` is false.
    pub asymmetry: Option<Asymmetry>,
    /// Absolute difference of the two resistances, in microhms.
    pub resistance_mismatch_uohm: u128,
}

/// The result of a run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Outcome {
    /// Every net asked for was routed; the checker's verdict on the routes is
    /// `check`.
    Routed {
        /// The routes, one per routed net, in routing order.
        routes: Routes,
        /// The same nets' lengths and resistances.
        nets: Vec<NetReport>,
        /// The pairs, in `routing.pairs` order.
        pairs: Vec<PairReport>,
        /// The route checker's verdict on `routes`.
        check: CheckReport,
        /// Nets of the problem left unrouted, at most `MAX_NOT_ROUTED` of
        /// them: those in no pair, none with `routing.route_unpaired`.
        not_routed: Vec<String>,
        /// How many nets are left unrouted.
        not_routed_count: usize,
    },
    /// Nothing is routed.
    Failed {
        /// Why.
        cause: Cause,
    },
}

impl Outcome {
    /// How the router ended.
    pub fn status(&self) -> Status {
        match self {
            Outcome::Routed { .. } => Status::Routed,
            Outcome::Failed { .. } => Status::Failed,
        }
    }
}

/// The router's report.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Report {
    /// [`ROUTE_SCHEMA`].
    pub schema: &'static str,
    /// Listing limit of `not_routed`, [`MAX_NOT_ROUTED`].
    pub max_not_routed: usize,
    /// What it found.
    pub outcome: Outcome,
}

/// Routes every pair of the problem about its axis, then, with
/// `routing.route_unpaired`, every other net, and checks the result.
///
/// Pins and wires meet only on grid nodes, so every pin on a net must be a
/// node of the routing grid, and the grid must mirror onto itself about every
/// axis that has a pair; both are input errors. The outline is the routing
/// region. Nets are routed in `routing.pairs` order, `a` before `b`, and the
/// unpaired ones after them in `problem.nets` order; a net
/// that finds no route when its turn comes fails the whole run, and the
/// failure names the nets routed before it rather than claiming the problem
/// is impossible.
pub fn route(
    problem: &Problem,
    plan: &LayoutPlan,
    placement: &Placement,
) -> Result<Report, InputError> {
    let resolved = validate::resolve(problem, plan, placement)?;
    let routing = problem
        .routing
        .as_ref()
        .ok_or_else(|| InputError::new(Document::Problem, "routing", "needed to route"))?;
    let report = |outcome| Report {
        schema: ROUTE_SCHEMA,
        max_not_routed: MAX_NOT_ROUTED,
        outcome,
    };
    let paired: Vec<usize> = routing
        .pairs
        .iter()
        .flat_map(|p| [net_of(problem, &p.a), net_of(problem, &p.b)])
        .collect();
    // The nets routed on their own after the pairs, in document order.
    let unpaired: Vec<usize> = (0..problem.nets.len())
        .filter(|n| routing.route_unpaired && !paired.contains(n))
        .collect();
    let routed: Vec<usize> = paired.iter().chain(&unpaired).copied().collect();
    let declared = |net: usize| {
        problem.nets[net].current.is_some()
            || validate::partner_of(problem, net).is_some_and(|p| problem.nets[p].current.is_some())
    };
    // Every net is sized, so the pair's partner and the report agree; only
    // the routed nets are drawn, so only their widths get obstacles.
    let sizing: Vec<Sizing> = (0..problem.nets.len())
        .map(|n| {
            Sizing::new(
                routing,
                &validate::widths_for(routing, validate::current_of(problem, n)),
            )
        })
        .collect();
    let mut drawn: Vec<[i64; 2]> = routed.iter().map(|&n| sizing[n].width).collect();
    drawn.sort_unstable();
    drawn.dedup();
    let sizing = Gauges { sizing, drawn };
    let finish = |nets: Vec<NetReport>, pairs: Vec<PairReport>, routes: Vec<Route>| {
        let not_routed: Vec<String> = problem
            .nets
            .iter()
            .enumerate()
            .filter(|(i, _)| !routed.contains(i))
            .map(|(_, n)| n.name.clone())
            .collect();
        let not_routed_count = not_routed.len();
        let routes = Routes {
            schema: ROUTES_SCHEMA.to_owned(),
            dbu_nm: problem.dbu_nm,
            nets: routes,
        };
        Ok(report(Outcome::Routed {
            check: route_check::check_routes(problem, plan, placement, &routes)?,
            routes,
            nets,
            pairs,
            not_routed: not_routed.into_iter().take(MAX_NOT_ROUTED).collect(),
            not_routed_count,
        }))
    };
    let failed = |cause| Ok(report(Outcome::Failed { cause }));

    if routed.is_empty() && !routing.route_unpaired {
        return finish(Vec::new(), Vec::new(), Vec::new());
    }
    let outline = *problem.outline.as_ref().ok_or_else(|| {
        InputError::new(Document::Problem, "outline", "needed as the routing region")
    })?;
    let widest = routed.iter().fold(
        routing.layers[0].width.max(routing.layers[1].width),
        |w, &n| {
            w.max(sizing.sizing[n].width[0])
                .max(sizing.sizing[n].width[1])
        },
    );
    let grid = Grid::new(routing, outline, widest)?;
    let axes = Axes::new(problem, routing, &resolved, &grid)?;
    let pins = Pins::new(problem, routing, &resolved, &grid)?;
    let mut board = Board::new(problem, routing, &resolved, &axes, pins, grid, &sizing);

    let mut nets: Vec<NetReport> = Vec::new();
    let mut pairs: Vec<PairReport> = Vec::new();
    let mut routes: Vec<Route> = Vec::new();
    let mut done: Vec<String> = Vec::new();
    for pair in &routing.pairs {
        let (ia, ib) = (net_of(problem, &pair.a), net_of(problem, &pair.b));
        let slot = axes.slot(problem, &pair.axis);
        let axis = &axes.list[slot];
        let side = board.pins.side(ia, axis, &board.grid);
        let mut asymmetry = None;
        let mut independent = true;
        if let Some(side) = side {
            if board.pins.mirror(ia, ib, axis, &board.grid) {
                match board.route_net(ia, Set::Mirrored(slot), axis.range(side, &board.grid)) {
                    Ok((route_a, used_a)) => {
                        let mut route_b = mirror(&route_a, axis);
                        route_b.name = pair.b.clone();
                        let used_b: Vec<usize> = used_a
                            .iter()
                            .filter_map(|&v| board.grid.mirror(v, axis))
                            .collect();
                        board.reserve(&used_a, ia);
                        board.reserve(&used_b, ib);
                        let exact = board.resistance(ia, &route_a);
                        nets.push(net_report(
                            routing,
                            sizing.sizing[ia],
                            declared(ia),
                            &problem.nets[ia].name,
                            &route_a,
                            exact,
                        ));
                        nets.push(net_report(
                            routing,
                            sizing.sizing[ib],
                            declared(ib),
                            &problem.nets[ib].name,
                            &route_b,
                            exact,
                        ));
                        routes.push(route_a);
                        routes.push(route_b);
                        pairs.push(PairReport {
                            a: pair.a.clone(),
                            b: pair.b.clone(),
                            axis: pair.axis.clone(),
                            mirrored: true,
                            asymmetry: None,
                            resistance_mismatch_uohm: 0,
                        });
                        done.push(pair.a.clone());
                        done.push(pair.b.clone());
                        independent = false;
                    }
                    Err(cause) if matches!(cause, Cause::DocumentLimit { .. }) => {
                        return failed(cause)
                    }
                    Err(_) => asymmetry = Some(Asymmetry::NoSymmetricRoute),
                }
            } else {
                asymmetry = Some(Asymmetry::PinsDiffer);
            }
        } else {
            asymmetry = Some(Asymmetry::CrossesAxis);
        }
        if independent {
            let (route_a, used_a) =
                match board.route_net(ia, Set::Real, (Range::all(), Range::all())) {
                    Ok(found) => found,
                    Err(cause) => return failed(with_after(cause, &done)),
                };
            board.reserve(&used_a, ia);
            done.push(pair.a.clone());
            let (route_b, used_b) =
                match board.route_net(ib, Set::Real, (Range::all(), Range::all())) {
                    Ok(found) => found,
                    Err(cause) => return failed(with_after(cause, &done)),
                };
            board.reserve(&used_b, ib);
            done.push(pair.b.clone());
            let (ea, eb) = (
                board.resistance(ia, &route_a),
                board.resistance(ib, &route_b),
            );
            nets.push(net_report(
                routing,
                sizing.sizing[ia],
                declared(ia),
                &problem.nets[ia].name,
                &route_a,
                ea,
            ));
            nets.push(net_report(
                routing,
                sizing.sizing[ib],
                declared(ib),
                &problem.nets[ib].name,
                &route_b,
                eb,
            ));
            routes.push(route_a);
            routes.push(route_b);
            pairs.push(PairReport {
                a: pair.a.clone(),
                b: pair.b.clone(),
                axis: pair.axis.clone(),
                mirrored: false,
                asymmetry,
                resistance_mismatch_uohm: round(ea.abs_diff(eb), sizing.sizing[ia].scale),
            });
        }
    }
    for &n in &unpaired {
        let (route, used) = match board.route_net(n, Set::Real, (Range::all(), Range::all())) {
            Ok(found) => found,
            Err(cause) => return failed(with_after(cause, &done)),
        };
        board.reserve(&used, n);
        done.push(problem.nets[n].name.clone());
        let exact = board.resistance(n, &route);
        nets.push(net_report(
            routing,
            sizing.sizing[n],
            declared(n),
            &problem.nets[n].name,
            &route,
            exact,
        ));
        routes.push(route);
    }
    finish(nets, pairs, routes)
}

/// Gives a no-route failure the nets that were routed before it.
fn with_after(cause: Cause, done: &[String]) -> Cause {
    match cause {
        Cause::NoRoute { net, .. } => Cause::NoRoute {
            net,
            after: done.to_vec(),
        },
        other => other,
    }
}

fn net_of(problem: &Problem, name: &str) -> usize {
    problem
        .nets
        .iter()
        .position(|n| n.name == name)
        .expect("validated")
}

fn net_report(
    routing: &Routing,
    sizing: Sizing,
    declared: bool,
    name: &str,
    route: &Route,
    exact: u128,
) -> NetReport {
    let layer = |l: usize| routing.layers[l].id.clone();
    let length = |l: usize| -> i64 {
        route
            .segments
            .iter()
            .filter(|s| s.layer == layer(l))
            .map(|s| (s.x1 - s.x0).abs() + (s.y1 - s.y0).abs())
            .sum()
    };
    NetReport {
        name: name.to_owned(),
        length: (0..2)
            .map(|l| Length {
                layer: layer(l),
                length: length(l),
            })
            .collect(),
        vias: route.vias.iter().map(|v| v.count).sum(),
        resistance_uohm: round(exact, sizing.scale),
        width: declared.then(|| {
            (0..2)
                .map(|l| Width {
                    layer: layer(l),
                    width: sizing.width[l],
                })
                .collect()
        }),
        vias_per_change: declared.then_some(sizing.count),
    }
}

/// Exact resistances are microhms times the scale; round half up.
fn round(exact: u128, scale: u128) -> u128 {
    (exact + scale / 2) / scale
}

/// The mirror image of a route about an axis.
fn mirror(route: &Route, axis: &AxisInfo) -> Route {
    let flip = |x: i64| axis.twice - x;
    Route {
        name: route.name.clone(),
        segments: route
            .segments
            .iter()
            .map(|s| {
                let (x0, y0, x1, y1) = if axis.vertical {
                    (flip(s.x0), s.y0, flip(s.x1), s.y1)
                } else {
                    (s.x0, flip(s.y0), s.x1, flip(s.y1))
                };
                Segment {
                    layer: s.layer.clone(),
                    x0: x0.min(x1),
                    y0: y0.min(y1),
                    x1: x0.max(x1),
                    y1: y0.max(y1),
                    width: s.width,
                }
            })
            .collect(),
        vias: route
            .vias
            .iter()
            .map(|v| ViaChange {
                x: if axis.vertical { flip(v.x) } else { v.x },
                y: if axis.vertical { v.y } else { flip(v.y) },
                count: v.count,
            })
            .collect(),
    }
}

/// Which obstacles a search sees.
#[derive(Clone, Copy)]
enum Set {
    Real,
    Mirrored(usize),
}

/// A half-open band of node indices a search may use.
#[derive(Clone, Copy)]
struct Range {
    low: i64,
    high: i64,
}

impl Range {
    fn all() -> Self {
        Range {
            low: i64::MIN,
            high: i64::MAX,
        }
    }

    fn holds(&self, index: i64) -> bool {
        self.low <= index && index <= self.high
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Low,
    High,
}

/// One symmetry axis that has a pair, as the grid sees it.
#[derive(Clone)]
struct AxisInfo {
    vertical: bool,
    twice: i64,
    /// Node index `i` across the axis maps to `c - i`.
    c: i64,
}

impl AxisInfo {
    /// The columns and rows a mirrored route of `side` may use: those that
    /// map onto the grid, on that side of the axis.
    fn range(&self, side: Side, grid: &Grid) -> (Range, Range) {
        let half = |count: usize| {
            let count = count as i64;
            let (low, high) = ((self.c - (count - 1)).max(0), self.c.min(count - 1));
            match side {
                Side::Low => Range {
                    low,
                    high: high.min((self.c - 1).div_euclid(2)),
                },
                Side::High => Range {
                    low: low.max(self.c.div_euclid(2) + 1),
                    high,
                },
            }
        };
        if self.vertical {
            (half(grid.cols), Range::all())
        } else {
            (Range::all(), half(grid.rows))
        }
    }
}

/// The axes that have a pair, one slot each.
struct Axes {
    list: Vec<AxisInfo>,
    /// Problem axis index to slot.
    slots: Vec<Option<usize>>,
}

impl Axes {
    fn new(
        problem: &Problem,
        routing: &Routing,
        resolved: &Resolved<'_>,
        grid: &Grid,
    ) -> Result<Self, InputError> {
        let mut slots = vec![None; problem.symmetry_axes.len()];
        let mut list = Vec::new();
        for pair in &routing.pairs {
            let k = problem
                .symmetry_axes
                .iter()
                .position(|a| a.id == pair.axis)
                .expect("validated");
            if slots[k].is_some() {
                continue;
            }
            let vertical = problem.symmetry_axes[k].axis == Axis::Vertical;
            let twice = resolved.axes[k];
            let origin = if vertical { grid.x } else { grid.y };
            if (twice - 2 * origin) % grid.pitch != 0 {
                return Err(InputError::new(
                    Document::Problem,
                    "routing.grid",
                    format!(
                        "does not mirror about axis \"{}\"; no node maps to a node",
                        pair.axis
                    ),
                ));
            }
            list.push(AxisInfo {
                vertical,
                twice,
                c: (twice - 2 * origin) / grid.pitch,
            });
            slots[k] = Some(list.len() - 1);
        }
        Ok(Axes { list, slots })
    }

    fn slot(&self, problem: &Problem, id: &str) -> usize {
        let k = problem
            .symmetry_axes
            .iter()
            .position(|a| a.id == id)
            .expect("validated");
        self.slots[k].expect("has a pair")
    }
}

/// The placed bounding box of a block.
fn placed(block: Rect, at: &PlacedBlock) -> Rect {
    let r = orient(block, at.orientation);
    Rect {
        x0: r.x0 + at.x,
        y0: r.y0 + at.y,
        x1: r.x1 + at.x,
        y1: r.y1 + at.y,
    }
}

/// A pin's position in the placed frame.
fn placed_pin(pin: &Pin, at: &PlacedBlock) -> (i64, i64) {
    let (x, y) = orient_point(pin.x, pin.y, at.orientation);
    (x + at.x, y + at.y)
}

fn doubled(r: Rect) -> [i64; 4] {
    [2 * r.x0, 2 * r.y0, 2 * r.x1, 2 * r.y1]
}

/// `a / b` rounded up, for `b > 0`.
fn ceil_div(a: i64, b: i64) -> i64 {
    -(-a).div_euclid(b)
}

/// Smallest node index whose doubled coordinate plus `shift` may exceed `bound`.
fn above(bound: i64, shift: i64, origin: i64, pitch: i64) -> i64 {
    (bound - shift - 2 * origin).div_euclid(2 * pitch) - 1
}

/// Largest node index whose doubled coordinate plus `shift` may be below `bound`.
fn below(bound: i64, shift: i64, origin: i64, pitch: i64) -> i64 {
    (bound - shift - 2 * origin).div_euclid(2 * pitch) + 1
}

/// Clamps a loose index range to the grid.
fn between(low: i64, high: i64, count: usize) -> Option<(usize, usize)> {
    let low = low.max(0);
    let high = high.min(count as i64 - 1);
    (low <= high).then_some((low as usize, high as usize))
}

/// The node grid.
struct Grid {
    pitch: i64,
    /// x of column 0.
    x: i64,
    /// y of row 0.
    y: i64,
    cols: usize,
    rows: usize,
    nodes: usize,
    spacing: [i64; 2],
}

impl Grid {
    /// The nodes whose wire of the widest width any net draws fits inside
    /// the outline.
    fn new(routing: &Routing, outline: Rect, widest: i64) -> Result<Self, InputError> {
        let (pitch, gx, gy) = (routing.grid.pitch, routing.grid.x, routing.grid.y);
        let spacing = [routing.layers[0].spacing, routing.layers[1].spacing];
        let span = |lo: i64, hi: i64, origin: i64| {
            let first = ceil_div(2 * lo + widest - 2 * origin, 2 * pitch);
            let last = (2 * hi - widest - 2 * origin).div_euclid(2 * pitch);
            (origin + first * pitch, (last - first + 1).max(0))
        };
        let (x, cols) = span(outline.x0, outline.x1, gx);
        let (y, rows) = span(outline.y0, outline.y1, gy);
        let nodes = cols.saturating_mul(rows);
        if nodes == 0 {
            return Err(InputError::new(
                Document::Problem,
                "outline",
                "holds no routing grid node",
            ));
        }
        if nodes > MAX_GRID_NODES as i64 {
            return Err(InputError::new(
                Document::Problem,
                "routing.grid",
                format!("the outline holds {nodes} nodes per layer, at most {MAX_GRID_NODES}"),
            ));
        }
        let (cols, rows, nodes) = (cols as usize, rows as usize, nodes as usize);
        Ok(Grid {
            pitch,
            x,
            y,
            cols,
            rows,
            nodes,
            spacing,
        })
    }

    /// The column of a coordinate, when it is one.
    fn column(&self, x: i64) -> Option<usize> {
        self.index(x - self.x, self.cols)
    }

    /// The row of a coordinate, when it is one.
    fn row(&self, y: i64) -> Option<usize> {
        self.index(y - self.y, self.rows)
    }

    fn index(&self, offset: i64, count: usize) -> Option<usize> {
        if offset.rem_euclid(self.pitch) != 0 {
            return None;
        }
        let i = offset.div_euclid(self.pitch);
        (0..count as i64).contains(&i).then_some(i as usize)
    }

    fn cx(&self, i: usize) -> i64 {
        self.x + self.pitch * i as i64
    }

    fn cy(&self, j: usize) -> i64 {
        self.y + self.pitch * j as i64
    }

    fn flat(&self, layer: usize, i: usize, j: usize) -> usize {
        layer * self.nodes + j * self.cols + i
    }

    fn unflat(&self, flat: usize) -> (usize, usize, usize) {
        let (layer, rest) = (flat / self.nodes, flat % self.nodes);
        (layer, rest % self.cols, rest / self.cols)
    }

    /// The node that mirrors `flat` about the axis, when it is on the grid.
    fn mirror(&self, flat: usize, axis: &AxisInfo) -> Option<usize> {
        let (layer, i, j) = self.unflat(flat);
        let (count, index) = if axis.vertical {
            (self.cols, i as i64)
        } else {
            (self.rows, j as i64)
        };
        let m = axis.c - index;
        (0..count as i64).contains(&m).then(|| {
            if axis.vertical {
                self.flat(layer, m as usize, j)
            } else {
                self.flat(layer, i, m as usize)
            }
        })
    }
}

const NODE: u8 = 1;
const EAST: u8 = 2;
const NORTH: u8 = 4;
const FREE: i32 = -1;
/// Owner of a node reserved for a mirror image that nothing drew.
const PHANTOM: i32 = -2;

/// What a search must avoid: fixed obstacles, one set per pair of widths the
/// nets draw, and the nodes other nets own.
struct Obstacles {
    /// The fixed bits for each distinct `[width on layer 0, width on layer 1]`.
    fixed: Vec<([i64; 2], Vec<u8>)>,
    owner: Vec<i32>,
}

impl Obstacles {
    fn new(grid: &Grid, drawn: &[[i64; 2]]) -> Self {
        Obstacles {
            fixed: drawn
                .iter()
                .map(|&w| (w, vec![0; 2 * grid.nodes]))
                .collect(),
            owner: vec![FREE; 2 * grid.nodes],
        }
    }

    fn bits(&self, width: [i64; 2]) -> &[u8] {
        &self
            .fixed
            .iter()
            .find(|(w, _)| *w == width)
            .expect("every net's widths are drawn")
            .1
    }

    /// Blocks every node and edge whose wire of `width` on `layer` meets the
    /// doubled rectangle `r`, except the nodes in `exempt`. Touching is allowed.
    fn mark(&mut self, grid: &Grid, layer: usize, width: [i64; 2], r: [i64; 4], exempt: &[usize]) {
        let bits = &mut self
            .fixed
            .iter_mut()
            .find(|(w, _)| *w == width)
            .expect("every net's widths are drawn")
            .1;
        let (w, p) = (width[layer], grid.pitch);
        let (x_lo, x_hi) = (above(r[0], w, grid.x, p), below(r[2], -w, grid.x, p));
        let (y_lo, y_hi) = (above(r[1], w, grid.y, p), below(r[3], -w, grid.y, p));
        let meets_node = |cx: i64, cy: i64| {
            2 * cx + w > r[0] && 2 * cx - w < r[2] && 2 * cy + w > r[1] && 2 * cy - w < r[3]
        };
        if let Some((il, ih)) = between(x_lo, x_hi, grid.cols) {
            if let Some((jl, jh)) = between(y_lo, y_hi, grid.rows) {
                for j in jl..=jh {
                    for i in il..=ih {
                        let (cx, cy) = (grid.cx(i), grid.cy(j));
                        if meets_node(cx, cy) {
                            let v = grid.flat(layer, i, j);
                            if !exempt.contains(&v) {
                                bits[v] |= NODE;
                            }
                        }
                    }
                }
            }
        }
        // An east edge spans columns i and i + 1; a north edge rows j and j + 1.
        if let Some((jl, jh)) = between(y_lo, y_hi, grid.rows) {
            if let Some((il, ih)) = between(
                above(r[0], 2 * p, grid.x, p),
                below(r[2], 0, grid.x, p),
                grid.cols - 1,
            ) {
                for j in jl..=jh {
                    let cy = grid.cy(j);
                    if 2 * cy + w > r[1] && 2 * cy - w < r[3] {
                        for i in il..=ih {
                            let cx = grid.cx(i);
                            if 2 * cx + 2 * p > r[0] && 2 * cx < r[2] {
                                bits[grid.flat(layer, i, j)] |= EAST;
                            }
                        }
                    }
                }
            }
        }
        if let Some((il, ih)) = between(x_lo, x_hi, grid.cols) {
            if let Some((jl, jh)) = between(
                above(r[1], 2 * p, grid.y, p),
                below(r[3], 0, grid.y, p),
                grid.rows - 1,
            ) {
                for i in il..=ih {
                    let cx = grid.cx(i);
                    if 2 * cx + w > r[0] && 2 * cx - w < r[2] {
                        for j in jl..=jh {
                            let cy = grid.cy(j);
                            if 2 * cy + 2 * p > r[1] && 2 * cy < r[3] {
                                bits[grid.flat(layer, i, j)] |= NORTH;
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Every net's sizing, and the distinct pairs of widths the router draws.
struct Gauges {
    /// Per net.
    sizing: Vec<Sizing>,
    /// Sorted and deduplicated: one obstacle set is built for each.
    drawn: Vec<[i64; 2]>,
}

/// One net's wire widths and via count, with the exact costs they give.
#[derive(Clone, Copy)]
struct Sizing {
    /// Width on each layer.
    width: [i64; 2],
    /// Via squares at each layer change.
    count: usize,
    /// The width stated on each layer's segments: `Some` when it differs
    /// from the layer's own.
    drawn: [Option<i64>; 2],
    /// Resistance of one database unit of wire on each layer, exact:
    /// microhms times `scale`.
    per_unit: [u128; 2],
    /// Resistance of one layer change, its vias in parallel, exact:
    /// microhms times `scale`.
    via: u128,
    /// Exact resistances are microhms times this: the widths' product times
    /// the via count.
    scale: u128,
}

impl Sizing {
    fn new(routing: &Routing, widths: &Widths) -> Self {
        let fit = |v: i128| i64::try_from(v).expect("validated");
        let width = [fit(widths.width[0]), fit(widths.width[1])];
        let count = usize::try_from(widths.count).expect("validated");
        let sheet = |l: usize| routing.layers[l].sheet_resistance as u128;
        let (w0, w1, n) = (width[0] as u128, width[1] as u128, count as u128);
        Sizing {
            drawn: [
                (width[0] != routing.layers[0].width).then_some(width[0]),
                (width[1] != routing.layers[1].width).then_some(width[1]),
            ],
            per_unit: [sheet(0) * 1000 * w1 * n, sheet(1) * 1000 * w0 * n],
            via: routing.via.resistance as u128 * 1000 * w0 * w1,
            scale: w0 * w1 * n,
            width,
            count,
        }
    }

    /// Resistance of one track step on layer `l`, in milliohms times the
    /// scale: what the search adds up.
    fn step(&self, l: usize, pitch: i64) -> u128 {
        self.per_unit[l] / 1000 * pitch as u128
    }

    /// Resistance of one layer change in milliohms times the scale.
    fn change(&self) -> u128 {
        self.via / 1000
    }
}

/// The obstacles of a grid under one mirror: none, or one axis.
enum Symmetry {
    None,
    About(usize),
}

/// Every pin on a net, as a node; the flat index carries its layer.
struct Pins {
    nets: Vec<Vec<usize>>,
}

impl Pins {
    fn new(
        problem: &Problem,
        routing: &Routing,
        resolved: &Resolved<'_>,
        grid: &Grid,
    ) -> Result<Self, InputError> {
        let layer_of = |pin: &Pin| -> usize {
            routing
                .layers
                .iter()
                .position(|l| Some(&l.id) == pin.layer.as_ref())
                .expect("validated")
        };
        let mut nets = vec![Vec::new(); problem.nets.len()];
        for (n, net) in problem.nets.iter().enumerate() {
            for (k, p) in net.pins.iter().enumerate() {
                let b = resolved.blocks[p.block.as_str()];
                let pin = resolved.shapes[b]
                    .pins
                    .iter()
                    .find(|q| q.name == p.pin)
                    .expect("validated");
                let (x, y) = placed_pin(pin, resolved.placed[b]);
                let Some((i, j)) = grid.column(x).zip(grid.row(y)) else {
                    return Err(InputError::new(
                        Document::Problem,
                        format!("nets[{n}].pins[{k}]"),
                        format!(
                            "pin \"{}\" of block \"{}\" is at ({x}, {y}), which is not a routing grid node",
                            p.pin, p.block
                        ),
                    ));
                };
                nets[n].push(grid.flat(layer_of(pin), i, j));
            }
        }
        Ok(Pins { nets })
    }

    /// The side of the axis every pin of the net is on, when they share one.
    fn side(&self, net: usize, axis: &AxisInfo, grid: &Grid) -> Option<Side> {
        let mut side: Option<Side> = None;
        for &v in &self.nets[net] {
            let (_, i, j) = grid.unflat(v);
            let index = (if axis.vertical { i } else { j }) as i64;
            let here = match (2 * index).cmp(&axis.c) {
                std::cmp::Ordering::Less => Side::Low,
                std::cmp::Ordering::Greater => Side::High,
                std::cmp::Ordering::Equal => return None,
            };
            match side {
                None => side = Some(here),
                Some(s) if s == here => {}
                Some(_) => return None,
            }
        }
        side
    }

    /// Whether `b`'s pins are the mirror images of `a`'s, including coincident pins.
    fn mirror(&self, a: usize, b: usize, axis: &AxisInfo, grid: &Grid) -> bool {
        if self.nets[a].len() != self.nets[b].len() {
            return false;
        }
        let Some(mut reflected) = self.nets[a]
            .iter()
            .map(|&v| grid.mirror(v, axis))
            .collect::<Option<Vec<_>>>()
        else {
            return false;
        };
        let mut partner = self.nets[b].clone();
        reflected.sort_unstable();
        partner.sort_unstable();
        reflected == partner
    }
}

/// The grid with its obstacle sets, and the search's working memory.
struct Board<'a> {
    problem: &'a Problem,
    routing: &'a Routing,
    pins: Pins,
    grid: Grid,
    /// Every net's widths and via count, and the pairs of widths drawn.
    gauges: &'a Gauges,
    real: Obstacles,
    /// Per axis slot, the obstacles and their mirror images about that axis.
    mirrored: Vec<Obstacles>,
    /// The axes the mirrored sets are about, by slot.
    axes: Vec<AxisInfo>,
    /// The tree of the net being routed, and the search's memory.
    working: Working,
}

impl<'a> Board<'a> {
    fn new(
        problem: &'a Problem,
        routing: &'a Routing,
        resolved: &Resolved<'_>,
        axes: &Axes,
        pins: Pins,
        grid: Grid,
        gauges: &'a Gauges,
    ) -> Self {
        let drawn = &gauges.drawn;
        let pin_nodes = |block: usize, layer: usize| -> Vec<usize> {
            resolved.shapes[block]
                .pins
                .iter()
                .filter(|pin| {
                    routing
                        .layers
                        .iter()
                        .position(|l| Some(&l.id) == pin.layer.as_ref())
                        == Some(layer)
                })
                .filter_map(|pin| {
                    let (x, y) = placed_pin(pin, resolved.placed[block]);
                    grid.column(x)
                        .zip(grid.row(y))
                        .map(|(i, j)| grid.flat(layer, i, j))
                })
                .collect()
        };
        let build = |symmetry: Symmetry| -> Obstacles {
            let mut set = Obstacles::new(&grid, drawn);
            let about = |v: usize| match symmetry {
                Symmetry::None => None,
                Symmetry::About(k) => grid.mirror(v, &axes.list[k]),
            };
            // Every width sees the obstacles, each inflated by its own wire.
            for &widths in drawn {
                for keep_out in &problem.keep_outs {
                    for layer in 0..2 {
                        let r = doubled(keep_out.rect);
                        set.mark(&grid, layer, widths, r, &[]);
                        if let Symmetry::About(k) = symmetry {
                            set.mark(&grid, layer, widths, flip_rect(r, &axes.list[k]), &[]);
                        }
                    }
                }
                for (b, block) in problem.blocks.iter().enumerate() {
                    let pad = |layer: usize| 2 * grid.spacing[layer];
                    let box_d = doubled(placed(*resolved.shapes[b].bbox, resolved.placed[b]));
                    for (layer, routing_layer) in routing.layers.iter().enumerate() {
                        if !block
                            .obstructs
                            .as_ref()
                            .expect("validated")
                            .contains(&routing_layer.id)
                        {
                            continue;
                        }
                        let around = [
                            box_d[0] - pad(layer),
                            box_d[1] - pad(layer),
                            box_d[2] + pad(layer),
                            box_d[3] + pad(layer),
                        ];
                        let exempt = pin_nodes(b, layer);
                        set.mark(&grid, layer, widths, around, &exempt);
                        if let Symmetry::About(k) = symmetry {
                            let far = exempt
                                .iter()
                                .filter_map(|&v| grid.mirror(v, &axes.list[k]))
                                .collect::<Vec<_>>();
                            set.mark(&grid, layer, widths, flip_rect(around, &axes.list[k]), &far);
                        }
                    }
                }
            }
            // A pin's mirror image is nobody's; then each pin is its net's.
            for pins in &pins.nets {
                for &v in pins {
                    if let Some(m) = about(v) {
                        if set.owner[m] == FREE {
                            set.owner[m] = PHANTOM;
                        }
                    }
                }
            }
            for (net, pins) in pins.nets.iter().enumerate() {
                for &v in pins {
                    set.owner[v] = net as i32;
                }
            }
            set
        };
        let real = build(Symmetry::None);
        let mirrored: Vec<Obstacles> = (0..axes.list.len())
            .map(|k| build(Symmetry::About(k)))
            .collect();
        let working = Working::new(grid.nodes);
        Board {
            problem,
            routing,
            pins,
            grid,
            gauges,
            real,
            mirrored,
            axes: axes.list.clone(),
            working,
        }
    }

    /// Routes the net as a tree against `set`, within `ranges`.
    fn route_net(
        &mut self,
        net: usize,
        set: Set,
        ranges: (Range, Range),
    ) -> Result<(Route, Vec<usize>), Cause> {
        let name = self.problem.nets[net].name.clone();
        let no_route = || Cause::NoRoute {
            net: name.clone(),
            after: Vec::new(),
        };
        self.working.start();
        let mut route = Route {
            name: name.clone(),
            segments: Vec::new(),
            vias: Vec::new(),
        };
        let mut used: Vec<usize> = Vec::new();
        let ids = [
            self.routing.layers[0].id.as_str(),
            self.routing.layers[1].id.as_str(),
        ];
        let sizing = &self.gauges.sizing[net];
        let obstacles = match set {
            Set::Real => &self.real,
            Set::Mirrored(k) => &self.mirrored[k],
        };
        let bits = Bits {
            fixed: obstacles.bits(sizing.width),
            owner: &obstacles.owner,
        };
        for (k, &v) in self.pins.nets[net].iter().enumerate() {
            if self.working.tree.own[v] {
                continue;
            }
            if k == 0 {
                // The first pin starts the tree; the others are joined to it.
                self.working.tree.own[v] = true;
                self.working.tree.sources.push(v);
                used.push(v);
                continue;
            }
            let path = search(&self.grid, sizing, bits, &mut self.working, net, ranges, v)
                .ok_or_else(no_route)?;
            for &u in &path {
                if !self.working.tree.own[u] {
                    self.working.tree.own[u] = true;
                    self.working.tree.sources.push(u);
                }
                used.push(u);
            }
            append(&self.grid, &ids, sizing, &path, &mut route);
            if route.segments.len() > MAX_SEGMENTS || route.vias.len() > MAX_VIAS {
                return Err(Cause::DocumentLimit { net: name });
            }
        }
        Ok((route, used))
    }

    /// Gives the net's nodes to it, in every set: really, and as mirror images.
    fn reserve(&mut self, used: &[usize], net: usize) {
        for &v in used {
            self.real.owner[v] = net as i32;
        }
        for (k, set) in self.mirrored.iter_mut().enumerate() {
            let axis = &self.axes[k];
            for &v in used {
                set.owner[v] = net as i32;
                if let Some(m) = self.grid.mirror(v, axis) {
                    if set.owner[m] == FREE {
                        set.owner[m] = PHANTOM;
                    }
                }
            }
        }
    }

    /// The exact resistance of a net's route: microhms times its scale.
    fn resistance(&self, net: usize, route: &Route) -> u128 {
        let sizing = &self.gauges.sizing[net];
        route
            .segments
            .iter()
            .map(|s| {
                let l = self.layer(&s.layer);
                sizing.per_unit[l] * ((s.x1 - s.x0).abs() + (s.y1 - s.y0).abs()) as u128
            })
            .sum::<u128>()
            + route.vias.len() as u128 * sizing.via
    }

    fn layer(&self, id: &str) -> usize {
        self.routing
            .layers
            .iter()
            .position(|l| l.id == id)
            .expect("validated")
    }
}

/// The mirror image of a doubled rectangle about an axis.
fn flip_rect(r: [i64; 4], axis: &AxisInfo) -> [i64; 4] {
    if axis.vertical {
        [2 * axis.twice - r[2], r[1], 2 * axis.twice - r[0], r[3]]
    } else {
        [r[0], 2 * axis.twice - r[3], r[2], 2 * axis.twice - r[1]]
    }
}

/// Adds a path's wires and vias to a route, merging collinear neighbours.
fn append(grid: &Grid, ids: &[&str; 2], sizing: &Sizing, path: &[usize], route: &mut Route) {
    for step in path.windows(2) {
        let (l0, i0, j0) = grid.unflat(step[0]);
        let (l1, i1, j1) = grid.unflat(step[1]);
        if l0 != l1 {
            route.vias.push(ViaChange {
                x: grid.cx(i0),
                y: grid.cy(j0),
                count: sizing.count,
            });
            continue;
        }
        let (x0, y0, x1, y1) = (grid.cx(i0), grid.cy(j0), grid.cx(i1), grid.cy(j1));
        let horizontal = y0 == y1;
        let (a, b) = if horizontal { (x0, x1) } else { (y0, y1) };
        let (lo, hi) = (a.min(b), a.max(b));
        if let Some(last) = route.segments.last_mut() {
            // A new branch can start anywhere on the tree. Merge only when
            // the intervals on the same line meet.
            let joins = last.layer == ids[l0]
                && if horizontal {
                    last.y0 == y0 && last.y1 == y0 && last.x0 <= hi && lo <= last.x1
                } else {
                    last.x0 == x0 && last.x1 == x0 && last.y0 <= hi && lo <= last.y1
                };
            if joins {
                if horizontal {
                    last.x0 = last.x0.min(lo);
                    last.x1 = last.x1.max(hi);
                } else {
                    last.y0 = last.y0.min(lo);
                    last.y1 = last.y1.max(hi);
                }
                continue;
            }
        }
        route.segments.push(Segment {
            layer: ids[l0].to_owned(),
            x0: if horizontal { lo } else { x0 },
            y0: if horizontal { y0 } else { lo },
            x1: if horizontal { hi } else { x1 },
            y1: if horizontal { y1 } else { hi },
            width: sizing.drawn[l0],
        });
    }
}

const NO_PARENT: u32 = u32::MAX;

/// What a search reads: the fixed bits for its net's widths, and the owner
/// of every node.
#[derive(Clone, Copy)]
struct Bits<'a> {
    fixed: &'a [u8],
    owner: &'a [i32],
}

/// The net being routed: the nodes its tree holds, which are also where a
/// search for the next pin starts.
struct Tree {
    own: Vec<bool>,
    sources: Vec<usize>,
}

/// Working memory, reused between nets: the tree and the search's state.
struct Working {
    tree: Tree,
    dist: Vec<u128>,
    parent: Vec<u32>,
    seen: Vec<u32>,
    settled: Vec<u32>,
    generation: u32,
}

impl Working {
    fn new(nodes: usize) -> Self {
        Working {
            tree: Tree {
                own: vec![false; 2 * nodes],
                sources: Vec::new(),
            },
            dist: vec![0; 2 * nodes],
            parent: vec![NO_PARENT; 2 * nodes],
            seen: vec![0; 2 * nodes],
            settled: vec![0; 2 * nodes],
            generation: 0,
        }
    }

    /// Empties the tree for the next net.
    fn start(&mut self) {
        self.tree.own.fill(false);
        self.tree.sources.clear();
    }
}

/// Least-resistance path from any source to `target`, as flat nodes.
fn search(
    grid: &Grid,
    sizing: &Sizing,
    bits: Bits<'_>,
    w: &mut Working,
    net: usize,
    ranges: (Range, Range),
    target: usize,
) -> Option<Vec<usize>> {
    let Bits { fixed, owner } = bits;
    let (_, ti, tj) = grid.unflat(target);
    let allowed = |v: usize| -> bool {
        fixed[v] & NODE == 0 && (w.tree.own[v] || owner[v] == FREE || owner[v] == net as i32)
    };
    if !allowed(target) || !ranges.0.holds(ti as i64) || !ranges.1.holds(tj as i64) {
        return None;
    }
    w.generation = w.generation.wrapping_add(1);
    let gen = w.generation;
    let mut heap = BinaryHeap::new();
    for &v in &w.tree.sources {
        if allowed(v) {
            w.dist[v] = 0;
            w.parent[v] = NO_PARENT;
            w.seen[v] = gen;
            heap.push(Reverse((0, v as u32)));
        }
    }
    while let Some(Reverse((d, u))) = heap.pop() {
        if w.settled[u as usize] == gen || w.seen[u as usize] != gen || d != w.dist[u as usize] {
            continue;
        }
        w.settled[u as usize] = gen;
        if u as usize == target {
            return Some(trace(w, target));
        }
        let (l, i, j) = grid.unflat(u as usize);
        let (ii, jj) = (i as i64, j as i64);
        let mut relax = |layer: usize, i: usize, j: usize, cost: u128| {
            let v = grid.flat(layer, i, j);
            if w.tree.own[v] || w.settled[v] == gen || !allowed(v) {
                return;
            }
            let cand = d + cost;
            let from = u as usize;
            if w.seen[v] != gen
                || cand < w.dist[v]
                || (cand == w.dist[v] && from < w.parent[v] as usize)
            {
                w.dist[v] = cand;
                w.parent[v] = from as u32;
                w.seen[v] = gen;
                heap.push(Reverse((cand, v as u32)));
            }
        };
        let step = sizing.step(l, grid.pitch);
        let east = fixed[u as usize] & EAST == 0;
        let west = i > 0 && fixed[grid.flat(l, i - 1, j)] & EAST == 0;
        let north = fixed[u as usize] & NORTH == 0;
        let south = j > 0 && fixed[grid.flat(l, i, j - 1)] & NORTH == 0;
        if east && i + 1 < grid.cols && ranges.0.holds(ii + 1) {
            relax(l, i + 1, j, step);
        }
        if west && ranges.0.holds(ii - 1) {
            relax(l, i - 1, j, step);
        }
        if north && j + 1 < grid.rows && ranges.1.holds(jj + 1) {
            relax(l, i, j + 1, step);
        }
        if south && ranges.1.holds(jj - 1) {
            relax(l, i, j - 1, step);
        }
        relax(1 - l, i, j, sizing.change());
    }
    None
}

/// Reads a found path back from the parents.
fn trace(w: &Working, target: usize) -> Vec<usize> {
    let mut path = vec![target];
    let mut v = target;
    while w.parent[v] != NO_PARENT {
        v = w.parent[v] as usize;
        path.push(v);
    }
    path.reverse();
    path
}
