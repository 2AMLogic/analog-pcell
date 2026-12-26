//! The placer against the fixtures, an exhaustive reference and a committed report.

use std::path::PathBuf;
use std::process::{Command, Output};

use analog_pcell::{
    check, place, Cause, InputError, Kind, LayoutPlan, Options, Orientation, Outcome, PlaceReport,
    Placement, Problem, Status, PLACE_SCHEMA,
};
use serde_json::{json, Value as Json};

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
            check,
        } => {
            assert!(check.satisfied, "{check:?}");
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
