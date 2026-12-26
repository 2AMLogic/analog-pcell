//! Everything that must hold before a placement can be judged.

use std::collections::{BTreeMap, BTreeSet};

use crate::error::{Document, InputError};
use crate::model::{
    LayoutPlan, PlacedBlock, Placement, Problem, Rect, Routes, MAX_COORDINATE, PLACEMENT_SCHEMA,
    PLAN_SCHEMA, PROBLEM_SCHEMA, ROUTES_SCHEMA,
};
use crate::route::{MAX_ROUTE_PAIRS, MAX_SEGMENTS, MAX_VIAS};

/// The validated inputs, re-indexed by the problem's block and axis order.
pub(crate) struct Resolved<'a> {
    /// Block id to index in `problem.blocks`.
    pub blocks: BTreeMap<&'a str, usize>,
    /// Placement of each block, in problem order.
    pub placed: Vec<&'a PlacedBlock>,
    /// Doubled position of each axis, in problem order.
    pub axes: Vec<i64>,
}

type Result<T> = std::result::Result<T, InputError>;

/// Error builder bound to one document.
#[derive(Clone, Copy)]
pub(crate) struct In(Document);

impl In {
    pub(crate) const fn new(document: Document) -> Self {
        In(document)
    }

    pub(crate) fn fail<T>(self, path: impl Into<String>, message: impl Into<String>) -> Result<T> {
        Err(InputError::new(self.0, path, message))
    }

    pub(crate) fn range(
        self,
        value: i64,
        min: i64,
        max: i64,
        path: impl Fn() -> String,
    ) -> Result<()> {
        if value < min || value > max {
            return self.fail(path(), format!("{value} is outside {min}..={max}"));
        }
        Ok(())
    }

    fn coordinate(self, value: i64, path: impl Fn() -> String) -> Result<()> {
        self.range(value, -MAX_COORDINATE, MAX_COORDINATE, path)
    }

    fn distance(self, value: i64, path: impl Fn() -> String) -> Result<()> {
        self.range(value, 0, MAX_COORDINATE, path)
    }

    fn rect(self, r: &Rect, path: &str) -> Result<()> {
        for (name, value) in [("x0", r.x0), ("y0", r.y0), ("x1", r.x1), ("y1", r.y1)] {
            self.coordinate(value, || format!("{path}.{name}"))?;
        }
        if r.x0 >= r.x1 || r.y0 >= r.y1 {
            return self.fail(path, "needs x0 < x1 and y0 < y1");
        }
        Ok(())
    }

    pub(crate) fn unique<'a>(
        self,
        seen: &mut BTreeSet<&'a str>,
        value: &'a str,
        path: impl Fn() -> String,
    ) -> Result<()> {
        if value.is_empty() {
            return self.fail(path(), "must not be empty");
        }
        if !seen.insert(value) {
            return self.fail(path(), format!("duplicate \"{value}\""));
        }
        Ok(())
    }

    fn block(
        self,
        blocks: &BTreeMap<&str, usize>,
        id: &str,
        path: impl Fn() -> String,
    ) -> Result<usize> {
        match blocks.get(id) {
            Some(&i) => Ok(i),
            None => self.fail(path(), format!("unknown block \"{id}\"")),
        }
    }

    /// A constraint's block list: at least two, all known, none twice.
    fn members(self, blocks: &BTreeMap<&str, usize>, ids: &[String], path: &str) -> Result<()> {
        if ids.len() < 2 {
            return self.fail(path, "needs at least two blocks");
        }
        let mut seen = BTreeSet::new();
        for (i, id) in ids.iter().enumerate() {
            let at = || format!("{path}[{i}]");
            self.block(blocks, id, at)?;
            self.unique(&mut seen, id, at)?;
        }
        Ok(())
    }
}

pub(crate) fn resolve<'a>(
    problem: &'a Problem,
    plan: &'a LayoutPlan,
    placement: &'a Placement,
) -> Result<Resolved<'a>> {
    let blocks = problem_index(problem, plan)?;
    let (placed, axes) = resolve_placement(problem, placement, &blocks)?;
    Ok(Resolved {
        blocks,
        placed,
        axes,
    })
}

