//! The planner's routes as what `klt gen-compose` draws: paths between pins.
//!
//! A route is a tree of wires and layer changes. `klt gen-compose` draws a
//! two-pin net as one path through `waypoints_um`, and a larger net as named
//! legs between two of its pins each. So the tree is cut into paths, each from
//! a pin up to the nearest pin above it, the first pin of the net being the
//! root; a path may run along a part of the tree another path already covers,
//! which `klt` merges. Every corner and every layer change of a path is a
//! waypoint, plane-bearing where the layer changes, and so are the two pins:
//! the path runs from pin centre to pin centre, and `klt` adds nothing between
//! them. A layer change right at a pin is left to `klt`'s own via drop there.
//! A route that is not such a tree, or that this form cannot draw, is a typed
//! error naming the net.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use crate::model::{Layer, Net, Point, Route};

use super::{grid, Leg, PortRef, RouteProblem, Waypoint};

/// A vertex of the tree: a point on a routing layer.
type Node = (i64, i64, usize);

/// How two neighbouring vertices are joined.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Step {
    /// A wire on a layer, at its width in database units.
    Wire(usize, i64),
    /// One layer change.
    Via,
}

/// What the request carries for one route.
pub(super) struct Planned {
    /// The plane a net of one path starts on.
    pub layer_role: Option<String>,
    /// The width of that path, in micrometres.
    pub width_um: Option<f64>,
    /// The points that path is forced through.
    pub waypoints_um: Vec<Waypoint>,
    /// The named legs of a net of several paths.
    pub legs: Vec<Leg>,
}

/// One path of the tree, from the pin nearer the root to the pin it joins to.
struct Path {
    from: usize,
    to: usize,
    vertices: Vec<Node>,
    /// The step from each vertex to the next.
    steps: Vec<Step>,
}

