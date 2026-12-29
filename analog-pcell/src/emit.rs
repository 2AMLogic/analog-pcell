//! Emission of a `klt gen-compose` request from a placement the checker accepts.
//!
//! Four documents make the request: the problem, its layout plan, the placement
//! and a compose setup, which carries what `klt gen-compose` needs and the
//! other three cannot hold. A fifth, a routes document, is optional: with it
//! the planner's own routes are handed to `klt` as the paths it draws, once
//! the route checker has found them sound. The checker judges the placement
//! first, and every intent the request cannot carry is a typed error, never a
//! silent omission. The `klt` fields read and written are recorded in
//! `docs/klt-contract.md`.

mod paths;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::Path;

use serde::{Deserialize, Serialize, Serializer};
use serde_json::Value as Json;

use crate::check::{check_with_kinds, Report};
use crate::error::{Document, InputError};
use crate::geometry::orient_point;
use crate::model::{parse, LayoutPlan, NetPair, Orientation, Placement, Point, Problem, Routes};
use crate::route_check::{self, Report as RouteCheckReport};
use crate::shape::{json_object, present};
use crate::validate::{resolve, In};

/// Schema identifier of the compose setup document.
pub const COMPOSE_SETUP_SCHEMA: &str = "analog-pcell.compose_setup/1";
/// Schema identifier of the `klt gen-compose` request written.
pub const COMPOSE_REQUEST_SCHEMA: &str = "klt.gen_compose.request/1";
/// The one `schema_version` of a `klt gen` response that is read.
pub const GEN_REPORT_SCHEMA_VERSION: u64 = 1;

/// Allow floating-point roundoff from conversion and JSON, measured in grid steps.
const GRID_TOLERANCE: f64 = 8.0 * f64::EPSILON;

json_object! {
    /// The PDK every block was generated against, as `klt gen-compose` takes it.
    #[derive(Clone, Debug, PartialEq, Eq, Serialize)]
    #[serde(deny_unknown_fields)]
    pub struct Pdk {
        /// The variant, as `klt pdk find --pdk` accepts.
        pub variant: String,
        /// An explicit install root. Absent, `klt` resolves the variant itself.
        #[serialize(skip_serializing_if = "Option::is_none")]
        #[serde(default, deserialize_with = "present")]
        pub root: Option<String>,
    }
}

json_object! {
    /// Where the `klt gen` responses of one block are.
    #[derive(Clone, Debug, PartialEq, Eq)]
    #[serde(deny_unknown_fields)]
    pub struct SetupBlock {
        /// A block of the problem.
        pub id: String,
        /// Path of a rigid block's `klt gen` response, relative to the setup
        /// document. Present exactly when `variants` is empty.
        #[serde(default, deserialize_with = "present")]
        pub generator_report: Option<String>,
        /// One response per shape of a variant-bearing block; empty for a
        /// rigid block.
        #[serde(default)]
        pub variants: Vec<SetupVariant>,
    }
}

json_object! {
    /// The `klt gen` response that drew one shape of a block.
    #[derive(Clone, Debug, PartialEq, Eq)]
    #[serde(deny_unknown_fields)]
    pub struct SetupVariant {
        /// A `variant_id` of the block.
        pub variant_id: String,
        /// Path of the response, relative to the setup document.
        pub generator_report: String,
    }
}

json_object! {
    /// The `klt` layer role of one routing layer of the problem.
    #[derive(Clone, Debug, PartialEq, Eq, Serialize)]
    #[serde(deny_unknown_fields)]
    pub struct ComposeLayer {
        /// A routing layer of the problem.
        pub layer: String,
        /// The `klt` layer role it is drawn as, such as `"metal"`.
        pub layer_role: String,
    }
}

json_object! {
    /// The plane and width `klt gen-compose` draws every net on that names
    /// neither, and, with a routes document, the role of each routing layer.
    #[derive(Clone, Debug, PartialEq, Serialize)]
    #[serde(deny_unknown_fields)]
    pub struct ComposeRouting {
        /// A layer role the PDK family has a layer for, such as `"metal"`.
        /// Absent when `layers` is given.
        #[serde(default, deserialize_with = "present")]
        pub layer_role: Option<String>,
        /// Wire width in micrometres, greater than 0. Absent when `layers`
        /// is given.
        #[serde(default, deserialize_with = "present")]
        pub width_um: Option<f64>,
        /// The role of each routing layer of the problem, by id. Given only
        /// when the planner's routes are handed on, and then instead of
        /// `layer_role` and `width_um`, which every path then names itself.
        #[serialize(skip_serializing_if = "Option::is_none")]
        #[serde(default, deserialize_with = "present")]
        pub layers: Option<Vec<ComposeLayer>>,
    }
}

json_object! {
    /// A single-pin net, labelled at its port and not routed.
    #[derive(Clone, Debug, PartialEq, Eq, Serialize)]
    #[serde(deny_unknown_fields)]
    pub struct Label {
        /// The net name written as the label.
        pub net: String,
        /// A block of the problem.
        pub block: String,
        /// A port of that block's `klt gen` response.
        pub port: String,
    }
}

