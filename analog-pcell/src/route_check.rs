//! The route checker. It shares no code with the router, so that it can judge one.
//!
//! Every pin, wire and via is a rectangle in doubled coordinates, so that an
//! odd wire width still has integer edges. Two shapes on the same layer either
//! overlap, touch along an edge, or are apart by a gap. A net's shapes must
//! join its pins; different nets must neither touch nor come closer than the
//! layer's spacing; and a drawn shape must stay clear of keep-outs, of the
//! blocks that draw on its layer, and inside the outline. A block is its
//! bounding box, but a guard ring only its walls: the cavity is free and an
//! opening is a gap in one wall. A wire is as wide
//! as its net's current needs, and so is every layer change in vias. A layer
//! change draws its landing pad on each layer, `via_pad` wide when stated.
//! Where a horizontal and a vertical wire of one net meet on a layer, the drawn
//! path fills the square about the meeting point; a wire's arms alone leave one
//! quadrant of it bare, so that square is a shape of its own ([`corners`]).

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use crate::error::{Document, InputError};
use crate::model::{
    LayoutPlan, Orientation, PlacedBlock, Placement, Problem, Rect, Ring, Routes, Segment, Wall,
};
use crate::validate::{self, Widths};

/// Schema identifier of the report.
pub const ROUTE_CHECK_SCHEMA: &str = "analog-pcell.route_check/1";
/// Most defects a report lists; `defect_count` still counts all of them.
pub const MAX_DEFECTS: usize = 100;

/// One defect, tagged by kind.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Defect {
    /// Shapes of two nets share an edge of positive length or overlap on a layer.
    Short {
        /// The two nets, in problem order.
        nets: Vec<String>,
        /// The routing layer.
        layer: String,
    },
    /// Shapes of two nets on a layer are closer than the layer's spacing.
    Spacing {
        /// The two nets, in problem order.
        nets: Vec<String>,
        /// The routing layer.
        layer: String,
        /// The smallest gap found, in database units.
        measured: i64,
        /// The layer's spacing.
        required: i64,
    },
    /// The pins of a routed net are not all connected.
    Open {
        /// The net.
        net: String,
        /// Groups of shapes that hold a pin; 1 is a connected net.
        pieces: usize,
    },
    /// A wire or via enters a keep-out.
    KeepOut {
        /// The net.
        net: String,
        /// The keep-out.
        keep_out: String,
        /// The routing layer of the shape.
        layer: String,
    },
    /// A wire or via enters the bounding box of a block that draws on its
    /// layer, or for a guard ring one of its walls, kept `spacing` away.
    Obstructed {
        /// The net.
        net: String,
        /// The block.
        block: String,
        /// The routing layer.
        layer: String,
    },
    /// A wire or via lies partly outside the outline.
    Outline {
        /// The net.
        net: String,
        /// Area of its shapes outside, in square database units.
        area: i64,
    },
    /// A wire on a layer is narrower than the layer's width or than what
    /// the net's current needs there.
    Width {
        /// The net.
        net: String,
        /// The routing layer.
        layer: String,
        /// The narrowest wire found, in database units.
        measured: i64,
        /// The least width allowed there.
        required: i64,
    },
    /// A layer change has fewer via squares in parallel than the net's
    /// current needs.
    ViaCount {
        /// The net.
        net: String,
        /// The fewest via squares at a change.
        measured: usize,
        /// The least number allowed.
        required: usize,
    },
}

/// The verdict on one routes document.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Report {
    /// [`ROUTE_CHECK_SCHEMA`].
    pub schema: &'static str,
    /// True when no checked rule is broken.
    pub satisfied: bool,
    /// Number of defects found, including those not listed.
    pub defect_count: u64,
    /// Listing limit, [`MAX_DEFECTS`].
    pub max_defects: usize,
    /// The first defects, grouped by kind, then in problem order.
    pub defects: Vec<Defect>,
}

/// A rectangle in doubled coordinates: `(x0, y0, x1, y1)`.
pub(crate) type Quad = [i64; 4];

