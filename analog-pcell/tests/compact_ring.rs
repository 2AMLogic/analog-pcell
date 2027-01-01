//! Compaction of placements with guard rings: what a frame holds open, what it
//! keeps in, and what the certificate verifier makes of it.
//!
//! Every case is hand-derived: the comment above each expected extent says
//! which lengths add up to it.

use analog_pcell::{
    check, compact, verify_compaction, CompactReport, LayoutPlan, Placement, Problem, Side,
    TermKind,
};
use serde_json::{json, Value as Json};

#[derive(Clone)]
struct Case {
    problem: Json,
    plan: Json,
    placement: Json,
}

impl Case {
    fn typed(&self) -> (Problem, LayoutPlan, Placement) {
        let show = |e: analog_pcell::InputError| e.to_string();
        (
            Problem::from_json(&self.problem.to_string())
                .map_err(show)
                .unwrap(),
            LayoutPlan::from_json(&self.plan.to_string())
                .map_err(show)
                .unwrap(),
            Placement::from_json(&self.placement.to_string())
                .map_err(show)
                .unwrap(),
        )
    }

    fn verify(&self, report: &CompactReport) -> Result<(), String> {
        let (problem, plan, placement) = self.typed();
        verify_compaction(&problem, &plan, &placement, report)
    }

    /// Compacts a placement the checker accepts, and requires a legal result
    /// with verified certificates.
    fn solved(&self) -> CompactReport {
        let (problem, plan, placement) = self.typed();
        let judged = check(&problem, &plan, &placement).unwrap();
        assert!(judged.satisfied, "{:?}", judged.violations);
        let report = compact(&problem, &plan, &placement).unwrap();
        let judged = check(&problem, &plan, &report.placement).unwrap();
        assert!(judged.satisfied, "{:?}", judged.violations);
        self.verify(&report).unwrap();
        report
    }

    /// The placed box of a block in the compacted placement.
    fn placed(&self, report: &CompactReport, id: &str) -> (i64, i64, i64, i64) {
        let (problem, plan, placement) = self.typed();
        let _ = (plan, placement);
        let block = problem.blocks.iter().find(|b| b.id == id).expect("a block");
        let bbox = block.bbox.expect("a rigid block");
        let at = report
            .placement
            .blocks
            .iter()
            .find(|b| b.id == id)
            .expect("placed");
        let mirror_x = matches!(
            at.orientation,
            analog_pcell::Orientation::MirrorX | analog_pcell::Orientation::Rotate180
        );
        let mirror_y = matches!(
            at.orientation,
            analog_pcell::Orientation::MirrorY | analog_pcell::Orientation::Rotate180
        );
        let (x0, x1) = if mirror_x {
            (-bbox.x1, -bbox.x0)
        } else {
            (bbox.x0, bbox.x1)
        };
        let (y0, y1) = if mirror_y {
            (-bbox.y1, -bbox.y0)
        } else {
            (bbox.y0, bbox.y1)
        };
        (x0 + at.x, y0 + at.y, x1 + at.x, y1 + at.y)
    }
}

fn size(report: &CompactReport) -> [i64; 2] {
    let r = report.bbox_after;
    [r.x1 - r.x0, r.y1 - r.y0]
}

/// A rigid block with no pins.
fn block(id: &str, w: i64, h: i64) -> Json {
    json!({"id": id, "bbox": {"x0": 0, "y0": 0, "x1": w, "y1": h}})
}

/// A ring block: a rigid box that carries its frame.
fn ring(id: &str, w: i64, h: i64, wall: i64, clearance: i64, openings: Json) -> Json {
    let mut ring = block(id, w, h);
    ring["ring"] = json!({"wall": wall, "clearance": clearance, "openings": openings});
    ring
}

fn at(id: &str, x: i64, y: i64) -> Json {
    json!({"id": id, "x": x, "y": y})
}

/// A problem whose layout plan gives every block a group, with the rings'
/// members named by `encloses`.
fn case(
    blocks: Vec<Json>,
    min_spacing: i64,
    places: Vec<Json>,
    encloses: &[(&str, &[&str])],
) -> Case {
    let groups: Vec<Json> = blocks
        .iter()
        .map(|b| {
            let id = b["id"].as_str().expect("an id");
            match encloses.iter().find(|(ring, _)| *ring == id) {
                Some((_, members)) => json!({"id": id, "encloses": members}),
                None => json!({"id": id}),
            }
        })
        .collect();
    Case {
        problem: json!({
            "schema": "analog-pcell.problem/1", "dbu_nm": 1, "layout_plan": "plan.json",
            "blocks": blocks, "min_spacing": min_spacing
        }),
        plan: json!({"device_groups": groups}),
        placement: json!({
            "schema": "analog-pcell.placement/1", "dbu_nm": 1, "blocks": places
        }),
    }
}

