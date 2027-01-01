//! Wires and vias as further variables of the compaction program.
//!
//! The routes are stretched, not redrawn: every wire and via stays, with its
//! layer, width and via count, and only coordinates move. Each route
//! coordinate is a variable, or rides on a block when it is at one of the
//! net's pins, and what the route checker judges is stated as difference
//! constraints between the edges of shapes. `compact_verify` rebuilds the
//! same constraints by its own code. `docs/formats.md` defines them.

use std::collections::BTreeMap;

use serde::Serialize;

use super::ilp::Row;
use super::{Boxed, Side, System, Term, TermKind};
use crate::geometry::orient_point;
use crate::model::{
    Axis, Problem, Rect, Route, Routes, Routing, Segment, ViaChange, MAX_COORDINATE,
};
use crate::pattern::Fraction;
use crate::route::Length;
use crate::validate::Resolved;

/// Most wire segments and via entries together that compaction takes.
pub const MAX_COMPACT_ROUTE_SHAPES: usize = 256;

/// Why routes must be redrawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RedrawReason {
    /// Two shapes that must stay apart are held apart by neither x nor y
    /// alone, as at a corner with a spacing of 0.
    CornerContact,
    /// The stretched routes did not pass the route checker.
    CheckFailed,
}

/// A net's wire length on each layer before and after.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RouteNet {
    /// The net.
    pub name: String,
    /// Length on each layer in the input.
    pub length_before: Vec<Length>,
    /// Length on each layer in the returned routes.
    pub length_after: Vec<Length>,
}

/// Whether a routed pair's wires and vias mirror each other about its axis.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RoutePair {
    /// One net.
    pub a: String,
    /// The other.
    pub b: String,
    /// The symmetry axis.
    pub axis: String,
    /// In the input, about the input's axis position.
    pub mirrored_before: bool,
    /// In the returned routes, about the returned axis position.
    pub mirrored_after: bool,
}

/// What became of the routes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum RouteCompaction {
    /// The routes, stretched to the returned placement.
    Compacted {
        /// Nets, segments and vias in the input's order.
        routes: Routes,
        /// Number of routed nets.
        net_count: u64,
        /// Listing limit of `nets`, the most nets `compact` takes.
        max_nets: usize,
        /// Per routed net, in the routes' order.
        nets: Vec<RouteNet>,
        /// Number of `routing.pairs` with both nets routed.
        pair_count: u64,
        /// Listing limit of `pairs`.
        max_pairs: usize,
        /// Those pairs, in the problem's order.
        pairs: Vec<RoutePair>,
    },
    /// No routes are returned. The placement and certificates are those of
    /// the blocks alone, as without routes.
    Redraw {
        /// Why.
        reason: RedrawReason,
    },
}

/// What an edge is measured from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Base {
    /// A block's low edge.
    Block(usize),
    /// The free route variable of the class this node names.
    Free(usize),
    /// Nothing: the offset is the value.
    Fixed,
}

/// One edge on one axis: twice the base plus `offset`, in doubled units.
#[derive(Clone, Copy)]
pub(super) struct End {
    base: Base,
    offset: i64,
}

impl End {
    fn shifted(self, by: i64) -> End {
        End {
            offset: self.offset + by,
            ..self
        }
    }
}

/// By how much each edge of a shape lies inside its box on each layer, in
/// doubled units: 0 except for a via on the layer of its smaller pad.
type Inset = [i64; 2];

/// A named thing with a low and a high edge on each axis.
struct Shape {
    name: String,
    low: [End; 2],
    high: [End; 2],
}

/// Net, layers and source of a drawn or pin shape.
#[derive(Clone, Copy)]
struct Drawn {
    shape: usize,
    net: usize,
    layers: [bool; 2],
    wire: bool,
    inset: Inset,
}

struct Node {
    name: String,
    net: usize,
    /// Layers, both for a via.
    layers: [bool; 2],
    input: [i64; 2],
    /// The block and the pin's offset from its low edges, for a pin node.
    pin: Option<(usize, [i64; 2])>,
}

/// The centre of node `b` less that of node `a`, or the edges of two shapes,
/// is at least `need` (doubled) on `axis`; `None` is both axes.
struct Want {
    kind: TermKind,
    /// Names, in the order the kind states.
    shapes: [usize; 2],
    axis: Option<usize>,
    need: [i64; 2],
    gap: Option<i64>,
}

