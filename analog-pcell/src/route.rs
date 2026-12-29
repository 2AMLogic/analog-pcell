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
//! With `routing.grid.pin_tracks` the tracks are no longer evenly spaced: the
//! lattice is joined by every net pin's coordinates and closed under
//! reflection about the paired axes. Tracks may then be arbitrarily close, so
//! clearance between nets is taken from the drawn rectangles of both, each
//! path is checked against its own net's geometry before it is kept, and so
//! is the square a drawn path fills where one of its wires bends: a bend
//! whose square an obstacle holds is forbidden for that pin's search, as the
//! square of every accepted bend is copper to the nets routed after it.
//!
//! For each pair, `a` is routed on its side of the axis against the obstacles
//! and their mirror images, and `b` is the exact mirror image of the result.
//! The symmetrised obstacles make that valid: whatever `a` avoids, `b` avoids
//! too. When `a` has pins on both sides of the axis, when `b`'s pins are not
//! the mirror images of `a`'s, or when no route exists on the half-plane, both
//! nets are routed on their own and the pair is reported as not mirrored.
//!
//! With `routing.reserve_pin_pads`, the landing pads a net cannot avoid, at
//! pins that leave their block only through a via, are kept clear of every
//! other net from the start, so no earlier net can take that room.
//!
//! With `routing.route_unpaired`, the nets in no pair are then routed one at a
//! time, in document order, against the real obstacles and every earlier
//! route. They come after the pairs, so they cannot disturb a mirrored one.
//! With `routing.max_order_attempts`, a pass that finds no route is repeated
//! in other orders, each from the board as the pairs left it. A pass depends
//! only on the nets it took and their order, so an order that begins like a
//! failed one as far as the failure fails too and is skipped. The next order
//! is the failed one with the failing net moved to the front or, when that is
//! already known to fail, the first order by document position that is not.
//! Every attempt therefore differs and, with attempts enough, every order is
//! tried or ruled out.
//!
//! A guard ring obstructs by the stretches of its walls between its openings,
//! so wires may use its cavity and pass through an opening where a track
//! runs through it. The tracks do not move to an opening.
//!
//! Nothing here shares code with the route checker, so that it can judge the
//! result. Every number is an integer and ties are broken by node order, so
//! the same inputs give the same bytes on every platform.

use std::cmp::Reverse;
use std::collections::{BTreeSet, BinaryHeap};

use serde::Serialize;

use crate::error::{Document, InputError};
use crate::geometry::{orient, orient_point};
use crate::model::{
    Axis, LayoutPlan, Pin, PlacedBlock, Placement, Problem, Rect, Ring, Route, Routes, Routing,
    Segment, ViaChange, Wall, ROUTES_SCHEMA,
};
use crate::route_check::{self, Report as CheckReport};
use crate::route_clean::{self, Quad, Shape};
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
/// Most rings a `no_route` names; `ring_count` counts all of them.
pub const MAX_NO_ROUTE_RINGS: usize = 16;
/// Most grid nodes per layer the outline may hold.
pub const MAX_GRID_NODES: usize = 1 << 18;
/// With pin tracks, most searches repeated for one pin because the path found
/// would have broken its own net's geometry rules; then the net has no route.
pub const MAX_CLEANUP_RETRIES: usize = 256;
/// Largest `routing.max_order_attempts`.
pub const MAX_ORDER_ATTEMPTS: usize = 1024;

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
        /// Guard rings the net has to cross, in problem order, at most
        /// [`MAX_NO_ROUTE_RINGS`]: those that obstruct a routing layer and
        /// hold some of the net's pins in their cavity but not all. It does
        /// not say that they are why no route was found.
        #[serde(skip_serializing_if = "Vec::is_empty")]
        rings: Vec<String>,
        /// How many such rings there are; absent with `rings`.
        #[serde(skip_serializing_if = "is_zero")]
        ring_count: usize,
    },
    /// The net's route has more segments or vias than a routes document holds.
    DocumentLimit {
        /// The net.
        net: String,
    },
}

fn is_zero(count: &usize) -> bool {
    *count == 0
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

/// How a search over unpaired net orders ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OrderSearchEnd {
    /// An order routed every net.
    Routed,
    /// `max_attempts` were made and none succeeded; untried orders remain.
    AttemptLimit,
    /// Every order was tried or ruled out, and none succeeded.
    AllOrdersFailed,
}

/// What the search over unpaired net orders did.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct OrderSearch {
    /// `routing.max_order_attempts`.
    pub max_attempts: usize,
    /// Passes over the unpaired nets, the one in `nets` order included.
    pub attempts: usize,
    /// How it ended.
    pub end: OrderSearchEnd,
    /// The unpaired nets in the order that succeeded, at most
    /// `MAX_ROUTE_NETS`; absent when none did.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub order: Option<Vec<String>>,
}

/// The router's report.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Report {
    /// [`ROUTE_SCHEMA`].
    pub schema: &'static str,
    /// Listing limit of `not_routed`, [`MAX_NOT_ROUTED`].
    pub max_not_routed: usize,
    /// The search over unpaired net orders: present when
    /// `routing.max_order_attempts` is set and the pass in `nets` order
    /// routed every net or found no route.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub order_search: Option<OrderSearch>,
    /// What it found.
    pub outcome: Outcome,
}

