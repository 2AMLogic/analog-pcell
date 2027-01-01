//! The route half of the verifier. It rebuilds the points, shapes and classes
//! of the input routes from the documents, by its own code, so that every
//! route term and every returned route can be judged.

use std::collections::BTreeMap;

use super::{require, Inequality, Outcome, RectSide};
use crate::compact::{Report, RouteCompaction, Sense, Side, Term, TermKind, Variable};
use crate::model::{
    Axis, LayoutPlan, Orientation, PlacedBlock, Placement, Problem, Rect, Ring, Route, Routes,
    Routing, Wall, MAX_COORDINATE,
};
use crate::route_check::check_routes;
use crate::validate::resolve;

/// Twice a coordinate on one axis: twice `variable` plus `offset`, with
/// `input` its value in the input.
#[derive(Clone)]
struct Edge {
    variable: Option<Variable>,
    offset: i64,
    input: i64,
}

impl Edge {
    fn shifted(&self, by: i64) -> Edge {
        Edge {
            variable: self.variable.clone(),
            offset: self.offset + by,
            input: self.input + by,
        }
    }
}

#[derive(Clone)]
struct Shape {
    /// None for a block or a keep-out.
    net: Option<usize>,
    block: Option<usize>,
    layers: [bool; 2],
    drawn: bool,
    /// The centre of a via.
    via: Option<[i64; 2]>,
    /// By how much each edge lies inside `low` and `high` on each layer, in
    /// doubled units: a via's box is its larger landing pad.
    inset: [i64; 2],
    low: [Edge; 2],
    high: [Edge; 2],
}

impl Shape {
    /// The input rectangle in doubled coordinates.
    fn rect(&self) -> Rect {
        Rect {
            x0: self.low[0].input,
            y0: self.low[1].input,
            x1: self.high[0].input,
            y1: self.high[1].input,
        }
    }
}

struct Point {
    net: usize,
    layers: [bool; 2],
    input: [i64; 2],
    /// The block that holds it and its offset from the low edges, for a pin.
    pin: Option<(usize, [i64; 2])>,
    /// The first point of its class, per axis.
    class: [usize; 2],
}

/// A segment end or via of one route.
struct Mark<'r> {
    name: String,
    /// The layer and width of a wire, or the count of a via.
    make: (Option<&'r String>, i64),
    at: [i64; 2],
    /// The segment's other end; `at` for a via.
    other: [i64; 2],
}

pub(super) struct Geometry<'a> {
    problem: &'a Problem,
    routing: &'a Routing,
    routes: &'a Routes,
    block_variables: Vec<Variable>,
    names: Vec<String>,
    index: BTreeMap<String, usize>,
    points: Vec<Point>,
    shapes: BTreeMap<String, Shape>,
    /// Start and end point of every segment.
    segments: Vec<[usize; 2]>,
    /// Pin squares of every block: `(x, y, layer)` in the input.
    block_pins: Vec<Vec<(i64, i64, usize)>>,
    /// The box of every block in the input.
    boxes: Vec<Rect>,
    /// Input positions of the symmetry axes, doubled.
    axes: Vec<i64>,
}

/// The placed rectangle of a block-frame rectangle: oriented about the
/// block's local origin, then moved to the block's position.
fn place(r: &Rect, at: &PlacedBlock) -> Rect {
    let [ax, ay] = turned(r.x0, r.y0, at.orientation);
    let [bx, by] = turned(r.x1, r.y1, at.orientation);
    Rect {
        x0: ax.min(bx) + at.x,
        y0: ay.min(by) + at.y,
        x1: ax.max(bx) + at.x,
        y1: ay.max(by) + at.y,
    }
}

/// The solid stretches of a placed ring's walls, in the order the format
/// states: the left wall, the right, the bottom, then the top, each from the
/// low end of the `bbox` to its high end in the block's own frame, with the
/// openings of that wall cut out. Every wall spans the whole side, so the
/// four of them share the corners.
fn wall_pieces(bbox: &Rect, ring: &Ring, at: &PlacedBlock) -> Vec<Rect> {
    let mut pieces = Vec::new();
    for side in [Wall::Left, Wall::Right, Wall::Bottom, Wall::Top] {
        let along_y = matches!(side, Wall::Left | Wall::Right);
        let span = if along_y {
            (bbox.y0, bbox.y1)
        } else {
            (bbox.x0, bbox.x1)
        };
        // The solid stretches are what the openings leave of the span.
        let mut cut: Vec<(i64, i64)> = ring
            .openings
            .iter()
            .filter(|o| o.side == side)
            .map(|o| (o.start, o.end))
            .collect();
        cut.sort_unstable();
        let mut solid = Vec::new();
        let mut at_end = span.0;
        for (start, end) in cut {
            if at_end < start {
                solid.push((at_end, start));
            }
            at_end = at_end.max(end);
        }
        if at_end < span.1 {
            solid.push((at_end, span.1));
        }
        for (from, to) in solid {
            let strip = match side {
                Wall::Left => (bbox.x0, bbox.x0 + ring.wall),
                Wall::Right => (bbox.x1 - ring.wall, bbox.x1),
                Wall::Bottom => (bbox.y0, bbox.y0 + ring.wall),
                Wall::Top => (bbox.y1 - ring.wall, bbox.y1),
            };
            let local = if along_y {
                Rect {
                    x0: strip.0,
                    y0: from,
                    x1: strip.1,
                    y1: to,
                }
            } else {
                Rect {
                    x0: from,
                    y0: strip.0,
                    x1: to,
                    y1: strip.1,
                }
            };
            pieces.push(place(&local, at));
        }
    }
    pieces
}

