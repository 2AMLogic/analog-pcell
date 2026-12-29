//! Everything that must hold before a placement can be judged.

use std::collections::{BTreeMap, BTreeSet};

use crate::error::{Document, InputError};
use crate::model::{
    Block, LayoutPlan, Pin, PlacedBlock, Placement, Problem, Rect, Routes, Routing, Shape, Wall,
    MAX_COORDINATE, MAX_RING_OPENINGS, PLACEMENT_SCHEMA, PLAN_SCHEMA, PROBLEM_SCHEMA,
    ROUTES_SCHEMA,
};
use crate::route::{MAX_ORDER_ATTEMPTS, MAX_ROUTE_NETS, MAX_ROUTE_PAIRS, MAX_SEGMENTS, MAX_VIAS};

/// The validated inputs, re-indexed by the problem's block and axis order.
pub(crate) struct Resolved<'a> {
    /// Block id to index in `problem.blocks`.
    pub blocks: BTreeMap<&'a str, usize>,
    /// Placement of each block, in problem order.
    pub placed: Vec<&'a PlacedBlock>,
    /// The geometry each block takes, in problem order.
    pub shapes: Vec<Shape<'a>>,
    /// Doubled position of each axis, in problem order.
    pub axes: Vec<i64>,
}

/// One ring of a validated plan, by block index: the block that draws it and
/// the blocks it encloses, in the plan's `encloses` order.
pub(crate) struct Enclosure {
    /// The ring block.
    pub ring: usize,
    /// The enclosed blocks.
    pub members: Vec<usize>,
}

type Result<T> = std::result::Result<T, InputError>;

/// Every shape a block may take: its own when rigid, otherwise each of its
/// variants, in `variants` order.
fn shapes_of(block: &Block) -> impl Iterator<Item = (Rect, &[Pin])> {
    let own = block.bbox.map(|bbox| (bbox, block.pins.as_slice()));
    own.into_iter()
        .chain(block.variants.iter().map(|v| (v.bbox, v.pins.as_slice())))
}

/// The JSON path of shape `s` of `blocks[i]`: the block's own fields when
/// it is rigid, and the variant's otherwise.
fn shape_path(i: usize, block: &Block, s: usize) -> String {
    if block.variants.is_empty() {
        format!("blocks[{i}]")
    } else {
        format!("blocks[{i}].variants[{s}]")
    }
}

/// Every pin of every shape the block may take, with the JSON path of the pin.
fn pins_of<'p>(i: usize, block: &'p Block) -> impl Iterator<Item = (String, &'p Pin)> + 'p {
    shapes_of(block)
        .enumerate()
        .flat_map(move |(s, (_, pins))| {
            let shape = shape_path(i, block, s);
            pins.iter()
                .enumerate()
                .map(move |(j, pin)| (format!("{shape}.pins[{j}]"), pin))
        })
}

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
    resolve_placement(problem, placement, blocks)
}

/// Validates the plan and the problem, and indexes the problem's blocks.
pub(crate) fn problem_index<'a>(
    problem: &'a Problem,
    plan: &'a LayoutPlan,
) -> Result<BTreeMap<&'a str, usize>> {
    let (groups, rings) = resolve_plan(plan)?;
    resolve_problem(problem, &groups, &rings)
}

/// The rings of a validated plan, by block index, in plan order.
///
/// Panics when the documents were not validated: every ring and every member
/// must then have a block.
pub(crate) fn enclosures(plan: &LayoutPlan, blocks: &BTreeMap<&str, usize>) -> Vec<Enclosure> {
    plan.device_groups
        .iter()
        .filter(|group| !group.encloses.is_empty())
        .map(|group| Enclosure {
            ring: blocks[group.id.as_str()],
            members: group
                .encloses
                .iter()
                .map(|id| blocks[id.as_str()])
                .collect(),
        })
        .collect()
}

/// Refuses a ringed plan on behalf of a stage that cannot keep a ring's
/// constraints, naming the first ring.
pub(crate) fn refuse_rings(plan: &LayoutPlan, stage: &str) -> Result<()> {
    plan.device_groups
        .iter()
        .enumerate()
        .find(|(_, group)| !group.encloses.is_empty())
        .map_or(Ok(()), |(i, group)| {
            In(Document::LayoutPlan).fail(
                format!("device_groups[{i}].encloses"),
                format!(
                    "{stage} does not support enclosure (guard rings): ring \"{}\" encloses other groups",
                    group.id
                ),
            )
        })
}