pub(super) struct Wires {
    shapes: Vec<Shape>,
    drawn: Vec<usize>,
    wants: Vec<Want>,
    /// Nodes that name a free variable, per axis.
    pub(super) free: [Vec<usize>; 2],
    nodes: Vec<Node>,
    /// `[x, y]` base of every node.
    at: Vec<[End; 2]>,
    /// Pins tied to another pin through their class: `(root, pin, axis)`.
    attached: Vec<(usize, usize, usize)>,
    /// Mirrored node pairs, with the symmetry axis.
    mirrored: Vec<(usize, usize, usize)>,
    /// Vias that are clear of a block only by sitting on its pin: the via's
    /// node, the block, and the offset from its low edges they keep.
    exempt: Vec<(usize, usize, [i64; 2])>,
    /// Node of the start and end of each segment, and of each via.
    segments: Vec<Vec<[usize; 2]>>,
    vias: Vec<Vec<usize>>,
    outline: Option<Rect>,
    /// Ids of the symmetry axes, in problem order.
    axis_ids: Vec<String>,
}

/// Drops each `b - a >= d` that two other rows already imply. They are taken
/// one at a time against what is left, so nothing is lost.
fn prune(between: &mut BTreeMap<(usize, usize), (i64, Term)>, rows: &[Row]) {
    // The block rows of this form stay whatever is dropped here.
    let mut least: BTreeMap<(usize, usize), i64> = BTreeMap::new();
    for row in rows {
        if let [(b, 1), (a, -1)] = row.coeffs[..] {
            let held = least.entry((a, b)).or_insert(row.rhs);
            *held = (*held).max(row.rhs);
        }
    }
    let keys: Vec<(usize, usize)> = between.keys().copied().collect();
    for (a, b) in keys {
        let minimum = between[&(a, b)].0;
        let weight = |between: &BTreeMap<(usize, usize), (i64, Term)>, key| {
            let own = between.get(&key).map(|e| e.0);
            own.max(least.get(&key).copied())
        };
        let from_a = between
            .range((a, 0)..=(a, usize::MAX))
            .map(|(key, _)| key.1)
            .chain(least.range((a, 0)..=(a, usize::MAX)).map(|(key, _)| key.1));
        let implied = least.get(&(a, b)).is_some_and(|&d| d >= minimum)
            || from_a.into_iter().any(|c| {
                c != a
                    && c != b
                    && matches!(
                        (weight(between, (a, c)), weight(between, (c, b))),
                        (Some(x), Some(y)) if x + y >= minimum
                    )
            });
        if implied {
            between.remove(&(a, b));
        }
    }
}

fn find(parent: &mut [usize], mut i: usize) -> usize {
    while parent[i] != i {
        parent[i] = parent[parent[i]];
        i = parent[i];
    }
    i
}

/// Joins two classes under the lower index.
fn unite(parent: &mut [usize], a: usize, b: usize) {
    let (a, b) = (find(parent, a), find(parent, b));
    parent[a.max(b)] = a.min(b);
}

/// Whether the two routes mirror each other about `axis` at doubled position
/// `t`; if so, the matching segments, with whether their ends swap, and vias.
#[allow(clippy::type_complexity)]
pub(super) fn mirror_match(
    routing: &Routing,
    a: &Route,
    b: &Route,
    axis: Axis,
    t: i64,
) -> Option<(Vec<(usize, usize, bool)>, Vec<(usize, usize)>)> {
    let k = usize::from(axis == Axis::Horizontal);
    let flip = |x: i64, y: i64| {
        let mut p = [x, y];
        p[k] = t - p[k];
        (p[0], p[1])
    };
    let width = |s: &Segment| {
        let layer = routing.layers.iter().find(|l| l.id == s.layer);
        s.width.unwrap_or_else(|| layer.map_or(0, |l| l.width))
    };
    if a.segments.len() != b.segments.len() || a.vias.len() != b.vias.len() {
        return None;
    }
    let mut used = vec![false; b.segments.len()];
    let mut segments = Vec::new();
    for (i, s) in a.segments.iter().enumerate() {
        let (mut from, mut to) = (flip(s.x0, s.y0), flip(s.x1, s.y1));
        // A segment along the mirrored direction has its ends swapped.
        let swap = from.0 > to.0 || from.1 > to.1;
        if swap {
            std::mem::swap(&mut from, &mut to);
        }
        let j = b.segments.iter().enumerate().position(|(j, o)| {
            !used[j]
                && o.layer == s.layer
                && width(o) == width(s)
                && (o.x0, o.y0) == from
                && (o.x1, o.y1) == to
        })?;
        used[j] = true;
        segments.push((i, j, swap));
    }
    let mut used = vec![false; b.vias.len()];
    let mut vias = Vec::new();
    for (i, v) in a.vias.iter().enumerate() {
        let at = flip(v.x, v.y);
        let j = b
            .vias
            .iter()
            .enumerate()
            .position(|(j, o)| !used[j] && o.count == v.count && (o.x, o.y) == at)?;
        used[j] = true;
        vias.push((i, j));
    }
    Some((segments, vias))
}