fn turned(x: i64, y: i64, o: Orientation) -> [i64; 2] {
    let x = match o {
        Orientation::MirrorX | Orientation::Rotate180 => -x,
        _ => x,
    };
    let y = match o {
        Orientation::MirrorY | Orientation::Rotate180 => -y,
        _ => y,
    };
    [x, y]
}

/// Whether each wire and via of `a` has its image in `b` about the line.
fn mirrored(routing: &Routing, a: &Route, b: &Route, axis: Axis, twice: i64) -> bool {
    let k = usize::from(axis == Axis::Horizontal);
    let wires = |route: &Route, flip: bool| {
        let mut all: Vec<_> = route
            .segments
            .iter()
            .map(|s| {
                let mut ends = [[s.x0, s.y0], [s.x1, s.y1]];
                if flip {
                    for end in &mut ends {
                        end[k] = twice - end[k];
                    }
                    ends.sort_unstable();
                }
                let own = routing.layers.iter().find(|l| l.id == s.layer);
                let width = s.width.or(own.map(|l| l.width));
                (s.layer.clone(), width, ends)
            })
            .collect();
        all.sort();
        all
    };
    let vias = |route: &Route, flip: bool| {
        let mut all: Vec<_> = route
            .vias
            .iter()
            .map(|v| {
                let mut at = [v.x, v.y];
                if flip {
                    at[k] = twice - at[k];
                }
                (at, v.count)
            })
            .collect();
        all.sort_unstable();
        all
    };
    wires(a, true) == wires(b, false) && vias(a, true) == vias(b, false)
}

/// `upper - lower >= need`, in doubled units.
fn difference(lower: &Edge, upper: &Edge, need: i64) -> Outcome<Inequality> {
    require(lower.variable != upper.variable, || {
        "a route term relates one variable to itself".to_owned()
    })?;
    let mut coefficients = Vec::new();
    if let Some(v) = &upper.variable {
        coefficients.push((v.clone(), 1));
    }
    if let Some(v) = &lower.variable {
        coefficients.push((v.clone(), -1));
    }
    Ok(Inequality {
        coefficients,
        minimum: (need - upper.offset + lower.offset + 1)
            .div_euclid(2)
            .into(),
    })
}

