//! The placer against the fixtures, an exhaustive reference and a committed report.

use std::path::PathBuf;
use std::process::{Command, Output};

use analog_pcell::{
    check, place, Cause, Fraction, InputError, Kind, LayoutPlan, Options, Orientation, Outcome,
    PlaceReport, Placement, Problem, Status, PLACE_SCHEMA,
};
use serde_json::{json, Value as Json};
use std::collections::BTreeMap;

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

fn read(path: &str) -> String {
    std::fs::read_to_string(fixtures().join(path)).unwrap()
}

fn json_of(path: &str) -> Json {
    serde_json::from_str(&read(path)).unwrap()
}

fn layout_plan(ids: &[&str]) -> Json {
    json!({"device_groups": ids.iter().map(|id| json!({"id": id})).collect::<Vec<_>>()})
}

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_analog-pcell"))
        .args(args)
        .output()
        .unwrap()
}

fn place_command(case: &str, extra: &[&str]) -> Output {
    let mut args = vec!["place", "--problem", case];
    args.extend_from_slice(extra);
    run(&args)
}

fn typed(problem: &Json, plan: &Json) -> (Problem, LayoutPlan) {
    let show = |e: InputError| e.to_string();
    let problem = Problem::from_json(&problem.to_string())
        .map_err(show)
        .unwrap();
    let plan = LayoutPlan::from_json(&plan.to_string())
        .map_err(show)
        .unwrap();
    (problem, plan)
}

fn solve(problem: &Json, plan: &Json, seed: u64, moves: u64) -> PlaceReport {
    let (problem, plan) = typed(problem, plan);
    place(&problem, &plan, &Options { seed, moves })
        .map_err(|e| e.to_string())
        .unwrap()
}

fn judge(problem: &Json, plan: &Json, placement: &Placement) -> analog_pcell::Report {
    let (problem, plan) = typed(problem, plan);
    check(&problem, &plan, placement)
        .map_err(|e| e.to_string())
        .unwrap()
}

fn placed(report: &PlaceReport) -> (&Placement, i64, i64, i64) {
    match &report.outcome {
        Outcome::Placed {
            placement,
            area,
            wirelength,
            dead_space,
            dead_space_fraction,
            packing_efficiency,
            check,
        } => {
            assert!(check.satisfied, "{check:?}");
            // A rigid problem keeps its report: no fraction is reported.
            assert!(dead_space_fraction.is_none() && packing_efficiency.is_none());
            (placement, *area, *wirelength, *dead_space)
        }
        other => panic!("{other:?}"),
    }
}

fn block(id: &str, w: i64, h: i64) -> Json {
    json!({"id": id, "bbox": {"x0": 0, "y0": 0, "x1": w, "y1": h}})
}

fn origin(placement: &Placement, id: &str) -> (i64, i64) {
    let block = placement.blocks.iter().find(|b| b.id == id).unwrap();
    (block.x, block.y)
}

#[test]
fn every_placement_passes_the_checker() {
    let plan = json_of("plan.json");
    let mut cases: Vec<(String, Json)> =
        ["symmetry", "spacing", "proximity", "alignment", "keep_out"]
            .iter()
            .map(|case| (case.to_string(), json_of(&format!("{case}/problem.json"))))
            .collect();
    let mut outlined = json_of("symmetry/problem.json");
    outlined["outline"] = json!({"x0": -500, "y0": -500, "x1": 700, "y1": 700});
    cases.push(("outline".into(), outlined));
    let mut spaced = json_of("symmetry/problem.json");
    spaced["min_spacing"] = json!(20);
    spaced["spacings"] = json!([{"a": "left", "b": "tail", "min": 60}]);
    cases.push(("pair spacing".into(), spaced));

    for (case, problem) in &cases {
        for seed in [0, 1, 2, 3] {
            let report = solve(problem, &plan, seed, 5000);
            assert_eq!(report.outcome.status(), Status::Placed, "{case} {seed}");
            let (placement, area, _, dead_space) = placed(&report);
            assert_eq!(report.schema, PLACE_SCHEMA);
            assert_eq!(report.seed, seed);
            assert!(report.moves_used <= 5000);
            assert_eq!(area - dead_space, 100 * 50 * 2 + 80 * 40, "{case} {seed}");
            let verdict = judge(problem, &plan, placement);
            assert!(verdict.satisfied, "{case} {seed}: {verdict:?}");
        }
    }
}

type Rect = (i64, i64, i64, i64);

fn oriented(bbox: &Json, facing: &str) -> Rect {
    let (x0, y0, x1, y1) = (
        bbox["x0"].as_i64().unwrap(),
        bbox["y0"].as_i64().unwrap(),
        bbox["x1"].as_i64().unwrap(),
        bbox["y1"].as_i64().unwrap(),
    );
    match facing {
        "mirror_x" => (-x1, y0, -x0, y1),
        "mirror_y" => (x0, -y1, x1, -y0),
        "rotate_180" => (-x1, -y0, -x0, -y1),
        _ => (x0, y0, x1, y1),
    }
}

/// The smallest bounding-box area of any placement that passes the checker
/// when every block's lower-left corner is on a coarse grid. This reference
/// shares nothing with the placer: it tries positions and reads the checker.
/// Orientations are fixed, because every constraint measures bounding boxes,
/// which the four orientations preserve, and a pair needs a mirrored one.
struct Grid {
    problem: Problem,
    plan: LayoutPlan,
    document: Json,
    ids: Vec<String>,
    facings: Vec<&'static str>,
    locals: Vec<Rect>,
    min_spacing: i64,
    step: i64,
    cells: i64,
    origins: Vec<(i64, i64)>,
    best: Option<i64>,
}

impl Grid {
    fn new(problem: &Json, plan: &Json, step: i64, cells: i64) -> Self {
        let show = |e: InputError| e.to_string();
        let typed = Problem::from_json(&problem.to_string())
            .map_err(show)
            .unwrap();
        let plan = LayoutPlan::from_json(&plan.to_string())
            .map_err(show)
            .unwrap();
        let blocks = problem["blocks"].as_array().unwrap();
        let ids: Vec<String> = blocks
            .iter()
            .map(|b| b["id"].as_str().unwrap().to_owned())
            .collect();
        let index = |id: &Json| ids.iter().position(|i| i == id.as_str().unwrap()).unwrap();
        let mut facings = vec!["none"; blocks.len()];
        for axis in problem["symmetry_axes"].as_array().unwrap_or(&Vec::new()) {
            for pair in axis["pairs"].as_array().unwrap_or(&Vec::new()) {
                facings[index(&pair["b"])] = if axis["axis"] == "vertical" {
                    "mirror_x"
                } else {
                    "mirror_y"
                };
            }
        }
        let locals = blocks
            .iter()
            .zip(&facings)
            .map(|(b, facing)| oriented(&b["bbox"], facing))
            .collect();
        Grid {
            min_spacing: problem["min_spacing"].as_i64().unwrap_or(0),
            origins: vec![(0, 0); blocks.len()],
            problem: typed,
            plan,
            document: problem.clone(),
            ids,
            facings,
            locals,
            step,
            cells,
            best: None,
        }
    }

    fn index(&self, id: &Json) -> usize {
        self.ids
            .iter()
            .position(|i| i == id.as_str().unwrap())
            .unwrap()
    }

    fn rect(&self, b: usize) -> Rect {
        let (x0, y0, x1, y1) = self.locals[b];
        (
            x0 + self.origins[b].0,
            y0 + self.origins[b].1,
            x1 + self.origins[b].0,
            y1 + self.origins[b].1,
        )
    }

    /// Whether block `b`, where it is, is clear of every block before it.
    fn clear(&self, b: usize) -> bool {
        let r = self.rect(b);
        (0..b).all(|other| {
            let s = self.rect(other);
            r.2 + self.min_spacing <= s.0
                || s.2 + self.min_spacing <= r.0
                || r.3 + self.min_spacing <= s.1
                || s.3 + self.min_spacing <= r.1
        })
    }

    /// The doubled axis coordinate the blocks imply, if one is exact.
    fn twice_position(&self, axis: &Json) -> Option<i64> {
        let vertical = axis["axis"] == "vertical";
        let across = |b: usize| {
            let r = self.rect(b);
            if vertical {
                (r.0, r.2)
            } else {
                (r.1, r.3)
            }
        };
        if let Some(pair) = axis["pairs"].as_array()?.first() {
            let (a0, a1) = across(self.index(&pair["a"]));
            let (b0, b1) = across(self.index(&pair["b"]));
            let sum = a0 + a1 + b0 + b1;
            (sum % 2 == 0).then_some(sum / 2)
        } else {
            let (a0, a1) = across(self.index(&axis["self_symmetric"][0]));
            Some(a0 + a1)
        }
    }

    fn search(&mut self, level: usize) {
        if level == self.ids.len() {
            let blocks: Vec<Json> = self
                .ids
                .iter()
                .zip(&self.origins)
                .zip(&self.facings)
                .map(|((id, &(x, y)), facing)| json!({"id": id, "x": x, "y": y, "orientation": facing}))
                .collect();
            let mut axes = Vec::new();
            for axis in self.document["symmetry_axes"]
                .as_array()
                .unwrap_or(&Vec::new())
            {
                let Some(twice_position) = self.twice_position(axis) else {
                    return;
                };
                axes.push(json!({"id": axis["id"], "twice_position": twice_position}));
            }
            let placement = Placement::from_json(
                &json!({
                    "schema": "analog-pcell.placement/1",
                    "dbu_nm": self.document["dbu_nm"],
                    "blocks": blocks,
                    "axes": axes,
                })
                .to_string(),
            )
            .unwrap();
            let report = check(&self.problem, &self.plan, &placement).unwrap();
            if report.satisfied {
                let area = self.enclosure(0..=self.ids.len() - 1);
                self.best = Some(self.best.map_or(area, |best| best.min(area)));
            }
            return;
        }
        for gx in 0..self.cells {
            for gy in 0..self.cells {
                self.origins[level] = (
                    gx * self.step - self.locals[level].0,
                    gy * self.step - self.locals[level].1,
                );
                // The bounding box only grows, so a partial one that is
                // already as large as the best cannot lead to a smaller area.
                if self.clear(level)
                    && self
                        .best
                        .is_none_or(|best| self.enclosure(0..=level) < best)
                {
                    self.search(level + 1);
                }
            }
        }
    }

    /// The bounding-box area of the blocks in `range`.
    fn enclosure(&self, range: std::ops::RangeInclusive<usize>) -> i64 {
        let (x0, y0, x1, y1) = range.fold((i64::MAX, i64::MAX, i64::MIN, i64::MIN), |b, i| {
            let r = self.rect(i);
            (b.0.min(r.0), b.1.min(r.1), b.2.max(r.2), b.3.max(r.3))
        });
        (x1 - x0) * (y1 - y0)
    }
}

/// The exhaustive reference: the least bounding-box area over the grid.
fn grid_optimum(problem: &Json, plan: &Json, step: i64, cells: i64) -> i64 {
    let mut grid = Grid::new(problem, plan, step, cells);
    grid.search(0);
    grid.best.expect("some legal placement")
}

/// Both sides minimise the bounding-box area of every block; the instances
/// declare no nets, so wirelength is zero. The reference is the exhaustive
/// enumeration above, whose grid is coarse, so the placer may tie or beat it:
/// the asserted ratio `placer / reference` is at most 1 on every instance.
#[test]
fn the_area_is_no_worse_than_exhaustive_enumeration() {
    let plan = layout_plan(&["p", "q", "r"]);
    let three = json!({
        "schema": "analog-pcell.problem/1", "dbu_nm": 1, "layout_plan": "plan.json",
        "blocks": [block("p", 20, 20), block("q", 20, 10), block("r", 10, 20)],
    });
    assert_eq!(grid_optimum(&three, &plan, 10, 6), 900);
    let (_, area, wirelength, _) = placed(&solve(&three, &plan, 3, 20_000));
    assert_eq!(wirelength, 0);
    assert!(area <= 900, "placer {area}, reference 900");

    let plan = layout_plan(&["a", "b", "c", "d"]);
    let symmetric = json!({
        "schema": "analog-pcell.problem/1", "dbu_nm": 1, "layout_plan": "plan.json",
        "blocks": [block("a", 10, 10), block("b", 10, 10), block("c", 20, 10), block("d", 10, 30)],
        "symmetry_axes": [{"id": "ax", "axis": "vertical", "pairs": [{"a": "a", "b": "b"}]}],
    });
    let reference = grid_optimum(&symmetric, &plan, 10, 7);
    let (_, area, _, _) = placed(&solve(&symmetric, &plan, 5, 20_000));
    assert_eq!(reference, 900);
    assert!(area <= reference, "placer {area}, reference {reference}");

    let plan = layout_plan(&["a", "b", "c", "d", "e"]);
    let five = json!({
        "schema": "analog-pcell.problem/1", "dbu_nm": 1, "layout_plan": "plan.json",
        "blocks": [block("a", 30, 10), block("b", 20, 20), block("c", 20, 10), block("d", 10, 20), block("e", 10, 10)],
        "min_spacing": 10,
    });
    let reference = grid_optimum(&five, &plan, 10, 8);
    let (_, area, _, _) = placed(&solve(&five, &plan, 7, 20_000));
    assert!(area <= reference, "placer {area}, reference {reference}");

    let plan = layout_plan(&["a", "b", "c", "d", "e", "f"]);
    let two_pairs = json!({
        "schema": "analog-pcell.problem/1", "dbu_nm": 1, "layout_plan": "plan.json",
        "blocks": [block("a", 10, 10), block("b", 10, 10), block("c", 10, 10), block("d", 10, 10), block("e", 10, 10), block("f", 10, 10)],
        "symmetry_axes": [{"id": "ax", "axis": "vertical",
                           "pairs": [{"a": "a", "b": "b"}, {"a": "c", "b": "d"}]}],
    });
    let reference = grid_optimum(&two_pairs, &plan, 10, 3);
    assert_eq!(reference, 600);
    let (_, area, _, dead_space) = placed(&solve(&two_pairs, &plan, 11, 20_000));
    assert!(area <= reference, "placer {area}, reference {reference}");
    assert_eq!(dead_space, area - 600);
}