impl Wires {
    /// Reads routes that the route checker has passed.
    pub(super) fn new(
        problem: &Problem,
        resolved: &Resolved<'_>,
        boxes: &[Boxed],
        routes: &Routes,
    ) -> Result<Wires, RedrawReason> {
        let routing = problem.routing.as_ref().expect("the routes were checked");
        let layer_of = |id: &str| {
            routing
                .layers
                .iter()
                .position(|l| l.id == id)
                .expect("validated")
        };
        let one = |l: usize| [l == 0, l == 1];
        let net_of = |name: &str| {
            problem
                .nets
                .iter()
                .position(|n| n.name == name)
                .expect("validated")
        };
        let block_pin = |b: usize, name: &str| {
            let pin = resolved.shapes[b]
                .pins
                .iter()
                .find(|p| p.name == name)
                .expect("validated");
            let (x, y) = orient_point(pin.x, pin.y, resolved.placed[b].orientation);
            let offset = [x - boxes[b].offset[0], y - boxes[b].offset[1]];
            (offset, layer_of(pin.layer.as_deref().expect("validated")))
        };

        // Pins first, so that a class with a pin is named by one.
        let mut nodes = Vec::new();
        for (n, net) in problem.nets.iter().enumerate() {
            for (m, pin) in net.pins.iter().enumerate() {
                let b = resolved.blocks[pin.block.as_str()];
                let (offset, layer) = block_pin(b, &pin.pin);
                nodes.push(Node {
                    name: format!("pins[{n}][{m}]"),
                    net: n,
                    layers: one(layer),
                    input: [0, 1].map(|k| boxes[b].low[k] + offset[k]),
                    pin: Some((b, offset)),
                });
            }
        }
        let pins = nodes.len();
        let mut segments = Vec::new();
        let mut vias = Vec::new();
        for (i, route) in routes.nets.iter().enumerate() {
            let net = net_of(&route.name);
            let mut ends = Vec::new();
            for (j, s) in route.segments.iter().enumerate() {
                let layers = one(layer_of(&s.layer));
                for (end, input) in [("start", [s.x0, s.y0]), ("end", [s.x1, s.y1])] {
                    nodes.push(Node {
                        name: format!("nets[{i}].segments[{j}].{end}"),
                        net,
                        layers,
                        input,
                        pin: None,
                    });
                }
                ends.push([nodes.len() - 2, nodes.len() - 1]);
            }
            segments.push(ends);
            let mut centres = Vec::new();
            for (j, v) in route.vias.iter().enumerate() {
                nodes.push(Node {
                    name: format!("nets[{i}].vias[{j}]"),
                    net,
                    layers: [true, true],
                    input: [v.x, v.y],
                    pin: None,
                });
                centres.push(nodes.len() - 1);
            }
            vias.push(centres);
        }

        // Classes of nodes that keep one coordinate.
        let mut parent = [
            (0..nodes.len()).collect::<Vec<_>>(),
            (0..nodes.len()).collect::<Vec<_>>(),
        ];
        let mut same: BTreeMap<(usize, [i64; 2]), usize> = BTreeMap::new();
        for (i, node) in nodes.iter().enumerate() {
            let first = *same.entry((node.net, node.input)).or_insert(i);
            for p in &mut parent {
                unite(p, first, i);
            }
        }
        // Each segment keeps its ends in order, and the nodes on it between them.
        let mut order = Vec::new();
        for [s, e] in segments.iter().flatten().copied() {
            let along = usize::from(nodes[s].input[0] == nodes[e].input[0]);
            let across = 1 - along;
            unite(&mut parent[across], s, e);
            order.push((s, e, along, 2));
            for (i, node) in nodes.iter().enumerate() {
                let within = nodes[s].input[along] <= node.input[along]
                    && node.input[along] <= nodes[e].input[along];
                let shares = (0..2).any(|l| node.layers[l] && nodes[s].layers[l]);
                if i != s
                    && i != e
                    && node.net == nodes[s].net
                    && shares
                    && within
                    && node.input[across] == nodes[s].input[across]
                {
                    unite(&mut parent[across], s, i);
                    for (a, b) in [(s, i), (i, e)] {
                        let apart = nodes[b].input[along] - nodes[a].input[along];
                        order.push((a, b, along, 2 * apart.min(1)));
                    }
                }
            }
        }

        let mut free = [Vec::new(), Vec::new()];
        let mut at = Vec::with_capacity(nodes.len());
        let mut attached = Vec::new();
        for i in 0..nodes.len() {
            let ends = [0, 1].map(|k| {
                let root = find(&mut parent[k], i);
                match nodes[root].pin {
                    Some((b, offset)) => {
                        if i < pins && root != i {
                            attached.push((root, i, k));
                        }
                        End {
                            base: Base::Block(b),
                            offset: 2 * offset[k],
                        }
                    }
                    None => {
                        if root == i {
                            free[k].push(i);
                        }
                        End {
                            base: Base::Free(root),
                            offset: 0,
                        }
                    }
                }
            });
            at.push(ends);
        }

        let mut wires = Wires {
            shapes: Vec::new(),
            drawn: Vec::new(),
            wants: Vec::new(),
            free,
            nodes,
            at,
            attached,
            mirrored: Vec::new(),
            exempt: Vec::new(),
            segments,
            vias,
            outline: problem.outline,
            axis_ids: problem.symmetry_axes.iter().map(|a| a.id.clone()).collect(),
        };
        // A shape per node first, its centre: names the order terms use.
        for i in 0..wires.nodes.len() {
            wires.shapes.push(Shape {
                name: wires.nodes[i].name.clone(),
                low: wires.at[i],
                high: wires.at[i],
            });
        }
        for &(s, e, along, need) in &order {
            wires.wants.push(Want {
                kind: TermKind::RouteOrder,
                shapes: [s, e],
                axis: Some(along),
                need: [need; 2],
                gap: None,
            });
        }
        wires.shapes_and_wants(problem, resolved, boxes, routes, routing, pins)?;
        wires.mirrors(problem, resolved, routes, routing);
        Ok(wires)
    }