json_object! {
    /// The composed cell and its stream.
    #[derive(Clone, Debug, PartialEq, Eq, Serialize)]
    #[serde(deny_unknown_fields)]
    pub struct ComposeOptions {
        /// Name of the top cell.
        pub cell_name: String,
        /// Path of the stream `klt gen-compose` writes.
        pub output: String,
    }
}

json_object! {
    /// What `klt gen-compose` needs beyond a problem, its plan and a placement.
    #[derive(Clone, Debug, PartialEq)]
    #[serde(deny_unknown_fields)]
    pub struct ComposeSetup {
        /// [`COMPOSE_SETUP_SCHEMA`].
        pub schema: String,
        /// The PDK every response was generated against.
        pub pdk: Pdk,
        /// One entry per block of the problem.
        pub blocks: Vec<SetupBlock>,
        /// Absent when no metal is to be drawn: the nets are then validated only.
        #[serde(default, deserialize_with = "present")]
        pub routing: Option<ComposeRouting>,
        /// The nets of one pin, labelled where they are.
        #[serde(default)]
        pub pins: Vec<Label>,
        /// The composed cell.
        pub options: ComposeOptions,
    }
}

impl ComposeSetup {
    /// Parses a compose setup document. Its references are checked by [`emit`].
    pub fn from_json(text: &str) -> Result<Self, InputError> {
        parse(Document::ComposeSetup, text)
    }
}

/// The request `klt gen-compose` places and wires the blocks from.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ComposeRequest {
    /// [`COMPOSE_REQUEST_SCHEMA`].
    pub schema: &'static str,
    /// The setup's PDK.
    pub pdk: Pdk,
    /// Every block, in problem order, with its response inline.
    pub blocks: Vec<RequestBlock>,
    /// The placement's origins.
    pub placement: ExplicitPlacement,
    /// The problem's nets, in document order: the order `klt` routes them in.
    pub connectivity: Vec<Connection>,
    /// The setup's labels.
    pub pins: Vec<Label>,
    /// The setup's routing.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub routing: Option<ComposeRouting>,
    /// The setup's cell, with the placement gate on.
    pub options: RequestOptions,
}

/// One block of the request.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct RequestBlock {
    /// The block's id.
    pub id: String,
    /// Its `klt gen` response, inline.
    pub generator_report: Json,
    /// The placement's orientation.
    pub orientation: Orientation,
}

/// The `explicit` placement strategy: an origin per block.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ExplicitPlacement {
    /// Always `"explicit"`.
    pub strategy: &'static str,
    /// Every block id, in problem order.
    pub order: Vec<String>,
    /// Each block's translation in micrometres, by id.
    pub origins_um: BTreeMap<String, UmPoint>,
}

/// A point in micrometres.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct UmPoint {
    /// x.
    pub x: f64,
    /// y.
    pub y: f64,
}

/// A net `klt gen-compose` routes or validates. With a routes document, a
/// net of one path also names its plane, its width and the points `klt` must
/// draw it through, and a net of several paths names them as legs.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Connection {
    /// The problem's net name.
    pub net: String,
    /// Its pins, each a port of the block's response.
    pub pins: Vec<PortRef>,
    /// The plane a net of one path starts on.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub layer_role: Option<String>,
    /// The width of a net of one path, in micrometres.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub width_um: Option<f64>,
    /// The points a net of one path is forced through.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub waypoints_um: Vec<Waypoint>,
    /// The named legs of a net of several paths.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub legs: Vec<Leg>,
}

impl Connection {
    /// A net `klt gen-compose` routes on its own.
    pub fn plain(net: &str, pins: Vec<PortRef>) -> Self {
        Connection {
            net: net.to_owned(),
            pins,
            layer_role: None,
            width_um: None,
            waypoints_um: Vec::new(),
            legs: Vec::new(),
        }
    }
}

/// A point a path is forced through: `[x, y]` in micrometres, or
/// `[x, y, "layer_role"]` where the path changes plane.
#[derive(Clone, Debug, PartialEq)]
pub struct Waypoint {
    /// x in micrometres.
    pub x: f64,
    /// y in micrometres.
    pub y: f64,
    /// The plane the path continues on from here; absent when it stays.
    pub layer_role: Option<String>,
}

impl Serialize for Waypoint {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match &self.layer_role {
            None => (&self.x, &self.y).serialize(serializer),
            Some(role) => (&self.x, &self.y, role).serialize(serializer),
        }
    }
}

/// One named leg of a net of several paths: a path between two of its pins.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Leg {
    /// The pin the leg starts at.
    pub from_pin: PortRef,
    /// The pin it ends at.
    pub to_pin: PortRef,
    /// The plane the leg starts on.
    pub layer_role: String,
    /// Its width, in micrometres.
    pub width_um: f64,
    /// The points it is forced through, its two pins included.
    pub waypoints_um: Vec<Waypoint>,
}

/// A port of one block.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PortRef {
    /// A block of the problem.
    pub block: String,
    /// A port of its response.
    pub port: String,
}

/// The request's `options`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RequestOptions {
    /// The setup's `cell_name`.
    pub cell_name: String,
    /// The setup's `output`.
    pub output: String,
    /// Always `true`: the checker has passed, so `klt` refuses any overlap.
    pub check_placement: bool,
}

