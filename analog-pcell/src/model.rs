//! The typed documents. Cross-references and ranges are checked in `validate`.

use serde::{Deserialize, Serialize};

use crate::error::{Document, InputError};
use crate::shape::{json_object, present, string_enum};

/// Schema identifier of the problem document.
pub const PROBLEM_SCHEMA: &str = "analog-pcell.problem/1";
/// Schema identifier of the placement document.
pub const PLACEMENT_SCHEMA: &str = "analog-pcell.placement/1";
/// Schema identifier of the `klayout-tools` layout plan this crate reads.
pub const PLAN_SCHEMA: &str = "klt.layout_plan.request/1";
/// Schema identifier of the routes document.
pub const ROUTES_SCHEMA: &str = "analog-pcell.routes/1";
/// Largest magnitude of any coordinate or distance, in database units.
///
/// The bound keeps every sum, doubled coordinate and overlap area in `i64`.
pub const MAX_COORDINATE: i64 = 1 << 30;

/// Most openings one ring declares.
pub const MAX_RING_OPENINGS: usize = 32;

json_object! {
    /// An axis-aligned rectangle with `x0 < x1` and `y0 < y1`.
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
    #[serde(deny_unknown_fields)]
    pub struct Rect {
        /// Left edge.
        pub x0: i64,
        /// Bottom edge.
        pub y0: i64,
        /// Right edge.
        pub x1: i64,
        /// Top edge.
        pub y1: i64,
    }
}

json_object! {
    /// A pin position in its block's local frame.
    #[derive(Clone, Debug, PartialEq, Eq, Serialize)]
    #[serde(deny_unknown_fields)]
    pub struct Pin {
        /// Name, unique within the block.
        pub name: String,
        /// Local x.
        pub x: i64,
        /// Local y.
        pub y: i64,
        /// The routing layer the pin is on. Every pin on a net needs one
        /// when the problem routes.
        #[serialize(skip_serializing_if = "Option::is_none")]
        #[serde(default, deserialize_with = "present")]
        pub layer: Option<String>,
    }
}

json_object! {
    /// One caller-supplied shape of a block, among which a placement chooses.
    #[derive(Clone, Debug, PartialEq, Eq, Serialize)]
    #[serde(deny_unknown_fields)]
    pub struct Variant {
        /// Unique within the block.
        pub variant_id: String,
        /// Bounding box in the block's local frame.
        pub bbox: Rect,
        /// Pin positions in the same frame.
        #[serde(default)]
        pub pins: Vec<Pin>,
        /// The generator parameters that drew this shape. Metadata: it is
        /// kept so that a caller can recover them from the selected `variant_id`.
        #[serialize(skip_serializing_if = "Option::is_none")]
        #[serde(default, deserialize_with = "present")]
        pub params: Option<serde_json::Value>,
    }
}

json_object! {
    /// The footprint of one layout-plan device group: its own, or a list of
    /// variants a placement selects from.
    #[derive(Clone, Debug, PartialEq, Eq, Serialize)]
    #[serde(deny_unknown_fields)]
    pub struct Block {
        /// A `device_groups[].id` of the layout plan.
        pub id: String,
        /// Bounding box in the block's local frame. Present exactly when `variants` is empty.
        #[serialize(skip_serializing_if = "Option::is_none")]
        #[serde(default, deserialize_with = "present")]
        pub bbox: Option<Rect>,
        /// Pin positions.
        #[serde(default)]
        pub pins: Vec<Pin>,
        /// Shapes the block may take instead of `bbox` and `pins`; empty for a rigid block.
        #[serialize(skip_serializing_if = "Vec::is_empty")]
        #[serde(default)]
        pub variants: Vec<Variant>,
        /// Routing layers the block draws on, so no wire may cross its
        /// bounding box there. Needed for every block when the problem
        /// routes, as an empty list when it draws on neither; absent otherwise.
        #[serialize(skip_serializing_if = "Option::is_none")]
        #[serde(default, deserialize_with = "present")]
        pub obstructs: Option<Vec<String>>,
        /// The guard ring the block draws around the groups its layout-plan
        /// entry `encloses`. Present exactly when that list is nonempty; a
        /// ring is rigid, so it has `bbox` and no `variants`.
        #[serialize(skip_serializing_if = "Option::is_none")]
        #[serde(default, deserialize_with = "present")]
        pub ring: Option<Ring>,
    }
}