#[test]
fn the_report_bytes_are_pinned_and_repeatable() {
    let case = fixtures().join("place").join("problem.json");
    let case = case.to_str().unwrap();
    let first = place_command(case, &["--seed", "7", "--moves", "20000"]);
    let second = place_command(case, &["--seed", "7", "--moves", "20000"]);
    assert_eq!(first.status.code(), Some(0), "{first:?}");
    assert_eq!(first.stdout, second.stdout);
    assert_eq!(
        String::from_utf8(first.stdout).unwrap(),
        read("place/report.json")
    );

    let other = place_command(case, &["--seed", "8", "--moves", "20000"]);
    assert_eq!(other.status.code(), Some(0));
}

#[test]
fn a_keep_out_that_leaves_no_room_is_infeasible_and_a_spent_budget_is_exhausted() {
    let plan = layout_plan(&["a", "b"]);
    let blocked = json!({
        "schema": "analog-pcell.problem/1", "dbu_nm": 1, "layout_plan": "plan.json",
        "blocks": [block("a", 15, 6), block("b", 8, 6)],
        "outline": {"x0": 0, "y0": 0, "x1": 30, "y1": 20},
        "keep_outs": [{"id": "strap", "rect": {"x0": 10, "y0": 0, "x1": 20, "y1": 20}}],
    });
    let report = solve(&blocked, &plan, 1, 5000);
    assert_eq!(report.moves_used, 0);
    assert!(
        matches!(report.outcome, Outcome::Infeasible { cause: Cause::NoLegalPosition { ref block } } if block == "a")
    );

    let open = json!({
        "schema": "analog-pcell.problem/1", "dbu_nm": 1, "layout_plan": "plan.json",
        "blocks": [block("a", 100, 50), block("b", 100, 50), block("c", 10, 10)],
        "min_spacing": 20,
        "proximity_groups": [{"id": "near", "blocks": ["a", "c"], "max_gap": 25}],
    });
    let plan = layout_plan(&["a", "b", "c"]);
    let report = solve(&open, &plan, 1, 0);
    assert_eq!(
        report.outcome,
        Outcome::Exhausted {
            broken: vec![Kind::Proximity]
        }
    );
    assert_eq!(report.moves_used, 0);
    // The same problem is feasible: it only took more moves than that.
    let (_, _, _, _) = placed(&solve(&open, &plan, 1, 5000));
}

#[test]
fn the_wirelength_matches_a_hand_calculation() {
    let plan = layout_plan(&["a", "b"]);
    let mut a = block("a", 20, 10);
    let mut b = block("b", 20, 10);
    a["pins"] = json!([{"name": "p", "x": 10, "y": 5}]);
    b["pins"] = json!([{"name": "p", "x": 10, "y": 5}, {"name": "q", "x": 0, "y": 0}]);
    let row = json!({
        "schema": "analog-pcell.problem/1", "dbu_nm": 1, "layout_plan": "plan.json",
        "blocks": [a.clone(), b.clone()], "min_spacing": 5,
        "outline": {"x0": 0, "y0": 0, "x1": 45, "y1": 10},
        "nets": [{"name": "n", "pins": [{"block": "a", "pin": "p"}, {"block": "b", "pin": "p"}, {"block": "b", "pin": "q"}]}],
    });
    // The outline admits only the row: a is at 0..20, b at 25..45, both 0..10.
    // The pins are at (10, 5), (35, 5) and (25, 0): the bounding box is 25 by 5,
    // so the half-perimeter is 30.
    let report = solve(&row, &plan, 2, 2000);
    let (placement, area, wirelength, dead_space) = placed(&report);
    assert_eq!(origin(placement, "a"), (0, 0));
    assert_eq!(origin(placement, "b"), (25, 0));
    assert_eq!((area, dead_space, wirelength), (450, 50, 30));

    // The same pair about a vertical axis: a at 0..20 and b at 20..40, mirrored,
    // so b's pin p is at x = 40 - 5 = 35. The net spans 30 and rises 0.
    a["pins"] = json!([{"name": "p", "x": 5, "y": 5}]);
    b["pins"] = json!([{"name": "p", "x": 5, "y": 5}]);
    let pair = json!({
        "schema": "analog-pcell.problem/1", "dbu_nm": 1, "layout_plan": "plan.json",
        "blocks": [a, b],
        "symmetry_axes": [{"id": "ax", "axis": "vertical", "pairs": [{"a": "a", "b": "b"}]}],
        "nets": [{"name": "n", "pins": [{"block": "a", "pin": "p"}, {"block": "b", "pin": "p"}]}],
    });
    let report = solve(&pair, &plan, 2, 2000);
    let (placement, _, wirelength, _) = placed(&report);
    assert_eq!(origin(placement, "a"), (0, 0));
    assert_eq!(origin(placement, "b"), (40, 0));
    assert_eq!(placement.axes[0].twice_position, 40);
    assert_eq!(wirelength, 30);
}

#[test]
fn a_horizontal_axis_mirrors_a_pair_top_to_bottom() {
    let plan = layout_plan(&["a", "b", "s"]);
    let problem = json!({
        "schema": "analog-pcell.problem/1", "dbu_nm": 1, "layout_plan": "plan.json",
        "blocks": [{"id": "a", "bbox": {"x0": 0, "y0": 0, "x1": 40, "y1": 12}},
                   {"id": "b", "bbox": {"x0": 0, "y0": 0, "x1": 40, "y1": 12}},
                   {"id": "s", "bbox": {"x0": 0, "y0": 0, "x1": 30, "y1": 7}}],
        "min_spacing": 4,
        "symmetry_axes": [{"id": "ax", "axis": "horizontal", "pairs": [{"a": "a", "b": "b"}], "self_symmetric": ["s"]}],
    });
    let report = solve(&problem, &plan, 4, 3000);
    let (placement, _, _, _) = placed(&report);
    let facing = |id: &str| {
        placement
            .blocks
            .iter()
            .find(|b| b.id == id)
            .unwrap()
            .orientation
    };
    assert_eq!(
        (facing("a"), facing("b")),
        (Orientation::None, Orientation::MirrorY)
    );
    let (_, a) = origin(placement, "a");
    let (_, b) = origin(placement, "b");
    let (_, s) = origin(placement, "s");
    assert_eq!(placement.axes[0].twice_position, a + b);
    assert_eq!(placement.axes[0].twice_position, 2 * s + 7);
    assert_eq!(placement.axes[0].twice_position % 2, 1);
}

#[test]
fn a_block_on_two_axes_is_unsupported_and_bad_nets_are_errors() {
    let plan = layout_plan(&["a", "b", "c"]);
    let problem = json!({
        "schema": "analog-pcell.problem/1", "dbu_nm": 1, "layout_plan": "plan.json",
        "blocks": [block("a", 10, 6), block("b", 10, 6), block("c", 10, 6)],
        "symmetry_axes": [{"id": "ax", "axis": "vertical", "pairs": [{"a": "a", "b": "b"}]},
                          {"id": "ay", "axis": "horizontal", "pairs": [{"a": "a", "b": "c"}]}],
    });
    let report = solve(&problem, &plan, 1, 1000);
    assert_eq!(report.outcome.status(), Status::Unsupported);
    let plan = layout_plan(&["a", "b"]);
    assert!(
        matches!(report.outcome, Outcome::Unsupported { cause: Cause::TwoAxes { ref block, ref axes } } if block == "a" && axes.as_slice() == ["ax", "ay"])
    );

    let mut problem = json!({
        "schema": "analog-pcell.problem/1", "dbu_nm": 1, "layout_plan": "plan.json",
        "blocks": [{"id": "a", "bbox": {"x0": 0, "y0": 0, "x1": 10, "y1": 6}, "pins": [{"name": "g", "x": 1, "y": 1}]},
                   {"id": "b", "bbox": {"x0": 0, "y0": 0, "x1": 10, "y1": 6}, "pins": [{"name": "g", "x": 1, "y": 1}]}],
        "outline": {"x0": 0, "y0": 0, "x1": 100, "y1": 100},
        "nets": [{"name": "n", "pins": [{"block": "a", "pin": "g"}, {"block": "b", "pin": "g"}]}],
    });
    placed(&solve(&problem, &plan, 1, 1000));
    let error = |problem: &Json| {
        let show = |e: InputError| e.to_string();
        let typed = Problem::from_json(&problem.to_string())
            .map_err(show)
            .unwrap();
        let plan = LayoutPlan::from_json(&plan.to_string())
            .map_err(show)
            .unwrap();
        place(&typed, &plan, &Options { seed: 0, moves: 10 })
            .map_err(show)
            .unwrap_err()
    };
    problem["nets"][0]["pins"][1]["pin"] = json!("nope");
    assert_eq!(
        error(&problem),
        "problem: nets[0].pins[1].pin: block \"b\" has no pin \"nope\""
    );
    problem["nets"][0]["pins"][1]["pin"] = json!("g");
    problem["nets"] = json!([{"name": "n", "pins": [{"block": "a", "pin": "g"}, {"block": "b", "pin": "g"}]},
                               {"name": "m", "pins": [{"block": "a", "pin": "g"}, {"block": "b", "pin": "g"}]}]);
    assert_eq!(
        error(&problem),
        "problem: nets[1].pins[0]: pin \"g\" of block \"a\" is already on a net"
    );
    problem["nets"] = json!([{"name": "n", "pins": [{"block": "a", "pin": "g"}]}]);
    assert_eq!(
        error(&problem),
        "problem: nets[0].pins: needs at least two pins"
    );
    problem["nets"] = json!([]);
    problem["outline"]["x1"] = json!(0);
    assert!(error(&problem).starts_with("problem: outline: needs x0 < x1"));
}

#[test]
fn the_command_exits_by_outcome() {
    let case = fixtures().join("place").join("problem.json");
    let case = case.to_str().unwrap();
    assert_eq!(place_command(case, &[]).status.code(), Some(0));
    let report: Json = serde_json::from_slice(&place_command(case, &[]).stdout).unwrap();
    assert_eq!(report["schema"], PLACE_SCHEMA);
    assert_eq!(report["moves"], 10_000);
    assert_eq!(report["seed"], 0);
    assert_eq!(report["outcome"]["status"], "placed");
    assert_eq!(report["outcome"]["check"]["satisfied"], true);

    let blocked = fixtures().join("place").join("infeasible.json");
    let blocked = blocked.to_str().unwrap();
    let output = place_command(blocked, &[]);
    assert_eq!(output.status.code(), Some(1));
    let report: Json = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["outcome"]["status"], "infeasible");
    assert_eq!(report["moves_used"], 0);

    let far = fixtures().join("place").join("exhausted.json");
    let far = far.to_str().unwrap();
    let output = place_command(far, &["--moves", "0"]);
    assert_eq!(output.status.code(), Some(1));
    let report: Json = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["outcome"]["status"], "exhausted");
    assert_eq!(report["outcome"]["broken"], json!(["proximity"]));
    assert_eq!(report["moves_used"], 0);
    assert_eq!(
        place_command(far, &["--moves", "5000"]).status.code(),
        Some(0)
    );

    assert_eq!(
        place_command(case, &["--moves", "-1"]).status.code(),
        Some(2)
    );
    assert_eq!(place_command(case, &["--seed"]).status.code(), Some(2));
    assert_eq!(
        place_command(case, &["--seed", "1", "--seed", "2"])
            .status
            .code(),
        Some(2)
    );
    assert_eq!(place_command("absent.json", &[]).status.code(), Some(2));
    assert_eq!(run(&["place"]).status.code(), Some(2));
    assert_eq!(run(&["compact"]).status.code(), Some(2));
}

#[test]
fn the_same_problem_seed_and_budget_give_the_same_report() {
    let problem = json_of("place/problem.json");
    let plan = json_of("plan.json");
    assert_eq!(
        solve(&problem, &plan, 9, 3000),
        solve(&problem, &plan, 9, 3000)
    );
}

fn problem_of(blocks: Vec<Json>, extra: Json) -> (Json, Json) {
    let ids: Vec<&str> = blocks.iter().map(|b| b["id"].as_str().unwrap()).collect();
    let plan = layout_plan(&ids);
    let mut problem = json!({
        "schema": "analog-pcell.problem/1", "dbu_nm": 1, "layout_plan": "plan.json",
        "blocks": blocks, "min_spacing": 5,
    });
    for (key, value) in extra.as_object().unwrap() {
        problem[key.as_str()] = value.clone();
    }
    (problem, plan)
}