/// How a block's footprint in the problem differs from its generator's report.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Mismatch {
    /// The bounding boxes differ: the problem's, then the report's, each
    /// `(x0, y0, x1, y1)` in its own database units.
    Bbox([i64; 4], [i64; 4]),
    /// A pin of the problem is not a port of that name at that position: the
    /// pin, its position in problem units, and the port's in report units.
    Pin(String, (i64, i64), Option<(i64, i64)>),
}

/// What a route lacks for the request to carry it as paths between pins.
#[derive(Clone, Debug, PartialEq)]
pub enum RouteProblem {
    /// A wire or a layer change at this point that no path between two pins
    /// of the net passes through: a branch away from every pin, or a layer
    /// change nothing uses.
    OffPath(Point),
    /// The route does not run through a pin of the net: its wires miss the
    /// pin's point, though they may touch its edge.
    OffPin {
        /// The block.
        block: String,
        /// The port.
        port: String,
    },
    /// Two pins of the net are at one point, so the path between them has
    /// no length.
    Coincident {
        /// The block.
        block: String,
        /// The port.
        port: String,
    },
    /// The route joins two of its points twice, a loop that paths between
    /// pins cannot cover; the point is where it closes.
    Loop(Point),
    /// A layer change of several via squares, where `klt` draws one ladder.
    ViaRow {
        /// The centre of the row.
        at: Point,
        /// The squares.
        count: usize,
    },
    /// One path joins wires of different widths, and `klt` draws one width
    /// per path: the layers and widths, in database units.
    Widths {
        /// The layer and width of the first wire.
        a: (String, i64),
        /// Those of the other.
        b: (String, i64),
    },
    /// A point or a width of the route is not representable on a generator
    /// grid.
    Grid {
        /// What is off the grid: `waypoint x`, `waypoint y` or `width`.
        what: &'static str,
        /// The block whose generator grid.
        block: String,
        /// The value in problem database units.
        coordinate: i64,
        /// The report's `dbu_um`.
        report_dbu_um: f64,
        /// The problem's `dbu_nm`.
        problem_dbu_nm: i64,
    },
}

impl fmt::Display for RouteProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RouteProblem::OffPath(Point { x, y }) => {
                write!(f, "has wire at ({x}, {y}) that no path between two pins of the net passes through")
            }
            RouteProblem::OffPin { block, port } => {
                write!(f, "does not run through pin {block}.{port}")
            }
            RouteProblem::Coincident { block, port } => {
                write!(
                    f,
                    "has pin {block}.{port} where another pin of the net is, so the path between them has no length"
                )
            }
            RouteProblem::Loop(Point { x, y }) => {
                write!(f, "has a loop closing at ({x}, {y}), which paths between pins cannot cover")
            }
            RouteProblem::ViaRow { at: Point { x, y }, count } => {
                write!(
                    f,
                    "changes layer at ({x}, {y}) with {count} via squares, where klt gen-compose draws one via ladder"
                )
            }
            RouteProblem::Widths { a, b } => write!(
                f,
                "joins a wire of {} on layer \"{}\" and one of {} on layer \"{}\" in one path, and klt gen-compose draws one width per path",
                a.1, a.0, b.1, b.0
            ),
            RouteProblem::Grid {
                what,
                block,
                coordinate,
                report_dbu_um,
                problem_dbu_nm,
            } => write!(
                f,
                "{what} {coordinate} in {problem_dbu_nm} nm units cannot be represented on the {report_dbu_um} um grid of block \"{block}\""
            ),
        }
    }
}