string_enum! {
    /// Which wall of a ring's frame an opening cuts.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Wall {
        /// The wall along `bbox.y0`..`bbox.y1` at `bbox.x0`.
        Left => "left",
        /// The wall along `bbox.y0`..`bbox.y1` at `bbox.x1`.
        Right => "right",
        /// The wall along `bbox.x0`..`bbox.x1` at `bbox.y0`.
        Bottom => "bottom",
        /// The wall along `bbox.x0`..`bbox.x1` at `bbox.y1`.
        Top => "top",
    }
}

impl Wall {
    /// The JSON spelling.
    pub const fn name(self) -> &'static str {
        match self {
            Wall::Left => "left",
            Wall::Right => "right",
            Wall::Bottom => "bottom",
            Wall::Top => "top",
        }
    }
}

json_object! {
    /// A gap through one wall of a ring, where a wire may later pass.
    #[derive(Clone, Debug, PartialEq, Eq, Serialize)]
    #[serde(deny_unknown_fields)]
    pub struct RingOpening {
        /// The wall it cuts.
        pub side: Wall,
        /// Where it starts along that wall, in the block's local frame: at
        /// that `y` on the left and right walls, at that `x` on the bottom
        /// and top walls.
        pub start: i64,
        /// Where it ends along the wall; greater than `start`.
        pub end: i64,
    }
}

json_object! {
    /// The rectangular frame a ring block draws around the groups it encloses.
    #[derive(Clone, Debug, PartialEq, Eq, Serialize)]
    #[serde(deny_unknown_fields)]
    pub struct Ring {
        /// Thickness of each of the four walls, in database units; at least 1.
        pub wall: i64,
        /// Least gap between a member's bounding box and the inner face of
        /// the walls; at least 0.
        pub clearance: i64,
        /// Gaps where wires may later pass, at most [`MAX_RING_OPENINGS`].
        /// They reserve access only: no device may occupy the frame or leave
        /// the cavity through one.
        #[serde(default)]
        pub openings: Vec<RingOpening>,
    }
}

/// The geometry a block takes in one placement: a rigid block's own, or
/// that of its selected variant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Shape<'a> {
    /// The bounding box, in the block's local frame.
    pub bbox: &'a Rect,
    /// The pins, in the same frame.
    pub pins: &'a [Pin],
}

json_object! {
    /// A minimum spacing for one pair of blocks, replacing `min_spacing`.
    #[derive(Clone, Debug, PartialEq, Eq, Serialize)]
    #[serde(deny_unknown_fields)]
    pub struct Spacing {
        /// One block.
        pub a: String,
        /// The other block.
        pub b: String,
        /// Required gap.
        pub min: i64,
    }
}

string_enum! {
    /// Direction of a symmetry axis line.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Axis {
        /// The line `x = const`; blocks mirror left to right.
        Vertical => "vertical",
        /// The line `y = const`; blocks mirror top to bottom.
        Horizontal => "horizontal",
    }
}

json_object! {
    /// Two blocks that mirror each other about an axis.
    #[derive(Clone, Debug, PartialEq, Eq, Serialize)]
    #[serde(deny_unknown_fields)]
    pub struct Pair {
        /// One block.
        pub a: String,
        /// Its mirror image.
        pub b: String,
    }
}

json_object! {
    /// A symmetry axis. Its position belongs to the placement.
    #[derive(Clone, Debug, PartialEq, Eq, Serialize)]
    #[serde(deny_unknown_fields)]
    pub struct SymmetryAxis {
        /// Unique among symmetry axes.
        pub id: String,
        /// Direction of the axis line.
        pub axis: Axis,
        /// Mirrored pairs.
        #[serde(default)]
        pub pairs: Vec<Pair>,
        /// Blocks centred on the axis.
        #[serde(default)]
        pub self_symmetric: Vec<String>,
    }
}