    fn shape(&mut self, name: String, low: [End; 2], high: [End; 2]) -> usize {
        self.shapes.push(Shape { name, low, high });
        self.shapes.len() - 1
    }

    /// A rectangle about a node, `half` doubled units to each side.
    fn about(&mut self, name: String, node: usize, half: [i64; 2]) -> usize {
        let at = self.at[node];
        let low = [0, 1].map(|k| at[k].shifted(-half[k]));
        let high = [0, 1].map(|k| at[k].shifted(half[k]));
        self.shape(name, low, high)
    }

    fn input(&self, boxes: &[Boxed], end: End, k: usize) -> i64 {
        let base = match end.base {
            Base::Block(b) => boxes[b].low[k],
            Base::Free(n) => self.nodes[n].input[k],
            Base::Fixed => 0,
        };
        2 * base + end.offset
    }

    /// The least distance on axis `k` in the input from the low edge of one
    /// box of `a` and `b` to the high edge of the other. Where one holds the
    /// other this is more than their intersection, and what an inset is taken
    /// from: the inset box may still reach across.
    fn overlap(&self, boxes: &[Boxed], a: usize, b: usize, k: usize) -> i64 {
        let (a, b) = (&self.shapes[a], &self.shapes[b]);
        let across =
            |a: &Shape, b: &Shape| self.input(boxes, a.high[k], k) - self.input(boxes, b.low[k], k);
        across(a, b).min(across(b, a))
    }

    /// The axis with more to spare between `a` and `b`, and the two with the
    /// lower one first; none if they are `need` apart on neither axis.
    fn side(&self, boxes: &[Boxed], a: usize, b: usize, need: i64) -> Option<(usize, [usize; 2])> {
        let above = |lower: usize, upper: usize, k: usize| {
            self.input(boxes, self.shapes[upper].low[k], k)
                - self.input(boxes, self.shapes[lower].high[k], k)
        };
        let spare = |k: usize| above(a, b, k).max(above(b, a, k)) - need;
        let k = usize::from(spare(1) > spare(0));
        let shapes = if above(a, b, k) >= need {
            [a, b]
        } else {
            [b, a]
        };
        (spare(k) >= 0).then_some((k, shapes))
    }

    /// Holds `a` and `b` `need` apart, on the axis with more to spare.
    fn apart(
        &mut self,
        boxes: &[Boxed],
        a: usize,
        b: usize,
        need: i64,
        gap: i64,
    ) -> Result<(), RedrawReason> {
        let (k, shapes) = self
            .side(boxes, a, b, need)
            .ok_or(RedrawReason::CornerContact)?;
        self.wants.push(Want {
            kind: TermKind::RouteClearance,
            shapes,
            axis: Some(k),
            need: [need; 2],
            gap: Some(gap),
        });
        Ok(())
    }