/// Two rings side by side, each holding one block, with a third block outside
/// both. The rings may not touch; the pair spacing of the second ring and the
/// outside block is 7.
fn two_rings() -> Case {
    let mut case = case(
        vec![
            ring("ra", 100, 100, 10, 0, json!([])),
            block("a", 20, 20),
            ring("rb", 100, 100, 10, 0, json!([])),
            block("b", 20, 20),
            block("e", 30, 30),
        ],
        0,
        vec![
            at("ra", 0, 0),
            at("a", 40, 40),
            at("rb", 150, 0),
            at("b", 190, 40),
            at("e", 300, 0),
        ],
        &[("ra", &["a"]), ("rb", &["b"])],
    );
    case.problem["spacings"] = json!([{"a": "rb", "b": "e", "min": 7}]);
    case
}

#[test]
fn two_flat_rings_and_an_outside_block_keep_their_chosen_sides() {
    let case = two_rings();
    let report = case.solved();
    // Width: the first ring, 1 it may not share, the second ring, the pair
    // spacing of 7, and the block. Height: a ring alone.
    assert_eq!(size(&report), [100 + 1 + 100 + 7 + 30, 100]);
    let (ra, rb, e) = (
        case.placed(&report, "ra"),
        case.placed(&report, "rb"),
        case.placed(&report, "e"),
    );
    assert_eq!(rb.0 - ra.2, 1);
    assert_eq!(e.0 - rb.2, 7);
    // Each member sits at the inner corner of its own ring.
    for (frame, member) in [(ra, "a"), (rb, "b")] {
        let m = case.placed(&report, member);
        assert_eq!((m.0 - frame.0, m.1 - frame.1), (10, 10));
        assert!(
            m.2 <= frame.2 - 10 && m.3 <= frame.3 - 10,
            "{m:?} {frame:?}"
        );
    }
}

#[test]
fn an_outside_block_may_not_enter_a_mirrored_rings_opening() {
    let mut case = case(
        vec![
            ring(
                "g",
                200,
                200,
                10,
                0,
                json!([{"side": "left", "start": 80, "end": 120}]),
            ),
            block("m", 20, 20),
            block("e", 20, 20),
        ],
        5,
        vec![at("g", 200, 0), at("m", 90, 90), at("e", 205, 90)],
        &[("g", &["m"])],
    );
    // The ring turned about its own origin covers the same rectangle, and its
    // local left opening is then on the placed right wall, facing `e`.
    case.placement["blocks"][0]["orientation"] = json!("mirror_x");
    let report = case.solved();
    // Width: the ring, the spacing and the block. An opening is a gap for a
    // wire only: it gives a device nothing, so `e` stays outside the whole
    // outer rectangle. Height: the ring alone.
    assert_eq!(size(&report), [200 + 5 + 20, 200]);
    let (g, e) = (case.placed(&report, "g"), case.placed(&report, "e"));
    assert_eq!(e.0 - g.2, 5);
    assert_eq!((g.2 - g.0, g.3 - g.1), (200, 200));
}

#[test]
fn a_ring_holds_the_symmetry_axis_of_the_pair_it_encloses() {
    let mut case = case(
        vec![
            ring("g", 300, 200, 10, 5, json!([])),
            block("p", 50, 50),
            block("q", 50, 50),
            block("e", 30, 30),
        ],
        5,
        vec![
            at("g", 0, 0),
            at("p", 15, 15),
            at("q", 285, 15),
            at("e", 305, 0),
        ],
        &[("g", &["p", "q"])],
    );
    case.placement["blocks"][2]["orientation"] = json!("mirror_x");
    case.problem["symmetry_axes"] = json!([{
        "id": "s", "axis": "vertical", "pairs": [{"a": "p", "b": "q"}]
    }]);
    case.placement["axes"] = json!([{"id": "s", "twice_position": 300}]);
    let report = case.solved();
    // Width: the ring, the spacing and the block; the pair fits well inside.
    assert_eq!(size(&report), [300 + 5 + 30, 200]);
    // The axis stays across the cavity, in doubled coordinates.
    let g = case.placed(&report, "g");
    let twice = report.placement.axes[0].twice_position;
    assert!(
        (2 * (g.0 + 10)..=2 * (g.2 - 10)).contains(&twice),
        "{twice} outside {g:?}"
    );
    // Both halves of the pair stay inside the cavity less the clearance.
    for id in ["p", "q"] {
        let m = case.placed(&report, id);
        assert!(m.0 >= g.0 + 15 && m.2 <= g.2 - 15, "{id} {m:?} {g:?}");
    }
}

/// A ring whose cavity holds one keep-out, with a second keep-out and a block
/// beyond it. The cavity keep-out is what holds the ring's low edge back.
fn cavity_keep_out() -> Case {
    let mut case = case(
        vec![
            ring("g", 200, 200, 10, 0, json!([])),
            block("m", 20, 20),
            block("e", 30, 30),
        ],
        0,
        vec![at("g", 0, 0), at("m", 165, 20), at("e", 430, 0)],
        &[("g", &["m"])],
    );
    case.problem["keep_outs"] = json!([
        {"id": "kc", "rect": {"x0": 150, "y0": 150, "x1": 170, "y1": 170}},
        {"id": "ko", "rect": {"x0": 400, "y0": 0, "x1": 420, "y1": 200}}
    ]);
    case
}