json_object! {
    /// Blocks that must all be near each other.
    #[derive(Clone, Debug, PartialEq, Eq, Serialize)]
    #[serde(deny_unknown_fields)]
    pub struct ProximityGroup {
        /// Unique among proximity groups.
        pub id: String,
        /// At least two blocks.
        pub blocks: Vec<String>,
        /// Largest gap allowed between any two of them.
        pub max_gap: i64,
    }
}

string_enum! {
    /// The line that aligned blocks share.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Edge {
        /// Left edges.
        Left => "left",
        /// Right edges.
        Right => "right",
        /// Bottom edges.
        Bottom => "bottom",
        /// Top edges.
        Top => "top",
        /// Centre x.
        CenterX => "center_x",
        /// Centre y.
        CenterY => "center_y",
    }
}

json_object! {
    /// Blocks that share an edge line or a centre line.
    #[derive(Clone, Debug, PartialEq, Eq, Serialize)]
    #[serde(deny_unknown_fields)]
    pub struct Alignment {
        /// Unique among alignments.
        pub id: String,
        /// What is shared.
        pub edge: Edge,
        /// At least two blocks; the first is the reference.
        pub blocks: Vec<String>,
    }
}

json_object! {
    /// A region no block may cover.
    #[derive(Clone, Debug, PartialEq, Eq, Serialize)]
    #[serde(deny_unknown_fields)]
    pub struct KeepOut {
        /// Unique among keep-outs.
        pub id: String,
        /// The region, in the placed frame.
        pub rect: Rect,
    }
}

json_object! {
    /// A block pin that belongs to a net.
    #[derive(Clone, Debug, PartialEq, Eq, Serialize)]
    #[serde(deny_unknown_fields)]
    pub struct NetPin {
        /// The block.
        pub block: String,
        /// The name of one of its pins.
        pub pin: String,
    }
}

json_object! {
    /// Pins wired together. The placer measures their half-perimeter wirelength.
    #[derive(Clone, Debug, PartialEq, Eq, Serialize)]
    #[serde(deny_unknown_fields)]
    pub struct Net {
        /// Unique among nets.
        pub name: String,
        /// At least two; a pin is on at most one net.
        pub pins: Vec<NetPin>,
        /// The whole current the net carries, in the user's integer unit.
        /// It sizes every wire of the net; a pair is sized for the larger
        /// of its two nets. Absent, the layers' own widths serve.
        #[serialize(skip_serializing_if = "Option::is_none")]
        #[serde(default, deserialize_with = "present")]
        pub current: Option<i64>,
    }
}

json_object! {
    /// One of the two routing layers. A wire may run in either direction.
    #[derive(Clone, Debug, PartialEq, Eq, Serialize)]
    #[serde(deny_unknown_fields)]
    pub struct Layer {
        /// Unique among the routing layers.
        pub id: String,
        /// Width of every wire on the layer, and the least width a net's
        /// current may ask for.
        pub width: i64,
        /// Least gap between shapes of different nets on the layer.
        pub spacing: i64,
        /// Sheet resistance, in milliohms per square.
        pub sheet_resistance: i64,
        /// Most current one database unit of width carries, in the nets'
        /// unit. Needed by every layer when any net has a `current`.
        #[serialize(skip_serializing_if = "Option::is_none")]
        #[serde(default, deserialize_with = "present")]
        pub max_current_per_width: Option<i64>,
        /// Side of the square landing pad a layer change draws on the
        /// layer, at least the via's `size`; it may exceed the wire width.
        /// Absent, the via's square.
        #[serialize(skip_serializing_if = "Option::is_none")]
        #[serde(default, deserialize_with = "present")]
        pub via_pad: Option<i64>,
    }
}