/// Routes every pair of the problem about its axis, then, with
/// `routing.route_unpaired`, every other net, and checks the result.
///
/// Pins and wires meet only on grid nodes, so every pin on a net must be a
/// node of the routing grid, and the grid must mirror onto itself about every
/// axis that has a pair; both are input errors. `routing.grid.pin_tracks`
/// adds the tracks that make both hold for every pin inside the outline. The
/// outline is the routing region. Nets are routed in `routing.pairs` order,
/// `a` before `b`, and the unpaired ones after them in `problem.nets` order; a net
/// that finds no route when its turn comes fails the whole run, and the
/// failure names the nets routed before it rather than claiming the problem
/// is impossible.
///
/// With `routing.max_order_attempts`, a `no_route` among the unpaired nets
/// starts a bounded search over their orders, the pairs' routes fixed; see
/// [`OrderSearch`]. When it succeeds the routes are in the successful order,
/// and when it does not the failure is that of the pass in `nets` order.
///
/// A guard ring obstructs by its walls, not its bounding box, on the layers
/// its `obstructs` names. A net that cannot get through them on the track grid
/// is a `no_route` that names the rings it has to cross.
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
        order_search: None,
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
    // the routed nets are drawn, so only their footprints get obstacles.
    let sizing: Vec<Sizing> = (0..problem.nets.len())
        .map(|n| {
            Sizing::new(
                routing,
                &validate::widths_for(routing, validate::current_of(problem, n)),
            )
        })
        .collect();
    let mut drawn: Vec<Footprint> = routed
        .iter()
        .map(|&n| sizing[n].footprint(routing))
        .collect();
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
        Ok::<_, InputError>(report(Outcome::Routed {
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
    let mut grid = Grid::new(routing, outline, widest)?;
    if routing.grid.pin_tracks {
        grid.add_pin_tracks(problem, routing, &resolved, outline, widest)?;
    }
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
                let set = Set::Mirrored {
                    slot,
                    partner: ib,
                    side,
                };
                match board.route_net(ia, set, axis.range(side, &board.grid)) {
                    Ok((route_a, used_a)) => {
                        let mut route_b = mirror(&route_a, axis);
                        route_b.name = pair.b.clone();
                        let used_b: Vec<usize> = used_a
                            .iter()
                            .filter_map(|&v| board.grid.mirror(v, axis))
                            .collect();
                        board.reserve(&used_a, &route_a, ia);
                        board.reserve(&used_b, &route_b, ib);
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
            board.reserve(&used_a, &route_a, ia);
            done.push(pair.a.clone());
            let (route_b, used_b) =
                match board.route_net(ib, Set::Real, (Range::all(), Range::all())) {
                    Ok(found) => found,
                    Err(cause) => return failed(with_after(cause, &done)),
                };
            board.reserve(&used_b, &route_b, ib);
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
    // The board and the history as the pairs left them: every attempt
    // starts there.
    let after_pairs = routing.max_order_attempts.map(|_| board.snapshot());
    let mut order = unpaired.clone();
    let mut attempts = 0;
    // Beginnings of orders that are known not to succeed.
    let mut dead: BTreeSet<Vec<usize>> = BTreeSet::new();
    // The failure of the pass in `nets` order.
    let mut first_failure = None;
    loop {
        attempts += 1;
        let (mut nets, mut routes) = (nets.clone(), routes.clone());
        let mut done = done.clone();
        let mut stopped = None;
        for (k, &n) in order.iter().enumerate() {
            let (route, used) = match board.route_net(n, Set::Real, (Range::all(), Range::all())) {
                Ok(found) => found,
                Err(cause) => {
                    stopped = Some((k, with_after(cause, &done)));
                    break;
                }
            };
            board.reserve(&used, &route, n);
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
        let search = |end, order: Option<&[usize]>| {
            routing.max_order_attempts.map(|max_attempts| OrderSearch {
                max_attempts,
                attempts,
                end,
                order: order.map(|o| o.iter().map(|&n| problem.nets[n].name.clone()).collect()),
            })
        };
        let failed_at = match stopped {
            Some((k, cause)) => {
                // The search starts only on `no_route`.
                if attempts == 1
                    && (after_pairs.is_none() || matches!(cause, Cause::DocumentLimit { .. }))
                {
                    return failed(cause);
                }
                first_failure.get_or_insert(cause);
                k
            }
            None => {
                let mut report = finish(nets, pairs.clone(), routes)?;
                let sound =
                    matches!(&report.outcome, Outcome::Routed { check, .. } if check.satisfied);
                // The pass in `nets` order stands whatever the checker says.
                if attempts == 1 || sound {
                    report.order_search = search(OrderSearchEnd::Routed, Some(&order));
                    return Ok(report);
                }
                order.len() - 1
            }
        };
        let (Some(limit), Some(start)) = (routing.max_order_attempts, &after_pairs) else {
            unreachable!("only a search makes a second attempt");
        };
        dead.insert(order[..=failed_at].to_vec());
        let mut promoted = order.clone();
        promoted[..=failed_at].rotate_right(1);
        let next = if is_live(&promoted, &dead) {
            Some(promoted)
        } else {
            first_live(&unpaired, &dead)
        };
        let end = match next {
            None => OrderSearchEnd::AllOrdersFailed,
            Some(_) if attempts >= limit => OrderSearchEnd::AttemptLimit,
            Some(next) => {
                order = next;
                board.restore(start);
                continue;
            }
        };
        let mut report = report(Outcome::Failed {
            cause: first_failure.expect("the first attempt failed"),
        });
        report.order_search = search(end, None);
        return Ok(report);
    }
}

/// Whether no beginning of `order` is known to fail.
fn is_live(order: &[usize], dead: &BTreeSet<Vec<usize>>) -> bool {
    (1..=order.len()).all(|end| !dead.contains(&order[..end]))
}

/// The first order of `nets`, by their positions there, no beginning of
/// which is known to fail.
fn first_live(nets: &[usize], dead: &BTreeSet<Vec<usize>>) -> Option<Vec<usize>> {
    fn extend(prefix: &mut Vec<usize>, nets: &[usize], dead: &BTreeSet<Vec<usize>>) -> bool {
        if prefix.len() == nets.len() {
            return true;
        }
        for &n in nets {
            if prefix.contains(&n) {
                continue;
            }
            prefix.push(n);
            if !dead.contains(prefix.as_slice()) && extend(prefix, nets, dead) {
                return true;
            }
            prefix.pop();
        }
        false
    }
    let mut order = Vec::with_capacity(nets.len());
    extend(&mut order, nets, dead).then_some(order)
}

/// Gives a no-route failure the nets that were routed before it.
fn with_after(cause: Cause, done: &[String]) -> Cause {
    match cause {
        Cause::NoRoute {
            net,
            rings,
            ring_count,
            ..
        } => Cause::NoRoute {
            net,
            after: done.to_vec(),
            rings,
            ring_count,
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
    /// The obstacles and their images about the axis of `slot`, for the net
    /// on `side` of it whose mirror image is `partner`.
    Mirrored {
        slot: usize,
        partner: usize,
        side: Side,
    },
}

/// A closed band of node indices a search may use.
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
}

impl AxisInfo {
    /// The columns and rows a mirrored route of `side` may use: those that
    /// map onto the grid, on that side of the axis. They are consecutive.
    fn range(&self, side: Side, grid: &Grid) -> (Range, Range) {
        let tracks = if self.vertical { &grid.xs } else { &grid.ys };
        let mut band = Range {
            low: i64::MAX,
            high: i64::MIN,
        };
        for (i, &at) in tracks.iter().enumerate() {
            let here = match side {
                Side::Low => 2 * at < self.twice,
                Side::High => 2 * at > self.twice,
            };
            if here && tracks.binary_search(&(self.twice - at)).is_ok() {
                band.low = band.low.min(i as i64);
                band.high = band.high.max(i as i64);
            }
        }
        if self.vertical {
            (band, Range::all())
        } else {
            (Range::all(), band)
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
            let origin = if vertical {
                routing.grid.x
            } else {
                routing.grid.y
            };
            if !routing.grid.pin_tracks && (twice - 2 * origin) % grid.pitch != 0 {
                return Err(InputError::new(
                    Document::Problem,
                    "routing.grid",
                    format!(
                        "does not mirror about axis \"{}\"; no node maps to a node",
                        pair.axis
                    ),
                ));
            }
            list.push(AxisInfo { vertical, twice });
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

/// The solid rectangles of a ring in its local frame: the four walls, each
/// split by the openings on it.
fn ring_walls(bbox: Rect, ring: &Ring) -> Vec<Rect> {
    let Rect { x0, y0, x1, y1 } = bbox;
    let wall = ring.wall;
    let sides = [
        (Wall::Left, true, (x0, x0 + wall)),
        (Wall::Right, true, (x1 - wall, x1)),
        (Wall::Bottom, false, (y0, y0 + wall)),
        (Wall::Top, false, (y1 - wall, y1)),
    ];
    sides
        .into_iter()
        .flat_map(|(side, upright, (near, far))| {
            let whole = if upright { (y0, y1) } else { (x0, x1) };
            let cuts = ring.openings.iter().filter(|o| o.side == side);
            let stretches = cuts.fold(vec![whole], |left, cut| {
                left.into_iter()
                    .flat_map(|(a, b)| [(a, b.min(cut.start)), (a.max(cut.end), b)])
                    .filter(|(a, b)| a < b)
                    .collect()
            });
            stretches.into_iter().map(move |(a, b)| {
                if upright {
                    Rect {
                        x0: near,
                        y0: a,
                        x1: far,
                        y1: b,
                    }
                } else {
                    Rect {
                        x0: a,
                        y0: near,
                        x1: b,
                        y1: far,
                    }
                }
            })
        })
        .collect()
}

/// The cavity of a placed ring that obstructs a routing layer.
struct Cavity {
    /// The ring's id.
    ring: String,
    rect: Rect,
}

fn cavities(problem: &Problem, routing: &Routing, resolved: &Resolved<'_>) -> Vec<Cavity> {
    problem
        .blocks
        .iter()
        .enumerate()
        .filter_map(|(b, block)| {
            let ring = block.ring.as_ref()?;
            let obstructs = block.obstructs.as_ref().expect("validated");
            if !routing.layers.iter().any(|l| obstructs.contains(&l.id)) {
                return None;
            }
            let outer = placed(*resolved.shapes[b].bbox, resolved.placed[b]);
            Some(Cavity {
                ring: block.id.clone(),
                rect: Rect {
                    x0: outer.x0 + ring.wall,
                    y0: outer.y0 + ring.wall,
                    x1: outer.x1 - ring.wall,
                    y1: outer.y1 - ring.wall,
                },
            })
        })
        .collect()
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

/// The node grid: every column at every row, on both layers.
struct Grid {
    /// Distance between neighbouring tracks of the base lattice.
    pitch: i64,
    /// x of every column, ascending.
    xs: Vec<i64>,
    /// y of every row, ascending.
    ys: Vec<i64>,
    cols: usize,
    rows: usize,
    nodes: usize,
    spacing: [i64; 2],
}

impl Grid {
    /// The lattice nodes whose wire of the widest width any net draws fits
    /// inside the outline.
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
        let limit = MAX_GRID_NODES as i64;
        // With pin tracks an empty lattice may still be given nodes.
        let pinned = routing.grid.pin_tracks;
        if nodes == 0 && !pinned {
            return Err(no_node());
        }
        if nodes > limit || cols > limit || rows > limit {
            return Err(InputError::new(
                Document::Problem,
                "routing.grid",
                format!("the outline holds {nodes} nodes per layer, at most {MAX_GRID_NODES}"),
            ));
        }
        let tracks = |first: i64, count: i64| (0..count).map(|i| first + i * pitch).collect();
        let mut grid = Grid {
            pitch,
            xs: tracks(x, cols),
            ys: tracks(y, rows),
            cols: 0,
            rows: 0,
            nodes: 0,
            spacing,
        };
        grid.count();
        Ok(grid)
    }

    fn count(&mut self) {
        self.cols = self.xs.len();
        self.rows = self.ys.len();
        self.nodes = self.cols * self.rows;
    }

    /// Adds the coordinates of every net pin, then closes the columns under
    /// reflection about every vertical paired axis and the rows about every
    /// horizontal one. Only tracks a wire of the widest width fits on are
    /// kept, so a pin outside them stays off the grid.
    fn add_pin_tracks(
        &mut self,
        problem: &Problem,
        routing: &Routing,
        resolved: &Resolved<'_>,
        outline: Rect,
        widest: i64,
    ) -> Result<(), InputError> {
        let too_many = || {
            InputError::new(
                Document::Problem,
                "routing.grid",
                format!(
                    "the lattice and pin tracks hold more than {MAX_GRID_NODES} nodes per layer"
                ),
            )
        };
        let pins: Vec<(i64, i64)> = problem
            .nets
            .iter()
            .flat_map(|net| &net.pins)
            .map(|p| {
                let b = resolved.blocks[p.block.as_str()];
                let pin = resolved.shapes[b]
                    .pins
                    .iter()
                    .find(|q| q.name == p.pin)
                    .expect("validated");
                placed_pin(pin, resolved.placed[b])
            })
            .collect();
        let close = |tracks: &[i64],
                     pins: Vec<i64>,
                     low: i64,
                     high: i64,
                     vertical: bool|
         -> Result<Vec<i64>, InputError> {
            let images: BTreeSet<i64> = routing
                .pairs
                .iter()
                .filter_map(|pair| {
                    let k = problem
                        .symmetry_axes
                        .iter()
                        .position(|a| a.id == pair.axis)
                        .expect("validated");
                    ((problem.symmetry_axes[k].axis == Axis::Vertical) == vertical)
                        .then_some(resolved.axes[k])
                })
                .collect();
            let fits = |at: i64| 2 * at - widest >= 2 * low && 2 * at + widest <= 2 * high;
            let mut set: BTreeSet<i64> = tracks.iter().copied().collect();
            set.extend(pins.into_iter().filter(|&at| fits(at)));
            let mut open: Vec<i64> = set.iter().copied().collect();
            while let Some(at) = open.pop() {
                for &twice in &images {
                    let image = twice - at;
                    if fits(image) && set.insert(image) {
                        open.push(image);
                        // Parallel axes can fill the outline; stop early.
                        if set.len() > MAX_GRID_NODES {
                            return Err(too_many());
                        }
                    }
                }
                if set.len() > MAX_GRID_NODES {
                    return Err(too_many());
                }
            }
            Ok(set.into_iter().collect())
        };
        self.xs = close(
            &self.xs,
            pins.iter().map(|p| p.0).collect(),
            outline.x0,
            outline.x1,
            true,
        )?;
        self.ys = close(
            &self.ys,
            pins.iter().map(|p| p.1).collect(),
            outline.y0,
            outline.y1,
            false,
        )?;
        if self.xs.len().saturating_mul(self.ys.len()) > MAX_GRID_NODES {
            return Err(too_many());
        }
        self.count();
        if self.nodes == 0 {
            return Err(no_node());
        }
        Ok(())
    }

    /// The column of a coordinate, when it is one.
    fn column(&self, x: i64) -> Option<usize> {
        self.xs.binary_search(&x).ok()
    }

    /// The row of a coordinate, when it is one.
    fn row(&self, y: i64) -> Option<usize> {
        self.ys.binary_search(&y).ok()
    }

    fn cx(&self, i: usize) -> i64 {
        self.xs[i]
    }

    fn cy(&self, j: usize) -> i64 {
        self.ys[j]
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
        if axis.vertical {
            let m = self.column(axis.twice - self.cx(i))?;
            Some(self.flat(layer, m, j))
        } else {
            let m = self.row(axis.twice - self.cy(j))?;
            Some(self.flat(layer, i, m))
        }
    }

    /// Forbid the step of a run nearest a same-net breach. On a wire,
    /// project the gap onto the run and select the edge at that coordinate.
    fn forbid_step(&self, bits: &mut [u8], run: [usize; 2], at: [i64; 2]) {
        let (l0, i0, j0) = self.unflat(run[0]);
        let (l1, i1, j1) = self.unflat(run[1]);
        let edge = |tracks: &[i64], lo, hi, pos| {
            lo + tracks[lo..hi]
                .partition_point(|&v| 2 * v <= pos)
                .saturating_sub(1)
        };
        if l0 != l1 {
            bits[run[0]] |= VIA;
        } else if j0 == j1 {
            let i = edge(&self.xs, i0, i1, at[0]);
            bits[self.flat(l0, i, j0)] |= EAST;
        } else {
            let j = edge(&self.ys, j0, j1, at[1]);
            bits[self.flat(l0, i0, j)] |= NORTH;
        }
    }

    /// Blocks moves whose drawn rectangle overlaps `r` on this layer.
    /// The uniform grid also reserves a wire-width square at each node; under
    /// [`drawn_rules`] that square is marked [`CORNER`] instead, for the cleanup.
    fn mark(&self, bits: &mut [u8], layer: usize, footprint: Footprint, r: Quad, exempt: &[usize]) {
        let width = footprint.wire[layer];
        let across = |t: &[i64], lo: i64, hi: i64, span: i64| {
            t.partition_point(|&c| 2 * c + span <= lo)..t.partition_point(|&c| 2 * c - span < hi)
        };
        let along = |t: &[i64], lo: i64, hi: i64| {
            let edges = t.len().saturating_sub(1);
            t[t.len() - edges..].partition_point(|&c| 2 * c <= lo)
                ..t[..edges].partition_point(|&c| 2 * c < hi)
        };
        let ([dx, dy], bit) = match footprint.via {
            Some(spans) => (spans[layer], VIA),
            None => ([width, width], NODE),
        };
        let mut nodes = |dx: i64, dy: i64, bit| {
            let columns = across(&self.xs, r[0], r[2], dx);
            for j in across(&self.ys, r[1], r[3], dy) {
                for i in columns.clone() {
                    let v = self.flat(layer, i, j);
                    if !exempt.contains(&v) {
                        bits[v] |= bit;
                    }
                }
            }
        };
        nodes(dx, dy, bit);
        if footprint.via.is_some() {
            nodes(width, width, CORNER);
        }
        // An east edge spans columns i and i + 1; a north edge rows j and j + 1.
        let east = along(&self.xs, r[0], r[2]);
        for j in across(&self.ys, r[1], r[3], width) {
            for i in east.clone() {
                bits[self.flat(layer, i, j)] |= EAST;
            }
        }
        let north = along(&self.ys, r[1], r[3]);
        for i in across(&self.xs, r[0], r[2], width) {
            for j in north.clone() {
                bits[self.flat(layer, i, j)] |= NORTH;
            }
        }
    }
}

fn no_node() -> InputError {
    InputError::new(Document::Problem, "outline", "holds no routing grid node")
}

const NODE: u8 = 1;
const EAST: u8 = 2;
const NORTH: u8 = 4;
/// A layer change is blocked if either layer has this bit at its center.
const VIA: u8 = 8;
/// The square a wire draws about a node comes within an obstacle's reach.
/// The search may pass straight through such a node; a bend there is refused
/// by the cleanup, as a straight wire covers the square.
const CORNER: u8 = 16;
const FREE: i32 = -1;
/// Owner of a node reserved for a mirror image that nothing drew.
const PHANTOM: i32 = -2;

/// What a search must avoid: fixed obstacles, one set per footprint the
/// nets draw, and the nodes other nets own.
struct Obstacles {
    /// The fixed bits for each distinct wire and via footprint.
    fixed: Vec<(Footprint, Vec<u8>)>,
    owner: Vec<i32>,
}

impl Obstacles {
    fn new(grid: &Grid, drawn: &[Footprint]) -> Self {
        Obstacles {
            fixed: drawn
                .iter()
                .map(|&w| (w, vec![0; 2 * grid.nodes]))
                .collect(),
            owner: vec![FREE; 2 * grid.nodes],
        }
    }

    fn bits(&self, footprint: Footprint) -> &[u8] {
        &self
            .fixed
            .iter()
            .find(|(f, _)| *f == footprint)
            .expect("every routed footprint has an obstacle set")
            .1
    }
}

/// Whether moves are judged at their drawn dimensions against the drawn
/// copper of every net: on pin tracks, and on the uniform grid as soon as a
/// layer states a landing pad, which the pitch need not hold.
fn drawn_rules(routing: &Routing) -> bool {
    routing.grid.pin_tracks || has_pads(routing)
}

fn has_pads(routing: &Routing) -> bool {
    routing.layers.iter().any(|l| l.via_pad.is_some())
}

/// A wire's width on each layer and, under [`drawn_rules`], the dimensions
/// of a layer change on each layer. An east or north step ends flush at both node centers.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Footprint {
    wire: [i64; 2],
    via: Option<[[i64; 2]; 2]>,
}

/// Every net's sizing, and the distinct footprints the router draws.
struct Gauges {
    /// Per net.
    sizing: Vec<Sizing>,
    /// Sorted and deduplicated: one obstacle set is built for each.
    drawn: Vec<Footprint>,
}

/// One net's wire widths and via count, with the exact costs they give.
#[derive(Clone, Copy)]
struct Sizing {
    /// Width on each layer.
    width: [i64; 2],
    /// Via squares at each layer change.
    count: usize,
    /// Side of the landing pad on each layer; the via's own when unstated.
    pad: [i64; 2],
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
            pad: [0, 1].map(|l| routing.layers[l].via_pad.unwrap_or(routing.via.size)),
            width,
            count,
        }
    }

    fn footprint(&self, routing: &Routing) -> Footprint {
        let size = routing.via.size;
        Footprint {
            wire: self.width,
            via: drawn_rules(routing).then(|| self.pad.map(|pad| via_span(size, pad, self.count))),
        }
    }

    /// Resistance of a track step of `span` on layer `l`, in milliohms times
    /// the scale: what the search adds up.
    fn step(&self, l: usize, span: i64) -> u128 {
        self.per_unit[l] / 1000 * span as u128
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
            let at = if axis.vertical {
                grid.cx(i)
            } else {
                grid.cy(j)
            };
            let here = match (2 * at).cmp(&axis.twice) {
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

/// What [`Board::reserve`] changes, as it was at one moment.
struct Snapshot {
    real: Vec<i32>,
    mirrored: Vec<Vec<i32>>,
    copper: usize,
}

/// The grid with its obstacle sets, and the search's working memory.
struct Board<'a> {
    problem: &'a Problem,
    routing: &'a Routing,
    pins: Pins,
    grid: Grid,
    /// Every net's widths and via count, and the footprints drawn.
    gauges: &'a Gauges,
    real: Obstacles,
    /// Per axis slot, the obstacles and their mirror images about that axis.
    mirrored: Vec<Obstacles>,
    /// The axes the mirrored sets are about, by slot.
    axes: Vec<AxisInfo>,
    /// The rings a failed net may have had to cross.
    cavities: Vec<Cavity>,
    /// The tree of the net being routed, and the search's memory.
    working: Working,
    /// Under [`drawn_rules`], every net's pins and drawn wires and vias so far, as
    /// `(net, layer, rectangle)`.
    copper: Vec<(usize, usize, Quad)>,
    /// With `routing.reserve_pin_pads`, the landing pads that routing has to draw
    /// ([`certain_pads`]), as `(net, layer, rectangle)`. Other nets keep clear
    /// of them from the start; their own net is not judged against them.
    certain: Vec<(usize, usize, Quad)>,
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
            for (footprint, bits) in &mut set.fixed {
                let mut mark = |layer, rect, exempt: &[usize]| {
                    grid.mark(bits, layer, *footprint, rect, exempt);
                    if let Symmetry::About(k) = symmetry {
                        let far: Vec<_> = exempt.iter().filter_map(|&v| about(v)).collect();
                        grid.mark(
                            bits,
                            layer,
                            *footprint,
                            flip_rect(rect, &axes.list[k]),
                            &far,
                        );
                    }
                };
                // A pad may be wider than the widest wire, which is what
                // keeps the nodes inside the outline.
                if let Some(o) = problem.outline.filter(|_| has_pads(routing)) {
                    let [x0, y0, x1, y1] = doubled(o);
                    let far = i64::MAX / 4;
                    for outside in [
                        [-far, -far, x0, far],
                        [x1, -far, far, far],
                        [-far, -far, far, y0],
                        [-far, y1, far, far],
                    ] {
                        for layer in 0..2 {
                            mark(layer, outside, &[]);
                        }
                    }
                }
                for keep_out in &problem.keep_outs {
                    for layer in 0..2 {
                        mark(layer, doubled(keep_out.rect), &[]);
                    }
                }
                for (b, block) in problem.blocks.iter().enumerate() {
                    let pad = |layer: usize| 2 * grid.spacing[layer];
                    let (bbox, at) = (*resolved.shapes[b].bbox, resolved.placed[b]);
                    // A ring is solid only where its walls are.
                    let solids = match &block.ring {
                        Some(ring) => ring_walls(bbox, ring),
                        None => vec![bbox],
                    };
                    for (layer, routing_layer) in routing.layers.iter().enumerate() {
                        if !block
                            .obstructs
                            .as_ref()
                            .expect("validated")
                            .contains(&routing_layer.id)
                        {
                            continue;
                        }
                        let exempt = pin_nodes(b, layer);
                        for &solid in &solids {
                            let box_d = doubled(placed(solid, at));
                            let around = [
                                box_d[0] - pad(layer),
                                box_d[1] - pad(layer),
                                box_d[2] + pad(layer),
                                box_d[3] + pad(layer),
                            ];
                            mark(layer, around, &exempt);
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
        let mut copper = Vec::new();
        let mut certain = Vec::new();
        if drawn_rules(routing) {
            if routing.reserve_pin_pads {
                certain = certain_pads(problem, routing, resolved, &pins, &grid, gauges);
            }
            for (net, nodes) in pins.nets.iter().enumerate() {
                for &v in nodes {
                    let (l, i, j) = grid.unflat(v);
                    let pin = square(grid.cx(i), grid.cy(j), routing.layers[l].width);
                    copper.push((net, l, pin));
                }
            }
        }
        Board {
            copper,
            certain,
            problem,
            routing,
            pins,
            grid,
            gauges,
            real,
            mirrored,
            axes: axes.list.clone(),
            cavities: cavities(problem, routing, resolved),
            working,
        }
    }

    /// Under [`drawn_rules`], the net's obstacle bits: the fixed ones, and every
    /// wire step or via row that would touch another net's copper, or a pad
    /// another net is certain to draw, along an edge or come closer than the
    /// spacing. Against a mirrored set the
    /// images of all copper but the partner's count too, and the wire must
    /// stay clear of its own image.
    fn clearance(&self, net: usize, set: Set, footprint: Footprint, fixed: &[u8]) -> Vec<u8> {
        let mut bits = fixed.to_vec();
        let mut block = |layer: usize, r: Quad| {
            let s = self.grid.spacing[layer];
            let grown = |dx: i64, dy: i64| [r[0] - dx, r[1] - dy, r[2] + dx, r[3] + dy];
            if s > 0 {
                self.grid
                    .mark(&mut bits, layer, footprint, grown(2 * s, 2 * s), &[]);
            } else {
                // Shared edges, but not shared corners.
                self.grid
                    .mark(&mut bits, layer, footprint, grown(1, 0), &[]);
                self.grid
                    .mark(&mut bits, layer, footprint, grown(0, 1), &[]);
            }
        };
        for &(owner, layer, r) in self.copper.iter().chain(&self.certain) {
            if owner != net {
                block(layer, r);
            }
            if let Set::Mirrored { slot, partner, .. } = set {
                if owner != partner {
                    block(layer, flip_rect(r, &self.axes[slot]));
                }
            }
        }
        if let Set::Mirrored { slot, side, .. } = set {
            let axis = &self.axes[slot];
            let far = i64::MAX / 4;
            for layer in 0..2 {
                // The gap to the image is twice the distance to the axis.
                // At zero spacing, shared edges still need to be excluded.
                let edge = axis.twice - self.grid.spacing[layer].max(1);
                let mut beyond = if axis.vertical {
                    [edge, -far, far, far]
                } else {
                    [-far, edge, far, far]
                };
                if side == Side::High {
                    beyond = flip_rect(beyond, axis);
                }
                self.grid.mark(&mut bits, layer, footprint, beyond, &[]);
            }
        }
        bits
    }

    /// Routes the net as a tree against `set`, within `ranges`.
    fn route_net(
        &mut self,
        net: usize,
        set: Set,
        ranges: (Range, Range),
    ) -> Result<(Route, Vec<usize>), Cause> {
        let name = self.problem.nets[net].name.clone();
        let crossed = self.crossed(net);
        let no_route = || Cause::NoRoute {
            net: name.clone(),
            after: Vec::new(),
            rings: crossed.iter().take(MAX_NO_ROUTE_RINGS).cloned().collect(),
            ring_count: crossed.len(),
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
        let sizing = self.gauges.sizing[net];
        let exact = drawn_rules(self.routing);
        let obstacles = match set {
            Set::Real => &self.real,
            Set::Mirrored { slot, .. } => &self.mirrored[slot],
        };
        let footprint = sizing.footprint(self.routing);
        let fixed = obstacles.bits(footprint);
        let cleared = exact.then(|| self.clearance(net, set, footprint, fixed));
        let fixed = cleared.as_deref().unwrap_or(fixed);
        // The net's own geometry: its pins, then each accepted path.
        let mut own: Vec<Shape> = self
            .copper
            .iter()
            .filter(|c| c.0 == net)
            .map(|&(_, layer, r)| Shape::pin(layer, r))
            .collect();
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
            // Elements forbidden because a path through them broke a rule.
            let mut forbidden: Option<Vec<u8>> = None;
            let mut retries = 0;
            let path = loop {
                let bits = Bits {
                    fixed: forbidden.as_deref().unwrap_or(fixed),
                    owner: &obstacles.owner,
                };
                let path = search(&self.grid, &sizing, bits, &mut self.working, net, ranges, v)
                    .ok_or_else(no_route)?;
                if !exact {
                    break path;
                }
                let drawn = shapes(&self.grid, &sizing, self.routing.via.size, &path);
                let new: Vec<Shape> = drawn.iter().map(|d| d.0).collect();
                let breach = route_clean::first_breach(&own, &new, self.grid.spacing)
                    .map(|(bad, at)| (drawn[bad].1, at))
                    .or_else(|| self.corner_breach(&path, &route.segments, &sizing, bits.fixed));
                let Some((run, at)) = breach else {
                    own.extend(new);
                    break path;
                };
                retries += 1;
                if retries > MAX_CLEANUP_RETRIES {
                    return Err(no_route());
                }
                let bits = forbidden.get_or_insert_with(|| fixed.to_vec());
                self.grid.forbid_step(bits, run, at);
            };
            for &u in &path {
                if !self.working.tree.own[u] {
                    self.working.tree.own[u] = true;
                    self.working.tree.sources.push(u);
                }
                used.push(u);
            }
            append(&self.grid, &ids, &sizing, &path, &mut route);
            if route.segments.len() > MAX_SEGMENTS || route.vias.len() > MAX_VIAS {
                return Err(Cause::DocumentLimit { net: name });
            }
        }
        Ok((route, used))
    }

    /// The rings with some, but not all, of the net's pins in their cavity,
    /// its edges included: a member may touch them at zero clearance.
    fn crossed(&self, net: usize) -> Vec<String> {
        let pins = &self.pins.nets[net];
        self.cavities
            .iter()
            .filter(|c| {
                let inside = pins
                    .iter()
                    .filter(|&&v| {
                        let (_, i, j) = self.grid.unflat(v);
                        let (x, y) = (self.grid.cx(i), self.grid.cy(j));
                        c.rect.x0 <= x && x <= c.rect.x1 && c.rect.y0 <= y && y <= c.rect.y1
                    })
                    .count();
                0 < inside && inside < pins.len()
            })
            .map(|c| c.ring.clone())
            .collect()
    }

    /// The first square a bend of `path` draws where an obstacle holds it,
    /// with the step of the path nearest that square. A wire of the path that
    /// meets a wire of its net, among `prior` or earlier in the path, at right
    /// angles on one layer draws a square there unless one wire alone covers
    /// it ([`meeting`]); the node at the meeting point is then judged by
    /// [`CORNER`], which every obstacle of the search's `bits` sets.
    fn corner_breach(
        &self,
        path: &[usize],
        prior: &[Segment],
        sizing: &Sizing,
        bits: &[u8],
    ) -> Option<([usize; 2], [i64; 2])> {
        // (layer, horizontal, width, rectangle, run): the path's wires, then the net's.
        let wires: Vec<(usize, bool, i64, Quad, [usize; 2])> = runs(path)
            .filter_map(|run| {
                let (l0, i0, j0) = self.grid.unflat(run[0]);
                let (l1, i1, j1) = self.grid.unflat(run[1]);
                (l0 == l1).then(|| {
                    let r = wire_rect(
                        self.grid.cx(i0),
                        self.grid.cy(j0),
                        self.grid.cx(i1),
                        self.grid.cy(j1),
                        sizing.width[l0],
                    );
                    (l0, j0 == j1, sizing.width[l0], r, run)
                })
            })
            .collect();
        let old: Vec<(usize, bool, i64, Quad)> = prior
            .iter()
            .map(|s| {
                let l = self.layer(&s.layer);
                (
                    l,
                    s.y0 == s.y1,
                    sizing.width[l],
                    wire_rect(s.x0, s.y0, s.x1, s.y1, sizing.width[l]),
                )
            })
            .collect();
        for (n, &(l, horizontal, w, r, run)) in wires.iter().enumerate() {
            let earlier = old
                .iter()
                .map(|&(m, h, ow, other)| (m, h, ow, other))
                .chain(
                    wires[..n]
                        .iter()
                        .map(|&(m, h, ow, other, _)| (m, h, ow, other)),
                );
            for (m, h, ow, other) in earlier {
                if l != m || horizontal == h {
                    continue;
                }
                let Some(at) = (if horizontal {
                    meeting((w, r), (ow, other))
                } else {
                    meeting((ow, other), (w, r))
                }) else {
                    continue;
                };
                let (Some(col), Some(row)) =
                    (self.grid.column(at[0] / 2), self.grid.row(at[1] / 2))
                else {
                    continue;
                };
                if bits[self.grid.flat(l, col, row)] & CORNER != 0 {
                    return Some((run, at));
                }
            }
        }
        None
    }

    /// Gives the net's nodes to it, in every set: really, and as mirror images.
    /// Under [`drawn_rules`] its drawn rectangles become copper to keep clear of,
    /// the squares of its bends ([`corners`](Self::corners)) with them.
    fn reserve(&mut self, used: &[usize], route: &Route, net: usize) {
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
        if !drawn_rules(self.routing) {
            return;
        }
        for s in &route.segments {
            let l = self.layer(&s.layer);
            let w = self.gauges.sizing[net].width[l];
            let r = wire_rect(s.x0, s.y0, s.x1, s.y1, w);
            self.copper.push((net, l, r));
        }
        for (l, r) in self.corners(route, &self.gauges.sizing[net].width) {
            self.copper.push((net, l, r));
        }
        for v in &route.vias {
            for (l, pad) in self.gauges.sizing[net].pad.into_iter().enumerate() {
                let r = via_row(v.x, v.y, self.routing.via.size, pad, v.count);
                self.copper.push((net, l, r));
            }
        }
    }

    /// The squares the net's wires draw where a horizontal and a vertical one
    /// meet on a layer and neither covers the square alone ([`meeting`]), as
    /// the route checker draws them. They are copper like the wires.
    fn corners(&self, route: &Route, width: &[i64; 2]) -> Vec<(usize, Quad)> {
        let wires: Vec<(usize, bool, i64, Quad)> = route
            .segments
            .iter()
            .map(|s| {
                let l = self.layer(&s.layer);
                (
                    l,
                    s.y0 == s.y1,
                    width[l],
                    wire_rect(s.x0, s.y0, s.x1, s.y1, width[l]),
                )
            })
            .collect();
        let mut squares = BTreeSet::new();
        for (n, &(l, horizontal, w, r)) in wires.iter().enumerate() {
            for &(m, h, ow, other) in &wires[..n] {
                if l != m || horizontal == h {
                    continue;
                }
                let Some([x, y]) = (if horizontal {
                    meeting((w, r), (ow, other))
                } else {
                    meeting((ow, other), (w, r))
                }) else {
                    continue;
                };
                squares.insert((l, [x - w, y - w, x + w, y + w]));
            }
        }
        squares.into_iter().collect()
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            real: self.real.owner.clone(),
            mirrored: self.mirrored.iter().map(|s| s.owner.clone()).collect(),
            copper: self.copper.len(),
        }
    }

    /// Takes back every reservation made since `at`.
    fn restore(&mut self, at: &Snapshot) {
        self.real.owner.copy_from_slice(&at.real);
        for (set, owner) in self.mirrored.iter_mut().zip(&at.mirrored) {
            set.owner.copy_from_slice(owner);
        }
        self.copper.truncate(at.copper);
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

/// The landing pads the routed nets cannot avoid. A pin that its own block's
/// obstruction surrounds on its layer is left through a via, so a net that
/// joins it to another node draws a pad there on both layers. Without these,
/// an earlier net may run a wire where a later one has to change layers, and
/// no order of the two need have a route. A ring's pins are not counted.
fn certain_pads(
    problem: &Problem,
    routing: &Routing,
    resolved: &Resolved<'_>,
    pins: &Pins,
    grid: &Grid,
    gauges: &Gauges,
) -> Vec<(usize, usize, Quad)> {
    let paired = |name: &String| routing.pairs.iter().any(|p| p.a == *name || p.b == *name);
    let mut pads = Vec::new();
    for (net, nodes) in pins.nets.iter().enumerate() {
        let routed = routing.route_unpaired || paired(&problem.nets[net].name);
        // A net whose pins share one node draws nothing.
        if !routed || nodes.iter().all(|v| *v == nodes[0]) {
            continue;
        }
        for (pin, &v) in problem.nets[net].pins.iter().zip(nodes) {
            let b = resolved.blocks[pin.block.as_str()];
            let block = &problem.blocks[b];
            let (layer, i, j) = grid.unflat(v);
            let obstructs = block.obstructs.as_ref().expect("validated");
            if block.ring.is_some() || !obstructs.contains(&routing.layers[layer].id) {
                continue;
            }
            let (x, y) = (grid.cx(i), grid.cy(j));
            let spacing = grid.spacing[layer];
            let around = placed(*resolved.shapes[b].bbox, resolved.placed[b]);
            let surrounded = around.x0 - spacing < x
                && x < around.x1 + spacing
                && around.y0 - spacing < y
                && y < around.y1 + spacing;
            if !surrounded {
                continue;
            }
            let sizing = &gauges.sizing[net];
            for (l, pad) in sizing.pad.into_iter().enumerate() {
                let r = via_row(x, y, routing.via.size, pad, sizing.count);
                pads.push((net, l, r));
            }
        }
    }
    pads
}

/// A square of side `side` about a point, in doubled coordinates.
fn square(x: i64, y: i64, side: i64) -> Quad {
    [2 * x - side, 2 * y - side, 2 * x + side, 2 * y + side]
}

/// Width and height of the pads of a row of `count` vias of side `size`
/// along x: the union of a `pad` square about each.
fn via_span(size: i64, pad: i64, count: usize) -> [i64; 2] {
    [size * (count as i64 - 1) + pad, pad]
}

/// The pad of a via row about a point on one layer, doubled.
fn via_row(x: i64, y: i64, size: i64, pad: i64, count: usize) -> Quad {
    let [dx, dy] = via_span(size, pad, count);
    [2 * x - dx, 2 * y - dy, 2 * x + dx, 2 * y + dy]
}

/// Collinear runs, each given by its two ends in increasing flat-index
/// order. On this row-major grid consecutive steps in one direction have
/// the same signed stride. A layer change is always a run of one step.
fn runs(mut path: &[usize]) -> impl Iterator<Item = [usize; 2]> + '_ {
    std::iter::from_fn(move || {
        let (&start, tail) = path.split_first()?;
        let stride = *tail.first()? as isize - start as isize;
        let end = 1 + tail
            .windows(2)
            .take_while(|s| s[1] as isize - s[0] as isize == stride)
            .count();
        let last = path[end];
        path = &path[end..];
        Some([start.min(last), start.max(last)])
    })
}

/// The copper each run draws, with its endpoints for a possible retry.
fn shapes(grid: &Grid, sizing: &Sizing, via: i64, path: &[usize]) -> Vec<(Shape, [usize; 2])> {
    let mut drawn = Vec::new();
    for run in runs(path) {
        let (l0, i0, j0) = grid.unflat(run[0]);
        let (l1, i1, j1) = grid.unflat(run[1]);
        let (x0, y0) = (grid.cx(i0), grid.cy(j0));
        if l0 != l1 {
            for layer in 0..2 {
                let r = via_row(x0, y0, via, sizing.pad[layer], sizing.count);
                drawn.push((Shape::via(layer, r), run));
            }
        } else {
            let r = wire_rect(x0, y0, grid.cx(i1), grid.cy(j1), sizing.width[l0]);
            drawn.push((Shape::wire(l0, r), run));
        }
    }
    drawn
}

/// The doubled rectangle of an ordered segment with flush ends.
fn wire_rect(x0: i64, y0: i64, x1: i64, y1: i64, width: i64) -> Quad {
    if y0 == y1 {
        [2 * x0, 2 * y0 - width, 2 * x1, 2 * y0 + width]
    } else {
        [2 * x0 - width, 2 * y0, 2 * x0 + width, 2 * y1]
    }
}

/// Where a horizontal and a vertical wire, each `(width, rectangle)`, meet
/// so that neither alone covers the square a drawn path fills about the
/// meeting point: that point, doubled.
fn meeting(horizontal: (i64, Quad), vertical: (i64, Quad)) -> Option<[i64; 2]> {
    let (w, h) = horizontal;
    let (vw, v) = vertical;
    let ((hx0, hy, hx1), (vx, vy0, vy1)) = ((h[0], h[1] + w, h[2]), (v[0] + vw, v[1], v[3]));
    (hx0 <= vx
        && vx <= hx1
        && vy0 <= hy
        && hy <= vy1
        && !(hx0 <= vx - vw && vx + vw <= hx1)
        && !(vy0 <= hy - w && hy + w <= vy1))
        .then_some([vx, hy])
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
    for [start, end] in runs(path) {
        let (l0, i0, j0) = grid.unflat(start);
        let (l1, i1, j1) = grid.unflat(end);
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
        if let Some(last) = route.segments.last_mut() {
            // A new branch can start anywhere on the tree. Merge only when
            // the intervals on the same line meet.
            let joins = last.layer == ids[l0]
                && if horizontal {
                    last.y0 == y0 && last.y1 == y0 && last.x0 <= x1 && x0 <= last.x1
                } else {
                    last.x0 == x0 && last.x1 == x0 && last.y0 <= y1 && y0 <= last.y1
                };
            if joins {
                if horizontal {
                    last.x0 = last.x0.min(x0);
                    last.x1 = last.x1.max(x1);
                } else {
                    last.y0 = last.y0.min(y0);
                    last.y1 = last.y1.max(y1);
                }
                continue;
            }
        }
        route.segments.push(Segment {
            layer: ids[l0].to_owned(),
            x0,
            y0,
            x1,
            y1,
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
        let across = |a: i64, b: i64| sizing.step(l, b - a);
        let east = fixed[u as usize] & EAST == 0;
        let west = i > 0 && fixed[grid.flat(l, i - 1, j)] & EAST == 0;
        let north = fixed[u as usize] & NORTH == 0;
        let south = j > 0 && fixed[grid.flat(l, i, j - 1)] & NORTH == 0;
        if east && i + 1 < grid.cols && ranges.0.holds(ii + 1) {
            relax(l, i + 1, j, across(grid.cx(i), grid.cx(i + 1)));
        }
        if west && ranges.0.holds(ii - 1) {
            relax(l, i - 1, j, across(grid.cx(i - 1), grid.cx(i)));
        }
        if north && j + 1 < grid.rows && ranges.1.holds(jj + 1) {
            relax(l, i, j + 1, across(grid.cy(j), grid.cy(j + 1)));
        }
        if south && ranges.1.holds(jj - 1) {
            relax(l, i, j - 1, across(grid.cy(j - 1), grid.cy(j)));
        }
        if (fixed[u as usize] | fixed[grid.flat(1 - l, i, j)]) & VIA == 0 {
            relax(1 - l, i, j, sizing.change());
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleanup_checks_a_straight_run_once_and_retries_at_the_gap() {
        let problem =
            Problem::from_json(include_str!("../tests/fixtures/route/problem.json")).unwrap();
        let routing = problem.routing.unwrap();
        let sizing = Sizing::new(&routing, &validate::widths_for(&routing, 0));
        let outline = Rect {
            x0: 0,
            y0: -5,
            x1: 640020,
            y1: 5,
        };
        let grid = Grid::new(&routing, outline, 10).unwrap();
        let path: Vec<_> = (0..grid.cols).rev().collect();
        assert_eq!(path.len(), 32_001);

        let drawn = shapes(&grid, &sizing, routing.via.size, &path);
        let &[(wire, run)] = drawn.as_slice() else {
            panic!("expected one wire, got {} shapes", drawn.len());
        };
        // The pin's left edge falls inside the grid edge before its center.
        let middle = grid.cols / 2;
        let pin = Shape::pin(0, square(grid.cx(middle), 15, 10));
        let (_, at) = route_clean::first_breach(&[pin], &[wire], grid.spacing).unwrap();
        let mut bits = vec![0; 2 * grid.nodes];
        grid.forbid_step(&mut bits, run, at);
        assert_eq!(bits[middle - 1], EAST);
        assert_eq!(bits.iter().filter(|&&b| b != 0).count(), 1);
    }

    #[test]
    fn a_meeting_is_a_square_unless_one_arm_covers_it() {
        // A wire 10 wide from (0, 0) to (50, 0), doubled.
        let horizontal = (10, [0, -10, 100, 10]);
        // Ending at the horizontal's line, 5 past its end: the bend's bare quadrant.
        assert_eq!(meeting(horizontal, (10, [90, 0, 110, 60])), Some([100, 0]));
        // Through it, or landing where the horizontal runs a half width past on both sides.
        assert_eq!(meeting(horizontal, (10, [90, -60, 110, 60])), None);
        assert_eq!(meeting(horizontal, (10, [50, 0, 70, 60])), None);
        // Two wires in a line never meet.
        assert_eq!(meeting(horizontal, horizontal), None);
    }
}