/// Validates the plan and the problem, and indexes the problem's blocks.
pub(crate) fn problem_index<'a>(
    problem: &'a Problem,
    plan: &'a LayoutPlan,
) -> Result<BTreeMap<&'a str, usize>> {
    let groups = resolve_plan(plan)?;
    resolve_problem(problem, &groups)
}

fn resolve_plan(plan: &LayoutPlan) -> Result<BTreeSet<&str>> {
    let doc = In(Document::LayoutPlan);
    if let Some(schema) = &plan.schema {
        if schema != PLAN_SCHEMA {
            return doc.fail("schema", format!("expected \"{PLAN_SCHEMA}\""));
        }
    }
    let mut groups = BTreeSet::new();
    for (i, group) in plan.device_groups.iter().enumerate() {
        doc.unique(&mut groups, &group.id, || format!("device_groups[{i}].id"))?;
        if !group.encloses.is_empty() {
            return doc.fail(
                format!("device_groups[{i}].encloses"),
                format!(
                    "group \"{}\" encloses other groups; enclosure (guard rings) is not supported",
                    group.id
                ),
            );
        }
    }
    Ok(groups)
}

fn resolve_problem<'a>(
    problem: &'a Problem,
    groups: &BTreeSet<&str>,
) -> Result<BTreeMap<&'a str, usize>> {
    let doc = In(Document::Problem);
    if problem.schema != PROBLEM_SCHEMA {
        return doc.fail("schema", format!("expected \"{PROBLEM_SCHEMA}\""));
    }
    doc.range(problem.dbu_nm, 1, MAX_COORDINATE, || "dbu_nm".into())?;

    let mut blocks = BTreeMap::new();
    let mut ids = BTreeSet::new();
    for (i, block) in problem.blocks.iter().enumerate() {
        let id_path = || format!("blocks[{i}].id");
        doc.unique(&mut ids, &block.id, id_path)?;
        if !groups.contains(block.id.as_str()) {
            return doc.fail(
                id_path(),
                format!("unknown layout-plan device group \"{}\"", block.id),
            );
        }
        doc.rect(&block.bbox, &format!("blocks[{i}].bbox"))?;
        let mut pins = BTreeSet::new();
        for (j, pin) in block.pins.iter().enumerate() {
            let at = |field: &str| format!("blocks[{i}].pins[{j}].{field}");
            doc.unique(&mut pins, &pin.name, || at("name"))?;
            doc.coordinate(pin.x, || at("x"))?;
            doc.coordinate(pin.y, || at("y"))?;
        }
        blocks.insert(block.id.as_str(), i);
    }
    if let Some(missing) = groups.iter().find(|g| !ids.contains(*g)) {
        return doc.fail(
            "blocks",
            format!("no block for layout-plan device group \"{missing}\""),
        );
    }

    doc.distance(problem.min_spacing, || "min_spacing".into())?;
    let mut spaced = BTreeSet::new();
    for (i, s) in problem.spacings.iter().enumerate() {
        let a = doc.block(&blocks, &s.a, || format!("spacings[{i}].a"))?;
        let b = doc.block(&blocks, &s.b, || format!("spacings[{i}].b"))?;
        if a == b {
            return doc.fail(format!("spacings[{i}].b"), "must differ from \"a\"");
        }
        if !spaced.insert((a.min(b), a.max(b))) {
            return doc.fail(format!("spacings[{i}]"), "this pair already has a spacing");
        }
        doc.distance(s.min, || format!("spacings[{i}].min"))?;
    }

    let mut axis_ids = BTreeSet::new();
    for (i, axis) in problem.symmetry_axes.iter().enumerate() {
        doc.unique(&mut axis_ids, &axis.id, || format!("symmetry_axes[{i}].id"))?;
        if axis.pairs.is_empty() && axis.self_symmetric.is_empty() {
            return doc.fail(format!("symmetry_axes[{i}]"), "constrains no block");
        }
        let mut used = BTreeSet::new();
        for (j, pair) in axis.pairs.iter().enumerate() {
            for (field, id) in [("a", &pair.a), ("b", &pair.b)] {
                let at = || format!("symmetry_axes[{i}].pairs[{j}].{field}");
                doc.block(&blocks, id, at)?;
                doc.unique(&mut used, id, at)?;
            }
        }
        for (j, id) in axis.self_symmetric.iter().enumerate() {
            let at = || format!("symmetry_axes[{i}].self_symmetric[{j}]");
            doc.block(&blocks, id, at)?;
            doc.unique(&mut used, id, at)?;
        }
    }

    let mut seen = BTreeSet::new();
    for (i, group) in problem.proximity_groups.iter().enumerate() {
        let at = |field: &str| format!("proximity_groups[{i}].{field}");
        doc.unique(&mut seen, &group.id, || at("id"))?;
        doc.members(&blocks, &group.blocks, &at("blocks"))?;
        doc.distance(group.max_gap, || at("max_gap"))?;
    }
    let mut seen = BTreeSet::new();
    for (i, alignment) in problem.alignments.iter().enumerate() {
        let at = |field: &str| format!("alignments[{i}].{field}");
        doc.unique(&mut seen, &alignment.id, || at("id"))?;
        doc.members(&blocks, &alignment.blocks, &at("blocks"))?;
    }
    let mut seen = BTreeSet::new();
    for (i, keep_out) in problem.keep_outs.iter().enumerate() {
        doc.unique(&mut seen, &keep_out.id, || format!("keep_outs[{i}].id"))?;
        doc.rect(&keep_out.rect, &format!("keep_outs[{i}].rect"))?;
    }
    if let Some(outline) = &problem.outline {
        doc.rect(outline, "outline")?;
    }

    let mut nets: BTreeMap<&str, usize> = BTreeMap::new();
    let mut wired = BTreeSet::new();
    for (i, net) in problem.nets.iter().enumerate() {
        if net.name.is_empty() {
            return doc.fail(format!("nets[{i}].name"), "must not be empty");
        }
        if nets.insert(net.name.as_str(), i).is_some() {
            return doc.fail(
                format!("nets[{i}].name"),
                format!("duplicate \"{}\"", net.name),
            );
        }
        if net.pins.len() < 2 {
            return doc.fail(format!("nets[{i}].pins"), "needs at least two pins");
        }
        for (j, pin) in net.pins.iter().enumerate() {
            let at = |field: &str| format!("nets[{i}].pins[{j}].{field}");
            let block = doc.block(&blocks, &pin.block, || at("block"))?;
            if !problem.blocks[block].pins.iter().any(|p| p.name == pin.pin) {
                return doc.fail(
                    at("pin"),
                    format!("block \"{}\" has no pin \"{}\"", pin.block, pin.pin),
                );
            }
            if !wired.insert((block, pin.pin.as_str())) {
                return doc.fail(
                    format!("nets[{i}].pins[{j}]"),
                    format!(
                        "pin \"{}\" of block \"{}\" is already on a net",
                        pin.pin, pin.block
                    ),
                );
            }
        }
    }
    resolve_routing(problem, &blocks, &nets)?;
    Ok(blocks)
}