#[test]
fn an_empty_floorplan_uses_no_moves_and_passes_the_checker() {
    let (problem, plan) = problem_of(vec![], json!({}));
    let report = solve(&problem, &plan, 0, 1);
    let (placement, area, wirelength, dead_space) = placed(&report);
    assert_eq!(report.moves_used, 0);
    assert!(placement.blocks.is_empty());
    assert_eq!((area, wirelength, dead_space), (0, 0, 0));
    assert!(judge(&problem, &plan, placement).satisfied);
}

#[test]
fn unused_spacing_neither_rejects_a_square_nor_hides_a_keep_out_proof() {
    let side = 1_000_000_000;
    let (mut problem, plan) = problem_of(
        vec![block("a", side, side)],
        json!({"min_spacing": 1 << 30, "outline": {"x0": 0, "y0": 0, "x1": side, "y1": side}}),
    );
    let report = solve(&problem, &plan, 0, 1);
    let (placement, area, _, dead_space) = placed(&report);
    assert_eq!((area, dead_space), (side * side, 0));
    assert!(judge(&problem, &plan, placement).satisfied);

    problem["keep_outs"] = json!([{"id": "whole", "rect": problem["outline"]}]);
    let report = solve(&problem, &plan, 0, 1);
    assert_eq!(report.moves_used, 0);
    assert_eq!(
        report.outcome,
        Outcome::Infeasible {
            cause: Cause::NoLegalPosition { block: "a".into() }
        }
    );
}

#[test]
fn exhausted_includes_kinds_beyond_the_detail_limit() {
    let ids: Vec<_> = (0..16).map(|i| format!("b{i}")).collect();
    let (problem, plan) = problem_of(
        ids.iter().map(|id| block(id, 1, 1)).collect(),
        json!({
            "min_spacing": 0,
            "proximity_groups": [{"id": "near", "blocks": ids, "max_gap": 0}],
            "alignments": [{"id": "left", "edge": "left", "blocks": ["b0", "b15"]}]
        }),
    );
    assert_eq!(
        solve(&problem, &plan, 0, 0).outcome,
        Outcome::Exhausted {
            broken: vec![Kind::Proximity, Kind::Alignment]
        }
    );
}

#[test]
fn a_pair_with_odd_spacing_fits_about_a_half_unit_axis() {
    for (axis, width, height) in [("vertical", 3, 1), ("horizontal", 1, 3)] {
        let (problem, plan) = problem_of(
            vec![block("a", 1, 1), block("b", 1, 1)],
            json!({
                "min_spacing": 1,
                "outline": {"x0": 0, "y0": 0, "x1": width, "y1": height},
                "symmetry_axes": [{"id": "ax", "axis": axis, "pairs": [{"a": "a", "b": "b"}]}]
            }),
        );
        let report = solve(&problem, &plan, 0, 0);
        let (placement, area, _, dead_space) = placed(&report);
        assert_eq!(placement.axes[0].twice_position, 3);
        assert_eq!((area, dead_space), (3, 1));
        assert!(judge(&problem, &plan, placement).satisfied);
    }
}

#[test]
fn pairs_with_different_spacing_parities_share_the_narrowest_axis() {
    let (problem, plan) = problem_of(
        ["a", "b", "c", "d"].map(|id| block(id, 1, 1)).to_vec(),
        json!({
            "min_spacing": 0,
            "spacings": [{"a": "a", "b": "b", "min": 1}],
            "outline": {"x0": 0, "y0": 0, "x1": 3, "y1": 2},
            "symmetry_axes": [{"id": "ax", "axis": "vertical",
                               "pairs": [{"a": "a", "b": "b"}, {"a": "c", "b": "d"}]}]
        }),
    );
    // The initial sequence puts the pairs side by side. Stacking them
    // makes the wider pair determine the common axis.
    let report = solve(&problem, &plan, 0, 2000);
    let (placement, area, _, _) = placed(&report);
    assert_eq!(placement.axes[0].twice_position, 3);
    assert_eq!(area, 6);
    assert!(judge(&problem, &plan, placement).satisfied);
}

#[test]
fn an_axis_without_pairs_is_placed() {
    for selfs in [vec!["a"], vec!["a", "b"]] {
        for axis in ["vertical", "horizontal"] {
            let (problem, plan) = problem_of(
                vec![block("a", 40, 20), block("b", 30, 30), block("c", 20, 10)],
                json!({"symmetry_axes": [{"id": "ax", "axis": axis, "self_symmetric": selfs}]}),
            );
            for seed in [0, 1, 2, 3] {
                let report = solve(&problem, &plan, seed, 2000);
                let (placement, ..) = placed(&report);
                assert!(judge(&problem, &plan, placement).satisfied);
            }
        }
    }
}

#[test]
fn a_row_wider_than_one_side_of_the_range_is_translated_into_it() {
    let wide = 1_000_000_000;
    let (problem, plan) = problem_of(
        vec![
            block("a", wide, 10),
            block("b", wide, 10),
            block("c", wide, 10),
        ],
        json!({"alignments": [{"id": "al", "edge": "bottom", "blocks": ["a", "b", "c"]}]}),
    );
    let report = solve(&problem, &plan, 0, 200);
    let (placement, ..) = placed(&report);
    assert!(judge(&problem, &plan, placement).satisfied);
}

#[test]
fn blocks_too_large_for_the_coordinate_range_are_unsupported() {
    let too_large = Outcome::Unsupported {
        cause: Cause::CoordinateRange,
    };
    let huge = |id: &str| {
        let m = 1i64 << 30;
        json!({"id": id, "bbox": {"x0": -m, "y0": -m, "x1": m, "y1": m}})
    };
    // Both origins fit at the endpoints of the coordinate range. The row
    // has area 2^63, just beyond the report limit.
    let (mut problem, plan) = problem_of(vec![huge("a"), huge("b")], json!({"min_spacing": 0}));
    assert_eq!(solve(&problem, &plan, 0, 0).outcome, too_large);
    for block in problem["blocks"].as_array_mut().unwrap() {
        block["bbox"]["y1"] = json!((1i64 << 30) - 1);
    }
    let report = solve(&problem, &plan, 0, 0);
    let (placement, area, _, dead_space) = placed(&report);
    assert_eq!((area, dead_space), (i64::MAX - (1i64 << 32) + 1, 0));
    assert!(judge(&problem, &plan, placement).satisfied);

    // Both the packed area and the sum of block areas exceed i64.
    let (problem, plan) = problem_of(vec![huge("a"), huge("b"), huge("c")], json!({}));
    let report = solve(&problem, &plan, 0, 50);
    assert_eq!(report.outcome, too_large);

    // The area fits, but the only candidate measured is a row too long.
    let long = |id: &str| block(id, 1_000_000_000, 10);
    let (problem, plan) = problem_of(vec![long("a"), long("b"), long("c"), long("d")], json!({}));
    assert_eq!(solve(&problem, &plan, 0, 0).outcome, too_large);
}

#[test]
fn an_unknown_flag_is_a_usage_error() {
    let case = fixtures().join("symmetry/problem.json");
    let out = place_command(case.to_str().unwrap(), &["--move", "500"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty());
}

#[test]
fn a_penalty_too_heavy_to_weigh_still_improves() {
    let side = 1_000_000_000;
    let mut blocks = ["a", "b", "c", "d"].map(|id| block(id, side, side));
    blocks[0]["pins"] = ["p", "q", "r", "s"]
        .map(|name| json!({"name": name, "x": 0, "y": 0}))
        .into_iter()
        .collect();
    let (mut problem, plan) = problem_of(
        blocks.to_vec(),
        json!({"min_spacing": 0, "outline": {"x0": -side, "y0": -side, "x1": side, "y1": side}}),
    );
    // Both nets have no length wherever `a` goes: they only raise the weight.
    let pin = |name: &str| json!({"block": "a", "pin": name});
    for nets in [
        json!([]),
        json!([{"name": "m", "pins": [pin("p"), pin("q")]},
               {"name": "n", "pins": [pin("r"), pin("s")]}]),
    ] {
        problem["nets"] = nets;
        let report = solve(&problem, &plan, 3, 16);
        let (placement, area, wirelength, dead_space) = placed(&report);
        assert_eq!((area, wirelength, dead_space), (4 * side * side, 0, 0));
        assert!(judge(&problem, &plan, placement).satisfied);
    }
}

// ---- Variants ----

type Pair = (i64, i64);

/// A block that selects among shapes, each `(variant_id, width, height)`,
/// drawn from `(0, 0)`.
fn varied(id: &str, shapes: &[(&str, i64, i64)]) -> Json {
    json!({"id": id, "variants": shapes.iter().map(|&(v, w, h)| json!({
        "variant_id": v, "bbox": {"x0": 0, "y0": 0, "x1": w, "y1": h}, "params": {"w": w, "h": h}
    })).collect::<Vec<_>>()})
}

/// What a `placed` outcome on a problem with variants reports.
#[derive(Debug, PartialEq, Eq)]
struct Metrics {
    area: i64,
    wirelength: i64,
    dead_space: i64,
    dead: Fraction,
    packed: Fraction,
}

/// The `placed` outcome of a report on a problem with variants.
fn varied_outcome(report: &PlaceReport) -> (&Placement, Metrics) {
    match &report.outcome {
        Outcome::Placed {
            placement,
            area,
            wirelength,
            dead_space,
            dead_space_fraction: Some(dead),
            packing_efficiency: Some(packed),
            check,
        } => {
            assert!(check.satisfied, "{check:?}");
            (
                placement,
                Metrics {
                    area: *area,
                    wirelength: *wirelength,
                    dead_space: *dead_space,
                    dead: *dead,
                    packed: *packed,
                },
            )
        }
        other => panic!("{other:?}"),
    }
}

/// `num / den` in lowest terms.
fn ratio(num: i64, den: i64) -> Fraction {
    let (mut a, mut b) = (num.unsigned_abs(), den.unsigned_abs());
    while b != 0 {
        (a, b) = (b, a % b);
    }
    let gcd = a.max(1) as i128;
    Fraction {
        numerator: num as i128 / gcd,
        denominator: den as i128 / gcd,
    }
}

fn block_of<'a>(problem: &'a Json, id: &str) -> &'a Json {
    problem["blocks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["id"] == id)
        .unwrap()
}