json_object! {
    /// The via between the two routing layers.
    #[derive(Clone, Debug, PartialEq, Eq, Serialize)]
    #[serde(deny_unknown_fields)]
    pub struct Via {
        /// Side of its square, at most each wire width.
        pub size: i64,
        /// Resistance of one via, in milliohms.
        pub resistance: i64,
        /// Most current one via carries, in the nets' unit. Needed when
        /// any net has a `current`.
        #[serialize(skip_serializing_if = "Option::is_none")]
        #[serde(default, deserialize_with = "present")]
        pub max_current: Option<i64>,
    }
}

json_object! {
    /// Where the routing grid's nodes are: `(x + i * pitch, y + j * pitch)`,
    /// and with `pin_tracks` on the pins' tracks too.
    #[derive(Clone, Debug, PartialEq, Eq, Serialize)]
    #[serde(deny_unknown_fields)]
    pub struct RoutingGrid {
        /// Distance between neighbouring nodes.
        pub pitch: i64,
        /// x of a node.
        pub x: i64,
        /// y of a node.
        pub y: i64,
        /// Adds tracks at every net pin's coordinates, and at their images
        /// about the paired axes.
        #[serialize(skip_serializing_if = "std::ops::Not::not")]
        #[serde(default)]
        pub pin_tracks: bool,
    }
}

json_object! {
    /// Two nets whose routes must mirror each other about a symmetry axis.
    #[derive(Clone, Debug, PartialEq, Eq, Serialize)]
    #[serde(deny_unknown_fields)]
    pub struct NetPair {
        /// The net routed first.
        pub a: String,
        /// Its mirror image.
        pub b: String,
        /// The symmetry axis.
        pub axis: String,
    }
}

json_object! {
    /// What the matched-net router needs. Absent when nothing is routed.
    #[derive(Clone, Debug, PartialEq, Eq, Serialize)]
    #[serde(deny_unknown_fields)]
    pub struct Routing {
        /// Exactly two; the first is the lower layer.
        pub layers: Vec<Layer>,
        /// The via between them.
        pub via: Via,
        /// The grid.
        pub grid: RoutingGrid,
        /// Net pairs, routed in this order. A net is in at most one pair.
        #[serde(default)]
        pub pairs: Vec<NetPair>,
        /// Whether every net in no pair is routed too, after the pairs, in
        /// `nets` order.
        #[serde(default)]
        pub route_unpaired: bool,
        /// Turns on the search over unpaired net orders when the pass in
        /// `nets` order finds no route, and bounds its attempts, that pass
        /// included. Needs `route_unpaired`.
        #[serialize(skip_serializing_if = "Option::is_none")]
        #[serde(default, deserialize_with = "present")]
        pub max_order_attempts: Option<usize>,
        /// Keeps every net clear, from the start, of the landing pads other
        /// routed nets cannot avoid: those at a pin that its own block's
        /// obstruction surrounds. It acts where moves are judged at their
        /// drawn size, with pin tracks or a `via_pad`.
        #[serialize(skip_serializing_if = "std::ops::Not::not")]
        #[serde(default)]
        pub reserve_pin_pads: bool,
    }
}

json_object! {
    /// What a solver needs beyond the layout plan's matching intent.
    #[derive(Clone, Debug, PartialEq, Eq, Serialize)]
    #[serde(deny_unknown_fields)]
    pub struct Problem {
        /// [`PROBLEM_SCHEMA`].
        pub schema: String,
        /// Database unit in nanometres.
        pub dbu_nm: i64,
        /// Path of the layout plan, relative to this document.
        pub layout_plan: String,
        /// One entry per layout-plan device group: a rigid footprint, or the
        /// variants a placement selects from.
        pub blocks: Vec<Block>,
        /// Required gap between any two blocks.
        #[serde(default)]
        pub min_spacing: i64,
        /// Per-pair replacements of `min_spacing`.
        #[serde(default)]
        pub spacings: Vec<Spacing>,
        /// Symmetry axes.
        #[serde(default)]
        pub symmetry_axes: Vec<SymmetryAxis>,
        /// Proximity groups.
        #[serde(default)]
        pub proximity_groups: Vec<ProximityGroup>,
        /// Alignments.
        #[serde(default)]
        pub alignments: Vec<Alignment>,
        /// Keep-out regions.
        #[serde(default)]
        pub keep_outs: Vec<KeepOut>,
        /// The rectangle every block must lie inside, in the placed frame.
        #[serialize(skip_serializing_if = "Option::is_none")]
        #[serde(default, deserialize_with = "present")]
        pub outline: Option<Rect>,
        /// Nets, for wirelength. No placement check uses them.
        #[serde(default)]
        pub nets: Vec<Net>,
        /// The matched-net router's setup. Absent when nothing is routed.
        #[serialize(skip_serializing_if = "Option::is_none")]
        #[serde(default, deserialize_with = "present")]
        pub routing: Option<Routing>,
    }
}

