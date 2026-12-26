//! `analog-pcell`: clean-room MIT Rust constraint-driven analog placement and routing planner.
//!
//! This crate currently holds the placement problem and placement documents,
//! the checker that judges one against the other, and a symmetry-aware placer
//! that searches for a placement. The documents and every measurement are
//! defined in `docs/formats.md` in the repository.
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

mod check;
mod error;
mod model;
mod place;
mod shape;
mod validate;

pub use check::{
    check, Kind, Quantity, Relation, Report, Value, Violation, MAX_VIOLATIONS, REPORT_SCHEMA,
};
pub use error::{Document, InputError};
pub use model::{
    Alignment, Axis, AxisPosition, Block, DeviceGroup, Edge, KeepOut, LayoutPlan, Net, NetPin,
    Orientation, Pair, Pin, PlacedBlock, Placement, Problem, ProximityGroup, Rect, Spacing,
    SymmetryAxis, MAX_COORDINATE, PLACEMENT_SCHEMA, PLAN_SCHEMA, PROBLEM_SCHEMA,
};
pub use place::{place, Cause, Options, Outcome, Report as PlaceReport, Status, PLACE_SCHEMA};