/// Turns one checked route into paths between the net's pins. `pins` are the
/// net's pins in document order, placed, on their routing layers; `roles`
/// names the `klt` layer role of each routing layer; `grids` are the generator
/// grids every point and width must lie on.
pub(super) fn plan(
    net: &Net,
    route: &Route,
    pins: &[(Point, usize)],
    layers: &[Layer],
    roles: &[String],
    grids: &[(String, f64)],
    dbu_nm: i64,
) -> Result<Planned, RouteProblem> {
    let spot = |v: Node| Point { x: v.0, y: v.1 };
    let layer_of = |id: &str| layers.iter().position(|l| l.id == id).expect("validated");
    for via in &route.vias {
        if via.count > 1 {
            return Err(RouteProblem::ViaRow {
                at: Point { x: via.x, y: via.y },
                count: via.count,
            });
        }
    }

    // Every point where a wire may be cut: an end of a wire, a layer change
    // or a pin on its layer, and where two wires of the route cross.
    let mut cuts: Vec<BTreeSet<(i64, i64)>> = vec![BTreeSet::new(); layers.len()];
    for s in &route.segments {
        let l = layer_of(&s.layer);
        cuts[l].insert((s.x0, s.y0));
        cuts[l].insert((s.x1, s.y1));
    }
    for via in &route.vias {
        for set in &mut cuts {
            set.insert((via.x, via.y));
        }
    }
    for (point, l) in pins {
        cuts[*l].insert((point.x, point.y));
    }
    for (i, a) in route.segments.iter().enumerate() {
        for b in &route.segments[i + 1..] {
            if a.layer != b.layer {
                continue;
            }
            let (a_horizontal, b_horizontal) = (a.y0 == a.y1, b.y0 == b.y1);
            if a_horizontal == b_horizontal {
                continue;
            }
            let (h, v) = if a_horizontal { (a, b) } else { (b, a) };
            if h.x0 < v.x0 && v.x0 < h.x1 && v.y0 < h.y0 && h.y0 < v.y1 {
                cuts[layer_of(&h.layer)].insert((v.x0, h.y0));
            }
        }
    }

    let mut tree: BTreeMap<Node, Vec<(Node, Step)>> = BTreeMap::new();
    let mut join = |a: Node, b: Node, step: Step| {
        tree.entry(a).or_default().push((b, step));
        tree.entry(b).or_default().push((a, step));
    };
    for s in &route.segments {
        let l = layer_of(&s.layer);
        let step = Step::Wire(l, s.width.unwrap_or(layers[l].width));
        let horizontal = s.y0 == s.y1;
        let (lo, hi) = if horizontal {
            (s.x0, s.x1)
        } else {
            (s.y0, s.y1)
        };
        let along = &cuts[l];
        let fixed = if horizontal { s.y0 } else { s.x0 };
        let coordinate = |(x, y): (i64, i64)| if horizontal { (x, y) } else { (y, x) };
        let mut stops: Vec<i64> = along
            .iter()
            .map(|&point| coordinate(point))
            .filter(|&(c, other)| other == fixed && lo < c && c < hi)
            .map(|(c, _)| c)
            .collect();
        stops.push(lo);
        stops.push(hi);
        stops.sort_unstable();
        let node = |c: i64| {
            if horizontal {
                (c, s.y0, l)
            } else {
                (s.x0, c, l)
            }
        };
        for pair in stops.windows(2) {
            join(node(pair[0]), node(pair[1]), step);
        }
    }
    let mut changed = BTreeSet::new();
    for via in &route.vias {
        if changed.insert((via.x, via.y)) {
            join((via.x, via.y, 0), (via.x, via.y, 1), Step::Via);
        }
    }
    for edges in tree.values_mut() {
        edges.sort_unstable();
    }

    let nodes: Vec<Node> = pins
        .iter()
        .map(|(point, l)| (point.x, point.y, *l))
        .collect();
    for (k, node) in nodes.iter().enumerate() {
        if nodes[..k]
            .iter()
            .any(|other| (other.0, other.1) == (node.0, node.1))
        {
            return Err(RouteProblem::Coincident {
                block: net.pins[k].block.clone(),
                port: net.pins[k].pin.clone(),
            });
        }
        if tree.get(node).is_none_or(|edges| edges.is_empty()) {
            return Err(RouteProblem::OffPin {
                block: net.pins[k].block.clone(),
                port: net.pins[k].pin.clone(),
            });
        }
    }

    // Every vertex hangs from the first pin, every leaf is a pin, and no two
    // vertices are joined twice: a tree.
    let mut seen: BTreeSet<Node> = BTreeSet::from([nodes[0]]);
    let mut above: BTreeMap<Node, (Node, Step)> = BTreeMap::new();
    let mut queue = VecDeque::from([nodes[0]]);
    let mut loop_at = None;
    'walk: while let Some(u) = queue.pop_front() {
        let mut skipped: Option<Node> = None;
        for &(w, step) in &tree[&u] {
            if !seen.insert(w) {
                // The edge a vertex was reached by is walked once more from
                // its parent; a second one closes a loop.
                let reached_by = above.get(&u).is_some_and(|(parent, _)| *parent == w);
                if !reached_by || skipped == Some(w) {
                    loop_at = Some(spot(w));
                    break 'walk;
                }
                skipped = Some(w);
                continue;
            }
            above.insert(w, (u, step));
            queue.push_back(w);
        }
    }
    if let Some(at) = loop_at {
        return Err(RouteProblem::Loop(at));
    }
    if let Some(node) = tree.keys().find(|v| !seen.contains(v)) {
        return Err(RouteProblem::OffPath(spot(*node)));
    }
    for (node, edges) in &tree {
        if edges.len() == 1 && !nodes.contains(node) {
            return Err(RouteProblem::OffPath(spot(*node)));
        }
    }

    let mut paths = Vec::new();
    for (to, leaf) in nodes.iter().enumerate().skip(1) {
        let mut vertices = vec![*leaf];
        let mut steps = Vec::new();
        while let Some((parent, step)) = above.get(vertices.last().expect("non-empty")) {
            vertices.push(*parent);
            steps.push(*step);
            if nodes.contains(parent) {
                break;
            }
        }
        let from = nodes
            .iter()
            .position(|node| node == vertices.last().expect("non-empty"))
            .expect("a pin ends the path");
        vertices.reverse();
        steps.reverse();
        // A layer change at a pin is klt's own via drop there.
        if steps.first() == Some(&Step::Via) {
            vertices.remove(0);
            steps.remove(0);
        }
        if steps.last() == Some(&Step::Via) {
            vertices.pop();
            steps.pop();
        }
        paths.push(Path {
            from,
            to,
            vertices,
            steps,
        });
    }

    let micrometres = |dbu: i64| (dbu * dbu_nm) as f64 / 1000.0;
    let on_grid = |what: &'static str, value: i64| -> Result<f64, RouteProblem> {
        for (block, dbu_um) in grids {
            if grid(micrometres(value), *dbu_um).is_none() {
                return Err(RouteProblem::Grid {
                    what,
                    block: block.clone(),
                    coordinate: value,
                    report_dbu_um: *dbu_um,
                    problem_dbu_nm: dbu_nm,
                });
            }
        }
        Ok(micrometres(value))
    };
    let pin = |k: usize| PortRef {
        block: net.pins[k].block.clone(),
        port: net.pins[k].pin.clone(),
    };
    let mut legs = Vec::new();
    for path in &paths {
        let Step::Wire(first, width) = path.steps[0] else {
            unreachable!("a path without a layer change at either end starts with a wire");
        };
        for step in &path.steps {
            if let Step::Wire(other, other_width) = step {
                if *other_width != width {
                    return Err(RouteProblem::Widths {
                        a: (layers[first].id.clone(), width),
                        b: (layers[*other].id.clone(), *other_width),
                    });
                }
            }
        }
        let width_um = on_grid("width", width)?;
        let n = path.vertices.len();
        let mut waypoints = Vec::new();
        for (i, v) in path.vertices.iter().enumerate() {
            let elsewhere = |p: &Node| (p.0, p.1) != (v.0, v.1);
            let before = path.vertices[..i].iter().rev().find(|p| elsewhere(p));
            let after = path.vertices[i + 1..].iter().find(|p| elsewhere(p));
            // The path turns when the direction it arrives in differs from
            // the one it leaves in, layer changes aside.
            let turns = match (before, after) {
                (Some(before), Some(after)) => {
                    ((v.0 - before.0).signum(), (v.1 - before.1).signum())
                        != ((after.0 - v.0).signum(), (after.1 - v.1).signum())
                }
                _ => false,
            };
            // A turn right before a layer change is that change's own waypoint.
            let corner = turns && path.vertices.get(i + 1).is_some_and(elsewhere);
            let changes = i > 0 && path.vertices[i - 1].2 != v.2;
            if i == 0 || i == n - 1 || corner || changes {
                waypoints.push(Waypoint {
                    x: on_grid("waypoint x", v.0)?,
                    y: on_grid("waypoint y", v.1)?,
                    layer_role: changes.then(|| roles[v.2].clone()),
                });
            }
        }
        legs.push(Leg {
            from_pin: pin(path.from),
            to_pin: pin(path.to),
            layer_role: roles[first].clone(),
            width_um,
            waypoints_um: waypoints,
        });
    }
    let [leg] = legs.as_slice() else {
        return Ok(Planned {
            layer_role: None,
            width_um: None,
            waypoints_um: Vec::new(),
            legs,
        });
    };
    Ok(Planned {
        layer_role: Some(leg.layer_role.clone()),
        width_um: Some(leg.width_um),
        waypoints_um: leg.waypoints_um.clone(),
        legs: Vec::new(),
    })
}