string_enum! {
    /// Block orientation, with the names and meanings of `klt gen-compose`.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub enum Orientation {
        /// As drawn.
        #[default]
        None => "none",
        /// Negate x (left-right).
        MirrorX => "mirror_x",
        /// Negate y (top-bottom).
        MirrorY => "mirror_y",
        /// Negate both.
        Rotate180 => "rotate_180",
    }
}

json_object! {
    /// Where one block goes: oriented about its local origin, then translated.
    #[derive(Clone, Debug, PartialEq, Eq, Serialize)]
    #[serde(deny_unknown_fields)]
    pub struct PlacedBlock {
        /// A block of the problem.
        pub id: String,
        /// Origin x.
        pub x: i64,
        /// Origin y.
        pub y: i64,
        /// Orientation.
        #[serde(default)]
        pub orientation: Orientation,
        /// The `variant_id` of the shape the block takes. Required for a
        /// block with `variants`; an error on a rigid block.
        #[serialize(skip_serializing_if = "Option::is_none")]
        #[serde(default, deserialize_with = "present")]
        pub variant_id: Option<String>,
    }
}

json_object! {
    /// The chosen position of a symmetry axis.
    #[derive(Clone, Debug, PartialEq, Eq, Serialize)]
    #[serde(deny_unknown_fields)]
    pub struct AxisPosition {
        /// A symmetry axis of the problem.
        pub id: String,
        /// Twice the axis coordinate, so that half database units are exact.
        pub twice_position: i64,
    }
}

json_object! {
    /// An origin and orientation for every block, and a position for every axis.
    #[derive(Clone, Debug, PartialEq, Eq, Serialize)]
    #[serde(deny_unknown_fields)]
    pub struct Placement {
        /// [`PLACEMENT_SCHEMA`].
        pub schema: String,
        /// Must equal the problem's `dbu_nm`.
        pub dbu_nm: i64,
        /// Every block of the problem, once.
        pub blocks: Vec<PlacedBlock>,
        /// Every symmetry axis of the problem, once.
        #[serde(default)]
        pub axes: Vec<AxisPosition>,
    }
}

json_object! {
    /// A point in the placed frame.
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
    #[serde(deny_unknown_fields)]
    pub struct Point {
        /// x.
        pub x: i64,
        /// y.
        pub y: i64,
    }
}

fn one() -> usize {
    1
}

fn is_one(count: &usize) -> bool {
    *count == 1
}

json_object! {
    /// A straight wire on one layer, from `(x0, y0)` to `(x1, y1)`.
    #[derive(Clone, Debug, PartialEq, Eq, Serialize)]
    #[serde(deny_unknown_fields)]
    pub struct Segment {
        /// A routing layer.
        pub layer: String,
        /// Start x.
        pub x0: i64,
        /// Start y.
        pub y0: i64,
        /// End x. Equals `x0`, or `y1` equals `y0`.
        pub x1: i64,
        /// End y.
        pub y1: i64,
        /// Width of the wire about its line. Absent, the layer's `width`.
        #[serialize(skip_serializing_if = "Option::is_none")]
        #[serde(default, deserialize_with = "present")]
        pub width: Option<i64>,
    }
}