/// Orients a point about the local origin.
fn orient_point(x: i64, y: i64, o: Orientation) -> (i64, i64) {
    match o {
        Orientation::None => (x, y),
        Orientation::MirrorX => (-x, y),
        Orientation::MirrorY => (x, -y),
        Orientation::Rotate180 => (-x, -y),
    }
}

/// The placed bounding box of a block, oriented about its origin, then moved.
fn placed(block: &Rect, at: &PlacedBlock) -> Quad {
    let (ax, ay) = orient_point(block.x0, block.y0, at.orientation);
    let (bx, by) = orient_point(block.x1, block.y1, at.orientation);
    [
        2 * (ax.min(bx) + at.x),
        2 * (ay.min(by) + at.y),
        2 * (ax.max(bx) + at.x),
        2 * (ay.max(by) + at.y),
    ]
}

fn doubled(r: &Rect) -> Quad {
    [2 * r.x0, 2 * r.y0, 2 * r.x1, 2 * r.y1]
}

/// The solid rectangles of a placed ring: on each wall, what lies before,
/// between and after its openings. The walls share the corners. They come in
/// the documented order: the left wall, the right, the bottom and the top,
/// each from its low end to its high end in the block's own frame.
pub(crate) fn walls(bbox: &Rect, ring: &Ring, at: &PlacedBlock) -> Vec<Quad> {
    let mut solid = Vec::new();
    for side in [Wall::Left, Wall::Right, Wall::Bottom, Wall::Top] {
        let (from, to) = match side {
            Wall::Left | Wall::Right => (bbox.y0, bbox.y1),
            Wall::Bottom | Wall::Top => (bbox.x0, bbox.x1),
        };
        let mut cuts: Vec<(i64, i64)> = ring
            .openings
            .iter()
            .filter(|o| o.side == side)
            .map(|o| (o.start, o.end))
            .collect();
        cuts.sort_unstable();
        // The end of the wall closes the last stretch.
        cuts.push((to, to));
        let mut low = from;
        for (start, end) in cuts {
            // Openings that meet leave nothing between them.
            if low < start {
                let mut r = *bbox;
                match side {
                    Wall::Left => r.x1 = bbox.x0 + ring.wall,
                    Wall::Right => r.x0 = bbox.x1 - ring.wall,
                    Wall::Bottom => r.y1 = bbox.y0 + ring.wall,
                    Wall::Top => r.y0 = bbox.y1 - ring.wall,
                }
                match side {
                    Wall::Left | Wall::Right => (r.y0, r.y1) = (low, start),
                    Wall::Bottom | Wall::Top => (r.x0, r.x1) = (low, start),
                }
                solid.push(placed(&r, at));
            }
            low = end;
        }
    }
    solid
}

/// A square of the given side about a point, in doubled coordinates.
fn square(x: i64, y: i64, side: i64) -> Quad {
    [2 * x - side, 2 * y - side, 2 * x + side, 2 * y + side]
}

/// The landing pads of `count` via squares of side `size` in a row along x
/// about a point, on a layer whose pad has side `pad`, doubled: the union of
/// a `pad` square about each via, which is one rectangle.
fn row(x: i64, y: i64, size: i64, pad: i64, count: usize) -> Quad {
    let long = size * (count as i64 - 1) + pad;
    [2 * x - long, 2 * y - pad, 2 * x + long, 2 * y + pad]
}