impl<'a> Geometry<'a> {
    pub(super) fn new(
        problem: &'a Problem,
        plan: &LayoutPlan,
        input: &Placement,
        routes: &'a Routes,
        boxes: &[Rect],
    ) -> Outcome<Self> {
        let judged = check_routes(problem, plan, input, routes).map_err(|e| e.to_string())?;
        require(judged.satisfied, || {
            "the input routes break routing rules".to_owned()
        })?;
        let resolved = resolve(problem, plan, input).map_err(|e| e.to_string())?;
        let routing = problem.routing.as_ref().expect("checked above");
        let layer_of = |id: &str| {
            routing
                .layers
                .iter()
                .position(|l| l.id == id)
                .expect("validated")
        };
        let on = |l: usize| [l == 0, l == 1];
        let block_variables: Vec<Variable> = problem
            .blocks
            .iter()
            .map(|b| Variable::Block(b.id.clone()))
            .collect();
        let block_pins: Vec<Vec<(i64, i64, usize)>> = (0..problem.blocks.len())
            .map(|b| {
                let at = resolved.placed[b];
                resolved.shapes[b]
                    .pins
                    .iter()
                    .filter_map(|p| {
                        let [x, y] = turned(p.x, p.y, at.orientation);
                        Some((x + at.x, y + at.y, layer_of(p.layer.as_deref()?)))
                    })
                    .collect()
            })
            .collect();

        let mut names = Vec::new();
        let mut points = Vec::new();
        let mut add = |name: String, point: Point| {
            names.push(name);
            points.push(point);
            points.len() - 1
        };
        for (n, net) in problem.nets.iter().enumerate() {
            for (m, pin) in net.pins.iter().enumerate() {
                let b = resolved.blocks[pin.block.as_str()];
                let at = resolved.placed[b];
                let own = resolved.shapes[b]
                    .pins
                    .iter()
                    .find(|p| p.name == pin.pin)
                    .expect("validated");
                let [x, y] = turned(own.x, own.y, at.orientation);
                let position = [x + at.x, y + at.y];
                let offset = [position[0] - boxes[b].x0, position[1] - boxes[b].y0];
                add(
                    format!("pins[{n}][{m}]"),
                    Point {
                        net: n,
                        layers: on(layer_of(own.layer.as_deref().expect("validated"))),
                        input: position,
                        pin: Some((b, offset)),
                        class: [0; 2],
                    },
                );
            }
        }
        let mut segments = Vec::new();
        let mut drawn: Vec<(String, usize, usize, i64, Option<usize>)> = Vec::new();
        for (i, route) in routes.nets.iter().enumerate() {
            let net = problem
                .nets
                .iter()
                .position(|n| n.name == route.name)
                .expect("validated");
            let point = |layers: [bool; 2], input: [i64; 2]| Point {
                net,
                layers,
                input,
                pin: None,
                class: [0; 2],
            };
            for (j, s) in route.segments.iter().enumerate() {
                let l = layer_of(&s.layer);
                let name = format!("nets[{i}].segments[{j}]");
                let start = add(format!("{name}.start"), point(on(l), [s.x0, s.y0]));
                let end = add(format!("{name}.end"), point(on(l), [s.x1, s.y1]));
                segments.push([start, end]);
                let width = s.width.unwrap_or(routing.layers[l].width);
                drawn.push((name, start, end, width, None));
            }
            for (j, v) in route.vias.iter().enumerate() {
                let name = format!("nets[{i}].vias[{j}]");
                let at = add(name.clone(), point([true, true], [v.x, v.y]));
                drawn.push((name, at, at, routing.via.size, Some(v.count)));
            }
        }

        // Classes, by passing the lowest index along every link.
        let on_segment = |p: usize, s: usize, e: usize, points: &[Point]| {
            let along = usize::from(points[s].input[0] == points[e].input[0]);
            let (at, from, to) = (points[p].input, points[s].input, points[e].input);
            points[p].net == points[s].net
                && (0..2).any(|l| points[p].layers[l] && points[s].layers[l])
                && at[1 - along] == from[1 - along]
                && from[along] <= at[along]
                && at[along] <= to[along]
        };
        let mut links: [Vec<(usize, usize)>; 2] = [Vec::new(), Vec::new()];
        let mut same: BTreeMap<(usize, [i64; 2]), usize> = BTreeMap::new();
        for (i, p) in points.iter().enumerate() {
            let first = *same.entry((p.net, p.input)).or_insert(i);
            links[0].push((first, i));
            links[1].push((first, i));
        }
        for &[s, e] in &segments {
            let along = usize::from(points[s].input[0] == points[e].input[0]);
            let across = &mut links[1 - along];
            across.push((s, e));
            across.extend(
                (0..points.len())
                    .filter(|&p| on_segment(p, s, e, &points))
                    .map(|p| (s, p)),
            );
        }
        for (k, links) in links.iter().enumerate() {
            let mut label: Vec<usize> = (0..points.len()).collect();
            let mut changed = true;
            while changed {
                changed = false;
                for &(a, b) in links {
                    let least = label[a].min(label[b]);
                    changed |= label[a] != least || label[b] != least;
                    (label[a], label[b]) = (least, least);
                }
            }
            for (p, l) in points.iter_mut().zip(label) {
                p.class[k] = l;
            }
        }

        let mut geometry = Geometry {
            problem,
            routing,
            routes,
            block_variables,
            index: names.iter().cloned().zip(0..).collect(),
            names,
            points,
            shapes: BTreeMap::new(),
            segments,
            block_pins,
            boxes: boxes.to_vec(),
            axes: resolved.axes.clone(),
        };
        let pins: usize = problem.nets.iter().map(|n| n.pins.len()).sum();
        for i in 0..pins {
            let p = &geometry.points[i];
            let (net, layers) = (p.net, p.layers);
            let half = routing.layers[usize::from(layers[1])].width;
            let shape = Shape {
                net: Some(net),
                block: None,
                layers,
                drawn: false,
                via: None,
                inset: [0; 2],
                low: [0, 1].map(|k| geometry.centre(i, k).shifted(-half)),
                high: [0, 1].map(|k| geometry.centre(i, k).shifted(half)),
            };
            geometry.shapes.insert(geometry.names[i].clone(), shape);
        }
        for (name, start, end, width, via) in drawn {
            let p = &geometry.points[start];
            let mut inset = [0; 2];
            let half = match via {
                Some(count) => {
                    let pads = [0, 1].map(|l| routing.layers[l].via_pad.unwrap_or(width));
                    let outer = pads[0].max(pads[1]);
                    inset = pads.map(|pad| outer - pad);
                    [(count as i64 - 1) * width + outer, outer]
                }
                None => {
                    let flat = p.input[1] == geometry.points[end].input[1];
                    if flat {
                        [0, width]
                    } else {
                        [width, 0]
                    }
                }
            };
            let shape = Shape {
                net: Some(p.net),
                block: None,
                layers: p.layers,
                drawn: true,
                via: via.map(|_| p.input),
                inset,
                low: [0, 1].map(|k| geometry.centre(start, k).shifted(-half[k])),
                high: [0, 1].map(|k| geometry.centre(end, k).shifted(half[k])),
            };
            geometry.shapes.insert(name, shape);
        }
        let fixed = |v: i64| Edge {
            variable: None,
            offset: 2 * v,
            input: 2 * v,
        };
        let mut solid = |name: String, block: Option<usize>, low: [Edge; 2], high: [Edge; 2]| {
            let shape = Shape {
                net: None,
                block,
                layers: [true, true],
                drawn: false,
                via: None,
                inset: [0; 2],
                low,
                high,
            };
            geometry.shapes.insert(name, shape);
        };
        for (b, r) in boxes.iter().enumerate() {
            let edge = |low: i64, size: i64| Edge {
                variable: Some(geometry.block_variables[b].clone()),
                offset: 2 * size,
                input: 2 * (low + size),
            };
            // A rectangle of the block, by its offsets from the block's box.
            let piece = |p: &Rect| {
                (
                    [edge(r.x0, p.x0 - r.x0), edge(r.y0, p.y0 - r.y0)],
                    [edge(r.x0, p.x1 - r.x0), edge(r.y0, p.y1 - r.y0)],
                )
            };
            match &problem.blocks[b].ring {
                // A ring is solid in its walls alone.
                Some(ring) => {
                    let at = resolved.placed[b];
                    for (j, p) in wall_pieces(resolved.shapes[b].bbox, ring, at)
                        .iter()
                        .enumerate()
                    {
                        let (low, high) = piece(p);
                        solid(format!("blocks[{b}].walls[{j}]"), Some(b), low, high);
                    }
                }
                None => {
                    let (low, high) = piece(r);
                    solid(format!("blocks[{b}]"), Some(b), low, high);
                }
            }
        }
        for (i, k) in problem.keep_outs.iter().enumerate() {
            let r = k.rect;
            solid(
                format!("keep_outs[{i}]"),
                None,
                [fixed(r.x0), fixed(r.y0)],
                [fixed(r.x1), fixed(r.y1)],
            );
        }
        Ok(geometry)
    }