json_object! {
    /// One layer change: `count` via squares side by side in a row along x,
    /// centred on `(x, y)`, all carrying the net's current in parallel.
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
    #[serde(deny_unknown_fields)]
    pub struct ViaChange {
        /// x of the row's centre.
        pub x: i64,
        /// y of the row.
        pub y: i64,
        /// Via squares, 1 when absent.
        #[serialize(skip_serializing_if = "is_one")]
        #[serde(default = "one")]
        pub count: usize,
    }
}

json_object! {
    /// One net's wires and vias, a tree that joins its pins.
    #[derive(Clone, Debug, PartialEq, Eq, Serialize)]
    #[serde(deny_unknown_fields)]
    pub struct Route {
        /// A net of the problem.
        pub name: String,
        /// Wires, each of one width per layer, the layer's own unless the
        /// net's current asks for more.
        #[serde(default)]
        pub segments: Vec<Segment>,
        /// The layer changes between the two layers.
        #[serde(default)]
        pub vias: Vec<ViaChange>,
    }
}

json_object! {
    /// The routes of any nets, drawn by the router or by hand.
    #[derive(Clone, Debug, PartialEq, Eq, Serialize)]
    #[serde(deny_unknown_fields)]
    pub struct Routes {
        /// [`ROUTES_SCHEMA`].
        pub schema: String,
        /// Must equal the problem's.
        pub dbu_nm: i64,
        /// At most one per net.
        pub nets: Vec<Route>,
    }
}

json_object! {
    /// The part of a layout-plan device group this crate reads.
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct DeviceGroup {
        /// Group id; a block has the same id.
        pub id: String,
        /// Groups this one surrounds. Nonempty makes the group a ring: its
        /// block then carries `ring`, and [`check`](crate::check()) judges
        /// the enclosure.
        #[serde(default)]
        pub encloses: Vec<String>,
        /// Orientation the plan declares. Not checked.
        #[serde(default, deserialize_with = "present")]
        pub orientation: Option<Orientation>,
    }
}

json_object! {
    /// The fields of a `klt.layout_plan.request/1` document that are read here.
    ///
    /// `klayout-tools` owns that format, so other fields are tolerated.
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct LayoutPlan {
        /// [`PLAN_SCHEMA`] when present.
        #[serde(default, deserialize_with = "present")]
        pub schema: Option<String>,
        /// Matched or placed units.
        pub device_groups: Vec<DeviceGroup>,
        /// Row intent. Not checked.
        #[serde(default)]
        pub rows: Vec<serde_json::Value>,
        /// Abutment intent. Not checked.
        #[serde(default)]
        pub abutment: Vec<serde_json::Value>,
    }
}

pub(crate) fn parse<'de, T: Deserialize<'de>>(
    document: Document,
    text: &'de str,
) -> Result<T, InputError> {
    let mut de = serde_json::Deserializer::from_str(text);
    let value = serde_path_to_error::deserialize(&mut de).map_err(|e| {
        let path = e.path().to_string();
        InputError::new(document, path, e.into_inner().to_string())
    })?;
    de.end()
        .map_err(|e| InputError::new(document, ".", e.to_string()))?;
    Ok(value)
}

impl Problem {
    /// Parses a problem document. References are checked by [`check`](crate::check()).
    pub fn from_json(text: &str) -> Result<Self, InputError> {
        parse(Document::Problem, text)
    }
}

impl Placement {
    /// Parses a placement document.
    pub fn from_json(text: &str) -> Result<Self, InputError> {
        parse(Document::Placement, text)
    }
}

impl Routes {
    /// Parses a routes document. References are checked by
    /// [`check_routes`](crate::check_routes()).
    pub fn from_json(text: &str) -> Result<Self, InputError> {
        parse(Document::Routes, text)
    }
}

impl LayoutPlan {
    /// Parses the parts of a layout plan that are read here.
    pub fn from_json(text: &str) -> Result<Self, InputError> {
        parse(Document::LayoutPlan, text)
    }
}