/// Validates the routing setup against the layers, blocks, nets and axes.
fn resolve_routing(
    problem: &Problem,
    blocks: &BTreeMap<&str, usize>,
    nets: &BTreeMap<&str, usize>,
) -> Result<()> {
    let doc = In(Document::Problem);
    let Some(routing) = &problem.routing else {
        for (i, block) in problem.blocks.iter().enumerate() {
            if block.obstructs.is_some() {
                return doc.fail(format!("blocks[{i}].obstructs"), "needs routing");
            }
            for (j, pin) in block.pins.iter().enumerate() {
                if pin.layer.is_some() {
                    return doc.fail(format!("blocks[{i}].pins[{j}].layer"), "needs routing");
                }
            }
        }
        return Ok(());
    };

    if routing.layers.len() != 2 {
        return doc.fail("routing.layers", "needs exactly two layers");
    }
    let mut layers = BTreeSet::new();
    let mut narrowest = i64::MAX;
    let mut widest_rule = (0, "");
    for (i, layer) in routing.layers.iter().enumerate() {
        let at = |field: &str| format!("routing.layers[{i}].{field}");
        doc.unique(&mut layers, &layer.id, || at("id"))?;
        doc.range(layer.width, 1, MAX_COORDINATE, || at("width"))?;
        doc.distance(layer.spacing, || at("spacing"))?;
        doc.distance(layer.sheet_resistance, || at("sheet_resistance"))?;
        narrowest = narrowest.min(layer.width);
        // Touching wires short even when the layer requests zero spacing.
        let rule = (layer.width + layer.spacing.max(1), layer.id.as_str());
        if rule.0 > widest_rule.0 {
            widest_rule = rule;
        }
    }
    doc.range(routing.via.size, 1, narrowest, || "routing.via.size".into())?;
    doc.distance(routing.via.resistance, || "routing.via.resistance".into())?;
    let grid = &routing.grid;
    doc.coordinate(grid.pitch, || "routing.grid.pitch".into())?;
    if grid.pitch < widest_rule.0 {
        return doc.fail(
            "routing.grid.pitch",
            format!(
                "must be at least {} for layer \"{}\"",
                widest_rule.0, widest_rule.1
            ),
        );
    }
    doc.coordinate(grid.x, || "routing.grid.x".into())?;
    doc.coordinate(grid.y, || "routing.grid.y".into())?;

    for (i, block) in problem.blocks.iter().enumerate() {
        let Some(obstructs) = &block.obstructs else {
            return doc.fail(
                format!("blocks[{i}].obstructs"),
                "needed when the problem routes",
            );
        };
        let mut seen = BTreeSet::new();
        for (j, id) in obstructs.iter().enumerate() {
            let at = || format!("blocks[{i}].obstructs[{j}]");
            if !layers.contains(id.as_str()) {
                return doc.fail(at(), format!("unknown routing layer \"{id}\""));
            }
            doc.unique(&mut seen, id, at)?;
        }
        for (j, pin) in block.pins.iter().enumerate() {
            if let Some(layer) = &pin.layer {
                if !layers.contains(layer.as_str()) {
                    return doc.fail(
                        format!("blocks[{i}].pins[{j}].layer"),
                        format!("unknown routing layer \"{layer}\""),
                    );
                }
            }
        }
    }
    for (i, net) in problem.nets.iter().enumerate() {
        for (j, p) in net.pins.iter().enumerate() {
            let pin = &problem.blocks[blocks[p.block.as_str()]]
                .pins
                .iter()
                .find(|q| q.name == p.pin)
                .expect("validated above");
            if pin.layer.is_none() {
                return doc.fail(
                    format!("nets[{i}].pins[{j}]"),
                    format!("pin \"{}\" of block \"{}\" has no layer", p.pin, p.block),
                );
            }
        }
    }

    if routing.pairs.len() > MAX_ROUTE_PAIRS {
        return doc.fail("routing.pairs", format!("at most {MAX_ROUTE_PAIRS} pairs"));
    }
    let axes: BTreeSet<&str> = problem
        .symmetry_axes
        .iter()
        .map(|axis| axis.id.as_str())
        .collect();
    let mut paired = BTreeSet::new();
    for (i, pair) in routing.pairs.iter().enumerate() {
        for (field, name) in [("a", &pair.a), ("b", &pair.b)] {
            let at = || format!("routing.pairs[{i}].{field}");
            if !nets.contains_key(name.as_str()) {
                return doc.fail(at(), format!("unknown net \"{name}\""));
            }
            if !paired.insert(name.as_str()) {
                return doc.fail(at(), format!("net \"{name}\" is already in a pair"));
            }
        }
        if !axes.contains(pair.axis.as_str()) {
            return doc.fail(
                format!("routing.pairs[{i}].axis"),
                format!("unknown symmetry axis \"{}\"", pair.axis),
            );
        }
    }
    Ok(())
}