/// Why no request could be written.
#[derive(Clone, Debug, PartialEq)]
pub enum EmitError {
    /// A document could not be used: unreadable, malformed, or naming a block
    /// or shape the problem does not have.
    Input(InputError),
    /// The placement breaks a constraint. The checker's report says which.
    Violations(Report),
    /// The layout plan carries intent the checker does not verify, which the
    /// request would drop.
    Unchecked(Vec<&'static str>),
    /// A placement origin cannot be represented on its block's generator grid.
    DatabaseUnit {
        /// The block.
        block: String,
        /// The origin axis, `x` or `y`.
        axis: &'static str,
        /// The origin coordinate in problem database units.
        coordinate: i64,
        /// The report's `dbu_um`.
        report_dbu_um: f64,
        /// The problem's `dbu_nm`.
        problem_dbu_nm: i64,
    },
    /// A block's footprint in the problem is not the one its report gives.
    Footprint {
        /// The block.
        block: String,
        /// What differs.
        mismatch: Mismatch,
    },
    /// The problem's keep-outs, which `klt gen-compose`'s router never sees.
    KeepOuts(Vec<String>),
    /// The net pairs the problem would have mirrored, which `klt gen-compose`
    /// routes one by one.
    RoutingPairs(Vec<NetPair>),
    /// The problem's two-layer routing rules cannot be carried into the request.
    RoutingConstraints,
    /// The plan has a ring. `klt.gen_compose.request/1` cannot say that a
    /// ring's footprint encloses its members, so `options.check_placement`
    /// would refuse the ring against each of them, and without the gate the
    /// request could compose an unchecked overlap.
    Enclosure { rings: Vec<String> },
    /// The routes break a rule of the route checker. Its report says which.
    RouteViolations(RouteCheckReport),
    /// Nets of the problem with no route in the routes document, which `klt`
    /// would draw on its own, without the planner's constraints.
    UnroutedNets(Vec<String>),
    /// A route the request cannot carry as drawn.
    Route {
        /// The net.
        net: String,
        /// What cannot be carried.
        problem: RouteProblem,
    },
    /// A label names a port its block's report does not have.
    UnknownPort {
        /// The label's net.
        net: String,
        /// The block.
        block: String,
        /// The port.
        port: String,
    },
    /// A label lands on a port a routed net already connects, which `klt`
    /// rejects.
    LabelOnNet {
        /// The label's net.
        label: String,
        /// The net that routes the port.
        net: String,
        /// The block.
        block: String,
        /// The port.
        port: String,
    },
    /// A block was generated against another PDK variant than the setup names.
    Variant {
        /// The block.
        block: String,
        /// The report's `pdk.variant`.
        report: String,
        /// The setup's `pdk.variant`.
        setup: String,
    },
    /// An invalid `klt gen` response, with the offending field when known.
    Report {
        /// The block the response drew.
        block: String,
        /// JSON path inside the response, `.` when it is not JSON.
        path: String,
        /// What is wrong there.
        message: String,
    },
}

impl fmt::Display for EmitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EmitError::Input(e) => write!(f, "{e}"),
            EmitError::Violations(report) => write!(
                f,
                "the placement breaks {} constraint(s); the report is on standard output",
                report.violation_count
            ),
            EmitError::Unchecked(items) => write!(
                f,
                "the layout plan carries intent the checker does not verify, which the request would drop: {}",
                items.join(", ")
            ),
            EmitError::DatabaseUnit {
                block,
                axis,
                coordinate,
                report_dbu_um,
                problem_dbu_nm,
            } => write!(
                f,
                "block \"{block}\": origin {axis}={coordinate} in {problem_dbu_nm} nm units cannot be represented on the generator's {report_dbu_um} um grid"
            ),
            EmitError::Footprint { block, mismatch } => match mismatch {
                Mismatch::Bbox(problem, report) => write!(
                    f,
                    "block \"{block}\": bbox {problem:?} in problem units differs from {report:?} in generator units"
                ),
                Mismatch::Pin(pin, at, None) => write!(
                    f,
                    "block \"{block}\": pin \"{pin}\" at {at:?} has no port of that name in the generator report"
                ),
                Mismatch::Pin(pin, at, Some(port)) => write!(
                    f,
                    "block \"{block}\": pin \"{pin}\" is at {at:?} in problem units and {port:?} in generator units"
                ),
            },
            EmitError::KeepOuts(ids) => write!(
                f,
                "the problem has keep-outs {}, which klt gen-compose's router does not see; drop routing to emit the request without metal",
                ids.join(", ")
            ),
            EmitError::RoutingPairs(pairs) => write!(
                f,
                "the problem declares {} routed net pair(s) ({}), which klt gen-compose routes one by one and does not mirror",
                pairs.len(),
                pairs.iter().map(|p| format!("{} mirrors {}", p.b, p.a)).collect::<Vec<_>>().join(", ")
            ),
            EmitError::RoutingConstraints => write!(
                f,
                "klt gen-compose cannot preserve the problem's routing.layers, routing.via, routing.grid, block obstructions or pin layers; omit routing from the compose setup to emit without metal"
            ),
            EmitError::Enclosure { rings } => write!(
                f,
                "the layout plan has guard ring(s) {}; klt.gen_compose.request/1 has no way to say a ring encloses its members, so options.check_placement would refuse the ring against each of them and without the gate no check would; emit writes no request",
                rings.join(", ")
            ),
            EmitError::RouteViolations(report) => write!(
                f,
                "the routes break {} rule(s) of the route checker; the report is on standard output",
                report.defect_count
            ),
            EmitError::UnroutedNets(nets) => write!(
                f,
                "{} net(s) of the problem have no route in the routes document ({}); klt gen-compose would draw them without the planner's constraints, so route them too or omit the routes document",
                nets.len(),
                nets.join(", ")
            ),
            EmitError::Route { net, problem } => {
                write!(f, "route of net \"{net}\": {problem}")
            }
            EmitError::UnknownPort { net, block, port } => {
                write!(f, "label {net}: block \"{block}\" has no port \"{port}\"")
            }
            EmitError::LabelOnNet { label, net, block, port } => write!(
                f,
                "label {label}: port {block}.{port} is already a pin of the routed net {net}"
            ),
            EmitError::Variant { block, report, setup } => write!(
                f,
                "block \"{block}\" was generated against PDK variant {report}, not the setup's {setup}"
            ),
            EmitError::Report { block, path, message } => {
                write!(f, "generator report of block \"{block}\": {path}: {message}")
            }
        }
    }
}

impl From<InputError> for EmitError {
    fn from(error: InputError) -> Self {
        EmitError::Input(error)
    }
}

impl std::error::Error for EmitError {}

/// The fields of a `klt gen` response that are read. Other fields are kept
/// as they are for the request.
#[derive(Deserialize)]
struct GenReport {
    schema_version: u64,
    pdk: ReportPdk,
    dbu_um: f64,
    bbox_um: UmRect,
    #[serde(default)]
    ports: Vec<ReportPort>,
}

