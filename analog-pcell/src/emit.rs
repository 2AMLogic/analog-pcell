//! Emission of a `klt gen-compose` request from a placement the checker accepts.
//!
//! Four documents make the request: the problem, its layout plan, the placement
//! and a compose setup, which carries what `klt gen-compose` needs and the
//! other three cannot hold. The checker judges the placement first, and every
//! intent the request cannot carry is a typed error, never a silent omission.
//! The `klt` fields read and written are recorded in `docs/klt-contract.md`.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value as Json;

use crate::check::{check_with_kinds, Report};
use crate::error::{Document, InputError};
use crate::model::{parse, LayoutPlan, NetPair, Orientation, Placement, Problem};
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
    /// The plane and width `klt gen-compose` draws every net on.
    #[derive(Clone, Debug, PartialEq, Serialize)]
    #[serde(deny_unknown_fields)]
    pub struct ComposeRouting {
        /// A layer role the PDK family has a layer for, such as `"metal"`.
        pub layer_role: String,
        /// Wire width in micrometres, greater than 0.
        pub width_um: f64,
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

/// A net `klt gen-compose` routes or validates.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Connection {
    /// The problem's net name.
    pub net: String,
    /// Its pins, each a port of the block's response.
    pub pins: Vec<PortRef>,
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
        non_empty(&routing.layer_role, || "routing.layer_role".to_string())?;
        if !routing.width_um.is_finite() || routing.width_um <= 0.0 {
            return doc.fail("routing.width_um", "must be finite and greater than 0");
        }
    }
    non_empty(&setup.options.cell_name, || "options.cell_name".to_string())?;
    non_empty(&setup.options.output, || "options.output".to_string())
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
pub fn emit(
    problem: &Problem,
    plan: &LayoutPlan,
    placement: &Placement,
    setup: &ComposeSetup,
    base: &Path,
) -> Result<ComposeRequest, EmitError> {
    let resolved = resolve(problem, plan, placement)?;
    let (report, _) = check_with_kinds(problem, plan, &resolved);
    if !report.satisfied {
        return Err(EmitError::Violations(report));
    }
    if !report.unchecked.is_empty() {
        return Err(EmitError::Unchecked(report.unchecked.clone()));
    }
    check_setup(setup, problem)?;
    if let Some(routing) = &problem.routing {
        if !routing.pairs.is_empty() {
            return Err(EmitError::RoutingPairs(routing.pairs.clone()));
        }
        if setup.routing.is_some() {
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

    Ok(ComposeRequest {
        schema: COMPOSE_REQUEST_SCHEMA,
        pdk: setup.pdk.clone(),
        blocks,
        placement: ExplicitPlacement {
            strategy: "explicit",
            order,
            origins_um: origins,
        },
        connectivity: problem
            .nets
            .iter()
            .map(|net| Connection {
                net: net.name.clone(),
                pins: net
                    .pins
                    .iter()
                    .map(|pin| PortRef {
                        block: pin.block.clone(),
                        port: pin.pin.clone(),
                    })
                    .collect(),
            })
            .collect(),
        pins: setup.pins.clone(),
        routing: setup.routing.clone(),
        options: RequestOptions {
            cell_name: setup.options.cell_name.clone(),
            output: setup.options.output.clone(),
            check_placement: true,
        },
    })
}