    fn shapes_and_wants(
        &mut self,
        problem: &Problem,
        resolved: &Resolved<'_>,
        boxes: &[Boxed],
        routes: &Routes,
        routing: &Routing,
        pins: usize,
    ) -> Result<(), RedrawReason> {
        let spacing = |l: usize| routing.layers[l].spacing;
        let mut all: Vec<Drawn> = Vec::new();
        for i in 0..pins {
            let node = &self.nodes[i];
            let (net, layers) = (node.net, node.layers);
            let width = routing.layers[usize::from(layers[1])].width;
            let name = node.name.clone();
            let shape = self.about(name, i, [width; 2]);
            all.push(Drawn {
                shape,
                net,
                layers,
                wire: false,
                inset: [0; 2],
            });
        }
        // The node of each via shape, for the exemption at a pin.
        let mut via_at: BTreeMap<usize, usize> = BTreeMap::new();
        for (i, route) in routes.nets.iter().enumerate() {
            for (j, s) in route.segments.iter().enumerate() {
                let [from, to] = self.segments[i][j];
                let layers = self.nodes[from].layers;
                let width = s
                    .width
                    .unwrap_or(routing.layers[usize::from(layers[1])].width);
                let mut low = self.at[from];
                let mut high = self.at[to];
                let across = usize::from(s.y0 == s.y1);
                low[across] = low[across].shifted(-width);
                high[across] = high[across].shifted(width);
                let net = self.nodes[from].net;
                let shape = self.shape(format!("nets[{i}].segments[{j}]"), low, high);
                all.push(Drawn {
                    shape,
                    net,
                    layers,
                    wire: true,
                    inset: [0; 2],
                });
            }
            for (j, v) in route.vias.iter().enumerate() {
                let node = self.vias[i][j];
                let size = routing.via.size;
                let pads = [0, 1].map(|l| routing.layers[l].via_pad.unwrap_or(size));
                let pad = pads[0].max(pads[1]);
                let half = [(v.count as i64 - 1) * size + pad, pad];
                let shape = self.about(format!("nets[{i}].vias[{j}]"), node, half);
                via_at.insert(shape, node);
                all.push(Drawn {
                    shape,
                    net: self.nodes[node].net,
                    layers: [true, true],
                    wire: true,
                    inset: pads.map(|p| pad - p),
                });
            }
        }
        self.drawn = all.iter().filter(|d| d.wire).map(|d| d.shape).collect();

        // The solid shapes of each block: its box, or the stretches of a
        // ring's walls that its openings leave.
        let mut obstacles: Vec<Vec<usize>> = Vec::with_capacity(boxes.len());
        for (b, block) in problem.blocks.iter().enumerate() {
            let edge = |offset: i64| End {
                base: Base::Block(b),
                offset,
            };
            let mut pieces = Vec::new();
            match &block.ring {
                // A ring is solid in its walls alone: the cavity is free and
                // an opening is a gap, as the route checker reads them.
                Some(ring) => {
                    let solid = crate::route_check::walls(
                        resolved.shapes[b].bbox,
                        ring,
                        resolved.placed[b],
                    );
                    for (j, quad) in solid.iter().enumerate() {
                        let at = |i: usize| edge(quad[i] - 2 * boxes[b].low[i % 2]);
                        pieces.push(self.shape(
                            format!("blocks[{b}].walls[{j}]"),
                            [at(0), at(1)],
                            [at(2), at(3)],
                        ));
                    }
                }
                None => {
                    let high = [0, 1].map(|k| edge(2 * boxes[b].size[k]));
                    pieces.push(self.shape(format!("blocks[{b}]"), [edge(0); 2], high));
                }
            }
            obstacles.push(pieces);
        }
        let keep_outs: Vec<usize> = problem
            .keep_outs
            .iter()
            .enumerate()
            .map(|(i, k)| {
                let fixed = |v: i64| End {
                    base: Base::Fixed,
                    offset: 2 * v,
                };
                let r = k.rect;
                self.shape(
                    format!("keep_outs[{i}]"),
                    [fixed(r.x0), fixed(r.y0)],
                    [fixed(r.x1), fixed(r.y1)],
                )
            })
            .collect();

        for (i, a) in all.iter().enumerate() {
            for b in &all[i + 1..] {
                let shared = || (0..2).filter(|&l| a.layers[l] && b.layers[l]);
                let inset = |l: usize| a.inset[l] + b.inset[l];
                // Touching is a short, even with a spacing of 0.
                let clearance = shared()
                    .map(|l| ((2 * spacing(l)).max(1) - inset(l), spacing(l)))
                    .max();
                let Some((need, gap)) = clearance else {
                    continue;
                };
                if a.net != b.net {
                    if a.wire || b.wire {
                        self.apart(boxes, a.shape, b.shape, need, gap)?;
                    }
                    continue;
                }
                // The layer on which the two overlap the most.
                let inset = shared().map(inset).min().expect("they share a layer");
                let over = [0, 1].map(|k| self.overlap(boxes, a.shape, b.shape, k) - inset);
                if over[0] >= 0 && over[1] >= 0 && over != [0, 0] {
                    for shapes in [[a.shape, b.shape], [b.shape, a.shape]] {
                        self.wants.push(Want {
                            kind: TermKind::RouteContact,
                            shapes,
                            axis: None,
                            need: [over[0].min(1) + inset, over[1].min(1) + inset],
                            gap: None,
                        });
                    }
                }
            }
        }

        for d in all.iter().filter(|d| d.wire) {
            for (b, block) in problem.blocks.iter().enumerate() {
                let obstructs = block.obstructs.as_ref().expect("validated");
                let via = via_at.get(&d.shape).copied();
                // A via at the block's own pin on the layer is allowed.
                let at_pin = |l: usize| {
                    via.is_some_and(|node| {
                        resolved.shapes[b].pins.iter().any(|p| {
                            let placed = resolved.placed[b];
                            let (x, y) = orient_point(p.x, p.y, placed.orientation);
                            p.layer.as_deref() == Some(routing.layers[l].id.as_str())
                                && [x + placed.x, y + placed.y] == self.nodes[node].input
                        })
                    })
                };
                let shared =
                    || (0..2).filter(|&l| d.layers[l] && obstructs.contains(&routing.layers[l].id));
                let need = |l: usize| (2 * spacing(l) - d.inset[l], spacing(l));
                let mut held = shared().map(need).max();
                let kept = shared().filter(|&l| !at_pin(l)).map(need).max();
                // Where the exemption is what lets the via be this close, the
                // via must stay on the pin. One that is clear of all that is
                // solid does not need it, and keeps its distance as any other.
                let close = held.is_some_and(|(need, _)| {
                    let apart = |&solid| self.side(boxes, d.shape, solid, need).is_some();
                    !obstacles[b].iter().all(apart)
                });
                if close && held.map(|n| n.0) > kept.map(|n| n.0) {
                    let node = via.expect("only a via is exempt");
                    let offset = [0, 1].map(|k| self.nodes[node].input[k] - boxes[b].low[k]);
                    self.exempt.push((node, b, offset));
                    held = kept;
                }
                if let Some((need, gap)) = held {
                    for &solid in &obstacles[b] {
                        self.apart(boxes, d.shape, solid, need, gap)?;
                    }
                }
            }
            for &k in &keep_outs {
                self.apart(boxes, d.shape, k, 0, 0)?;
            }
        }
        Ok(())
    }