/// Validates a routes document against the problem it was drawn for.
pub(crate) fn resolve_routes(problem: &Problem, routes: &Routes) -> Result<()> {
    let doc = In(Document::Routes);
    if routes.schema != ROUTES_SCHEMA {
        return doc.fail("schema", format!("expected \"{ROUTES_SCHEMA}\""));
    }
    if routes.dbu_nm != problem.dbu_nm {
        return doc.fail("dbu_nm", format!("the problem uses {} nm", problem.dbu_nm));
    }
    let routing = problem
        .routing
        .as_ref()
        .expect("validated with the problem");
    let layers: BTreeSet<&str> = routing.layers.iter().map(|l| l.id.as_str()).collect();
    let nets: BTreeSet<&str> = problem.nets.iter().map(|n| n.name.as_str()).collect();
    let mut seen = BTreeSet::new();
    for (i, route) in routes.nets.iter().enumerate() {
        doc.unique(&mut seen, &route.name, || format!("nets[{i}].name"))?;
        if !nets.contains(route.name.as_str()) {
            return doc.fail(
                format!("nets[{i}].name"),
                format!("unknown net \"{}\"", route.name),
            );
        }
        if route.segments.len() > MAX_SEGMENTS {
            return doc.fail(
                format!("nets[{i}].segments"),
                format!("at most {MAX_SEGMENTS} segments"),
            );
        }
        if route.vias.len() > MAX_VIAS {
            return doc.fail(
                format!("nets[{i}].vias"),
                format!("at most {MAX_VIAS} vias"),
            );
        }
        for (j, s) in route.segments.iter().enumerate() {
            let at = |field: &str| format!("nets[{i}].segments[{j}].{field}");
            if !layers.contains(s.layer.as_str()) {
                return doc.fail(
                    at("layer"),
                    format!("unknown routing layer \"{}\"", s.layer),
                );
            }
            for (name, value) in [("x0", s.x0), ("y0", s.y0), ("x1", s.x1), ("y1", s.y1)] {
                doc.coordinate(value, || at(name))?;
            }
            let straight = s.x0 == s.x1 || s.y0 == s.y1;
            let ordered = s.x0 <= s.x1 && s.y0 <= s.y1;
            let point = s.x0 == s.x1 && s.y0 == s.y1;
            if !straight || !ordered || point {
                return doc.fail(
                    format!("nets[{i}].segments[{j}]"),
                    "needs a horizontal or a vertical line, not a point, with x0 <= x1 and y0 <= y1",
                );
            }
        }
        for (j, v) in route.vias.iter().enumerate() {
            doc.coordinate(v.x, || format!("nets[{i}].vias[{j}].x"))?;
            doc.coordinate(v.y, || format!("nets[{i}].vias[{j}].y"))?;
        }
    }
    Ok(())
}

