//! `analog-pcell`: clean-room MIT Rust constraint-driven analog placement and routing planner.
//!
//! This crate currently holds the placement problem and placement documents,
//! the checker that judges one against the other, a symmetry-aware placer that
//! searches for a placement, a matched-net router with the checker that
//! judges its routes, and a generator of unit-cell patterns for ratioed
//! devices with the measurements that rank them. The documents and every
//! measurement are defined in `docs/formats.md` in the repository.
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

mod check;
mod error;
mod geometry;
mod model;
mod pattern;
mod place;
mod route;
mod route_check;
mod shape;
mod validate;

pub use check::{
    check, Kind, Quantity, Relation, Report, Value, Violation, MAX_VIOLATIONS, REPORT_SCHEMA,
};
pub use error::{Document, InputError};
pub use model::{
    Alignment, Axis, AxisPosition, Block, DeviceGroup, Edge, KeepOut, Layer, LayoutPlan, Net,
    NetPair, NetPin, Orientation, Pair, Pin, PlacedBlock, Placement, Point, Problem,
    ProximityGroup, Rect, Route, Routes, Routing, RoutingGrid, Segment, Spacing, SymmetryAxis,
    Variant, Via, MAX_COORDINATE, PLACEMENT_SCHEMA, PLAN_SCHEMA, PROBLEM_SCHEMA, ROUTES_SCHEMA,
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
    route, Asymmetry, Cause as RouteCause, Length, NetReport, Outcome as RouteOutcome, PairReport,
    Report as RouteReport, Status as RouteStatus, MAX_GRID_NODES, MAX_NOT_ROUTED, MAX_ROUTE_NETS,
    MAX_ROUTE_PAIRS, MAX_SEGMENTS, MAX_VIAS, ROUTE_SCHEMA,
};
pub use route_check::{
    check_routes, Defect, Report as RouteCheckReport, MAX_DEFECTS, ROUTE_CHECK_SCHEMA,
};