#[derive(Deserialize)]
struct ReportPdk {
    variant: String,
}

#[derive(Deserialize)]
struct UmRect {
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
}

#[derive(Deserialize)]
struct ReportPort {
    name: String,
    x_um: f64,
    y_um: f64,
}

/// A coordinate in micrometres as a database unit count: `None` when it does
/// not lie on the grid or exceeds the stream's signed coordinate range.
fn grid(um: f64, dbu: f64) -> Option<i64> {
    let quotient = um / dbu;
    let nearest = quotient.round();
    if !(f64::from(i32::MIN)..=f64::from(i32::MAX)).contains(&nearest)
        || (quotient - nearest).abs() > GRID_TOLERANCE * quotient.abs().max(1.0)
    {
        return None;
    }
    Some(nearest as i64)
}

fn non_empty(value: &str, path: impl Fn() -> String) -> Result<(), InputError> {
    if value.is_empty() {
        return In::new(Document::ComposeSetup).fail(path(), "must not be empty");
    }
    Ok(())
}

/// Checks the setup against the problem: every block once, of its kind, and
/// every label, routing and option well formed.
fn check_setup(setup: &ComposeSetup, problem: &Problem) -> Result<(), InputError> {
    let doc = In::new(Document::ComposeSetup);
    if setup.schema != COMPOSE_SETUP_SCHEMA {
        return doc.fail("schema", format!("expected \"{COMPOSE_SETUP_SCHEMA}\""));
    }
    if problem.blocks.is_empty() {
        return doc.fail("blocks", "at least one block is required for composition");
    }
    non_empty(&setup.pdk.variant, || "pdk.variant".to_string())?;
    if let Some(root) = &setup.pdk.root {
        non_empty(root, || "pdk.root".to_string())?;
    }
    let mut seen = BTreeSet::new();
    for (i, entry) in setup.blocks.iter().enumerate() {
        let at = || format!("blocks[{i}]");
        doc.unique(&mut seen, &entry.id, at)?;
        let Some(block) = problem.blocks.iter().find(|b| b.id == entry.id) else {
            return doc.fail(at(), format!("unknown block \"{}\"", entry.id));
        };
        let report = || format!("blocks[{i}].generator_report");
        match (&entry.generator_report, block.variants.is_empty()) {
            (Some(path), true) => non_empty(path, report)?,
            (Some(_), false) => {
                return doc.fail(
                    report(),
                    "the block is variant-bearing: give one response per shape under variants",
                );
            }
            (None, true) => return doc.fail(report(), "missing field"),
            (None, false) => {}
        }
        let shapes: BTreeSet<&str> = block
            .variants
            .iter()
            .map(|v| v.variant_id.as_str())
            .collect();
        let mut given = BTreeSet::new();
        for (j, variant) in entry.variants.iter().enumerate() {
            let id = || format!("blocks[{i}].variants[{j}].variant_id");
            doc.unique(&mut given, &variant.variant_id, id)?;
            if !shapes.contains(variant.variant_id.as_str()) {
                return doc.fail(id(), format!("block \"{}\" has no such variant", entry.id));
            }
            non_empty(&variant.generator_report, || {
                format!("blocks[{i}].variants[{j}].generator_report")
            })?;
        }
        if let Some(shape) = shapes.difference(&given).next() {
            return doc.fail(
                format!("blocks[{i}].variants"),
                format!("no response for variant \"{shape}\""),
            );
        }
    }
    for block in &problem.blocks {
        if !seen.contains(block.id.as_str()) {
            return doc.fail("blocks", format!("no entry for block \"{}\"", block.id));
        }
    }
    let mut labelled = BTreeSet::new();
    let mut net_names: BTreeSet<_> = problem.nets.iter().map(|net| net.name.as_str()).collect();
    for (i, label) in setup.pins.iter().enumerate() {
        doc.unique(&mut net_names, &label.net, || format!("pins[{i}].net"))?;
        for (field, value) in [("block", &label.block), ("port", &label.port)] {
            non_empty(value, || format!("pins[{i}].{field}"))?;
        }
        if !problem.blocks.iter().any(|b| b.id == label.block) {
            return doc.fail(
                format!("pins[{i}].block"),
                format!("unknown block \"{}\"", label.block),
            );
        }
        if !labelled.insert((label.block.as_str(), label.port.as_str())) {
            return doc.fail(
                format!("pins[{i}]"),
                format!("port {}.{} is labelled twice", label.block, label.port),
            );
        }
    }
    if let Some(routing) = &setup.routing {
        if let Some(layers) = &routing.layers {
            if routing.layer_role.is_some() || routing.width_um.is_some() {
                return doc.fail(
                    "routing",
                    "layer_role and width_um are not given with layers: every path of a route names its own plane and width",
                );
            }
            if layers.is_empty() {
                return doc.fail("routing.layers", "at least one entry is required");
            }
            let mut layer_ids = BTreeSet::new();
            let mut roles: BTreeMap<&str, &str> = BTreeMap::new();
            for (i, entry) in layers.iter().enumerate() {
                doc.unique(&mut layer_ids, &entry.layer, || {
                    format!("routing.layers[{i}].layer")
                })?;
                non_empty(&entry.layer_role, || {
                    format!("routing.layers[{i}].layer_role")
                })?;
                if let Some(other) = roles.insert(entry.layer_role.as_str(), entry.layer.as_str()) {
                    return doc.fail(
                        format!("routing.layers[{i}].layer_role"),
                        format!(
                            "layers \"{other}\" and \"{}\" both map to role \"{}\"",
                            entry.layer, entry.layer_role
                        ),
                    );
                }
            }
        } else {
            let (Some(role), Some(width)) = (&routing.layer_role, routing.width_um) else {
                let missing = if routing.layer_role.is_none() {
                    "routing.layer_role"
                } else {
                    "routing.width_um"
                };
                return doc.fail(missing, "missing field");
            };
            non_empty(role, || "routing.layer_role".to_string())?;
            if !width.is_finite() || width <= 0.0 {
                return doc.fail("routing.width_um", "must be finite and greater than 0");
            }
        }
    }
    non_empty(&setup.options.cell_name, || "options.cell_name".to_string())?;
    non_empty(&setup.options.output, || "options.output".to_string())
}