    /// The centre of a point, on the variable its class keeps.
    fn centre(&self, p: usize, k: usize) -> Edge {
        let root = self.points[p].class[k];
        let (variable, offset) = match self.points[root].pin {
            Some((b, offset)) => (self.block_variables[b].clone(), 2 * offset[k]),
            None => (Variable::Route(self.names[root].clone()), 0),
        };
        Edge {
            variable: Some(variable),
            offset,
            input: 2 * self.points[p].input[k],
        }
    }

    /// The input's box of the wires and vias on axis `k`.
    pub(super) fn hull(&self, k: usize) -> Option<(i64, i64)> {
        self.shapes
            .values()
            .filter(|s| s.drawn)
            .map(|s| {
                (
                    s.low[k].input.div_euclid(2),
                    -(-s.high[k].input).div_euclid(2),
                )
            })
            .reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))
    }

    /// The gap two shapes keep, and the least doubled distance, if they must
    /// keep apart at all.
    fn separation(&self, a: &Shape, b: &Shape) -> Option<(i64, i64)> {
        let (a, b) = if a.drawn { (a, b) } else { (b, a) };
        if !a.drawn {
            return None;
        }
        let spacing = |l: usize| self.routing.layers[l].spacing;
        if let Some(net) = b.net {
            // Touching is a short, even with a spacing of 0.
            let (need, gap) = (0..2)
                .filter(|&l| a.layers[l] && b.layers[l])
                .map(|l| {
                    let need = (2 * spacing(l)).max(1) - a.inset[l] - b.inset[l];
                    (need, spacing(l))
                })
                .max()?;
            return (a.net != Some(net)).then_some((gap, need));
        }
        let Some(block) = b.block else {
            return Some((0, 0));
        };
        let (need, gap) = self.obstruction(a, block, self.exempt(a, block))?;
        Some((gap, need))
    }

    /// The least doubled distance drawn shape `a` owes `block`, with the
    /// spacing it comes from; `exempting` leaves out the layers on which `a`
    /// is a via at the block's own pin.
    fn obstruction(&self, a: &Shape, block: usize, exempting: bool) -> Option<(i64, i64)> {
        let obstructs = self.problem.blocks[block].obstructs.as_ref()?;
        (0..2)
            .filter(|&l| a.layers[l] && obstructs.contains(&self.routing.layers[l].id))
            .filter(|&l| {
                !(exempting
                    && a.via
                        .is_some_and(|[x, y]| self.block_pins[block].contains(&(x, y, l))))
            })
            .map(|l| {
                let spacing = self.routing.layers[l].spacing;
                (2 * spacing - a.inset[l], spacing)
            })
            .max()
    }

    /// Whether shape `a` is allowed so near `block` only as a via on its pin,
    /// which it must then stay on: without the exemption it would owe the
    /// block more, and some solid part of the block is nearer than that.
    fn exempt(&self, a: &Shape, block: usize) -> bool {
        let need = |exempting| self.obstruction(a, block, exempting).map(|n| n.0);
        let Some(full) = need(false) else {
            return false;
        };
        a.drawn
            && need(true).is_none_or(|kept| kept < full)
            && self
                .shapes
                .values()
                .filter(|s| s.block == Some(block))
                .any(|solid| Self::side(a, solid, full).is_none())
    }

    /// Where point `p` is from the low edge of `block` on axis `k`, in the input.
    fn offset_in(&self, p: usize, block: usize, k: usize) -> i64 {
        let box_of = self.boxes[block];
        self.points[p].input[k] - [box_of.x0, box_of.y0][k]
    }

    /// Whether `p` is on segment `[s, e]`, which runs along axis `along`.
    fn lies_on(&self, p: usize, [s, e]: [usize; 2], along: usize) -> bool {
        let (at, from, to) = (
            self.points[p].input,
            self.points[s].input,
            self.points[e].input,
        );
        self.points[p].net == self.points[s].net
            && (0..2).any(|l| self.points[p].layers[l] && self.points[s].layers[l])
            && at[1 - along] == from[1 - along]
            && from[along] <= at[along]
            && at[along] <= to[along]
    }

    /// Which segment end or via of route `b` is the image of each one of route
    /// `a` in the input, one to one; none when the routes do not mirror about
    /// symmetry axis `s`. Of equal entries, the first unused one is taken.
    fn images(&self, a: usize, b: usize, s: usize) -> Option<Vec<(String, String)>> {
        let normal = usize::from(self.problem.symmetry_axes[s].axis == Axis::Horizontal);
        let image = |mut at: [i64; 2]| {
            at[normal] = self.axes[s] - at[normal];
            at
        };
        let (from, mut to) = (self.marks(a), self.marks(b));
        if from.len() != to.len() {
            return None;
        }
        from.into_iter()
            .map(|m| {
                let i = to.iter().position(|o| {
                    o.make == m.make && o.at == image(m.at) && o.other == image(m.other)
                })?;
                Some((m.name, to.remove(i).name))
            })
            .collect()
    }

    /// Whether the mirror about `axis` ties point `p` to point `q`: a pair on
    /// it has input routes that mirror, `p` is a segment end or via of its
    /// `a`, and `q` is the image of it in its `b`. A pin is never tied,
    /// wherever it lies.
    fn tied(&self, p: &str, q: &str, axis: &str) -> bool {
        let Some(s) = self.problem.symmetry_axes.iter().position(|x| x.id == axis) else {
            return false;
        };
        let route = |n: &str| self.routes.nets.iter().position(|r| r.name == n);
        self.routing
            .pairs
            .iter()
            .filter(|x| x.axis == axis)
            .filter_map(|x| self.images(route(&x.a)?, route(&x.b)?, s))
            .any(|images| images.iter().any(|(from, to)| from == p && to == q))
    }

    /// The segment ends and vias of route `i`.
    fn marks(&self, i: usize) -> Vec<Mark<'_>> {
        let route = &self.routes.nets[i];
        let mut marks = Vec::new();
        for (j, s) in route.segments.iter().enumerate() {
            let own = self.routing.layers.iter().find(|l| l.id == s.layer);
            let width = s.width.or(own.map(|l| l.width)).unwrap_or(0);
            let ends = [("start", [s.x0, s.y0]), ("end", [s.x1, s.y1])];
            for (e, (end, at)) in ends.into_iter().enumerate() {
                marks.push(Mark {
                    name: format!("nets[{i}].segments[{j}].{end}"),
                    make: (Some(&s.layer), width),
                    at,
                    other: ends[1 - e].1,
                });
            }
        }
        for (j, v) in route.vias.iter().enumerate() {
            marks.push(Mark {
                name: format!("nets[{i}].vias[{j}]"),
                make: (None, v.count as i64),
                at: [v.x, v.y],
                other: [v.x, v.y],
            });
        }
        marks
    }

    /// The selected side, when one axis alone supplies the required clearance.
    fn side(a: &Shape, b: &Shape, need: i64) -> Option<RectSide> {
        let (a, b) = (a.rect(), b.rect());
        let side = RectSide::between(a, b);
        (side.gap(a, b) >= need).then_some(side)
    }

    /// Every two shapes that must keep apart, with the least doubled distance.
    fn kept_apart(&self) -> impl Iterator<Item = (&String, &String, i64)> {
        self.shapes.iter().enumerate().flat_map(move |(i, (m, a))| {
            self.shapes
                .iter()
                .skip(i + 1)
                .filter_map(move |(n, b)| Some((m, n, self.separation(a, b)?.1)))
        })
    }

    /// Whether two shapes that must keep apart are held so by neither axis.
    pub(super) fn corner_contact(&self) -> bool {
        self.kept_apart()
            .any(|(a, b, need)| Self::side(&self.shapes[a], &self.shapes[b], need).is_none())
    }

    /// The least overlap of their boxes that keeps two shapes of one net in
    /// contact, if they are in contact in the input: on a shared layer, along
    /// more than a point.
    fn contact(a: &Shape, b: &Shape) -> Option<[i64; 2]> {
        let inset = (0..2)
            .filter(|&l| a.layers[l] && b.layers[l])
            .map(|l| a.inset[l] + b.inset[l])
            .min()?;
        // From the low edge of each box to the high edge of the other, not
        // the intersection of the boxes, which where one holds the other says
        // nothing of where the inset edges are.
        let over = [0, 1].map(|k| {
            (a.high[k].input - b.low[k].input).min(b.high[k].input - a.low[k].input) - inset
        });
        (a.net.is_some() && a.net == b.net && over[0] >= 0 && over[1] >= 0 && over != [0, 0])
            .then(|| over.map(|o| o.min(1) + inset))
    }

    /// Requires `out`, the same wires and vias elsewhere, to keep what these
    /// keep: points together, their order along every wire, contacts, and the
    /// side of everything they stay away from. A certificate need not use all
    /// of these, so they are checked apart from it.
    fn keeps(&self, out: &Geometry<'_>) -> Outcome<()> {
        for (p, point) in self.points.iter().enumerate() {
            for k in 0..2 {
                let root = point.class[k];
                require(out.points[p].input[k] == out.points[root].input[k], || {
                    format!("{} has left {}", self.names[p], self.names[root])
                })?;
            }
        }
        for &[s, e] in &self.segments {
            let along = usize::from(self.points[s].input[0] == self.points[e].input[0]);
            for p in (0..self.points.len()).filter(|&p| self.lies_on(p, [s, e], along)) {
                for (a, b) in [(s, p), (p, e)] {
                    let apart = self.points[b].input[along] - self.points[a].input[along];
                    let now = out.points[b].input[along] - out.points[a].input[along];
                    require(now >= apart.min(1), || {
                        format!("{} has passed {}", self.names[a], self.names[b])
                    })?;
                }
            }
        }
        for (i, (m, a)) in self.shapes.iter().enumerate() {
            for (n, b) in self.shapes.iter().skip(i + 1) {
                let Some(least) = Self::contact(a, b) else {
                    continue;
                };
                let (c, d) = (&out.shapes[m], &out.shapes[n]);
                let held = (0..2).all(|k| {
                    let least = least[k];
                    c.high[k].input - d.low[k].input >= least
                        && d.high[k].input - c.low[k].input >= least
                });
                require(held, || format!("{m} and {n} have lost their contact"))?;
            }
        }
        for (name, a) in &self.shapes {
            for block in (0..self.problem.blocks.len()).filter(|&b| self.exempt(a, b)) {
                let p = self.index[name];
                let held = (0..2).all(|k| {
                    out.offset_in(out.index[name], block, k) == self.offset_in(p, block, k)
                });
                require(held, || {
                    format!("{name} has left the pin of blocks[{block}]")
                })?;
            }
        }
        for (m, n, need) in self.kept_apart() {
            let side = Self::side(&self.shapes[m], &self.shapes[n], need);
            let held =
                side.is_some_and(|s| s.gap(out.shapes[m].rect(), out.shapes[n].rect()) >= need);
            require(held, || format!("{m} and {n} have changed sides"))?;
        }
        Ok(())
    }

    /// The inequality a route term stands for on axis `k`.
    pub(super) fn rebuild(&self, k: usize, t: &Term) -> Outcome<Inequality> {
        use TermKind as K;
        let what = || format!("term {t:?} does not follow from the documents");
        require(t.blocks.is_empty(), what)?;
        let shape = |name: &String| self.shapes.get(name).ok_or_else(what);
        let point = |name: &String| self.index.get(name).copied().ok_or_else(what);
        let edge = |variable: Variable| Edge {
            variable: Some(variable),
            offset: 0,
            input: 0,
        };
        let bound = |e: &Edge, sign: i64, minimum: i64| {
            let variable = e.variable.clone().ok_or_else(what)?;
            Ok::<_, String>(Inequality {
                coefficients: vec![(variable, sign)],
                minimum: minimum.into(),
            })
        };
        // An equality `sum == value`, read one way or the other.
        let equality = |sum: Vec<(Variable, i64)>, value: i64| {
            let sign = match t.sense {
                Some(Sense::AtLeast) => 1,
                Some(Sense::AtMost) => -1,
                None => return Err(what()),
            };
            Ok(Inequality {
                coefficients: sum.into_iter().map(|(v, c)| (v, sign * c)).collect(),
                minimum: i128::from(sign) * i128::from(value),
            })
        };
        match (t.kind, t.shapes.as_slice()) {
            (K::RouteSpanLow, [a]) => {
                let a = shape(a)?;
                require(a.drawn, what)?;
                difference(&edge(Variable::Low), &a.low[k], 0)
            }
            (K::RouteSpanHigh, [a]) => {
                let a = shape(a)?;
                require(a.drawn, what)?;
                difference(&a.high[k], &edge(Variable::High), 0)
            }
            (K::RouteClearance, [a, b]) => {
                let (a, b) = (shape(a)?, shape(b)?);
                let (gap, need) = self.separation(a, b).ok_or_else(what)?;
                let held = Self::side(a, b, need) == Some(RectSide::low_on(k));
                require(t.gap == Some(gap) && held, what)?;
                difference(&a.high[k], &b.low[k], need)
            }
            (K::RouteContact, [a, b]) => {
                let (a, b) = (shape(a)?, shape(b)?);
                let least = Self::contact(a, b).ok_or_else(what)?;
                difference(&b.low[k], &a.high[k], least[k])
            }
            (K::RouteOrder, [p, q]) => {
                let (p, q) = (point(p)?, point(q)?);
                let held = self.segments.iter().any(|&[s, e]| {
                    let along = usize::from(self.points[s].input[0] == self.points[e].input[0]);
                    along == k
                        && ((p == s && self.lies_on(q, [s, e], k))
                            || (q == e && self.lies_on(p, [s, e], k)))
                });
                require(held, what)?;
                let apart = self.points[q].input[k] - self.points[p].input[k];
                difference(&self.centre(p, k), &self.centre(q, k), 2 * apart.min(1))
            }
            (K::RouteOutline, [a]) => {
                let a = shape(a)?;
                require(a.drawn, what)?;
                let o = self.problem.outline.ok_or_else(what)?;
                match t.side.ok_or_else(what)? {
                    Side::Low => {
                        let e = &a.low[k];
                        let limit = [o.x0, o.y0][k];
                        bound(e, 1, (2 * limit - e.offset + 1).div_euclid(2))
                    }
                    Side::High => {
                        let e = &a.high[k];
                        let limit = [o.x1, o.y1][k];
                        bound(e, -1, (e.offset - 2 * limit + 1).div_euclid(2))
                    }
                }
            }
            (K::RouteAttach, [a, b]) => {
                let (a, b) = (point(a)?, point(b)?);
                let (p, q) = (&self.points[a], &self.points[b]);
                let (Some((i, from)), Some((j, to))) = (p.pin, q.pin) else {
                    return Err(what());
                };
                require(i != j && p.class[k] == q.class[k], what)?;
                equality(
                    vec![
                        (self.block_variables[j].clone(), 1),
                        (self.block_variables[i].clone(), -1),
                    ],
                    from[k] - to[k],
                )
            }
            (K::RouteMirror, [p, q]) => {
                let id = t.constraint.as_deref().ok_or_else(what)?;
                require(self.tied(p, q, id), what)?;
                let (a, b) = (point(p)?, point(q)?);
                let s = self
                    .problem
                    .symmetry_axes
                    .iter()
                    .position(|x| x.id == id)
                    .ok_or_else(what)?;
                let normal = usize::from(self.problem.symmetry_axes[s].axis == Axis::Horizontal);
                let (ca, cb) = (self.centre(a, k), self.centre(b, k));
                let (va, vb) = (ca.variable.ok_or_else(what)?, cb.variable.ok_or_else(what)?);
                if normal == k {
                    let axis = Variable::Axis(id.to_owned());
                    equality(
                        vec![(va, 1), (vb, 1), (axis, -1)],
                        -(ca.offset + cb.offset) / 2,
                    )
                } else {
                    require(va != vb, what)?;
                    equality(vec![(vb, 1), (va, -1)], (ca.offset - cb.offset) / 2)
                }
            }
            (K::RouteExempt, [a, b]) => {
                let via = shape(a)?;
                let p = point(a)?;
                // The block itself, which for a ring is no shape of its own.
                let block = (0..self.boxes.len())
                    .find(|i| *b == format!("blocks[{i}]"))
                    .ok_or_else(what)?;
                require(self.exempt(via, block), what)?;
                let at = self.centre(p, k);
                let (v, own) = (
                    at.variable.ok_or_else(what)?,
                    self.block_variables[block].clone(),
                );
                require(v != own, what)?;
                equality(
                    vec![(own, 1), (v, -1)],
                    at.offset / 2 - self.offset_in(p, block, k),
                )
            }
            (K::RouteRange, [a]) => {
                let p = point(a)?;
                require(self.points[p].pin.is_none(), what)?;
                let sign = match t.side.ok_or_else(what)? {
                    Side::Low => 1,
                    Side::High => -1,
                };
                let at = self.centre(p, k);
                bound(&at, sign, -MAX_COORDINATE - sign * (at.offset / 2))
            }
            _ => Err(what()),
        }
    }

    /// Checks the returned routes against the input and report, and returns their geometry.
    pub(super) fn returned(
        &self,
        plan: &LayoutPlan,
        report: &'a Report,
        out_boxes: &[Rect],
    ) -> Outcome<Self> {
        let Some(RouteCompaction::Compacted {
            routes,
            net_count,
            nets,
            pair_count,
            pairs,
            ..
        }) = &report.routes
        else {
            return Err("the report returns no routes".to_owned());
        };
        let before = self.routes;
        let same = routes.schema == before.schema
            && routes.dbu_nm == before.dbu_nm
            && routes.nets.len() == before.nets.len()
            && routes.nets.iter().zip(&before.nets).all(|(a, b)| {
                a.name == b.name
                    && a.segments.len() == b.segments.len()
                    && a.vias.len() == b.vias.len()
                    && a.segments
                        .iter()
                        .zip(&b.segments)
                        .all(|(s, o)| s.layer == o.layer && s.width == o.width)
                    && a.vias.iter().zip(&b.vias).all(|(v, o)| v.count == o.count)
            });
        require(same, || {
            "the returned routes are not the input's wires and vias".to_owned()
        })?;
        let judged = check_routes(self.problem, plan, &report.placement, routes)
            .map_err(|e| e.to_string())?;
        require(judged.satisfied, || {
            "the returned routes break routing rules".to_owned()
        })?;

        let out = Geometry::new(self.problem, plan, &report.placement, routes, out_boxes)?;
        self.keeps(&out)?;

        let total = |route: &Route, layer: &str| {
            route
                .segments
                .iter()
                .filter(|s| s.layer == layer)
                .map(|s| (s.x1 - s.x0) + (s.y1 - s.y0))
                .sum::<i64>()
        };
        let lengths = nets.len() == routes.nets.len()
            && *net_count == nets.len() as u64
            && nets.iter().enumerate().all(|(i, n)| {
                n.name == routes.nets[i].name
                    && [
                        (&n.length_before, &before.nets[i]),
                        (&n.length_after, &routes.nets[i]),
                    ]
                    .into_iter()
                    .all(|(stated, route)| {
                        stated.len() == self.routing.layers.len()
                            && stated
                                .iter()
                                .zip(&self.routing.layers)
                                .all(|(s, l)| s.layer == l.id && s.length == total(route, &l.id))
                    })
            });
        require(lengths, || "the stated lengths are wrong".to_owned())?;

        let mut expected = Vec::new();
        for pair in &self.routing.pairs {
            let index = |n: &str| before.nets.iter().position(|r| r.name == n);
            let (Some(a), Some(b)) = (index(&pair.a), index(&pair.b)) else {
                continue;
            };
            let s = self
                .problem
                .symmetry_axes
                .iter()
                .position(|x| x.id == pair.axis)
                .expect("validated");
            let kind = self.problem.symmetry_axes[s].axis;
            let after = report.placement.axes.iter().find(|x| x.id == pair.axis);
            let held = |routes: &Routes, twice: i64| {
                mirrored(self.routing, &routes.nets[a], &routes.nets[b], kind, twice)
            };
            let was = held(before, self.axes[s]);
            let is = after.is_some_and(|x| held(routes, x.twice_position));
            // Entry for entry as in the input: a `route_mirror` term may
            // rest on any of them, so another matching is not enough.
            if let Some(images) = self.images(a, b, s) {
                let normal = usize::from(kind == Axis::Horizontal);
                let held = after.is_some_and(|x| {
                    images.iter().all(|(p, q)| {
                        let mut image = out.points[out.index[p]].input;
                        image[normal] = x.twice_position - image[normal];
                        out.points[out.index[q]].input == image
                    })
                });
                require(held, || {
                    format!("the pair \"{}\", \"{}\" lost its mirror", pair.a, pair.b)
                })?;
            }
            expected.push((&pair.a, &pair.b, &pair.axis, was, is));
        }
        let stated: Vec<_> = pairs
            .iter()
            .map(|p| (&p.a, &p.b, &p.axis, p.mirrored_before, p.mirrored_after))
            .collect();
        require(
            stated == expected && *pair_count == pairs.len() as u64,
            || "the stated pairs are wrong".to_owned(),
        )?;
        Ok(out)
    }
}