    /// The pairs whose input routes mirror each other, node by node.
    fn mirrors(
        &mut self,
        problem: &Problem,
        resolved: &Resolved<'_>,
        routes: &Routes,
        routing: &Routing,
    ) {
        for pair in &routing.pairs {
            let route = |n: &str| routes.nets.iter().position(|r| r.name == n);
            let (Some(a), Some(b)) = (route(&pair.a), route(&pair.b)) else {
                continue;
            };
            let s = problem
                .symmetry_axes
                .iter()
                .position(|x| x.id == pair.axis)
                .expect("validated");
            let axis = problem.symmetry_axes[s].axis;
            let found = mirror_match(
                routing,
                &routes.nets[a],
                &routes.nets[b],
                axis,
                resolved.axes[s],
            );
            let Some((segments, vias)) = found else {
                continue;
            };
            for (i, j, swap) in segments {
                for end in 0..2 {
                    let other = if swap { 1 - end } else { end };
                    self.mirrored
                        .push((self.segments[a][i][end], self.segments[b][j][other], s));
                }
            }
            for (i, j) in vias {
                self.mirrored.push((self.vias[a][i], self.vias[b][j], s));
            }
        }
    }

    /// The input's value of the free variable node `n` names.
    pub(super) fn value(&self, n: usize, k: usize) -> i64 {
        self.nodes[n].input[k]
    }

