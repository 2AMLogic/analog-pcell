//! `analog-pcell`: clean-room MIT Rust constraint-driven analog placement and routing planner.
//!
//! This crate currently holds the placement problem and placement documents,
//! the checker that judges one against the other, a symmetry-aware placer that
//! searches for a placement, a matched-net router with the checker that
//! judges its routes, a compactor that shrinks a legal placement and
//! certifies what holds its size, with the verifier of that certificate, a generator of unit-cell patterns for ratioed devices
//! with the measurements that rank them, and the writer of a `klt gen-compose`
//! request from a checked placement. A guard ring around the groups a plan
//! says it `encloses` is checked, placed and routed through its openings; the
//! compactor and the emitter refuse it, as they cannot keep its walls. The documents and every measurement are
//! defined in `docs/formats.md` and `docs/klt-contract.md` in the repository.
//!
//! ```
//! # use analog_pcell::{check, LayoutPlan, Placement, Problem};
//! let plan = LayoutPlan::from_json(r#"{"device_groups": [{"id": "m1"}]}"#)?;
//! let problem = Problem::from_json(
//!     r#"{"schema": "analog-pcell.problem/1", "dbu_nm": 1, "layout_plan": "plan.json",
//!         "blocks": [{"id": "m1", "bbox": {"x0": 0, "y0": 0, "x1": 10, "y1": 10}}]}"#,
//! )?;
//! let placement = Placement::from_json(
//!     r#"{"schema": "analog-pcell.placement/1", "dbu_nm": 1,
//!         "blocks": [{"id": "m1", "x": 0, "y": 0}]}"#,
//! )?;
//! assert!(check(&problem, &plan, &placement)?.satisfied);
//! # Ok::<(), analog_pcell::InputError>(())
//! ```
//!
//! Two devices of two units each cross-couple in a square array, with every
//! centroid exactly at the centre:
//!
//! ```
//! # use analog_pcell::{pattern, PatternOptions, PatternRequest, Search};
//! let request = PatternRequest::from_json(
//!     r#"{"schema": "analog-pcell.pattern_request/1",
//!         "devices": [{"id": "a", "units": 2}, {"id": "b", "units": 2}],
//!         "rows": {"min": 2, "max": 2}}"#,
//! )?;
//! let report = pattern(&request, &PatternOptions { search: Search::Auto })?;
//! assert_eq!(report.pattern.matrix, ["AB", "BA"]);
//! assert_eq!(report.measurements.offset.numerator, 0);
//! # Ok::<(), analog_pcell::InputError>(())
//! ```

//! Two devices of two units each cross-couple in a square array, with every
//! centroid exactly at the centre:
//!
//! ```
//! # use analog_pcell::{pattern, PatternOptions, PatternRequest, Search};
//! let request = PatternRequest::from_json(
//!     r#"{"schema": "analog-pcell.pattern_request/1",
//!         "devices": [{"id": "a", "units": 2}, {"id": "b", "units": 2}],
//!         "rows": {"min": 2, "max": 2}}"#,
//! )?;
//! let report = pattern(&request, &PatternOptions { search: Search::Auto })?;
//! assert_eq!(report.pattern.matrix, ["AB", "BA"]);
//! assert_eq!(report.measurements.offset.numerator, 0);
//! # Ok::<(), analog_pcell::InputError>(())
//! ```
//!
//! A checked placement becomes a `klt gen-compose` request, whose origins are
//! the placement's in micrometres:
//!
//! ```
//! # use analog_pcell::{emit, ComposeSetup, LayoutPlan, Placement, Problem};
//! # let dir = std::env::temp_dir().join(format!("analog-pcell-doc-{}", std::process::id()));
//! # std::fs::create_dir_all(&dir).unwrap();
//! # std::fs::write(dir.join("m1.json"), r#"{"schema_version": 1, "dbu_um": 0.001,
//! #     "generator": "mos_array", "cell_name": "m1", "gds_path": "m1.gds",
//! #     "pdk": {"variant": "sky130A"}, "bbox_um": {"x0": 0.0, "y0": 0.0, "x1": 0.01, "y1": 0.01},
//! #     "ports": [{"name": "a", "x_um": 0.0, "y_um": 0.005}, {"name": "b", "x_um": 0.01, "y_um": 0.005}]}"#).unwrap();
//! let plan = LayoutPlan::from_json(r#"{"device_groups": [{"id": "m1"}, {"id": "m2"}]}"#)?;
//! let problem = Problem::from_json(
//!     r#"{"schema": "analog-pcell.problem/1", "dbu_nm": 1, "layout_plan": "plan.json",
//!         "blocks": [{"id": "m1", "bbox": {"x0": 0, "y0": 0, "x1": 10, "y1": 10}, "pins": [
//!             {"name": "a", "x": 0, "y": 5}, {"name": "b", "x": 10, "y": 5}]},
//!           {"id": "m2", "bbox": {"x0": 0, "y0": 0, "x1": 10, "y1": 10}}],
//!         "nets": [{"name": "n", "pins": [{"block": "m1", "pin": "a"}, {"block": "m1", "pin": "b"}]}]}"#,
//! )?;
//! let placement = Placement::from_json(
//!     r#"{"schema": "analog-pcell.placement/1", "dbu_nm": 1,
//!         "blocks": [{"id": "m1", "x": 1000, "y": 0}, {"id": "m2", "x": 0, "y": 1000}]}"#,
//! )?;
//! let setup = ComposeSetup::from_json(
//!     r#"{"schema": "analog-pcell.compose_setup/1", "pdk": {"variant": "sky130A"},
//!         "blocks": [{"id": "m1", "generator_report": "m1.json"}, {"id": "m2", "generator_report": "m1.json"}],
//!         "options": {"cell_name": "top", "output": "top.gds"}}"#,
//! )?;
//! let request = emit(&problem, &plan, &placement, &setup, &dir, None)?;
//! assert_eq!(request.placement.origins_um["m1"].x, 1.0);
//! # std::fs::remove_dir_all(&dir).unwrap();
//! # Ok::<(), analog_pcell::EmitError>(())
//! ```