/// The square a drawn path fills where a horizontal and a vertical wire of one
/// net meet on one layer, doubled: `vertical.width` by `horizontal.width`
/// about the meeting point, as `klt` draws it. The wires' arms end flush at
/// their own ends, so a square that one arm alone covers adds no metal and is
/// left out; what remains is a quadrant the arms do not draw. The squares come
/// in sorted order, each once.
fn corners(
    segments: &[Segment],
    widths: &[i64],
    layer_of: &dyn Fn(&str) -> usize,
) -> Vec<(usize, Quad)> {
    // (layer, horizontal, width, rectangle), the rectangle as the sweep sees it.
    let wires: Vec<(usize, bool, i64, Quad)> = segments
        .iter()
        .map(|s| {
            let layer = layer_of(&s.layer);
            let w = s.width.unwrap_or(widths[layer]);
            let horizontal = s.y0 == s.y1;
            let r = if horizontal {
                [2 * s.x0, 2 * s.y0 - w, 2 * s.x1, 2 * s.y0 + w]
            } else {
                [2 * s.x0 - w, 2 * s.y0, 2 * s.x0 + w, 2 * s.y1]
            };
            (layer, horizontal, w, r)
        })
        .collect();
    let mut squares = BTreeSet::new();
    for &(l, horizontal, w, h) in &wires {
        if !horizontal {
            continue;
        }
        let (hx0, hy, hx1) = (h[0], h[1] + w, h[2]);
        for &(m, vertical, vw, v) in &wires {
            if l != m || vertical {
                continue;
            }
            let (vx, vy0, vy1) = (v[0] + vw, v[1], v[3]);
            // The vertical's x lies along the horizontal, the horizontal's y along the vertical.
            if !(hx0 <= vx && vx <= hx1 && vy0 <= hy && hy <= vy1) {
                continue;
            }
            let by_horizontal = hx0 <= vx - vw && vx + vw <= hx1;
            let by_vertical = vy0 <= hy - w && hy + w <= vy1;
            if !by_horizontal && !by_vertical {
                squares.insert((l, [vx - vw, hy - w, vx + vw, hy + w]));
            }
        }
    }
    squares.into_iter().collect()
}

enum Contact {
    Overlap,
    Touch,
    Apart(i64),
}

/// How two rectangles on one layer meet. A shared corner is apart with a gap of zero.
fn contact(a: Quad, b: Quad) -> Contact {
    let over_x = a[2].min(b[2]) - a[0].max(b[0]);
    let over_y = a[3].min(b[3]) - a[1].max(b[1]);
    if over_x > 0 && over_y > 0 {
        Contact::Overlap
    } else if (over_x == 0 && over_y > 0) || (over_y == 0 && over_x > 0) {
        Contact::Touch
    } else {
        Contact::Apart((-over_x).max(-over_y))
    }
}

/// Shared area of two rectangles, in square doubled units.
fn shared(a: Quad, b: Quad) -> i128 {
    let over_x = (a[2].min(b[2]) - a[0].max(b[0])).max(0) as i128;
    let over_y = (a[3].min(b[3]) - a[1].max(b[1])).max(0) as i128;
    over_x * over_y
}

fn area(r: Quad) -> i128 {
    (r[2] - r[0]) as i128 * (r[3] - r[1]) as i128
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Pin,
    Wire,
    Via,
}

struct Shape {
    net: usize,
    layer: usize,
    r: Quad,
    kind: Kind,
    /// Centre of the layer change a via's pad belongs to.
    at: Option<(i64, i64)>,
}

/// Groups shapes that touch, for the open check.
struct Joined(Vec<usize>);

impl Joined {
    fn new(count: usize) -> Self {
        Joined((0..count).collect())
    }

    fn root(&mut self, mut i: usize) -> usize {
        while self.0[i] != i {
            self.0[i] = self.0[self.0[i]];
            i = self.0[i];
        }
        i
    }

    fn join(&mut self, a: usize, b: usize) {
        let (a, b) = (self.root(a), self.root(b));
        if a != b {
            self.0[b] = a;
        }
    }
}

#[derive(Default)]
struct Found {
    count: u64,
    listed: Vec<Defect>,
}

impl Found {
    fn add(&mut self, defect: Defect) {
        self.count += 1;
        if self.listed.len() < MAX_DEFECTS {
            self.listed.push(defect);
        }
    }
}