/// A ring of the plan: its group id and the ids it `encloses`.
type DeclaredRing<'a> = (&'a str, &'a [String]);

/// The plan's group ids, and its rings with the ids they enclose.
fn resolve_plan(plan: &LayoutPlan) -> Result<(BTreeSet<&str>, Vec<DeclaredRing<'_>>)> {
    let doc = In(Document::LayoutPlan);
    if let Some(schema) = &plan.schema {
        if schema != PLAN_SCHEMA {
            return doc.fail("schema", format!("expected \"{PLAN_SCHEMA}\""));
        }
    }
    let mut groups = BTreeSet::new();
    for (i, group) in plan.device_groups.iter().enumerate() {
        doc.unique(&mut groups, &group.id, || format!("device_groups[{i}].id"))?;
    }
    let at: BTreeMap<&str, usize> = plan
        .device_groups
        .iter()
        .enumerate()
        .map(|(i, group)| (group.id.as_str(), i))
        .collect();
    let mut owner: BTreeMap<&str, &str> = BTreeMap::new();
    let mut rings = Vec::new();
    for (i, group) in plan.device_groups.iter().enumerate() {
        if group.encloses.is_empty() {
            continue;
        }
        let mut seen = BTreeSet::new();
        for (j, member) in group.encloses.iter().enumerate() {
            let path = || format!("device_groups[{i}].encloses[{j}]");
            match at.get(member.as_str()) {
                None => return doc.fail(path(), format!("unknown device group \"{member}\"")),
                Some(&m) if m == i => {
                    return doc.fail(path(), format!("\"{member}\" encloses itself"));
                }
                Some(&m) if !plan.device_groups[m].encloses.is_empty() => {
                    return doc.fail(
                        path(),
                        format!(
                            "ring \"{member}\" encloses other groups; nested rings are not supported"
                        ),
                    );
                }
                _ => {}
            }
            if !seen.insert(member.as_str()) {
                return doc.fail(path(), format!("duplicate \"{member}\""));
            }
            if let Some(ring) = owner.insert(member.as_str(), group.id.as_str()) {
                return doc.fail(
                    path(),
                    format!("\"{member}\" is already enclosed by ring \"{ring}\""),
                );
            }
        }
        rings.push((group.id.as_str(), group.encloses.as_slice()));
    }
    Ok((groups, rings))
}