mod check;
mod compact;
mod compact_verify;
mod emit;
mod error;
mod geometry;
mod model;
mod pattern;
mod place;
mod route;
mod route_check;
mod route_clean;
mod shape;
mod validate;

pub use check::{
    check, Kind, Quantity, Relation, Report, Value, Violation, MAX_VIOLATIONS, REPORT_SCHEMA,
};
pub use compact::{
    compact, compact_routes, Case, CaseSplit, Certificate, CompactError, Proves, RedrawReason,
    Report as CompactReport, RouteCompaction, RouteNet, RoutePair, Sense, Side, Slack, Term,
    TermKind, Variable, COMPACT_SCHEMA, MAX_CASES, MAX_COMPACT_BLOCKS, MAX_COMPACT_NETS,
    MAX_COMPACT_PINS, MAX_COMPACT_ROUTE_SHAPES, MAX_SLACK_ENTRIES, MAX_TERMS,
};
pub use compact_verify::{verify_compaction, verify_compaction_routes};
pub use emit::{
    emit, ComposeLayer, ComposeOptions, ComposeRequest, ComposeRouting, ComposeSetup, Connection,
    EmitError, ExplicitPlacement, Label, Leg, Mismatch, Pdk, PortRef, RequestBlock, RequestOptions,
    RouteProblem, SetupBlock, SetupVariant, UmPoint, Waypoint, COMPOSE_REQUEST_SCHEMA,
    COMPOSE_SETUP_SCHEMA, GEN_REPORT_SCHEMA_VERSION,
};
pub use error::{Document, InputError};
pub use model::{
    Alignment, Axis, AxisPosition, Block, DeviceGroup, Edge, KeepOut, Layer, LayoutPlan, Net,
    NetPair, NetPin, Orientation, Pair, Pin, PlacedBlock, Placement, Point, Problem,
    ProximityGroup, Rect, Ring, RingOpening, Route, Routes, Routing, RoutingGrid, Segment, Spacing,
    SymmetryAxis, Variant, Via, ViaChange, Wall, MAX_COORDINATE, MAX_RING_OPENINGS,
    PLACEMENT_SCHEMA, PLAN_SCHEMA, PROBLEM_SCHEMA, ROUTES_SCHEMA,
};
pub use pattern::{
    measure, pattern, Device as PatternDevice, DeviceReport, Dummies, Fraction, Measurements,
    Method, Moments, Offset, Options as PatternOptions, PairMismatch, Pattern, PatternRequest,
    Report as PatternReport, Rows as PatternRows, Search, DUMMY, EMPTY, MAX_CELLS, MAX_DEVICES,
    MAX_EXACT_STEPS, MAX_PAIRS, MAX_UNITS, PATTERN_REQUEST_SCHEMA, PATTERN_SCHEMA,
};
pub use place::{
    place, Cause, Options, Outcome, Report as PlaceReport, Status, MAX_EXACT_CANDIDATES,
    PLACE_SCHEMA,
};
pub use route::{
    route, Asymmetry, Cause as RouteCause, Length, NetReport, OrderSearch, OrderSearchEnd,
    Outcome as RouteOutcome, PairReport, Report as RouteReport, Status as RouteStatus, Width,
    MAX_CLEANUP_RETRIES, MAX_GRID_NODES, MAX_NOT_ROUTED, MAX_NO_ROUTE_RINGS, MAX_ORDER_ATTEMPTS,
    MAX_ROUTE_NETS, MAX_ROUTE_PAIRS, MAX_SEGMENTS, MAX_VIAS, ROUTE_SCHEMA,
};
pub use route_check::{
    check_routes, Defect, Report as RouteCheckReport, MAX_DEFECTS, ROUTE_CHECK_SCHEMA,
};