/// Judges a routes document against the problem it was drawn for.
///
/// Pins count as squares of their layer's wire width. A wire is as wide as
/// `width` says, or its layer's width when absent, and must be at least what
/// its net's current needs there. A net without a route is not checked for
/// an open, but its pins still take part in the short and spacing rules.
/// A guard ring obstructs by its walls on the layers its `obstructs` names,
/// so that a route may lie in the cavity or pass through an opening that
/// holds it and the layer's spacing on both sides.
/// Returns an error, not a report, when the documents are inconsistent.
pub fn check_routes(
    problem: &Problem,
    plan: &LayoutPlan,
    placement: &Placement,
    routes: &Routes,
) -> Result<Report, InputError> {
    let resolved = validate::resolve(problem, plan, placement)?;
    let routing = problem
        .routing
        .as_ref()
        .ok_or_else(|| InputError::new(Document::Problem, "routing", "needed to check routes"))?;
    validate::resolve_routes(problem, routes)?;

    let layer_of = |id: &str| routing.layers.iter().position(|l| l.id == id);
    let widths: Vec<i64> = routing.layers.iter().map(|l| l.width).collect();
    let spacings: Vec<i64> = routing.layers.iter().map(|l| l.spacing).collect();
    // What each net's current needs: a width per layer and a via count.
    let fit = |v: i128| i64::try_from(v).expect("validated");
    let needed: Vec<Widths> = (0..problem.nets.len())
        .map(|n| validate::widths_for(routing, validate::current_of(problem, n)))
        .collect();
    let nets: BTreeMap<&str, usize> = problem
        .nets
        .iter()
        .enumerate()
        .map(|(i, n)| (n.name.as_str(), i))
        .collect();

    // What of each block is solid: validation gives `ring` to rings alone.
    let solids: Vec<Vec<Quad>> = problem
        .blocks
        .iter()
        .zip(resolved.shapes.iter().zip(&resolved.placed))
        .map(|(block, (shape, at))| match &block.ring {
            Some(ring) => walls(shape.bbox, ring, at),
            None => vec![placed(shape.bbox, at)],
        })
        .collect();
    let block_obstructs: Vec<Vec<usize>> = problem
        .blocks
        .iter()
        .map(|block| {
            block
                .obstructs
                .as_ref()
                .expect("validated")
                .iter()
                .filter_map(|id| layer_of(id))
                .collect()
        })
        .collect();
    let block_pins: Vec<Vec<(i64, i64, usize)>> = resolved
        .shapes
        .iter()
        .zip(&resolved.placed)
        .map(|(shape, at)| {
            shape
                .pins
                .iter()
                .filter_map(|pin| {
                    let (dx, dy) = orient_point(pin.x, pin.y, at.orientation);
                    Some((dx + at.x, dy + at.y, layer_of(pin.layer.as_deref()?)?))
                })
                .collect()
        })
        .collect();

    let mut shapes: Vec<Shape> = Vec::new();
    let mut pins_of: Vec<Vec<usize>> = vec![Vec::new(); problem.nets.len()];
    for (net, n) in problem.nets.iter().enumerate() {
        for p in &n.pins {
            let b = resolved.blocks[p.block.as_str()];
            let pin = resolved.shapes[b]
                .pins
                .iter()
                .find(|q| q.name == p.pin)
                .expect("validated");
            let layer = layer_of(pin.layer.as_deref().expect("validated")).expect("validated");
            let (dx, dy) = orient_point(pin.x, pin.y, resolved.placed[b].orientation);
            let at = resolved.placed[b];
            pins_of[net].push(shapes.len());
            shapes.push(Shape {
                net,
                layer,
                r: square(dx + at.x, dy + at.y, widths[layer]),
                kind: Kind::Pin,
                at: None,
            });
        }
    }
    let mut routed: Vec<usize> = Vec::new();
    // A stated pad makes a layer change one rectangle per layer. Without any,
    // each via is judged as a square of its own, so that one row can report
    // both a short and a spacing.
    let padded = routing.layers.iter().any(|l| l.via_pad.is_some());
    let pads: Vec<i64> = routing
        .layers
        .iter()
        .map(|l| l.via_pad.unwrap_or(routing.via.size))
        .collect();
    // The layer whose pad holds the other's, for counting a via's area once.
    let outer = usize::from(pads[1] > pads[0]);
    // The two pads of each layer change, which the sweep never pairs: they are on
    // different layers.
    let mut via_pairs: Vec<(usize, usize)> = Vec::new();
    // The narrowest wire of each net on each layer, and the fewest via
    // squares at one of its layer changes.
    let mut narrowest: Vec<[i64; 2]> = vec![[i64::MAX; 2]; problem.nets.len()];
    let mut fewest: Vec<usize> = vec![usize::MAX; problem.nets.len()];
    for route in &routes.nets {
        let net = nets[route.name.as_str()];
        routed.push(net);
        for s in &route.segments {
            let layer = layer_of(&s.layer).expect("validated");
            let w = s.width.unwrap_or(widths[layer]);
            narrowest[net][layer] = narrowest[net][layer].min(w);
            let r = if s.y0 == s.y1 {
                [2 * s.x0, 2 * s.y0 - w, 2 * s.x1, 2 * s.y0 + w]
            } else {
                [2 * s.x0 - w, 2 * s.y0, 2 * s.x0 + w, 2 * s.y1]
            };
            shapes.push(Shape {
                net,
                layer,
                r,
                kind: Kind::Wire,
                at: None,
            });
        }
        for (layer, r) in corners(&route.segments, &widths, &|id: &str| {
            layer_of(id).expect("validated")
        }) {
            shapes.push(Shape {
                net,
                layer,
                r,
                kind: Kind::Wire,
                at: None,
            });
        }
        for v in &route.vias {
            fewest[net] = fewest[net].min(v.count);
            let squares = if padded { 1 } else { v.count };
            for k in 0..squares {
                let first = shapes.len();
                for (layer, &pad) in pads.iter().enumerate() {
                    let size = routing.via.size;
                    let r = if padded {
                        row(v.x, v.y, size, pad, v.count)
                    } else {
                        // The `k`-th square of the row, from the west.
                        let east = (2 * k as i64 + 1 - v.count as i64) * size;
                        let [x0, y0, x1, y1] = square(v.x, v.y, size);
                        [x0 + east, y0, x1 + east, y1]
                    };
                    shapes.push(Shape {
                        net,
                        layer,
                        r,
                        kind: Kind::Via,
                        at: Some((v.x, v.y)),
                    });
                }
                via_pairs.push((first, first + 1));
            }
        }
    }

    // The sweep visits every pair once, in a fixed order.
    let window = 2 * spacings.iter().copied().max().unwrap_or(0);
    let mut order: Vec<usize> = (0..shapes.len()).collect();
    order.sort_by(|&a, &b| (shapes[a].r, a).cmp(&(shapes[b].r, b)));
    let mut joined = Joined::new(shapes.len());
    for (a, b) in via_pairs {
        joined.join(a, b);
    }
    let mut shorts: BTreeSet<(usize, usize, usize)> = BTreeSet::new();
    let mut gaps: BTreeMap<(usize, usize, usize), i64> = BTreeMap::new();
    for (p, &ia) in order.iter().enumerate() {
        let a = &shapes[ia];
        for &ib in &order[p + 1..] {
            let b = &shapes[ib];
            if b.r[0] > a.r[2] + window {
                break;
            }
            if a.layer != b.layer {
                continue;
            }
            let key = (a.net.min(b.net), a.net.max(b.net), a.layer);
            if a.net == b.net {
                if !matches!(contact(a.r, b.r), Contact::Apart(_)) {
                    joined.join(ia, ib);
                }
            } else if a.kind != Kind::Pin || b.kind != Kind::Pin {
                match contact(a.r, b.r) {
                    Contact::Overlap | Contact::Touch => {
                        shorts.insert(key);
                    }
                    Contact::Apart(gap) => {
                        if gap < 2 * spacings[a.layer] {
                            let least = gaps.entry(key).or_insert(i64::MAX);
                            *least = (*least).min(gap);
                        }
                    }
                }
            }
        }
    }

    let mut opens = Vec::new();
    routed.sort_unstable();
    routed.dedup();
    for net in &routed {
        let roots: BTreeSet<usize> = pins_of[*net].iter().map(|&p| joined.root(p)).collect();
        if roots.len() > 1 {
            opens.push((*net, roots.len()));
        }
    }

    let drawn = shapes
        .iter()
        .filter(|s| s.kind != Kind::Pin)
        .collect::<Vec<_>>();
    let mut keep_outs = BTreeSet::new();
    let mut obstructed = BTreeSet::new();
    for s in &drawn {
        for (k, keep_out) in problem.keep_outs.iter().enumerate() {
            if shared(s.r, doubled(&keep_out.rect)) > 0 {
                keep_outs.insert((s.net, k, s.layer));
            }
        }
        for b in 0..problem.blocks.len() {
            if !block_obstructs[b].contains(&s.layer) {
                continue;
            }
            let pad = 2 * spacings[s.layer];
            let near = |r: &Quad| {
                let around = [r[0] - pad, r[1] - pad, r[2] + pad, r[3] + pad];
                shared(s.r, around) > 0
            };
            if !solids[b].iter().any(near) {
                continue;
            }
            let at_pin = matches!(s.kind, Kind::Via)
                && s.at
                    .is_some_and(|(x, y)| block_pins[b].contains(&(x, y, s.layer)));
            if !at_pin {
                obstructed.insert((s.net, b, s.layer));
            }
        }
    }
    let mut outside: BTreeMap<usize, i128> = BTreeMap::new();
    if let Some(outline) = &problem.outline {
        let outline = doubled(outline);
        for s in &drawn {
            // A via is counted once, on the layer of its larger pad.
            if s.kind == Kind::Via && s.layer != outer {
                continue;
            }
            let out = area(s.r) - shared(s.r, outline);
            if out > 0 {
                *outside.entry(s.net).or_default() += out;
            }
        }
    }

    let mut found = Found::default();
    let name = |net: usize| problem.nets[net].name.clone();
    let layer = |l: usize| routing.layers[l].id.clone();
    for &(a, b, l) in &shorts {
        found.add(Defect::Short {
            nets: vec![name(a), name(b)],
            layer: layer(l),
        });
    }
    for (&(a, b, l), &gap) in &gaps {
        found.add(Defect::Spacing {
            nets: vec![name(a), name(b)],
            layer: layer(l),
            measured: gap / 2,
            required: spacings[l],
        });
    }
    for (net, pieces) in opens {
        found.add(Defect::Open {
            net: name(net),
            pieces,
        });
    }
    for (net, k, l) in keep_outs {
        found.add(Defect::KeepOut {
            net: name(net),
            keep_out: problem.keep_outs[k].id.clone(),
            layer: layer(l),
        });
    }
    for (net, b, l) in obstructed {
        found.add(Defect::Obstructed {
            net: name(net),
            block: problem.blocks[b].id.clone(),
            layer: layer(l),
        });
    }
    for (net, out) in outside {
        found.add(Defect::Outline {
            net: name(net),
            area: i64::try_from(out / 4).unwrap_or(i64::MAX),
        });
    }
    for (net, least) in narrowest.iter().enumerate() {
        for (l, &measured) in least.iter().enumerate() {
            let required = fit(needed[net].width[l]);
            if measured < required {
                found.add(Defect::Width {
                    net: name(net),
                    layer: layer(l),
                    measured,
                    required,
                });
            }
        }
    }
    let count = |v: i128| usize::try_from(v).expect("validated");
    for (net, &measured) in fewest.iter().enumerate() {
        let required = count(needed[net].count);
        if measured < required {
            found.add(Defect::ViaCount {
                net: name(net),
                measured,
                required,
            });
        }
    }

    let report = Report {
        schema: ROUTE_CHECK_SCHEMA,
        satisfied: found.count == 0,
        defect_count: found.count,
        max_defects: MAX_DEFECTS,
        defects: found.listed,
    };
    Ok(report)
}