#[test]
fn a_keep_out_in_the_cavity_stays_there_and_holds_the_ring_back() {
    let case = cavity_keep_out();
    let report = case.solved();
    // Width: the ring's low edge may not pass 140, or its left wall would
    // cover the cavity keep-out at 150; `e` stays right of the keep-out at
    // 420 and is 30 wide. Height: the ring alone.
    assert_eq!(size(&report), [450 - 140, 200]);
    let g = case.placed(&report, "g");
    assert_eq!(g.0, 140);
    // The cavity still holds the keep-out, which touches the inner face of
    // the left wall and covers no wall.
    assert!(g.0 + 10 <= 150 && 170 <= g.2 - 10, "{g:?}");

    // The bound needs the wall: the keep-out the ring's own box is held off
    // bounds its low edge by 200, which is not enough.
    let terms: Vec<(TermKind, Option<&str>, i64)> = report.width.cases[0]
        .terms
        .iter()
        .map(|t| (t.kind, t.constraint.as_deref(), t.minimum))
        .collect();
    assert!(
        terms.contains(&(TermKind::RingCavity, Some("kc"), 10 - 150)),
        "{terms:?}"
    );
    assert_eq!(
        report.width.cases[0]
            .terms
            .iter()
            .find(|t| t.kind == TermKind::RingCavity)
            .and_then(|t| t.side),
        Some(Side::High)
    );
}

#[test]
fn the_verifier_refuses_a_forged_wall_bound_coefficient_or_extent() {
    let case = two_rings();
    let report = case.solved();
    let kept = 10; // wall 10, clearance 0.

    // A term for more room than the ring's wall and clearance ask for.
    let mut forged = report.clone();
    let mut term = forged.width.cases[0].terms[0].clone();
    term.kind = TermKind::RingMember;
    term.constraint = Some("ra".to_owned());
    term.blocks = vec!["a".to_owned()];
    term.side = Some(Side::Low);
    term.gap = None;
    term.minimum = kept + 5;
    forged.width.cases[0].terms.push(term.clone());
    forged.width.cases[0].term_count += 1;
    let error = case.verify(&forged).unwrap_err();
    assert!(
        error.contains(&format!("should have minimum {kept}")),
        "{error}"
    );

    // The same term with the right bound no longer combines to `R - L`.
    let mut honest = forged.clone();
    let last = honest.width.cases[0].terms.last_mut().expect("just pushed");
    last.minimum = kept;
    let error = case.verify(&honest).unwrap_err();
    assert!(error.contains("not the stated bound"), "{error}");

    // A coefficient the sum no longer matches.
    let mut changed = report.clone();
    let scaled = changed.width.cases[0]
        .terms
        .iter_mut()
        .find(|t| t.minimum != 0)
        .expect("a term with a bound");
    scaled.coefficient.numerator += 1;
    let error = case.verify(&changed).unwrap_err();
    assert!(error.contains("not the stated bound"), "{error}");

    // An extent the returned placement does not attain.
    let mut claimed = report.clone();
    claimed.width.extent += 1;
    let error = case.verify(&claimed).unwrap_err();
    assert!(error.contains("the placement's extent is"), "{error}");
}

#[test]
fn the_verifier_refuses_a_placement_that_crossed_a_ring() {
    let case = two_rings();
    let report = case.solved();
    let mut moved = report.clone();
    // Legal, and as wide, but `e` is now on the other side of both rings.
    for block in &mut moved.placement.blocks {
        if block.id == "e" {
            block.x = -31;
        }
    }
    let (problem, plan, _) = case.typed();
    assert!(check(&problem, &plan, &moved.placement).unwrap().satisfied);
    let error = case.verify(&moved).unwrap_err();
    assert!(error.contains("on the chosen side"), "{error}");
}

#[test]
fn a_ring_may_be_pushed_until_it_touches_a_keep_out() {
    let mut case = case(
        vec![
            ring("g", 100, 100, 10, 0, json!([])),
            block("m", 20, 20),
            block("e", 30, 30),
        ],
        0,
        vec![at("g", 50, 0), at("m", 60, 10), at("e", 200, 0)],
        &[("g", &["m"])],
    );
    case.problem["keep_outs"] =
        json!([{"id": "kt", "rect": {"x0": 0, "y0": 0, "x1": 50, "y1": 100}}]);
    let report = case.solved();
    // Width: the ring and, 1 away because it may not touch, the block.
    assert_eq!(size(&report), [100 + 1 + 30, 100]);
    // The ring's own rectangle is what the keep-out is held off, so its wall
    // may end flush against it while covering none of it.
    let g = case.placed(&report, "g");
    assert_eq!(g.0, 50);
}