fn resolve_placement<'a>(
    problem: &Problem,
    placement: &'a Placement,
    blocks: &BTreeMap<&str, usize>,
) -> Result<(Vec<&'a PlacedBlock>, Vec<i64>)> {
    let doc = In(Document::Placement);
    if placement.schema != PLACEMENT_SCHEMA {
        return doc.fail("schema", format!("expected \"{PLACEMENT_SCHEMA}\""));
    }
    if placement.dbu_nm != problem.dbu_nm {
        return doc.fail("dbu_nm", format!("the problem uses {} nm", problem.dbu_nm));
    }

    let mut placed = vec![None; problem.blocks.len()];
    for (i, p) in placement.blocks.iter().enumerate() {
        let at = |field: &str| format!("blocks[{i}].{field}");
        let index = doc.block(blocks, &p.id, || at("id"))?;
        if placed[index].replace(p).is_some() {
            return doc.fail(at("id"), format!("duplicate \"{}\"", p.id));
        }
        doc.coordinate(p.x, || at("x"))?;
        doc.coordinate(p.y, || at("y"))?;
    }
    let placed = placed
        .into_iter()
        .zip(&problem.blocks)
        .map(|(p, block)| match p {
            Some(p) => Ok(p),
            None => doc.fail("blocks", format!("block \"{}\" is not placed", block.id)),
        })
        .collect::<Result<Vec<_>>>()?;

    let axis_index: BTreeMap<&str, usize> = problem
        .symmetry_axes
        .iter()
        .enumerate()
        .map(|(i, a)| (a.id.as_str(), i))
        .collect();
    let mut axes = vec![None; problem.symmetry_axes.len()];
    for (i, a) in placement.axes.iter().enumerate() {
        let at = |field: &str| format!("axes[{i}].{field}");
        let Some(&index) = axis_index.get(a.id.as_str()) else {
            return doc.fail(at("id"), format!("unknown symmetry axis \"{}\"", a.id));
        };
        if axes[index].replace(a.twice_position).is_some() {
            return doc.fail(at("id"), format!("duplicate \"{}\"", a.id));
        }
        let limit = 2 * MAX_COORDINATE;
        doc.range(a.twice_position, -limit, limit, || at("twice_position"))?;
    }
    let axes = axes
        .into_iter()
        .zip(&problem.symmetry_axes)
        .map(|(p, axis)| match p {
            Some(p) => Ok(p),
            None => doc.fail("axes", format!("axis \"{}\" has no position", axis.id)),
        })
        .collect::<Result<Vec<_>>>()?;
    Ok((placed, axes))
}