    pub(super) fn name(&self, n: usize) -> &str {
        &self.nodes[n].name
    }

    /// The box of the drawn shapes on axis `k` with the given block low edges
    /// and free values, rounded out to whole units.
    pub(super) fn hull(
        &self,
        k: usize,
        block: &dyn Fn(usize) -> i64,
        free: &dyn Fn(usize) -> i64,
    ) -> Option<(i64, i64)> {
        let value = |e: End| {
            let base = match e.base {
                Base::Block(b) => block(b),
                Base::Free(n) => free(n),
                Base::Fixed => 0,
            };
            2 * base + e.offset
        };
        self.drawn
            .iter()
            .map(|&s| {
                let s = &self.shapes[s];
                (
                    value(s.low[k]).div_euclid(2),
                    -(-value(s.high[k])).div_euclid(2),
                )
            })
            .reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))
    }

    /// Segment ends as `(start, end)` bases, for the length of the wires
    /// along axis `k`.
    pub(super) fn lengths(&self, k: usize) -> Vec<(Base, Base)> {
        self.segments
            .iter()
            .flatten()
            .map(|&[s, e]| (self.at[s][k].base, self.at[e][k].base))
            .filter(|(s, e)| s != e)
            .collect()
    }

    /// The routes with every node moved to its solved position.
    pub(super) fn redraw(&self, routes: &Routes, value: &dyn Fn(Base, usize) -> i64) -> Routes {
        let at = |n: usize, k: usize| {
            let e = self.at[n][k];
            value(e.base, k) + e.offset / 2
        };
        let mut out = routes.clone();
        for (i, route) in out.nets.iter_mut().enumerate() {
            for (j, s) in route.segments.iter_mut().enumerate() {
                let [from, to] = self.segments[i][j];
                *s = Segment {
                    x0: at(from, 0),
                    y0: at(from, 1),
                    x1: at(to, 0),
                    y1: at(to, 1),
                    ..s.clone()
                };
            }
            for (j, v) in route.vias.iter_mut().enumerate() {
                let n = self.vias[i][j];
                *v = ViaChange {
                    x: at(n, 0),
                    y: at(n, 1),
                    ..*v
                };
            }
        }
        out
    }

    /// Adds the routes' rows of axis `k` to the system. `var` gives the
    /// system's variable of a base, `low` and `high` those of `L` and `R`,
    /// and `across` the symmetry axes that are variables, first in order.
    pub(super) fn rows(
        &self,
        k: usize,
        system: &mut System,
        var: &dyn Fn(Base) -> usize,
        (low, high): (usize, usize),
        across: &[usize],
        pinned: bool,
    ) {
        // Rows between two variables, the tightest of each.
        let mut between: BTreeMap<(usize, usize), (i64, Term)> = BTreeMap::new();
        // Rows on one variable.
        let mut single: BTreeMap<(usize, usize, i64), (i64, Term)> = BTreeMap::new();
        let base = |e: End| (e.base != Base::Fixed).then(|| var(e.base));
        // `upper - lower >= need`, with each edge twice its variable plus its offset.
        let mut difference = |lower: (Option<usize>, i64),
                              upper: (Option<usize>, i64),
                              need: i64,
                              mut term: Term| {
            if lower.0 == upper.0 {
                return;
            }
            let rhs = (need - upper.1 + lower.1 + 1).div_euclid(2);
            term.minimum = rhs;
            match (lower.0, upper.0) {
                (Some(a), Some(b)) => {
                    let held = between.entry((a, b)).or_insert((rhs, term.clone()));
                    if rhs > held.0 {
                        *held = (rhs, term);
                    }
                }
                (a, b) => {
                    let (v, sign) = match (a, b) {
                        (None, Some(b)) => (b, 1),
                        (Some(a), None) => (a, -1),
                        _ => return,
                    };
                    let held = single
                        .entry((v, usize::from(sign < 0), sign))
                        .or_insert((rhs, term.clone()));
                    if rhs > held.0 {
                        *held = (rhs, term);
                    }
                }
            }
        };
        let term = |kind, names: &[usize]| Term {
            kind,
            constraint: None,
            blocks: Vec::new(),
            shapes: names.iter().map(|&s| self.shapes[s].name.clone()).collect(),
            sense: None,
            side: None,
            gap: None,
            minimum: 0,
            coefficient: Fraction {
                numerator: 0,
                denominator: 1,
            },
        };

        for want in &self.wants {
            if want.axis.is_some_and(|a| a != k) {
                continue;
            }
            let [a, b] = want.shapes;
            // A clearance and an order put `b` above `a`; a contact keeps
            // the high edge of `a` above the low edge of `b`.
            let (lower, upper) = if want.kind == TermKind::RouteContact {
                (self.shapes[b].low[k], self.shapes[a].high[k])
            } else {
                (self.shapes[a].high[k], self.shapes[b].low[k])
            };
            let mut t = term(want.kind, &[a, b]);
            t.gap = want.gap;
            difference(
                (base(lower), lower.offset),
                (base(upper), upper.offset),
                want.need[k],
                t,
            );
        }
        for &s in &self.drawn {
            let shape = &self.shapes[s];
            let (l, h) = (shape.low[k], shape.high[k]);
            difference(
                (Some(low), 0),
                (base(l), l.offset),
                0,
                term(TermKind::RouteSpanLow, &[s]),
            );
            difference(
                (base(h), h.offset),
                (Some(high), 0),
                0,
                term(TermKind::RouteSpanHigh, &[s]),
            );
        }
        prune(&mut between, &system.rows);
        for ((a, b), (rhs, t)) in between {
            system.term(&[(b, 1), (a, -1)], rhs, t);
        }
        for ((v, _, sign), (rhs, t)) in single {
            system.term(&[(v, sign)], rhs, t);
        }

        for &s in &self.drawn {
            let Some(o) = self.outline else { break };
            let shape = &self.shapes[s];
            for (side, end, sign, edge) in [
                (Side::Low, shape.low[k], 1, [o.x0, o.y0][k]),
                (Side::High, shape.high[k], -1, [o.x1, o.y1][k]),
            ] {
                let Some(v) = base(end) else { continue };
                // sign * (2 v + offset) >= sign * 2 edge
                let rhs = (sign * (2 * edge - end.offset) + 1).div_euclid(2);
                let mut t = term(TermKind::RouteOutline, &[s]);
                t.side = Some(side);
                t.minimum = rhs;
                system.term(&[(v, sign)], rhs, t);
            }
        }

        for &(root, pin, axis) in &self.attached {
            if axis != k {
                continue;
            }
            // Both are in one class, so their blocks must keep them level.
            let a = self.at[root][k];
            let (Base::Block(_), Some((block, offset))) = (a.base, self.nodes[pin].pin) else {
                continue;
            };
            let own = var(Base::Block(block));
            if base(a) == Some(own) {
                continue;
            }
            system.equality(
                &[(own, 1), (var(a.base), -1)],
                a.offset / 2 - offset[k],
                term(TermKind::RouteAttach, &[root, pin]),
            );
        }

        for &(a, b, s) in &self.mirrored {
            let (ea, eb) = (self.at[a][k], self.at[b][k]);
            let (va, vb) = (var(ea.base), var(eb.base));
            let mut t = term(TermKind::RouteMirror, &[a, b]);
            t.constraint = Some(self.axis_ids[s].clone());
            match across.iter().position(|&x| x == s) {
                // c(a) + c(b) = t
                Some(p) => system.equality(
                    &[(va, 1), (vb, 1), (p, -1)],
                    -(ea.offset + eb.offset) / 2,
                    t,
                ),
                None if va != vb => {
                    system.equality(&[(vb, 1), (va, -1)], (ea.offset - eb.offset) / 2, t)
                }
                None => {}
            }
        }

        for &(node, block, offset) in &self.exempt {
            let at = self.at[node][k];
            let (own, via) = (var(Base::Block(block)), var(at.base));
            if own == via {
                continue;
            }
            // The pin is the block's, so a ring is named whole, not by a wall.
            let mut t = term(TermKind::RouteExempt, &[node]);
            t.shapes.push(format!("blocks[{block}]"));
            system.equality(&[(own, 1), (via, -1)], at.offset / 2 - offset[k], t);
        }

        if pinned {
            // Every drawn coordinate, whether free or carried by a block.
            let drawn = self.segments.iter().flatten().flatten();
            let mut ranged = BTreeMap::new();
            for &n in drawn.chain(self.vias.iter().flatten()) {
                let at = self.at[n][k];
                ranged.entry((var(at.base), at.offset)).or_insert(n);
            }
            for ((v, offset), n) in ranged {
                for (side, sign) in [(Side::Low, 1), (Side::High, -1)] {
                    let minimum = -MAX_COORDINATE - sign * (offset / 2);
                    let mut t = term(TermKind::RouteRange, &[n]);
                    t.side = Some(side);
                    t.minimum = minimum;
                    system.term(&[(v, sign)], minimum, t);
                }
            }
        }
    }
}