/// Checks that the setup names a role for every routing layer of the problem.
/// Called only with a routes document, after the route checker has accepted
/// the documents.
fn check_layers(setup: &ComposeSetup, problem: &Problem) -> Result<(), InputError> {
    let doc = In::new(Document::ComposeSetup);
    let Some(layers) = setup
        .routing
        .as_ref()
        .and_then(|routing| routing.layers.as_ref())
    else {
        return doc.fail("routing.layers", "needed to draw the routes");
    };
    let declared = &problem.routing.as_ref().expect("checked").layers;
    for (i, entry) in layers.iter().enumerate() {
        if !declared.iter().any(|layer| layer.id == entry.layer) {
            return doc.fail(
                format!("routing.layers[{i}].layer"),
                format!("the problem has no routing layer \"{}\"", entry.layer),
            );
        }
    }
    for layer in declared {
        if !layers.iter().any(|entry| entry.layer == layer.id) {
            return doc.fail(
                "routing.layers",
                format!("no role for routing layer \"{}\"", layer.id),
            );
        }
    }
    Ok(())
}

/// Where the response of a block's selected shape is, in the setup.
fn report_path<'a>(setup: &'a ComposeSetup, block: &str, variant: Option<&str>) -> &'a str {
    let entry = &setup
        .blocks
        .iter()
        .find(|e| e.id == block)
        .expect("checked");
    match variant {
        None => entry.generator_report.as_deref().expect("checked"),
        Some(id) => {
            &entry
                .variants
                .iter()
                .find(|v| v.variant_id == id)
                .expect("checked")
                .generator_report
        }
    }
}