fn resolve_problem<'a>(
    problem: &'a Problem,
    groups: &BTreeSet<&str>,
    rings: &[DeclaredRing<'_>],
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
        let rigid = block.variants.is_empty();
        if rigid {
            if block.bbox.is_none() {
                return doc.fail(format!("blocks[{i}]"), "needs bbox, or a nonempty variants");
            }
        } else {
            if block.bbox.is_some() {
                return doc.fail(
                    format!("blocks[{i}].bbox"),
                    "is not allowed with variants; each variant has its own",
                );
            }
            if !block.pins.is_empty() {
                return doc.fail(
                    format!("blocks[{i}].pins"),
                    "belong to the variants of a block that has them",
                );
            }
            let mut variant_ids = BTreeSet::new();
            for (s, variant) in block.variants.iter().enumerate() {
                let at = |field: &str| format!("blocks[{i}].variants[{s}].{field}");
                doc.unique(&mut variant_ids, &variant.variant_id, || at("variant_id"))?;
                if variant.params.as_ref().is_some_and(|p| !p.is_object()) {
                    return doc.fail(at("params"), "must be an object");
                }
            }
        }
        for (s, (bbox, pins)) in shapes_of(block).enumerate() {
            let shape = shape_path(i, block, s);
            doc.rect(&bbox, &format!("{shape}.bbox"))?;
            let mut names = BTreeSet::new();
            for (j, pin) in pins.iter().enumerate() {
                let at = |field: &str| format!("{shape}.pins[{j}].{field}");
                doc.unique(&mut names, &pin.name, || at("name"))?;
                doc.coordinate(pin.x, || at("x"))?;
                doc.coordinate(pin.y, || at("y"))?;
            }
        }
        blocks.insert(block.id.as_str(), i);
    }
    if let Some(missing) = groups.iter().find(|g| !ids.contains(*g)) {
        return doc.fail(
            "blocks",
            format!("no block for layout-plan device group \"{missing}\""),
        );
    }
    let rings = resolve_rings(problem, &blocks, rings)?;

    doc.distance(problem.min_spacing, || "min_spacing".into())?;
    let mut spaced = BTreeSet::new();
    for (i, s) in problem.spacings.iter().enumerate() {
        let a = doc.block(&blocks, &s.a, || format!("spacings[{i}].a"))?;
        let b = doc.block(&blocks, &s.b, || format!("spacings[{i}].b"))?;
        if a == b {
            return doc.fail(format!("spacings[{i}].b"), "must differ from \"a\"");
        }
        for (ring, member) in [(a, b), (b, a)] {
            if rings.is_ring[ring] && rings.home[member] == Some(ring) {
                return doc.fail(
                    format!("spacings[{i}]"),
                    format!(
                        "\"{}\" encloses \"{}\"; the ring's clearance governs their gap, not a pair spacing",
                        problem.blocks[ring].id, problem.blocks[member].id
                    ),
                );
            }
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
        // Which ring the axis lies in: the same for every member.
        let mut within: Option<(Option<usize>, usize)> = None;
        for (j, pair) in axis.pairs.iter().enumerate() {
            let at = |field: &str| format!("symmetry_axes[{i}].pairs[{j}].{field}");
            for (field, id) in [("a", &pair.a), ("b", &pair.b)] {
                let b = doc.block(&blocks, id, || at(field))?;
                doc.unique(&mut used, id, || at(field))?;
                same_ring(doc, &mut within, problem, &rings, b, || at(field))?;
            }
            // The pair selects one variant for both, so both offer the same ones.
            for (mine, others, field, named) in [
                (&pair.a, &pair.b, "b", &pair.a),
                (&pair.b, &pair.a, "a", &pair.b),
            ] {
                let (mine, others) = (
                    &problem.blocks[blocks[mine.as_str()]],
                    &problem.blocks[blocks[others.as_str()]],
                );
                if mine.variants.is_empty() != others.variants.is_empty() {
                    return doc.fail(
                        format!("symmetry_axes[{i}].pairs[{j}]"),
                        format!(
                            "\"{}\" and \"{}\" are both rigid or both have variants",
                            pair.a, pair.b
                        ),
                    );
                }
                for variant in &mine.variants {
                    if !others
                        .variants
                        .iter()
                        .any(|v| v.variant_id == variant.variant_id)
                    {
                        return doc.fail(
                            at(field),
                            format!(
                                "has no variant \"{}\", which \"{}\" offers",
                                variant.variant_id, named
                            ),
                        );
                    }
                }
            }
        }
        for (j, id) in axis.self_symmetric.iter().enumerate() {
            let at = || format!("symmetry_axes[{i}].self_symmetric[{j}]");
            let b = doc.block(&blocks, id, at)?;
            doc.unique(&mut used, id, at)?;
            same_ring(doc, &mut within, problem, &rings, b, at)?;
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
        if let Some(current) = net.current {
            doc.distance(current, || format!("nets[{i}].current"))?;
        }
        for (j, pin) in net.pins.iter().enumerate() {
            let at = |field: &str| format!("nets[{i}].pins[{j}].{field}");
            let block = doc.block(&blocks, &pin.block, || at("block"))?;
            // A net names a pin, so every shape the block may take offers it.
            for (s, (_, pins)) in shapes_of(&problem.blocks[block]).enumerate() {
                if !pins.iter().any(|p| p.name == pin.pin) {
                    let mut message = format!("block \"{}\" has no pin \"{}\"", pin.block, pin.pin);
                    if !problem.blocks[block].variants.is_empty() {
                        message.push_str(&format!(
                            " in variant \"{}\"",
                            problem.blocks[block].variants[s].variant_id
                        ));
                    }
                    return doc.fail(at("pin"), message);
                }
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

/// Which ring each block lies in, and which blocks are rings.
struct Rings {
    /// The ring enclosing the block, by index; absent outside every ring.
    home: Vec<Option<usize>>,
    /// Whether the block draws a ring.
    is_ring: Vec<bool>,
}

/// Validates each ring's frame geometry, and that `ring` and the plan's
/// `encloses` agree.
fn resolve_rings(
    problem: &Problem,
    blocks: &BTreeMap<&str, usize>,
    rings: &[DeclaredRing<'_>],
) -> Result<Rings> {
    let doc = In(Document::Problem);
    let mut found = Rings {
        home: vec![None; problem.blocks.len()],
        is_ring: vec![false; problem.blocks.len()],
    };
    for &(id, members) in rings {
        // Every plan group has a block, checked above.
        let i = blocks[id];
        found.is_ring[i] = true;
        let block = &problem.blocks[i];
        let at = |field: &str| format!("blocks[{i}].ring.{field}");
        if !block.variants.is_empty() {
            return doc.fail(
                format!("blocks[{i}].ring"),
                "a ring is rigid: it has bbox and no variants",
            );
        }
        let Some(ring) = &block.ring else {
            return doc.fail(
                format!("blocks[{i}]"),
                "needs ring: the layout plan says this group encloses other groups",
            );
        };
        let bbox = block.bbox.expect("rigid, so validated to have a bbox");
        doc.range(ring.wall, 1, MAX_COORDINATE, || at("wall"))?;
        doc.distance(ring.clearance, || at("clearance"))?;
        let (w, h) = (bbox.x1 - bbox.x0, bbox.y1 - bbox.y0);
        if w <= 2 * ring.wall || h <= 2 * ring.wall {
            return doc.fail(
                at("wall"),
                format!("leaves no cavity inside a {w} × {h} bbox"),
            );
        }
        let kept = ring.wall + ring.clearance;
        if w <= 2 * kept || h <= 2 * kept {
            return doc.fail(
                at("clearance"),
                format!(
                    "leaves no room for a member inside the {} × {} cavity with a wall of {}",
                    w - 2 * ring.wall,
                    h - 2 * ring.wall,
                    ring.wall
                ),
            );
        }
        if ring.openings.len() > MAX_RING_OPENINGS {
            return doc.fail(
                at("openings"),
                format!("at most {MAX_RING_OPENINGS} openings"),
            );
        }
        for (j, opening) in ring.openings.iter().enumerate() {
            let at = |field: &str| format!("blocks[{i}].ring.openings[{j}].{field}");
            doc.coordinate(opening.start, || at("start"))?;
            doc.coordinate(opening.end, || at("end"))?;
            if opening.start >= opening.end {
                return doc.fail(at("end"), "needs to be greater than start");
            }
            // The span of the wall that faces the cavity: a cut beyond it ends
            // in the solid material of a corner.
            let (low, high) = match opening.side {
                Wall::Left | Wall::Right => (bbox.y0 + ring.wall, bbox.y1 - ring.wall),
                Wall::Bottom | Wall::Top => (bbox.x0 + ring.wall, bbox.x1 - ring.wall),
            };
            if opening.start < low || opening.end > high {
                return doc.fail(
                    at("start"),
                    format!(
                        "the opening on the {} wall must face the cavity, {} <= start and end <= {}, so the corners stay solid",
                        opening.side.name(),
                        low,
                        high
                    ),
                );
            }
            for (k, other) in ring.openings[..j].iter().enumerate() {
                if other.side == opening.side
                    && other.start < opening.end
                    && opening.start < other.end
                {
                    return doc.fail(
                        at("start"),
                        format!("overlaps openings[{k}] on the {} wall", opening.side.name()),
                    );
                }
            }
        }
        for member in members {
            found.home[blocks[member.as_str()]] = Some(i);
        }
    }
    for (i, block) in problem.blocks.iter().enumerate() {
        if block.ring.is_some() && !found.is_ring[i] {
            return doc.fail(
                format!("blocks[{i}].ring"),
                "the layout plan's group encloses nothing; a ring needs a nonempty encloses",
            );
        }
    }
    Ok(found)
}

/// A member of a symmetry axis: not a ring itself, and inside the same ring
/// as every other member of the axis. `within` holds the ring of the first
/// member and that member.
fn same_ring(
    doc: In,
    within: &mut Option<(Option<usize>, usize)>,
    problem: &Problem,
    rings: &Rings,
    block: usize,
    path: impl Fn() -> String,
) -> Result<()> {
    if rings.is_ring[block] {
        return doc.fail(
            path(),
            format!(
                "ring \"{}\" cannot be mirrored or centred on a symmetry axis",
                problem.blocks[block].id
            ),
        );
    }
    let home = rings.home[block];
    let describe = |ring: Option<usize>| {
        ring.map_or_else(
            || "lies outside every ring".to_owned(),
            |r| format!("is enclosed by ring \"{}\"", problem.blocks[r].id),
        )
    };
    if let Some((first, named)) = *within {
        if first != home {
            return doc.fail(
                path(),
                format!(
                    "\"{}\" {} but \"{}\", on the same axis, {}; a symmetry axis lies wholly inside one ring or wholly outside every ring",
                    problem.blocks[block].id,
                    describe(home),
                    problem.blocks[named].id,
                    describe(first)
                ),
            );
        }
    } else {
        *within = Some((home, block));
    }
    Ok(())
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
            for (path, pin) in pins_of(i, block) {
                if pin.layer.is_some() {
                    return doc.fail(format!("{path}.layer"), "needs routing");
                }
            }
        }
        for (i, net) in problem.nets.iter().enumerate() {
            if net.current.is_some() {
                return doc.fail(format!("nets[{i}].current"), "needs routing");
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
        if let Some(limit) = layer.max_current_per_width {
            doc.range(limit, 1, MAX_COORDINATE, || at("max_current_per_width"))?;
        }
        narrowest = narrowest.min(layer.width);
        // Touching wires short even when the layer requests zero spacing.
        let rule = (layer.width + layer.spacing.max(1), layer.id.as_str());
        if rule.0 > widest_rule.0 {
            widest_rule = rule;
        }
    }
    doc.range(routing.via.size, 1, narrowest, || "routing.via.size".into())?;
    for (i, layer) in routing.layers.iter().enumerate() {
        if let Some(pad) = layer.via_pad {
            doc.range(pad, routing.via.size, MAX_COORDINATE, || {
                format!("routing.layers[{i}].via_pad")
            })?;
        }
    }
    doc.distance(routing.via.resistance, || "routing.via.resistance".into())?;
    if let Some(max) = routing.via.max_current {
        doc.range(max, 1, MAX_COORDINATE, || "routing.via.max_current".into())?;
    }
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
        for (path, pin) in pins_of(i, block) {
            if let Some(layer) = &pin.layer {
                if !layers.contains(layer.as_str()) {
                    return doc.fail(
                        format!("{path}.layer"),
                        format!("unknown routing layer \"{layer}\""),
                    );
                }
            }
        }
    }
    for (i, net) in problem.nets.iter().enumerate() {
        for (j, p) in net.pins.iter().enumerate() {
            let block = &problem.blocks[blocks[p.block.as_str()]];
            // Validation above guarantees the pin in every shape of the block.
            for (s, (_, pins)) in shapes_of(block).enumerate() {
                let pin = pins
                    .iter()
                    .find(|q| q.name == p.pin)
                    .expect("validated above");
                if pin.layer.is_none() {
                    let mut message =
                        format!("pin \"{}\" of block \"{}\" has no layer", p.pin, p.block);
                    if !block.variants.is_empty() {
                        message
                            .push_str(&format!(" in variant \"{}\"", block.variants[s].variant_id));
                    }
                    return doc.fail(format!("nets[{i}].pins[{j}]"), message);
                }
            }
        }
    }

    if routing.pairs.len() > MAX_ROUTE_PAIRS {
        return doc.fail("routing.pairs", format!("at most {MAX_ROUTE_PAIRS} pairs"));
    }
    if let Some(limit) = routing.max_order_attempts {
        let fail = |message| {
            Err(InputError::new(
                Document::Problem,
                "routing.max_order_attempts",
                message,
            ))
        };
        if !routing.route_unpaired {
            return fail("needs routing.route_unpaired".to_owned());
        }
        if !(1..=MAX_ORDER_ATTEMPTS).contains(&limit) {
            return fail(format!("must be from 1 to {MAX_ORDER_ATTEMPTS}"));
        }
    }
    if routing.route_unpaired && problem.nets.len() > MAX_ROUTE_NETS {
        return doc.fail(
            "nets",
            format!("at most {MAX_ROUTE_NETS} nets with routing.route_unpaired"),
        );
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
    resolve_currents(problem, grid.pitch)
}

/// The other net of the pair `net` is in, when it is in one.
pub(crate) fn partner_of(problem: &Problem, net: usize) -> Option<usize> {
    let name = problem.nets[net].name.as_str();
    let routing = problem
        .routing
        .as_ref()
        .expect("validated with the problem");
    routing.pairs.iter().find_map(|pair| {
        let other = if pair.a == name {
            &pair.b
        } else if pair.b == name {
            &pair.a
        } else {
            return None;
        };
        problem.nets.iter().position(|n| n.name == *other)
    })
}

/// The current a net is sized for: its own, or its pair's when that is larger.
pub(crate) fn current_of(problem: &Problem, net: usize) -> i64 {
    let own = |n: usize| problem.nets[n].current.unwrap_or(0);
    own(net).max(partner_of(problem, net).map_or(0, own))
}

/// A net's widths on the two layers and its via count, from its current.
pub(crate) struct Widths {
    /// Width on each layer.
    pub width: [i128; 2],
    /// Via squares at each layer change.
    pub count: i128,
}

/// The least width that carries `current` on each layer, the layer's own
/// width at least and wide enough to hold the via row; and the via count.
pub(crate) fn widths_for(routing: &Routing, current: i64) -> Widths {
    let current = current as i128;
    let per =
        |limit: Option<i64>| limit.map_or(0, |l| (current + i128::from(l) - 1) / i128::from(l));
    let count = per(routing.via.max_current).max(1);
    let width = |l: usize| {
        let own = i128::from(routing.layers[l].width);
        let need = per(routing.layers[l].max_current_per_width);
        own.max(need).max(count * i128::from(routing.via.size))
    };
    Widths {
        width: [width(0), width(1)],
        count,
    }
}

/// Judges every current against the limits, the document bounds and the
/// grid. Only the routed nets meet the grid (those of the pairs, or every net
/// with `route_unpaired`), but every width is bounded, because the checker
/// states it.
fn resolve_currents(problem: &Problem, pitch: i64) -> Result<()> {
    let doc = In(Document::Problem);
    let routing = problem.routing.as_ref().expect("validated above");
    for (i, net) in problem.nets.iter().enumerate() {
        if net.current.is_none() {
            continue;
        }
        for (l, layer) in routing.layers.iter().enumerate() {
            if layer.max_current_per_width.is_none() {
                return doc.fail(
                    format!("nets[{i}].current"),
                    format!(
                        "needs routing.layers[{l}].max_current_per_width on layer \"{}\"",
                        layer.id
                    ),
                );
            }
        }
        if routing.via.max_current.is_none() {
            return doc.fail(
                format!("nets[{i}].current"),
                "needs routing.via.max_current",
            );
        }
    }
    let routed = |net: usize| routing.route_unpaired || partner_of(problem, net).is_some();
    let mut sized = vec![false; problem.nets.len()];
    for i in 0..problem.nets.len() {
        let current = current_of(problem, i);
        if current == 0 || sized[i] {
            continue;
        }
        let other = partner_of(problem, i).unwrap_or(i);
        sized[i] = true;
        sized[other] = true;
        // The net whose own current is the pair's answers for the pair.
        let blame = [i, other]
            .into_iter()
            .find(|&n| problem.nets[n].current == Some(current))
            .unwrap_or(i);
        let at = || format!("nets[{blame}].current");
        let widths = widths_for(routing, current);
        if widths.count > MAX_VIAS as i128 {
            return doc.fail(
                at(),
                format!(
                    "needs {} vias at each layer change, above the {MAX_VIAS} a routes document holds",
                    widths.count
                ),
            );
        }
        for (l, layer) in routing.layers.iter().enumerate() {
            if widths.width[l] > MAX_COORDINATE as i128 {
                return doc.fail(
                    at(),
                    format!(
                        "needs a width of {} on layer \"{}\", above {MAX_COORDINATE}",
                        widths.width[l], layer.id
                    ),
                );
            }
            let room = i128::from(pitch - layer.spacing.max(1));
            if routed(i) && widths.width[l] > room {
                return doc.fail(
                    at(),
                    format!(
                        "needs a width of {} on layer \"{}\", but the grid's pitch of {pitch} holds at most {room}",
                        widths.width[l], layer.id
                    ),
                );
            }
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
            if let Some(width) = s.width {
                doc.range(width, 1, MAX_COORDINATE, || at("width"))?;
            }
        }
        for (j, v) in route.vias.iter().enumerate() {
            doc.coordinate(v.x, || format!("nets[{i}].vias[{j}].x"))?;
            doc.coordinate(v.y, || format!("nets[{i}].vias[{j}].y"))?;
            let count = v.count.min(i64::MAX as usize) as i64;
            doc.range(count, 1, MAX_VIAS as i64, || {
                format!("nets[{i}].vias[{j}].count")
            })?;
        }
    }
    Ok(())
}

pub(crate) fn resolve_placement<'a>(
    problem: &'a Problem,
    placement: &'a Placement,
    blocks: BTreeMap<&'a str, usize>,
) -> Result<Resolved<'a>> {
    let doc = In(Document::Placement);
    if placement.schema != PLACEMENT_SCHEMA {
        return doc.fail("schema", format!("expected \"{PLACEMENT_SCHEMA}\""));
    }
    if placement.dbu_nm != problem.dbu_nm {
        return doc.fail("dbu_nm", format!("the problem uses {} nm", problem.dbu_nm));
    }

    let mut placed = vec![None; problem.blocks.len()];
    let mut shapes: Vec<Option<Shape>> = vec![None; problem.blocks.len()];
    for (i, p) in placement.blocks.iter().enumerate() {
        let at = |field: &str| format!("blocks[{i}].{field}");
        let index = doc.block(&blocks, &p.id, || at("id"))?;
        if placed[index].replace(p).is_some() {
            return doc.fail(at("id"), format!("duplicate \"{}\"", p.id));
        }
        doc.coordinate(p.x, || at("x"))?;
        doc.coordinate(p.y, || at("y"))?;
        // The block's geometry: its own when rigid, otherwise that of the
        // variant it selects, which it must name and which must exist.
        let block = &problem.blocks[index];
        let of_variant = |selected: &str| -> Result<Shape> {
            block
                .variants
                .iter()
                .find(|v| v.variant_id == selected)
                .map(|v| Shape {
                    bbox: &v.bbox,
                    pins: v.pins.as_slice(),
                })
                .ok_or_else(|| {
                    InputError::new(
                        Document::Placement,
                        at("variant_id"),
                        format!("block \"{}\" has no variant \"{selected}\"", p.id),
                    )
                })
        };
        let shape = match (&block.bbox, &p.variant_id) {
            (Some(bbox), None) => Some(Shape {
                bbox,
                pins: block.pins.as_slice(),
            }),
            (Some(_), Some(_)) => {
                return doc.fail(
                    at("variant_id"),
                    format!("block \"{}\" has no variants", p.id),
                )
            }
            (None, None) => {
                return doc.fail(
                    at("variant_id"),
                    format!("block \"{}\" needs a variant_id", p.id),
                )
            }
            (None, Some(selected)) => Some(of_variant(selected)?),
        };
        shapes[index] = shape;
    }
    let (placed, shapes): (Vec<_>, Vec<_>) = placed
        .into_iter()
        .zip(shapes)
        .zip(&problem.blocks)
        .map(|((p, shape), block)| match (p, shape) {
            (Some(p), Some(shape)) => Ok((p, shape)),
            _ => doc.fail("blocks", format!("block \"{}\" is not placed", block.id)),
        })
        .collect::<Result<Vec<_>>>()?
        .into_iter()
        .unzip();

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
    Ok(Resolved {
        blocks,
        placed,
        shapes,
        axes,
    })
}