/// The shape a placed block takes, as the problem states it: its local
/// bounding box and named pins, or those of the variant it names.
fn selected(problem: &Json, at: &analog_pcell::PlacedBlock) -> (Rect, Vec<(String, Pair)>) {
    let block = block_of(problem, &at.id);
    let shape = match &at.variant_id {
        None => block,
        Some(id) => block["variants"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["variant_id"] == id.as_str())
            .unwrap_or_else(|| panic!("block \"{}\" has no variant \"{id}\"", at.id)),
    };
    let b = &shape["bbox"];
    let bbox = (
        b["x0"].as_i64().unwrap(),
        b["y0"].as_i64().unwrap(),
        b["x1"].as_i64().unwrap(),
        b["y1"].as_i64().unwrap(),
    );
    let pins = shape["pins"]
        .as_array()
        .map(|pins| {
            pins.iter()
                .map(|p| {
                    (
                        p["name"].as_str().unwrap().to_owned(),
                        (p["x"].as_i64().unwrap(), p["y"].as_i64().unwrap()),
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    (bbox, pins)
}

/// A local point, oriented about the origin, then moved with its block.
fn turned(point: Pair, at: &analog_pcell::PlacedBlock) -> Pair {
    let (x, y) = point;
    let (x, y) = match at.orientation {
        Orientation::None => (x, y),
        Orientation::MirrorX => (-x, y),
        Orientation::MirrorY => (x, -y),
        Orientation::Rotate180 => (-x, -y),
    };
    (x + at.x, y + at.y)
}

/// Every block names a variant exactly when it has variants, and one of its
/// own; every pair names one variant twice.
fn selections_are_consistent(problem: &Json, placement: &Placement) {
    let at = |id: &str| placement.blocks.iter().find(|b| b.id == id).unwrap();
    for axis in problem["symmetry_axes"].as_array().unwrap_or(&Vec::new()) {
        for pair in axis["pairs"].as_array().unwrap_or(&Vec::new()) {
            let (a, b) = (
                at(pair["a"].as_str().unwrap()),
                at(pair["b"].as_str().unwrap()),
            );
            assert_eq!(a.variant_id, b.variant_id, "{} and {}", a.id, b.id);
        }
    }
    for at in &placement.blocks {
        let variants = block_of(problem, &at.id)["variants"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        assert_eq!(at.variant_id.is_some(), !variants.is_empty(), "{}", at.id);
        if let Some(id) = &at.variant_id {
            assert!(
                variants.iter().any(|v| v["variant_id"] == id.as_str()),
                "\"{}\" is not a variant of \"{id}\"",
                at.id
            );
        }
    }
}

/// Recomputes the report's metrics from the selected geometry and compares:
/// the area from the bounding box of the placed selected boxes, the dead
/// space from their sum, the wirelength from the transformed selected pins
/// and the fractions as ratios of those.
fn audited(problem: &Json, plan: &Json, placement: &Placement, metrics: &Metrics) {
    let Metrics {
        area,
        wirelength,
        dead_space,
        dead,
        packed,
    } = metrics;
    let (area, wirelength, dead_space) = (*area, *wirelength, *dead_space);
    let verdict = judge(problem, plan, placement);
    assert!(verdict.satisfied, "{verdict:?}");
    selections_are_consistent(problem, placement);
    let mut bounds = (i64::MAX, i64::MAX, i64::MIN, i64::MIN);
    let mut total = 0i64;
    let mut pins: BTreeMap<(String, String), Pair> = BTreeMap::new();
    for at in &placement.blocks {
        let (bbox, shape_pins) = selected(problem, at);
        let (a, b) = (turned((bbox.0, bbox.1), at), turned((bbox.2, bbox.3), at));
        let r = (a.0.min(b.0), a.1.min(b.1), a.0.max(b.0), a.1.max(b.1));
        bounds = (
            bounds.0.min(r.0),
            bounds.1.min(r.1),
            bounds.2.max(r.2),
            bounds.3.max(r.3),
        );
        total += (r.2 - r.0) * (r.3 - r.1);
        for (name, point) in shape_pins {
            pins.insert((at.id.clone(), name), turned(point, at));
        }
    }
    assert_eq!(area, (bounds.2 - bounds.0) * (bounds.3 - bounds.1));
    assert_eq!(dead_space, area - total);
    assert_eq!(*dead, ratio(dead_space, area));
    assert_eq!(*packed, ratio(total, area));
    let hpwl: i64 = problem["nets"]
        .as_array()
        .map(|nets| {
            nets.iter()
                .map(|net| {
                    let points: Vec<Pair> = net["pins"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|p| {
                            pins[&(
                                p["block"].as_str().unwrap().to_owned(),
                                p["pin"].as_str().unwrap().to_owned(),
                            )]
                        })
                        .collect();
                    let xs: Vec<i64> = points.iter().map(|p| p.0).collect();
                    let ys: Vec<i64> = points.iter().map(|p| p.1).collect();
                    (xs.iter().max().unwrap() - xs.iter().min().unwrap())
                        + (ys.iter().max().unwrap() - ys.iter().min().unwrap())
                })
                .sum()
        })
        .unwrap_or(0);
    assert_eq!(wirelength, hpwl);
}

#[test]
fn a_variant_report_carries_its_selection_and_fractions() {
    let problem = json_of("place/variant/problem.json");
    let plan = json_of("plan.json");
    let report = solve(&problem, &plan, 7, 20000);
    assert_eq!(report.moves_used, 0);
    let (placement, metrics) = varied_outcome(&report);
    assert_eq!(
        selected_ids(&problem, placement),
        [
            ("left", Some("f2")),
            ("right", Some("f2")),
            ("tail", Some("m4"))
        ]
    );
    assert_eq!(
        metrics,
        Metrics {
            area: 240,
            wirelength: 0,
            dead_space: 0,
            dead: ratio(0, 240),
            packed: ratio(240, 240)
        }
    );
    audited(&problem, &plan, placement, &metrics);
}

/// The selected ids of the placement, by block id in problem order.
fn selected_ids<'a>(problem: &Json, placement: &'a Placement) -> Vec<(&'a str, Option<&'a str>)> {
    problem["blocks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| {
            let at = placement
                .blocks
                .iter()
                .find(|p| p.id == b["id"].as_str().unwrap())
                .unwrap();
            (at.id.as_str(), at.variant_id.as_deref())
        })
        .collect()
}
/// Sets the value at a JSON pointer, creating the objects on the way.
fn set(document: &mut Json, pointer: &str, value: Json) {
    let mut parts = pointer.trim_start_matches('/').split('/');
    let mut at = document;
    let mut last = parts.next().expect("a pointer");
    for part in parts {
        at = enter(at, last);
        last = part;
    }
    *enter(at, last) = value;
}

/// The value at `key` of an object or array, an empty object when missing.
fn enter<'a>(at: &'a mut Json, key: &str) -> &'a mut Json {
    match key.parse::<usize>() {
        Ok(index) => &mut at[index],
        Err(_) => at
            .as_object_mut()
            .unwrap()
            .entry(key.to_owned())
            .or_insert(json!({})),
    }
}

#[test]
fn variant_documents_report_their_errors_by_path() {
    let plan = layout_plan(&["a", "b", "c", "d"]);
    let shapes = [("x", 10, 8), ("y", 5, 16)];
    let base = json!({
        "schema": "analog-pcell.problem/1", "dbu_nm": 1, "layout_plan": "plan.json",
        "blocks": [varied("a", &shapes), block("b", 8, 10), varied("c", &shapes), block("d", 6, 6)],
        "symmetry_axes": [{"id": "ax", "axis": "vertical",
                           "pairs": [{"a": "a", "b": "c"}], "self_symmetric": ["b"]}],
    });
    let placed = json!({
        "schema": "analog-pcell.placement/1", "dbu_nm": 1,
        "blocks": [{"id": "a", "x": 0, "y": 0, "variant_id": "x"},
                   {"id": "b", "x": 6, "y": 18},
                   {"id": "c", "x": 20, "y": 0, "orientation": "mirror_x", "variant_id": "x"},
                   {"id": "d", "x": 30, "y": 0}],
        "axes": [{"id": "ax", "twice_position": 20}],
    });
    let typed = |problem: &Json| {
        let show = |e: InputError| e.to_string();
        Problem::from_json(&problem.to_string())
            .map_err(show)
            .unwrap()
    };
    let show = |e: InputError| e.to_string();
    let plan_of = |plan: &Json| {
        LayoutPlan::from_json(&plan.to_string())
            .map_err(show)
            .unwrap()
    };
    let judge_documents = |problem: &Json, placement: &Json| {
        let placement = Placement::from_json(&placement.to_string())
            .map_err(show)
            .unwrap();
        check(&typed(problem), &plan_of(&plan), &placement).map_err(show)
    };
    let place_error = |problem: &Json, plan: &Json| {
        place(
            &typed(problem),
            &plan_of(plan),
            &Options { seed: 0, moves: 10 },
        )
        .map_err(show)
        .unwrap_err()
    };
    assert!(judge_documents(&base, &placed).unwrap().satisfied);

    // (JSON pointer of the problem, its replacement, the error)
    let far = 1_i64 << 40;
    let problems = [
        ("/blocks/0/variants/0/bbox/x1", json!(0),
         "problem: blocks[0].variants[0].bbox: needs x0 < x1 and y0 < y1"),
        ("/blocks/0/variants/0/bbox/y1", json!(far),
         "problem: blocks[0].variants[0].bbox.y1: 1099511627776 is outside -1073741824..=1073741824"),
        ("/blocks/0/variants/0/pins", json!([{"name": "g", "x": 1, "y": far}]),
         "problem: blocks[0].variants[0].pins[0].y: 1099511627776 is outside -1073741824..=1073741824"),
        ("/blocks/0/variants/1/pins", json!([{"name": "g", "x": 1, "y": 1}, {"name": "g", "x": 2, "y": 2}]),
         "problem: blocks[0].variants[1].pins[1].name: duplicate \"g\""),
        ("/blocks/0/variants/0/variant_id", json!(""),
         "problem: blocks[0].variants[0].variant_id: must not be empty"),
        ("/blocks/0/variants/1/variant_id", json!("x"),
         "problem: blocks[0].variants[1].variant_id: duplicate \"x\""),
        ("/blocks/0/variants/0/params", json!(7),
         "problem: blocks[0].variants[0].params: must be an object"),
        ("/blocks/0/bbox", json!({"x0": 0, "y0": 0, "x1": 9, "y1": 9}),
         "problem: blocks[0].bbox: is not allowed with variants; each variant has its own"),
        ("/blocks/0/pins", json!([{"name": "g", "x": 0, "y": 0}]),
         "problem: blocks[0].pins: belong to the variants of a block that has them"),
        ("/blocks/3", json!({"id": "d"}),
         "problem: blocks[3]: needs bbox, or a nonempty variants"),
        ("/blocks/3", json!({"id": "d", "variants": []}),
         "problem: blocks[3]: needs bbox, or a nonempty variants"),
    ];
    for (pointer, replacement, expected) in problems {
        let mut problem = base.clone();
        set(&mut problem, pointer, replacement);
        assert_eq!(
            judge_documents(&problem, &placed).unwrap_err(),
            expected,
            "{pointer}"
        );
    }

    // A pair is both rigid or both of variants, with the same ids to share.
    let pair = |blocks: [Json; 2]| {
        json!({
            "schema": "analog-pcell.problem/1", "dbu_nm": 1, "layout_plan": "plan.json",
            "blocks": blocks,
            "symmetry_axes": [{"id": "ax", "axis": "vertical", "pairs": [{"a": "a", "b": "b"}]}],
        })
    };
    let plan = layout_plan(&["a", "b"]);
    let mixed = pair([varied("a", &shapes), block("b", 10, 8)]);
    assert_eq!(
        place_error(&mixed, &plan),
        "problem: symmetry_axes[0].pairs[0]: \"a\" and \"b\" are both rigid or both have variants"
    );
    let apart = pair([varied("a", &shapes), varied("b", &[("x", 10, 8)])]);
    assert_eq!(
        place_error(&apart, &plan),
        "problem: symmetry_axes[0].pairs[0].b: has no variant \"y\", which \"a\" offers"
    );
    let extra = pair([
        varied("a", &[("x", 10, 8)]),
        varied("b", &[("x", 10, 8), ("z", 10, 8)]),
    ]);
    assert_eq!(
        place_error(&extra, &plan),
        "problem: symmetry_axes[0].pairs[0].a: has no variant \"z\", which \"b\" offers"
    );

    // A net names a pin, so every variant of the block offers it.
    let plan = layout_plan(&["a", "b", "c", "d"]);
    let mut problem = base.clone();
    let net =
        json!([{"name": "n", "pins": [{"block": "a", "pin": "g"}, {"block": "c", "pin": "g"}]}]);
    problem["nets"] = net.clone();
    assert_eq!(
        place_error(&problem, &plan),
        "problem: nets[0].pins[0].pin: block \"a\" has no pin \"g\" in variant \"x\""
    );
    for block in [0, 2] {
        problem["blocks"][block]["variants"][0]["pins"] = json!([{"name": "g", "x": 1, "y": 1}]);
    }
    assert_eq!(
        place_error(&problem, &plan),
        "problem: nets[0].pins[0].pin: block \"a\" has no pin \"g\" in variant \"y\""
    );

    // (JSON pointer of the placement, its replacement, the error)
    let selections = [
        (
            "/blocks/0/variant_id",
            json!("nope"),
            "placement: blocks[0].variant_id: block \"a\" has no variant \"nope\"",
        ),
        (
            "/blocks/3/variant_id",
            json!("x"),
            "placement: blocks[3].variant_id: block \"d\" has no variants",
        ),
    ];
    for (pointer, replacement, expected) in selections {
        let mut placement = placed.clone();
        set(&mut placement, pointer, replacement);
        assert_eq!(
            judge_documents(&base, &placement).unwrap_err(),
            expected,
            "{pointer}"
        );
    }
    // An explicit null is not an omitted selection.
    let mut null = placed.clone();
    set(&mut null, "/blocks/0/variant_id", json!(null));
    let error = Placement::from_json(&null.to_string())
        .unwrap_err()
        .to_string();
    assert!(
        error.starts_with("placement: blocks[0].variant_id: invalid type: null, expected a string"),
        "{error}"
    );
    let mut silent = placed.clone();
    silent["blocks"][0]
        .as_object_mut()
        .unwrap()
        .remove("variant_id");
    assert_eq!(
        judge_documents(&base, &silent).unwrap_err(),
        "placement: blocks[0].variant_id: block \"a\" needs a variant_id"
    );
}

// ---- The exact search against an independent enumeration of its domain ----

#[derive(Clone)]
struct RefShape {
    bbox: Rect,
    pins: BTreeMap<String, Pair>,
    variant: Option<String>,
}

impl RefShape {
    fn size(&self) -> Pair {
        (self.bbox.2 - self.bbox.0, self.bbox.3 - self.bbox.1)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RefItem {
    Block(usize),
    Island(usize),
}

struct RefIsland {
    vertical: bool,
    pairs: Vec<(usize, usize)>,
    selfs: Vec<usize>,
}

/// The documented search domain, written from `docs/formats.md` and sharing
/// no code with the placer. Every variant choice with every sequence pair
/// is packed by the longest-chain rule, judged by the checker and ranked by
/// the documented objective; the first placement of the least objective wins.
struct Domain {
    problem: Problem,
    plan: LayoutPlan,
    document: Json,
    ids: Vec<String>,
    /// Each block's shapes; a pair's two lists run in parallel over the
    /// shapes both offer at one size.
    shapes: Vec<Vec<RefShape>>,
    islands: Vec<RefIsland>,
    items: Vec<RefItem>,
    min_spacing: i64,
    spacings: BTreeMap<(usize, usize), i64>,
    groups: Vec<Vec<usize>>,
    nets: Vec<Vec<(usize, String)>>,
    /// Weight of one unit of wirelength: the mean extent of every shape.
    wire_weight: i128,
    best: Option<(i128, Placement)>,
}

/// Every ordering of `0..n`, as a dictionary lists them.
fn orderings(n: usize) -> Vec<Vec<usize>> {
    fn extend(prefix: &[usize], left: &[usize], out: &mut Vec<Vec<usize>>) {
        if left.is_empty() {
            out.push(prefix.to_vec());
            return;
        }
        for (i, &first) in left.iter().enumerate() {
            let mut prefix = prefix.to_vec();
            prefix.push(first);
            let mut left = left.to_vec();
            left.remove(i);
            extend(&prefix, &left, out);
        }
    }
    let mut out = Vec::new();
    extend(&[], &(0..n).collect::<Vec<_>>(), &mut out);
    out
}

/// Counts the indices up through their lengths, the last one fastest; false
/// once they have all wrapped around.
fn advance(index: &mut [usize], lengths: &[usize]) -> bool {
    for (i, &len) in index.iter_mut().zip(lengths).rev() {
        if *i + 1 < len {
            *i += 1;
            return true;
        }
        *i = 0;
    }
    false
}

/// A local point, oriented about the origin.
fn spun(point: Pair, facing: Orientation) -> Pair {
    match facing {
        Orientation::None => point,
        Orientation::MirrorX => (-point.0, point.1),
        Orientation::MirrorY => (point.0, -point.1),
        Orientation::Rotate180 => (-point.0, -point.1),
    }
}

impl Domain {
    fn new(problem: &Json, plan: &Json) -> Self {
        let show = |e: InputError| e.to_string();
        let typed = Problem::from_json(&problem.to_string())
            .map_err(show)
            .unwrap();
        let typed_plan = LayoutPlan::from_json(&plan.to_string())
            .map_err(show)
            .unwrap();
        let blocks = problem["blocks"].as_array().unwrap();
        let ids: Vec<String> = blocks
            .iter()
            .map(|b| b["id"].as_str().unwrap().to_owned())
            .collect();
        let of = |id: &str| ids.iter().position(|i| i == id).unwrap();
        let coordinate = |shape: &Json, field: &str| shape["bbox"][field].as_i64().unwrap();
        let read = |shape: &Json| RefShape {
            bbox: (
                coordinate(shape, "x0"),
                coordinate(shape, "y0"),
                coordinate(shape, "x1"),
                coordinate(shape, "y1"),
            ),
            pins: shape["pins"]
                .as_array()
                .map(|pins| {
                    pins.iter()
                        .map(|p| {
                            (
                                p["name"].as_str().unwrap().to_owned(),
                                (p["x"].as_i64().unwrap(), p["y"].as_i64().unwrap()),
                            )
                        })
                        .collect()
                })
                .unwrap_or_default(),
            variant: shape["variant_id"].as_str().map(str::to_owned),
        };
        let has_variants = |b: usize| {
            blocks[b]["variants"]
                .as_array()
                .is_some_and(|v| !v.is_empty())
        };
        let mut shapes: Vec<Vec<RefShape>> = (0..ids.len())
            .map(|b| {
                if has_variants(b) {
                    blocks[b]["variants"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(read)
                        .collect()
                } else {
                    vec![read(&blocks[b])]
                }
            })
            .collect();
        let axes = problem["symmetry_axes"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let mut islands = Vec::new();
        let mut paired = vec![false; ids.len()];
        let mut groups: Vec<Vec<usize>> = Vec::new();
        for axis in &axes {
            let pairs: Vec<(usize, usize)> = axis["pairs"]
                .as_array()
                .map(|ps| {
                    ps.iter()
                        .map(|p| (of(p["a"].as_str().unwrap()), of(p["b"].as_str().unwrap())))
                        .collect()
                })
                .unwrap_or_default();
            let selfs: Vec<usize> = axis["self_symmetric"]
                .as_array()
                .map(|ss| ss.iter().map(|s| of(s.as_str().unwrap())).collect())
                .unwrap_or_default();
            for &(a, b) in &pairs {
                // Only a shape both offer at one size can mirror: keep those,
                // in the order of the first block's.
                let kept: Vec<(RefShape, RefShape)> = shapes[a]
                    .iter()
                    .filter_map(|mine| {
                        let yours = shapes[b].iter().find(|yours| {
                            yours.variant == mine.variant && yours.size() == mine.size()
                        })?;
                        Some((mine.clone(), yours.clone()))
                    })
                    .collect();
                let (mine, yours): (Vec<_>, Vec<_>) = kept.into_iter().unzip();
                shapes[a] = mine;
                shapes[b] = yours;
                if has_variants(a) {
                    groups.push(vec![a, b]);
                }
                paired[a] = true;
                paired[b] = true;
            }
            islands.push(RefIsland {
                vertical: axis["axis"] == "vertical",
                pairs,
                selfs,
            });
        }
        for (b, &paired) in paired.iter().enumerate() {
            if has_variants(b) && !paired {
                groups.push(vec![b]);
            }
        }
        let in_island = |b: usize| {
            islands.iter().any(|island| {
                island.selfs.contains(&b) || island.pairs.iter().any(|&(a, c)| a == b || c == b)
            })
        };
        let items: Vec<RefItem> = (0..ids.len())
            .filter(|&b| !in_island(b))
            .map(RefItem::Block)
            .chain((0..islands.len()).map(RefItem::Island))
            .collect();
        let min_spacing = problem["min_spacing"].as_i64().unwrap_or(0);
        let spacings = problem["spacings"]
            .as_array()
            .map(|ss| {
                ss.iter()
                    .map(|s| {
                        let a = of(s["a"].as_str().unwrap());
                        let b = of(s["b"].as_str().unwrap());
                        ((a.min(b), a.max(b)), s["min"].as_i64().unwrap())
                    })
                    .collect()
            })
            .unwrap_or_default();
        let nets = problem["nets"]
            .as_array()
            .map(|ns| {
                ns.iter()
                    .map(|net| {
                        net["pins"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .map(|p| {
                                (
                                    of(p["block"].as_str().unwrap()),
                                    p["pin"].as_str().unwrap().to_owned(),
                                )
                            })
                            .collect()
                    })
                    .collect()
            })
            .unwrap_or_default();
        let extents: i128 = shapes
            .iter()
            .flatten()
            .map(|s| (s.size().0 + s.size().1) as i128)
            .sum();
        let count: i128 = shapes.iter().map(|s| s.len() as i128).sum();
        Domain {
            problem: typed,
            plan: typed_plan,
            document: problem.clone(),
            ids,
            shapes,
            islands,
            items,
            min_spacing,
            spacings,
            groups,
            nets,
            wire_weight: (extents / (2 * count)).max(1),
            best: None,
        }
    }

    /// The least objective over the legal candidates, with the first
    /// placement that has it; none when no candidate is legal.
    fn search(mut self) -> Option<(i128, Placement)> {
        let lengths: Vec<usize> =
            [self.items.len(); 2]
                .into_iter()
                .chain(self.islands.iter().flat_map(|island| {
                    [island.pairs.len() + island.selfs.len(), island.pairs.len()]
                }))
                .collect();
        let tables: Vec<Vec<Vec<usize>>> = lengths.iter().map(|&n| orderings(n)).collect();
        let sizes: Vec<usize> = tables.iter().map(Vec::len).collect();
        let counts: Vec<usize> = self
            .groups
            .iter()
            .map(|g| self.shapes[g[0]].len())
            .collect();
        let mut choice = vec![0; counts.len()];
        loop {
            let mut index = vec![0; tables.len()];
            loop {
                let picked: Vec<&[usize]> = tables
                    .iter()
                    .zip(&index)
                    .map(|(table, &i)| table[i].as_slice())
                    .collect();
                let (placement, objective) = self.candidate(&choice, &picked);
                // Only a candidate that would win needs the checker's verdict.
                let wins = self.best.as_ref().is_none_or(|(o, _)| objective < *o);
                if wins
                    && check(&self.problem, &self.plan, &placement)
                        .unwrap()
                        .satisfied
                {
                    self.best = Some((objective, placement));
                }
                if !advance(&mut index, &sizes) {
                    break;
                }
            }
            if !advance(&mut choice, &counts) {
                break;
            }
        }
        self.best
    }

    /// Packs one candidate of the domain by the longest-chain rule and
    /// measures it: the placement, and `area + w * wirelength`.
    fn candidate(&self, choice: &[usize], picked: &[&[usize]]) -> (Placement, i128) {
        let n = self.ids.len();
        let mut selected = vec![0; n];
        for (group, &c) in self.groups.iter().zip(choice) {
            for &b in group {
                selected[b] = c;
            }
        }
        let shape = |b: usize| &self.shapes[b][selected[b]];
        let pair_gap = |a: usize, b: usize| {
            self.spacings
                .get(&(a.min(b), a.max(b)))
                .copied()
                .unwrap_or(self.min_spacing)
        };

        // The half of each island on one side of its axis, in doubled units
        // across the axis: the pair items come first, then the centred ones.
        let halves: Vec<(Vec<i64>, Vec<i64>, i64, i64)> = self
            .islands
            .iter()
            .enumerate()
            .map(|(k, island)| {
                let (across, rank) = (picked[2 + 2 * k], picked[3 + 2 * k]);
                let pairs = island.pairs.len();
                let count = pairs + island.selfs.len();
                let extent = |item: usize| {
                    let (w, h) = if item < pairs {
                        shape(island.pairs[item].0).size()
                    } else {
                        shape(island.selfs[item - pairs]).size()
                    };
                    match (island.vertical, item < pairs) {
                        (true, true) => (2 * w, h),
                        (true, false) => (w, h),
                        (false, true) => (2 * h, w),
                        (false, false) => (h, w),
                    }
                };
                let sizes: Vec<Pair> = (0..count).map(extent).collect();
                let members: Vec<usize> = island
                    .pairs
                    .iter()
                    .flat_map(|&(a, b)| [a, b])
                    .chain(island.selfs.iter().copied())
                    .collect();
                // Members that are not a pair keep the largest of their spacings.
                let mut outer = 0;
                for (i, &a) in members.iter().enumerate() {
                    for &b in &members[i + 1..] {
                        if !island.pairs.contains(&(a, b)) && !island.pairs.contains(&(b, a)) {
                            outer = outer.max(pair_gap(a, b));
                        }
                    }
                }
                let base: Vec<i64> = island
                    .pairs
                    .iter()
                    .map(|&(a, b)| {
                        pair_gap(a, b).max(if island.selfs.is_empty() {
                            outer
                        } else {
                            2 * outer
                        })
                    })
                    .chain(vec![0; island.selfs.len()])
                    .collect();
                // The second sequence: what follows a centred block in the
                // first comes before it, and the pair items in between keep
                // the order of their ranks.
                let mut second: Vec<usize> = Vec::new();
                let mut between: Vec<usize> = Vec::new();
                for &item in across.iter().rev() {
                    if item < pairs {
                        between.push(item);
                    } else {
                        between.sort_by_key(|&i| rank[i]);
                        second.append(&mut between);
                        second.push(item);
                    }
                }
                between.sort_by_key(|&i| rank[i]);
                second.append(&mut between);
                let row = |item: usize| second.iter().position(|&i| i == item).unwrap();
                // Items are pushed toward the axis: one that precedes
                // another in both sequences lies farther out than it.
                let mut near = base;
                let mut along = vec![0; count];
                for position in (0..count).rev() {
                    let i = across[position];
                    for &j in &across[position + 1..] {
                        if row(j) > row(i) {
                            near[i] = near[i].max(near[j] + sizes[j].0 + 2 * outer);
                        }
                    }
                }
                for position in 0..count {
                    let j = across[position];
                    for &i in &across[..position] {
                        if row(i) > row(j) {
                            along[j] = along[j].max(along[i] + sizes[i].1 + outer);
                        }
                    }
                }
                let mut width = (0..count).map(|i| near[i] + sizes[i].0).max().unwrap_or(0);
                let length = (0..count).map(|i| along[i] + sizes[i].1).max().unwrap_or(0);
                // A centred block fixes the parity of the axis position.
                let parity = island.selfs.first().map_or(width, |&s| {
                    let (w, h) = shape(s).size();
                    if island.vertical {
                        w
                    } else {
                        h
                    }
                }) % 2;
                for near_item in &mut near[..pairs] {
                    *near_item += (*near_item + parity) % 2;
                }
                width += (width + parity) % 2;
                (near, along, width, length)
            })
            .collect();

        // The floorplan of blocks and islands.
        let item_size = |item: RefItem| match item {
            RefItem::Block(b) => shape(b).size(),
            RefItem::Island(k) => {
                let (_, _, width, length) = halves[k];
                if self.islands[k].vertical {
                    (width, length)
                } else {
                    (length, width)
                }
            }
        };
        let item_gap = |i: RefItem, j: RefItem| {
            let members = |item: RefItem| -> Vec<usize> {
                match item {
                    RefItem::Block(b) => vec![b],
                    RefItem::Island(k) => {
                        let island = &self.islands[k];
                        island
                            .pairs
                            .iter()
                            .flat_map(|&(a, b)| [a, b])
                            .chain(island.selfs.iter().copied())
                            .collect()
                    }
                }
            };
            match (i, j) {
                (RefItem::Block(a), RefItem::Block(b)) => pair_gap(a, b),
                _ => members(i)
                    .into_iter()
                    .flat_map(|a| members(j).into_iter().map(move |b| (a, b)))
                    .map(|(a, b)| pair_gap(a, b))
                    .max()
                    .unwrap_or(0),
            }
        };
        let (first, second) = (picked[0], picked[1]);
        let column = |item: usize| second.iter().position(|&i| i == item).unwrap();
        let mut at = vec![(0i64, 0i64); self.items.len()];
        for (position, &j) in first.iter().enumerate() {
            let (mut left, mut below) = (0, 0);
            for &i in &first[..position] {
                let (w, h) = item_size(self.items[i]);
                if column(i) < column(j) {
                    left = left.max(at[i].0 + w + item_gap(self.items[i], self.items[j]));
                } else {
                    below = below.max(at[i].1 + h + item_gap(self.items[i], self.items[j]));
                }
            }
            at[j] = (left, below);
        }

        // Where every block goes.
        let mut origin = vec![(0i64, 0i64); n];
        let mut facing = vec![Orientation::None; n];
        let mut twice = vec![0i64; self.islands.len()];
        for (k, island) in self.islands.iter().enumerate() {
            let item = self
                .items
                .iter()
                .position(|item| *item == RefItem::Island(k))
                .unwrap();
            let (px, py) = at[item];
            let (near, along, width) = (&halves[k].0, &halves[k].1, halves[k].2);
            let t = if island.vertical { 2 * px } else { 2 * py } + width;
            twice[k] = t;
            for (i, &(a, b)) in island.pairs.iter().enumerate() {
                let (w, h) = shape(a).size();
                if island.vertical {
                    let x0 = (t - near[i] - 2 * w) / 2;
                    origin[a] = (x0 - shape(a).bbox.0, py + along[i] - shape(a).bbox.1);
                    origin[b] = (
                        t - (x0 + w) + shape(b).bbox.2,
                        py + along[i] - shape(b).bbox.1,
                    );
                    facing[b] = Orientation::MirrorX;
                } else {
                    let y0 = (t - near[i] - 2 * h) / 2;
                    origin[a] = (px + along[i] - shape(a).bbox.0, y0 - shape(a).bbox.1);
                    origin[b] = (
                        px + along[i] - shape(b).bbox.0,
                        t - (y0 + h) + shape(b).bbox.3,
                    );
                    facing[b] = Orientation::MirrorY;
                }
            }
            for (s, &b) in island.selfs.iter().enumerate() {
                let (w, h) = shape(b).size();
                let ahead = along[island.pairs.len() + s];
                if island.vertical {
                    let x0 = (t - w) / 2;
                    origin[b] = (x0 - shape(b).bbox.0, py + ahead - shape(b).bbox.1);
                } else {
                    let y0 = (t - h) / 2;
                    origin[b] = (px + ahead - shape(b).bbox.0, y0 - shape(b).bbox.1);
                }
            }
        }
        for (item, &place) in self.items.iter().zip(&at) {
            if let &RefItem::Block(b) = item {
                origin[b] = (place.0 - shape(b).bbox.0, place.1 - shape(b).bbox.1);
            }
        }

        let rect = |b: usize| {
            let (x0, y0) = spun((shape(b).bbox.0, shape(b).bbox.1), facing[b]);
            let (x1, y1) = spun((shape(b).bbox.2, shape(b).bbox.3), facing[b]);
            let (dx, dy) = origin[b];
            (
                x0.min(x1) + dx,
                y0.min(y1) + dy,
                x0.max(x1) + dx,
                y0.max(y1) + dy,
            )
        };
        let bounds = (0..n)
            .map(rect)
            .fold((i64::MAX, i64::MAX, i64::MIN, i64::MIN), |b, r| {
                (b.0.min(r.0), b.1.min(r.1), b.2.max(r.2), b.3.max(r.3))
            });
        // The lower-left corner of everything goes to the outline's, or to
        // the origin.
        let (dx, dy) = match self.document["outline"].as_object() {
            Some(outline) => (
                outline["x0"].as_i64().unwrap() - bounds.0,
                outline["y0"].as_i64().unwrap() - bounds.1,
            ),
            None => (-bounds.0, -bounds.1),
        };
        let placement = Placement {
            schema: analog_pcell::PLACEMENT_SCHEMA.to_owned(),
            dbu_nm: self.document["dbu_nm"].as_i64().unwrap(),
            blocks: (0..n)
                .map(|b| analog_pcell::PlacedBlock {
                    id: self.ids[b].clone(),
                    x: origin[b].0 + dx,
                    y: origin[b].1 + dy,
                    orientation: facing[b],
                    variant_id: shape(b).variant.clone(),
                })
                .collect(),
            axes: self
                .islands
                .iter()
                .enumerate()
                .map(|(k, island)| analog_pcell::AxisPosition {
                    id: self.document["symmetry_axes"][k]["id"]
                        .as_str()
                        .unwrap()
                        .to_owned(),
                    twice_position: twice[k] + if island.vertical { 2 * dx } else { 2 * dy },
                })
                .collect(),
        };
        let area = (bounds.2 - bounds.0) * (bounds.3 - bounds.1);
        let hpwl: i128 = self
            .nets
            .iter()
            .map(|net| {
                let points: Vec<Pair> = net
                    .iter()
                    .map(|&(b, ref name)| {
                        let (x, y) = spun(shape(b).pins[name], facing[b]);
                        (x + origin[b].0 + dx, y + origin[b].1 + dy)
                    })
                    .collect();
                let span = |pick: fn(Pair) -> i64| -> i64 {
                    let values: Vec<i64> = points.iter().map(|&p| pick(p)).collect();
                    values.iter().max().unwrap() - values.iter().min().unwrap()
                };
                i128::from(span(|p| p.0) + span(|p| p.1))
            })
            .sum();
        (placement, i128::from(area) + self.wire_weight * hpwl)
    }
}

/// The placer's exact result is the enumeration's: the same placement, as
/// the first candidate of the least objective, or no legal candidate on
/// either side.
fn matches_enumeration(name: &str, problem: &Json, plan: &Json) {
    let report = solve(problem, plan, 7, 20_000);
    let reference = Domain::new(problem, plan).search();
    match (&report.outcome, reference) {
        (Outcome::Placed { placement, .. }, Some((_, expected))) => {
            assert_eq!(report.moves_used, 0, "{name}: moves");
            assert_eq!(placement, &expected, "{name}: placement");
        }
        (Outcome::Exhausted { .. }, None) => {}
        (got, expected) => panic!("{name}: {got:?} against {expected:?}"),
    }
}

/// The block with these pins on every shape it may take.
fn pinned(mut block: Json, pins: Json) -> Json {
    match block.get_mut("variants").and_then(Json::as_array_mut) {
        Some(variants) => variants.iter_mut().for_each(|v| v["pins"] = pins.clone()),
        None => block["pins"] = pins,
    }
    block
}

#[test]
fn the_exact_search_matches_an_independent_enumeration_of_its_domain() {
    // Three blocks of two shapes each.
    let (problem, plan) = problem_of(
        vec![
            varied("a", &[("square", 10, 10), ("long", 20, 5)]),
            varied("b", &[("tall", 5, 20), ("square", 10, 10)]),
            varied("c", &[("flat", 16, 4), ("box", 8, 8)]),
        ],
        json!({}),
    );
    matches_enumeration("three blocks", &problem, &plan);
    let report = solve(&problem, &plan, 7, 20_000);
    let (placement, metrics) = varied_outcome(&report);
    audited(&problem, &plan, placement, &metrics);

    // A matched pair whose members list their shapes in different orders,
    // two centred blocks that share only an odd extent, two more blocks of
    // shapes and a rigid one, joined by two nets.
    let plan = layout_plan(&["p", "q", "s", "w", "r", "t", "u"]);
    let gate = json!([{"name": "g", "x": 1, "y": 1}]);
    let drain = json!([{"name": "d", "x": 0, "y": 0}]);
    let problem = json!({
        "schema": "analog-pcell.problem/1", "dbu_nm": 1, "layout_plan": "plan.json",
        "blocks": [
            pinned(varied("p", &[("tall", 6, 12), ("wide", 12, 6)]), gate.clone()),
            pinned(varied("q", &[("wide", 12, 6), ("tall", 6, 12)]), gate.clone()),
            varied("s", &[("even", 8, 6), ("odd", 9, 6)]),
            varied("w", &[("odd", 5, 7)]),
            pinned(varied("r", &[("sq", 5, 5), ("flat", 9, 3)]), drain.clone()),
            pinned(varied("t", &[("bar", 3, 9), ("sq", 5, 5)]), drain.clone()),
            pinned(block("u", 12, 7), json!([{"name": "g", "x": 0, "y": 3}, {"name": "d", "x": 12, "y": 3}])),
        ],
        "min_spacing": 3,
        "spacings": [{"a": "p", "b": "q", "min": 4}],
        "symmetry_axes": [{"id": "ax", "axis": "vertical",
                           "pairs": [{"a": "p", "b": "q"}], "self_symmetric": ["s", "w"]}],
        "nets": [{"name": "gate", "pins": [{"block": "u", "pin": "g"}, {"block": "p", "pin": "g"}]},
                 {"name": "drain", "pins": [{"block": "r", "pin": "d"}, {"block": "u", "pin": "d"}, {"block": "t", "pin": "d"}]}],
    });
    matches_enumeration("a pair, two centred blocks and nets", &problem, &plan);
    let report = solve(&problem, &plan, 7, 20_000);
    let (placement, metrics) = varied_outcome(&report);
    audited(&problem, &plan, placement, &metrics);
    // The axis can only be exact for both centred blocks on a half unit.
    assert_eq!(
        selected_ids(&problem, placement),
        [
            ("p", Some("tall")),
            ("q", Some("tall")),
            ("s", Some("odd")),
            ("w", Some("odd")),
            ("r", Some("sq")),
            ("t", Some("sq")),
            ("u", None),
        ]
    );
    assert_eq!(placement.axes[0].twice_position % 2, 1);

    // Five blocks, of two to four shapes; then four blocks of two to four
    // shapes that must also clear a keep-out inside an outline.
    let (five, plan) = problem_of(
        vec![
            varied(
                "a",
                &[("v0", 10, 10), ("v1", 6, 12), ("v2", 12, 6), ("v3", 8, 9)],
            ),
            varied("b", &[("tall", 5, 14), ("flat", 14, 5)]),
            block("c", 7, 7),
            block("d", 10, 10),
            block("e", 6, 8),
        ],
        json!({"min_spacing": 2}),
    );
    matches_enumeration("five blocks", &five, &plan);
    let report = solve(&five, &plan, 7, 20_000);
    let (placement, metrics) = varied_outcome(&report);
    audited(&five, &plan, placement, &metrics);

    let shapes: Vec<(&str, i64, i64)> = vec![("a", 9, 6), ("b", 5, 11), ("c", 11, 5), ("d", 7, 7)];
    let (outlined, plan) = problem_of(
        vec![
            varied("a", &shapes),
            varied("b", &shapes),
            varied("c", &shapes[..2]),
            varied("d", &shapes[2..]),
        ],
        json!({
            "outline": {"x0": 0, "y0": 0, "x1": 34, "y1": 30},
            "keep_outs": [{"id": "pad", "rect": {"x0": 14, "y0": 0, "x1": 20, "y1": 6}}],
        }),
    );
    matches_enumeration("four blocks in an outline", &outlined, &plan);
    let report = solve(&outlined, &plan, 7, 20_000);
    let (placement, metrics) = varied_outcome(&report);
    audited(&outlined, &plan, placement, &metrics);
}

#[test]
fn the_first_shapes_may_be_unpackable_while_others_fit() {
    // `big` and `wide`, the first shapes, cannot lie with the rigid block in
    // the outline; `small` and `tiny` can.
    let (problem, plan) = problem_of(
        vec![
            varied("a", &[("big", 10, 10), ("small", 4, 4)]),
            block("b", 6, 6),
            varied("c", &[("wide", 12, 8), ("tiny", 2, 2)]),
        ],
        json!({"min_spacing": 0, "outline": {"x0": 0, "y0": 0, "x1": 12, "y1": 12}}),
    );
    matches_enumeration("unpackable first shapes", &problem, &plan);
    let report = solve(&problem, &plan, 7, 20_000);
    let (placement, metrics) = varied_outcome(&report);
    assert_eq!(
        selected_ids(&problem, placement),
        [("a", Some("small")), ("b", None), ("c", Some("tiny"))]
    );
    assert_eq!(metrics.area, 60);
    audited(&problem, &plan, placement, &metrics);

    // A budget cannot help what no candidate satisfies: the enumeration
    // finds no legal candidate either, and the outcome is the exhausted one.
    let (problem, plan) = problem_of(
        vec![varied("a", &[("square", 10, 10)]), block("b", 5, 5)],
        json!({"outline": {"x0": 0, "y0": 0, "x1": 10, "y1": 10}}),
    );
    assert!(Domain::new(&problem, &plan).search().is_none());
    let report = solve(&problem, &plan, 7, 20_000);
    assert_eq!(report.moves_used, 0);
    assert_eq!(
        report.outcome,
        Outcome::Exhausted {
            broken: vec![Kind::Outline]
        }
    );
}

/// The OTA-style baseline of the issue: a mirrored pair and a centred tail on
/// one axis, as rigid 10 x 8 and 8 x 10 boxes.
fn rigid_ota() -> (Json, Json) {
    problem_of(
        vec![
            block("left", 10, 8),
            block("right", 10, 8),
            block("tail", 8, 10),
        ],
        json!({
            "min_spacing": 0,
            "symmetry_axes": [{"id": "diff", "axis": "vertical",
                               "pairs": [{"a": "left", "b": "right"}], "self_symmetric": ["tail"]}],
        }),
    )
}

#[test]
fn a_flat_tail_and_a_short_pair_beat_the_rigid_baseline() {
    // The report is pinned, and repeats: the exact search makes no moves.
    let case = fixtures().join("place/variant/problem.json");
    let first = place_command(case.to_str().unwrap(), &["--seed", "7", "--moves", "20000"]);
    let again = place_command(case.to_str().unwrap(), &["--seed", "0", "--moves", "0"]);
    assert_eq!(first.status.code(), Some(0), "{first:?}");
    assert_eq!(first.stdout, read("place/variant/report.json").as_bytes());
    let report: Json = serde_json::from_slice(&first.stdout).unwrap();
    let budgetless: Json = serde_json::from_slice(&again.stdout).unwrap();
    assert_eq!(report["moves_used"], 0);
    assert_eq!(
        report["outcome"]["placement"],
        budgetless["outcome"]["placement"]
    );

    let (problem, plan) = (json_of("place/variant/problem.json"), json_of("plan.json"));
    let report = solve(&problem, &plan, 7, 20_000);
    let (placement, metrics) = varied_outcome(&report);
    audited(&problem, &plan, placement, &metrics);
    matches_enumeration("the pair and the tail", &problem, &plan);
    assert_eq!(metrics.area, 240);
    assert_eq!((metrics.dead.numerator, metrics.dead.denominator), (0, 1));
    assert_eq!(
        (metrics.packed.numerator, metrics.packed.denominator),
        (1, 1)
    );

    // The same blocks as rigid boxes, enumerated under the same packing
    // rules. Both boxes are centred on the axis, so they can only be
    // stacked, which takes at least 20 x 18: the placer and the enumeration
    // agree on 360. Even the weaker bound of the issue, 280, is clear of the
    // variant placement.
    let (rigid, rigid_plan) = rigid_ota();
    let (objective, _) = Domain::new(&rigid, &rigid_plan).search().expect("legal");
    assert_eq!(objective, 360);
    let (_, rigid_area, _, rigid_dead_space) = placed(&solve(&rigid, &rigid_plan, 7, 20_000));
    assert_eq!((rigid_area, rigid_dead_space), (360, 120));
    assert!(
        metrics.area < 280 && 280 <= objective,
        "{} against {objective}",
        metrics.area
    );
}

#[test]
fn the_proofs_over_variants_do_not_search() {
    let plan = layout_plan(&["a", "b"]);
    let pair = |a: &[(&str, i64, i64)], b: &[(&str, i64, i64)]| {
        json!({
            "schema": "analog-pcell.problem/1", "dbu_nm": 1, "layout_plan": "plan.json",
            "blocks": [varied("a", a), varied("b", b)],
            "symmetry_axes": [{"id": "ax", "axis": "vertical", "pairs": [{"a": "a", "b": "b"}]}],
        })
    };
    let size = Cause::PairSize {
        axis: "ax".into(),
        a: "a".into(),
        b: "b".into(),
    };
    let report = solve(&pair(&[("x", 10, 8)], &[("x", 10, 9)]), &plan, 1, 5000);
    assert_eq!(report.moves_used, 0);
    assert_eq!(
        report.outcome,
        Outcome::Infeasible {
            cause: size.clone()
        }
    );
    // One shape of the pair has another size; the one they share is used.
    let report = solve(
        &pair(&[("x", 10, 9), ("y", 10, 8)], &[("x", 10, 8), ("y", 10, 8)]),
        &plan,
        1,
        5000,
    );
    let (placement, ..) = varied_outcome(&report);
    assert_eq!(
        selected_ids(
            &pair(&[("x", 10, 9), ("y", 10, 8)], &[("x", 10, 8), ("y", 10, 8)]),
            placement
        ),
        [("a", Some("y")), ("b", Some("y"))]
    );

    let plan = layout_plan(&["s", "w"]);
    let centred = |s: &[(&str, i64, i64)], w: &[(&str, i64, i64)]| {
        json!({
            "schema": "analog-pcell.problem/1", "dbu_nm": 1, "layout_plan": "plan.json",
            "blocks": [varied("s", s), varied("w", w)],
            "symmetry_axes": [{"id": "ax", "axis": "vertical", "self_symmetric": ["s", "w"]}],
        })
    };
    let apart = centred(&[("even", 8, 6)], &[("odd", 5, 7)]);
    let report = solve(&apart, &plan, 1, 5000);
    assert_eq!(report.moves_used, 0);
    assert_eq!(
        report.outcome,
        Outcome::Infeasible {
            cause: Cause::Parity { axis: "ax".into() }
        }
    );
    // Only the odd shape of `s` goes with `w`, so both take an odd one.
    let alike = centred(&[("even", 8, 6), ("odd", 9, 6)], &[("odd", 5, 7)]);
    let report = solve(&alike, &plan, 1, 5000);
    let (placement, ..) = varied_outcome(&report);
    assert_eq!(
        selected_ids(&alike, placement),
        [("s", Some("odd")), ("w", Some("odd"))]
    );
    assert_eq!(placement.axes[0].twice_position % 2, 1);

    let (problem, plan) = problem_of(
        vec![
            varied("a", &[("wide", 20, 5), ("tall", 5, 20)]),
            block("b", 2, 2),
        ],
        json!({"outline": {"x0": 0, "y0": 0, "x1": 12, "y1": 12}}),
    );
    let report = solve(&problem, &plan, 1, 5000);
    assert_eq!(report.moves_used, 0);
    assert_eq!(
        report.outcome,
        Outcome::Infeasible {
            cause: Cause::NoLegalPosition { block: "a".into() }
        }
    );
}

#[test]
fn a_large_variant_domain_is_annealed_and_its_report_is_pinned() {
    let case = fixtures().join("place/variant/seeded.json");
    let first = place_command(case.to_str().unwrap(), &["--seed", "7", "--moves", "20000"]);
    let second = place_command(case.to_str().unwrap(), &["--seed", "7", "--moves", "20000"]);
    assert_eq!(first.status.code(), Some(0), "{first:?}");
    assert_eq!(first.stdout, second.stdout);
    assert_eq!(
        String::from_utf8(first.stdout).unwrap(),
        read("place/variant/seeded-report.json")
    );

    let problem = json_of("place/variant/seeded.json");
    let plan = json_of("plan-seeded.json");
    for seed in [0, 1, 2, 7] {
        let report = solve(&problem, &plan, seed, 20_000);
        // Seven items exceed the exact domain, so the moves were spent.
        assert!(report.moves_used > 0, "{seed}");
        assert!(report.moves_used <= 20_000);
        let (placement, metrics) = varied_outcome(&report);
        // The outline admits only the flat pair and the quad tail, which are
        // not the first shapes: the seeded search changed them.
        assert_eq!(
            selected_ids(&problem, placement),
            [
                ("left", Some("flat")),
                ("right", Some("flat")),
                ("tail", Some("quad")),
                ("a", None),
                ("b", None),
                ("c", None),
                ("d", None),
                ("e", None)
            ],
            "{seed}"
        );
        audited(&problem, &plan, placement, &metrics);
    }
}

/// The ring fixture: a guard ring around a mirrored pair and a tail, with a
/// capacitor outside it. The ring is 300 × 200, its walls 10 and its
/// clearance 5, so its cavity is 10 inside its outer rectangle and its
/// members are held 15 inside it.
fn ring_case() -> (Json, Json) {
    (json_of("ring/problem.json"), json_of("ring/plan.json"))
}

fn facing(placement: &Placement, id: &str) -> &'static str {
    let orientation = placement
        .blocks
        .iter()
        .find(|b| b.id == id)
        .unwrap()
        .orientation;
    match orientation {
        Orientation::None => "none",
        Orientation::MirrorX => "mirror_x",
        Orientation::MirrorY => "mirror_y",
        Orientation::Rotate180 => "rotate_180",
    }
}

/// The placed bounding box of a block: its own, or that of the variant it selects.
fn rect_of(problem: &Json, placement: &Placement, id: &str) -> Rect {
    let block = block_of(problem, id);
    let selected = placement.blocks.iter().find(|b| b.id == id).unwrap();
    let bbox = match selected.variant_id.as_deref() {
        None => block["bbox"].clone(),
        Some(variant) => block["variants"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["variant_id"] == variant)
            .unwrap()["bbox"]
            .clone(),
    };
    let (x0, y0, x1, y1) = oriented(&bbox, facing(placement, id));
    let (x, y) = origin(placement, id);
    (x0 + x, y0 + y, x1 + x, y1 + y)
}

fn within(inner: Rect, outer: Rect) -> bool {
    inner.0 >= outer.0 && inner.1 >= outer.1 && inner.2 <= outer.2 && inner.3 <= outer.3
}

fn gap_between(a: Rect, b: Rect) -> i64 {
    let (dx, dy) = ((b.0 - a.2).max(a.0 - b.2), (b.1 - a.3).max(a.1 - b.3));
    dx.max(dy).max(0)
}

/// The frame the placement gives the ring: its outer rectangle, its cavity
/// and the rectangle its members must lie inside.
fn frame(placement: &Placement) -> (Rect, Rect, Rect) {
    let (x, y) = origin(placement, "guard");
    assert_eq!(facing(placement, "guard"), "none");
    let outer = (x, y, x + 300, y + 200);
    let cavity = (x + 10, y + 10, x + 290, y + 190);
    (outer, cavity, (x + 15, y + 15, x + 285, y + 185))
}

const FRAME_AREA: i64 = 300 * 200 - 280 * 180;
const MEMBERS_AREA: i64 = 100 * 50 * 2 + 80 * 40;
const CAP_AREA: i64 = 60 * 60;

/// The frame holds every member with the clearance, the foreign block stays
/// outside it, and the axis lies in the cavity.
fn audited_ring(problem: &Json, placement: &Placement, axis: Option<(i64, i64)>) {
    let (outer, _, inner) = frame(placement);
    for id in ["left", "right", "tail"] {
        assert!(within(rect_of(problem, placement, id), inner), "{id}");
    }
    let cap = rect_of(problem, placement, "cap");
    let separated = cap.2 <= outer.0 || cap.0 >= outer.2 || cap.3 <= outer.1 || cap.1 >= outer.3;
    assert!(
        separated && gap_between(cap, outer) >= 5,
        "{cap:?} {outer:?}"
    );
    if let Some((low, high)) = axis {
        let twice = placement.axes[0].twice_position;
        assert!(low <= twice && twice <= high, "{twice}");
    }
}

#[test]
fn a_ring_is_placed_around_a_pair_with_its_axis_inside() {
    let (problem, plan) = ring_case();
    for seed in 0..4 {
        let report = solve(&problem, &plan, seed, 5000);
        let (placement, area, wirelength, dead_space) = placed(&report);
        assert!(judge(&problem, &plan, placement).satisfied);
        let (_, cavity, _) = frame(placement);
        audited_ring(&problem, placement, Some((2 * cavity.0, 2 * cavity.2)));
        // The capacitor beside the ring: 365 × 200. The walls count as the
        // ring's material and the cavity does not, so nothing is counted twice.
        assert_eq!((area, wirelength), (73_000, 0));
        assert_eq!(dead_space, area - FRAME_AREA - MEMBERS_AREA - CAP_AREA);
        // The same seed gives the same placement.
        assert_eq!(
            *placement,
            placed(&solve(&problem, &plan, seed, 5000)).0.clone()
        );
    }

    // Top to bottom: the pair mirrors about a horizontal axis in the cavity.
    let mut problem = problem;
    problem["symmetry_axes"][0]["axis"] = json!("horizontal");
    for seed in 0..4 {
        let report = solve(&problem, &plan, seed, 5000);
        let (placement, area, _, dead_space) = placed(&report);
        assert_eq!(facing(placement, "right"), "mirror_y");
        assert!(judge(&problem, &plan, placement).satisfied);
        let (_, cavity, _) = frame(placement);
        audited_ring(&problem, placement, Some((2 * cavity.1, 2 * cavity.3)));
        assert_eq!(
            (area, dead_space),
            (73_000, 73_000 - FRAME_AREA - MEMBERS_AREA - CAP_AREA)
        );
    }
}

#[test]
fn a_ring_is_placed_around_an_enclosed_group_and_a_foreign_block() {
    let (mut problem, plan) = ring_case();
    // No axis: three ordinary groups in the ring, one block outside it.
    problem["symmetry_axes"] = json!([]);
    for seed in 0..4 {
        let report = solve(&problem, &plan, seed, 5000);
        let (placement, area, _, dead_space) = placed(&report);
        audited_ring(&problem, placement, None);
        assert!(placement.axes.is_empty());
        assert!(judge(&problem, &plan, placement).satisfied);
        assert_eq!(area - dead_space, FRAME_AREA + MEMBERS_AREA + 60 * 60);
    }
    // A spacing the foreign block keeps from a member reaches past the walls:
    // the ring's gap to it grows by the walls and the clearance.
    problem["spacings"] = json!([{"a": "cap", "b": "left", "min": 40}]);
    for seed in 0..4 {
        let report = solve(&problem, &plan, seed, 5000);
        let (placement, _, _, _) = placed(&report);
        assert!(judge(&problem, &plan, placement).satisfied);
        audited_ring(&problem, placement, None);
        assert!(
            gap_between(
                rect_of(&problem, placement, "cap"),
                rect_of(&problem, placement, "left")
            ) >= 40
        );
    }
    // A ring with a self-symmetric member: the axis is inside the cavity.
    problem["spacings"] = json!([]);
    problem["symmetry_axes"] = json!([{
        "id": "ay", "axis": "horizontal",
        "pairs": [{"a": "left", "b": "right"}], "self_symmetric": ["tail"]
    }]);
    for seed in 0..4 {
        let report = solve(&problem, &plan, seed, 5000);
        let (placement, _, _, _) = placed(&report);
        assert!(judge(&problem, &plan, placement).satisfied, "{seed}");
        let (_, cavity, _) = frame(placement);
        audited_ring(&problem, placement, Some((2 * cavity.1, 2 * cavity.3)));
    }
}

#[test]
fn a_ring_in_a_tight_outline_is_placed_and_a_ring_outside_one_is_proved() {
    let (mut problem, plan) = ring_case();
    // The outline holds the ring and the capacitor side by side, and nothing more.
    problem["outline"] = json!({"x0": 0, "y0": 0, "x1": 365, "y1": 200});
    for seed in 0..4 {
        let report = solve(&problem, &plan, seed, 20_000);
        let (placement, area, _, _) = placed(&report);
        assert_eq!(area, 73_000);
        assert!(judge(&problem, &plan, placement).satisfied);
    }
    // One unit short: the capacitor has no room, which the search cannot prove.
    problem["outline"]["x1"] = json!(364);
    for seed in 0..4 {
        let report = solve(&problem, &plan, seed, 20_000);
        assert_eq!(
            report.outcome,
            Outcome::Exhausted {
                broken: vec![Kind::Outline]
            }
        );
    }
    // A ring no orientation of which fits the outline is proved infeasible without searching.
    problem["outline"]["x1"] = json!(299);
    for seed in 0..4 {
        let report = solve(&problem, &plan, seed, 20_000);
        assert_eq!(
            report.outcome,
            Outcome::Infeasible {
                cause: Cause::NoLegalPosition {
                    block: "guard".to_owned()
                }
            }
        );
        assert_eq!(report.moves_used, 0);
    }
    // So is a member no shape of which fits into the ring's inner rectangle.
    let (mut problem, plan) = ring_case();
    problem["blocks"][3] = json!({"id": "tail", "bbox": {"x0": 0, "y0": 0, "x1": 300, "y1": 200}});
    for seed in 0..4 {
        let report = solve(&problem, &plan, seed, 20_000);
        assert_eq!(
            report.outcome,
            Outcome::Infeasible {
                cause: Cause::NoLegalPosition {
                    block: "tail".to_owned()
                }
            }
        );
        assert_eq!(report.moves_used, 0);
    }
    // A variant member is judged by every shape it offers: the small one fits.
    problem["blocks"][3] = json!({"id": "tail", "variants": [
        {"variant_id": "huge", "bbox": {"x0": 0, "y0": 0, "x1": 300, "y1": 200}},
        {"variant_id": "small", "bbox": {"x0": 0, "y0": 0, "x1": 80, "y1": 40}}
    ]});
    let report = solve(&problem, &plan, 1, 20_000);
    assert_eq!(
        report.moves_used, 0,
        "a variant problem is searched exactly"
    );
    let placement = match &report.outcome {
        Outcome::Placed { placement, .. } => placement,
        other => panic!("{other:?}"),
    };
    assert_eq!(
        placement
            .blocks
            .iter()
            .find(|b| b.id == "tail")
            .unwrap()
            .variant_id
            .as_deref(),
        Some("small")
    );
    audited_ring(&problem, placement, Some((0, i64::MAX)));
}

#[test]
fn a_ring_keeps_its_walls_clear_of_keep_outs() {
    let (mut problem, mut plan) = ring_case();
    // A keep-out above the ring: the ring goes below it, walls touching nothing.
    problem["outline"] = json!({"x0": 0, "y0": 0, "x1": 500, "y1": 260});
    problem["keep_outs"] = json!([{"id": "k", "rect": {"x0": 0, "y0": 200, "x1": 300, "y1": 260}}]);
    for seed in 0..4 {
        let report = solve(&problem, &plan, seed, 20_000);
        let (placement, _, _, _) = placed(&report);
        assert!(judge(&problem, &plan, placement).satisfied);
        audited_ring(&problem, placement, Some((0, i64::MAX)));
        let (outer, _, _) = frame(placement);
        assert!(outer.3 <= 200, "{outer:?}");
    }
    // A keep-out across the only wall the ring could draw is proved infeasible.
    problem["outline"] = json!({"x0": 0, "y0": 0, "x1": 300, "y1": 200});
    problem["keep_outs"] = json!([{"id": "k", "rect": {"x0": 0, "y0": 50, "x1": 20, "y1": 60}}]);
    assert_eq!(
        solve(&problem, &plan, 0, 20_000).outcome,
        Outcome::Infeasible {
            cause: Cause::NoLegalPosition {
                block: "guard".to_owned()
            }
        }
    );
    // A keep-out inside the cavity touches no wall: the ring itself has a
    // legal position, so nothing is proved, and what is returned is checked.
    problem["keep_outs"] =
        json!([{"id": "k", "rect": {"x0": 100, "y0": 100, "x1": 120, "y1": 120}}]);
    problem["blocks"].as_array_mut().unwrap().pop();
    plan["device_groups"].as_array_mut().unwrap().pop();
    for seed in 0..4 {
        let report = solve(&problem, &plan, seed, 20_000);
        match &report.outcome {
            Outcome::Placed { placement, .. } => {
                assert!(judge(&problem, &plan, placement).satisfied, "{seed}");
            }
            Outcome::Exhausted { .. } => {}
            other => panic!("{seed}: {other:?}"),
        }
    }
}

/// The least bounding-box area over a coarse grid of legal placements,
/// judged by the checker alone: every member's lower-left corner on the
/// grid inside the ring's inner rectangle, and the foreign block's on a
/// grid around the ring.
fn ring_grid_optimum(problem: &Json, plan: &Json) -> i64 {
    let (typed_problem, typed_plan) = typed(problem, plan);
    let size = 10;
    let mut best: Option<i64> = None;
    let xs = [3, 8, 13, 18, 23];
    let ys = [3, 8, 13];
    let mut members: Vec<(i64, i64, i64, i64)> = Vec::new();
    for &ax in &xs {
        for &ay in &ys {
            for &bx in &xs {
                for &by in &ys {
                    let (a, b) = (
                        (ax, ay, ax + size, ay + size),
                        (bx, by, bx + size, by + size),
                    );
                    if a.2 <= b.0 || b.2 <= a.0 || a.3 <= b.1 || b.3 <= a.1 {
                        members.push((ax, ay, bx, by));
                    }
                }
            }
        }
    }
    for &(ax, ay, bx, by) in &members {
        // The grid, and the positions one unit off each side of the ring,
        // which is as near as a foreign block may come.
        for cx in (-50..=50).step_by(10).chain([-11, 41]) {
            for cy in (-50..=50).step_by(10).chain([-11, 31]) {
                let placement = json!({
                    "schema": "analog-pcell.placement/1", "dbu_nm": 1,
                    "blocks": [
                        {"id": "guard", "x": 0, "y": 0},
                        {"id": "a", "x": ax, "y": ay},
                        {"id": "b", "x": bx, "y": by},
                        {"id": "c", "x": cx, "y": cy}
                    ]
                });
                let placement = Placement::from_json(&placement.to_string()).unwrap();
                if !check(&typed_problem, &typed_plan, &placement)
                    .unwrap()
                    .satisfied
                {
                    continue;
                }
                let (x0, y0, x1, y1) = (0, 0, 40, 30);
                let bounds = (x0.min(cx), y0.min(cy), x1.max(cx + size), y1.max(cy + size));
                let area = (bounds.2 - bounds.0) * (bounds.3 - bounds.1);
                best = Some(best.map_or(area, |b: i64| b.min(area)));
            }
        }
    }
    best.expect("some legal placement")
}

#[test]
fn a_ring_area_is_no_worse_than_exhaustive_enumeration() {
    // A 40 × 30 ring with walls of 2 and a clearance of 1 around two 10 × 10
    // blocks, with a third outside: no nets, so the placer minimises the area.
    let plan = json!({"device_groups": [
        {"id": "guard", "encloses": ["a", "b"]}, {"id": "a"}, {"id": "b"}, {"id": "c"}
    ]});
    let problem = json!({
        "schema": "analog-pcell.problem/1", "dbu_nm": 1, "layout_plan": "plan.json",
        "blocks": [
            {"id": "guard", "bbox": {"x0": 0, "y0": 0, "x1": 40, "y1": 30}, "ring": {"wall": 2, "clearance": 1}},
            block("a", 10, 10), block("b", 10, 10), block("c", 10, 10)
        ]
    });
    let reference = ring_grid_optimum(&problem, &plan);
    assert_eq!(
        reference, 1530,
        "the foreign block beside the ring, one unit off"
    );
    for seed in 0..4 {
        let report = solve(&problem, &plan, seed, 20_000);
        let (placement, area, wirelength, dead_space) = placed(&report);
        assert_eq!(wirelength, 0);
        assert!(area <= reference, "placer {area}, reference {reference}");
        assert!(judge(&problem, &plan, placement).satisfied);
        assert_eq!(area, 1530);
        // The walls are 40 × 30 less the 36 × 26 cavity.
        assert_eq!(area - dead_space, (1200 - 936) + 300);
        let guard = rect_of(&problem, placement, "guard");
        for id in ["a", "b"] {
            let r = rect_of(&problem, placement, id);
            assert!(
                r.0 >= guard.0 + 3
                    && r.1 >= guard.1 + 3
                    && r.2 <= guard.2 - 3
                    && r.3 <= guard.3 - 3,
                "{id}"
            );
        }
    }
}

#[test]
fn every_ring_placement_passes_the_checker() {
    let (problem, plan) = ring_case();
    let mut cases: Vec<(String, Json, Json)> = vec![
        ("vertical pair".to_owned(), problem.clone(), plan.clone()),
        ("ring fixture".to_owned(), problem.clone(), plan.clone()),
    ];
    let mut horizontal = problem.clone();
    horizontal["symmetry_axes"][0]["axis"] = json!("horizontal");
    cases.push(("horizontal pair".to_owned(), horizontal, plan.clone()));
    let mut spaced = problem.clone();
    spaced["min_spacing"] = json!(20);
    spaced["spacings"] = json!([{"a": "cap", "b": "guard", "min": 60}]);
    cases.push(("wide spacing".to_owned(), spaced, plan.clone()));
    let mut outlined = problem.clone();
    outlined["outline"] = json!({"x0": -1000, "y0": -1000, "x1": 1000, "y1": 1000});
    cases.push(("outlined".to_owned(), outlined, plan.clone()));
    let mut varied = problem.clone();
    varied["blocks"][3] = json!({"id": "tail", "variants": [
        {"variant_id": "wide", "bbox": {"x0": 0, "y0": 0, "x1": 120, "y1": 20}},
        {"variant_id": "tall", "bbox": {"x0": 0, "y0": 0, "x1": 40, "y1": 90}}
    ]});
    cases.push(("variant member".to_owned(), varied, plan.clone()));
    for (case, problem, plan) in &cases {
        for seed in 0..4 {
            let report = solve(problem, plan, seed, 5000);
            assert_eq!(report.outcome.status(), Status::Placed, "{case} {seed}");
            let placement = match &report.outcome {
                Outcome::Placed {
                    placement, check, ..
                } => {
                    assert!(check.satisfied);
                    placement
                }
                other => panic!("{other:?}"),
            };
            assert!(judge(problem, plan, placement).satisfied, "{case} {seed}");
            audited_ring(problem, placement, None);
            if case == "variant member" {
                assert_eq!(report.moves_used, 0);
                selections_are_consistent(problem, placement);
            }
        }
    }
}

#[test]
fn a_ring_stopped_by_its_far_wall_is_not_proved_infeasible() {
    // The only legal positions start at x = 1, where the cavity's right edge,
    // not the ring's left one, meets the keep-out.
    let plan = json!({"device_groups": [{"id": "guard", "encloses": ["a"]}, {"id": "a"}]});
    let problem = json!({
        "schema": "analog-pcell.problem/1", "dbu_nm": 1, "layout_plan": "plan.json",
        "blocks": [
            {"id": "guard", "bbox": {"x0": 0, "y0": 0, "x1": 10, "y1": 10},
             "ring": {"wall": 2, "clearance": 0}},
            block("a", 1, 1)
        ],
        "outline": {"x0": 0, "y0": 0, "x1": 14, "y1": 10},
        "keep_outs": [{"id": "k", "rect": {"x0": 7, "y0": 4, "x1": 9, "y1": 5}}]
    });
    let witness = json!({
        "schema": "analog-pcell.placement/1", "dbu_nm": 1,
        "blocks": [{"id": "guard", "x": 1, "y": 0}, {"id": "a", "x": 3, "y": 2}]
    });
    let witness = Placement::from_json(&witness.to_string()).unwrap();
    assert!(judge(&problem, &plan, &witness).satisfied);
    for seed in 0..4 {
        let report = solve(&problem, &plan, seed, 20_000);
        let (placement, _, _, _) = placed(&report);
        assert!(judge(&problem, &plan, placement).satisfied);
    }
}

#[test]
fn a_placed_foreign_block_never_touches_a_ring() {
    // No spacing at all: the placer still keeps one unit from the ring.
    let (mut problem, plan) = ring_case();
    problem["min_spacing"] = json!(0);
    problem["spacings"] = json!([]);
    for seed in 0..4 {
        let report = solve(&problem, &plan, seed, 5000);
        let (placement, area, _, _) = placed(&report);
        assert!(judge(&problem, &plan, placement).satisfied);
        let (outer, _, _) = frame(placement);
        assert_eq!(gap_between(rect_of(&problem, placement, "cap"), outer), 1);
        assert_eq!(area, 361 * 200);
    }
}