/// Writes a `klt gen-compose` request for a placement the checker accepts.
///
/// `base` is the directory of the setup document, against which its response
/// paths resolve. A response's relative `gds_path` is resolved against the
/// response's directory and made absolute before inlining. Each response is
/// checked against the footprint in the problem. Origins are in micrometres.
/// A placement that breaks a constraint is refused with its checker report.
///
/// With `routes`, the planner's own routes are handed on: the route checker
/// judges them first, every net of the problem has a route there, the setup's
/// `routing.layers` names the `klt` role of each routing layer, and the
/// request carries each route as the paths `klt` must draw, in micrometres on
/// the generator grids. A pair is then no longer refused and neither are the
/// two-layer rules, which the routes carry; `emit` does not judge whether a
/// pair's routes mirror each other, which the route report says.
///
/// A plan with a ring is refused with [`EmitError::Enclosure`], whatever the
/// routes: `klt.gen_compose.request/1` has no way to say that a ring's
/// footprint encloses its members, so its placement gate would refuse the
/// ring against each of them.
pub fn emit(
    problem: &Problem,
    plan: &LayoutPlan,
    placement: &Placement,
    setup: &ComposeSetup,
    base: &Path,
    routes: Option<&Routes>,
) -> Result<ComposeRequest, EmitError> {
    let resolved = resolve(problem, plan, placement)?;
    let (report, _) = check_with_kinds(problem, plan, &resolved);
    if !report.satisfied {
        return Err(EmitError::Violations(report));
    }
    if !report.unchecked.is_empty() {
        return Err(EmitError::Unchecked(report.unchecked.clone()));
    }
    // klt's placement gate judges solid footprints: a ring and a member of
    // its own intersect. No request can carry the enclosure, so none is written.
    let rings: Vec<String> = plan
        .device_groups
        .iter()
        .filter(|group| !group.encloses.is_empty())
        .map(|group| group.id.clone())
        .collect();
    if !rings.is_empty() {
        return Err(EmitError::Enclosure { rings });
    }
    check_setup(setup, problem)?;
    if let Some(routes) = routes {
        let report = route_check::check_routes(problem, plan, placement, routes)?;
        if !report.satisfied {
            return Err(EmitError::RouteViolations(report));
        }
        check_layers(setup, problem)?;
        let unrouted: Vec<String> = problem
            .nets
            .iter()
            .filter(|net| !routes.nets.iter().any(|route| route.name == net.name))
            .map(|net| net.name.clone())
            .collect();
        if !unrouted.is_empty() {
            return Err(EmitError::UnroutedNets(unrouted));
        }
    } else if setup
        .routing
        .as_ref()
        .is_some_and(|routing| routing.layers.is_some())
    {
        return Err(InputError::new(
            Document::ComposeSetup,
            "routing.layers",
            "is read only with a routes document",
        )
        .into());
    }
    if let Some(routing) = &problem.routing {
        if !routing.pairs.is_empty() && routes.is_none() {
            return Err(EmitError::RoutingPairs(routing.pairs.clone()));
        }
        if setup.routing.is_some() && routes.is_none() {
            return Err(EmitError::RoutingConstraints);
        }
    }
    if setup.routing.is_some() && !problem.keep_outs.is_empty() {
        let ids = problem.keep_outs.iter().map(|k| k.id.clone()).collect();
        return Err(EmitError::KeepOuts(ids));
    }

    let micrometres = |dbu: i64| (dbu * problem.dbu_nm) as f64 / 1000.0;
    let mut blocks = Vec::new();
    let mut order = Vec::new();
    let mut origins = BTreeMap::new();
    let mut ports = Vec::new();
    let mut grids = Vec::new();
    for (i, block) in problem.blocks.iter().enumerate() {
        let at = |path: &str, message: String| EmitError::Report {
            block: block.id.clone(),
            path: path.to_owned(),
            message,
        };
        let path = report_path(setup, &block.id, resolved.placed[i].variant_id.as_deref());
        let entry = setup
            .blocks
            .iter()
            .position(|s| s.id == block.id)
            .expect("checked");
        let report_file = base.join(path);
        let text = std::fs::read_to_string(&report_file).map_err(|e| {
            InputError::new(
                Document::ComposeSetup,
                format!("blocks[{entry}].generator_report"),
                format!("cannot read {path}: {e}"),
            )
        })?;
        let mut inline: Json =
            serde_json::from_str(&text).map_err(|e| at(".", format!("not JSON: {e}")))?;
        let response: GenReport =
            parse(Document::GeneratorReport, &text).map_err(|e| at(&e.path, e.message))?;
        if response.schema_version != GEN_REPORT_SCHEMA_VERSION {
            return Err(at(
                "schema_version",
                format!(
                    "expected {GEN_REPORT_SCHEMA_VERSION}, found {}",
                    response.schema_version
                ),
            ));
        }
        for field in ["generator", "cell_name", "gds_path"] {
            if !inline[field]
                .as_str()
                .is_some_and(|value| !value.is_empty())
            {
                return Err(at(field, "must be a non-empty string".to_owned()));
            }
        }
        let stream = inline["gds_path"].as_str().expect("checked");
        if stream.contains('\0') {
            return Err(at("gds_path", "must not contain a null byte".to_owned()));
        }
        if Path::new(stream).is_relative() {
            let path = report_file.with_file_name(stream);
            let absolute = std::path::absolute(&path).map_err(|e| {
                at(
                    "gds_path",
                    format!("cannot resolve {}: {e}", path.display()),
                )
            })?;
            let absolute = absolute
                .to_str()
                .ok_or_else(|| at("gds_path", "absolute path is not UTF-8".to_owned()))?;
            inline["gds_path"] = Json::String(absolute.to_owned());
        }
        if !response.dbu_um.is_finite() || response.dbu_um <= 0.0 {
            return Err(at("dbu_um", "must be finite and greater than 0".to_owned()));
        }
        grids.push((block.id.clone(), response.dbu_um));
        if response.pdk.variant != setup.pdk.variant {
            return Err(EmitError::Variant {
                block: block.id.clone(),
                report: response.pdk.variant.clone(),
                setup: setup.pdk.variant.clone(),
            });
        }
        let shape = resolved.shapes[i];
        let bbox = &response.bbox_um;
        let report_grid = |path: &str, um: f64| {
            grid(um, response.dbu_um).ok_or_else(|| {
                at(
                    path,
                    format!(
                        "{um} um is not representable on the {} um grid",
                        response.dbu_um
                    ),
                )
            })
        };
        let mut block_ports = BTreeMap::new();
        for (j, port) in response.ports.into_iter().enumerate() {
            let x = report_grid(&format!("ports[{j}].x_um"), port.x_um)?;
            let y = report_grid(&format!("ports[{j}].y_um"), port.y_um)?;
            if port.name.is_empty() || block_ports.insert(port.name, (x, y)).is_some() {
                return Err(at(
                    &format!("ports[{j}].name"),
                    "must be non-empty and unique".to_owned(),
                ));
            }
        }
        let reported = [
            report_grid("bbox_um.x0", bbox.x0)?,
            report_grid("bbox_um.y0", bbox.y0)?,
            report_grid("bbox_um.x1", bbox.x1)?,
            report_grid("bbox_um.y1", bbox.y1)?,
        ];
        let declared = [shape.bbox.x0, shape.bbox.y0, shape.bbox.x1, shape.bbox.y1];
        let problem_grid = |dbu| grid(micrometres(dbu), response.dbu_um);
        if declared.map(problem_grid) != reported.map(Some) {
            return Err(EmitError::Footprint {
                block: block.id.clone(),
                mismatch: Mismatch::Bbox(declared, reported),
            });
        }
        for pin in shape.pins {
            let position = block_ports.get(&pin.name).copied();
            let declared = problem_grid(pin.x).zip(problem_grid(pin.y));
            if position.is_none() || position != declared {
                return Err(EmitError::Footprint {
                    block: block.id.clone(),
                    mismatch: Mismatch::Pin(pin.name.clone(), (pin.x, pin.y), position),
                });
            }
        }
        let placed = resolved.placed[i];
        let origin = |axis, coordinate| {
            problem_grid(coordinate).ok_or_else(|| EmitError::DatabaseUnit {
                block: block.id.clone(),
                axis,
                coordinate,
                report_dbu_um: response.dbu_um,
                problem_dbu_nm: problem.dbu_nm,
            })?;
            Ok::<_, EmitError>(micrometres(coordinate))
        };
        origins.insert(
            block.id.clone(),
            UmPoint {
                x: origin("x", placed.x)?,
                y: origin("y", placed.y)?,
            },
        );
        order.push(block.id.clone());
        blocks.push(RequestBlock {
            id: block.id.clone(),
            generator_report: inline,
            orientation: placed.orientation,
        });
        ports.push(block_ports);
    }

    for label in &setup.pins {
        if !ports[resolved.blocks[label.block.as_str()]].contains_key(&label.port) {
            return Err(EmitError::UnknownPort {
                net: label.net.clone(),
                block: label.block.clone(),
                port: label.port.clone(),
            });
        }
        for net in &problem.nets {
            if net
                .pins
                .iter()
                .any(|pin| pin.block == label.block && pin.pin == label.port)
            {
                return Err(EmitError::LabelOnNet {
                    label: label.net.clone(),
                    net: net.name.clone(),
                    block: label.block.clone(),
                    port: label.port.clone(),
                });
            }
        }
    }

    let port_refs = |net: &crate::model::Net| -> Vec<PortRef> {
        net.pins
            .iter()
            .map(|pin| PortRef {
                block: pin.block.clone(),
                port: pin.pin.clone(),
            })
            .collect()
    };
    let mut routing = setup.routing.clone();
    let connectivity = match routes {
        None => problem
            .nets
            .iter()
            .map(|net| Connection::plain(&net.name, port_refs(net)))
            .collect(),
        Some(routes) => {
            let model = problem.routing.as_ref().expect("checked");
            let roles: Vec<String> = model
                .layers
                .iter()
                .map(|layer| {
                    let entry = setup
                        .routing
                        .as_ref()
                        .and_then(|routing| routing.layers.as_ref())
                        .expect("checked")
                        .iter()
                        .find(|entry| entry.layer == layer.id)
                        .expect("checked");
                    entry.layer_role.clone()
                })
                .collect();
            let mut connections = Vec::new();
            let mut first = None;
            for net in &problem.nets {
                let route = routes
                    .nets
                    .iter()
                    .find(|route| route.name == net.name)
                    .expect("every net has a route");
                let pins: Vec<(Point, usize)> = net
                    .pins
                    .iter()
                    .map(|pin| {
                        let b = resolved.blocks[pin.block.as_str()];
                        let shape_pin = resolved.shapes[b]
                            .pins
                            .iter()
                            .find(|q| q.name == pin.pin)
                            .expect("validated");
                        let (dx, dy) =
                            orient_point(shape_pin.x, shape_pin.y, resolved.placed[b].orientation);
                        let layer = model
                            .layers
                            .iter()
                            .position(|l| Some(&l.id) == shape_pin.layer.as_ref())
                            .expect("validated");
                        (
                            Point {
                                x: dx + resolved.placed[b].x,
                                y: dy + resolved.placed[b].y,
                            },
                            layer,
                        )
                    })
                    .collect();
                let planned = paths::plan(
                    net,
                    route,
                    &pins,
                    &model.layers,
                    &roles,
                    &grids,
                    problem.dbu_nm,
                )
                .map_err(|problem| EmitError::Route {
                    net: net.name.clone(),
                    problem,
                })?;
                let mut connection = Connection::plain(&net.name, port_refs(net));
                if let (Some(role), Some(width)) = (&planned.layer_role, planned.width_um) {
                    connection.layer_role = Some(role.clone());
                    connection.width_um = Some(width);
                    connection.waypoints_um = planned.waypoints_um;
                    if first.is_none() {
                        first = Some((role.clone(), width));
                    }
                } else {
                    for leg in &planned.legs {
                        if first.is_none() {
                            first = Some((leg.layer_role.clone(), leg.width_um));
                        }
                    }
                    connection.legs = planned.legs;
                }
                connections.push(connection);
            }
            // klt requires a request-wide plane and width; every path names
            // its own, so the first path's stands in.
            routing = first.map(|(layer_role, width_um)| ComposeRouting {
                layer_role: Some(layer_role),
                width_um: Some(width_um),
                layers: None,
            });
            connections
        }
    };

    Ok(ComposeRequest {
        schema: COMPOSE_REQUEST_SCHEMA,
        pdk: setup.pdk.clone(),
        blocks,
        placement: ExplicitPlacement {
            strategy: "explicit",
            order,
            origins_um: origins,
        },
        connectivity,
        pins: setup.pins.clone(),
        routing,
        options: RequestOptions {
            cell_name: setup.options.cell_name.clone(),
            output: setup.options.output.clone(),
            check_placement: true,
        },
    })
}
