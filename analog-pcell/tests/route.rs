//! The router against the fixtures, hand calculations and the route checker.

use std::path::PathBuf;
use std::process::{Command, Output};

use analog_pcell::{
    check_routes, route, Asymmetry, Defect, InputError, LayoutPlan, NetReport, PairReport, Point,
    Problem, Route, RouteCause, RouteCheckReport, RouteOutcome, RouteReport, RouteStatus, Routes,
    Segment, MAX_SEGMENTS, MAX_VIAS, ROUTES_SCHEMA, ROUTE_CHECK_SCHEMA, ROUTE_SCHEMA,
};
use serde_json::{json, Value as Json};

const PLACED: &str = "placement.json";

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/route")
}

fn read(path: &str) -> String {
    std::fs::read_to_string(fixtures().join(path)).unwrap()
}

fn json_of(path: &str) -> Json {
    serde_json::from_str(&read(path)).unwrap()
}

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_analog-pcell"))
        .args(args)
        .output()
        .unwrap()
}

fn route_command(case: &str, placement: &str, extra: &[&str]) -> Output {
    let mut args = vec!["route", "--problem", case, "--placement", placement];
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

fn typed_placement(placement: &Json) -> analog_pcell::Placement {
    analog_pcell::Placement::from_json(&placement.to_string())
        .map_err(|e| e.to_string())
        .unwrap()
}

fn solve_with(problem: &Json, plan: &Json, placement: &Json) -> RouteReport {
    let (problem, plan) = typed(problem, plan);
    route(&problem, &plan, &typed_placement(placement))
        .map_err(|e| e.to_string())
        .unwrap()
}

fn judge_with(
    problem: &Json,
    plan: &Json,
    placement: &Json,
    routes: &Json,
) -> Result<RouteCheckReport, String> {
    let (problem, plan) = typed(problem, plan);
    let routes = Routes::from_json(&routes.to_string()).map_err(|e| e.to_string())?;
    check_routes(&problem, &plan, &typed_placement(placement), &routes).map_err(|e| e.to_string())
}

/// The problem of a fixture case, with the plan it names.
fn case(name: &str) -> (Json, Json) {
    let problem = json_of(&format!("{name}/problem.json"));
    let path = fixtures()
        .join(name)
        .join(problem["layout_plan"].as_str().unwrap());
    let plan = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    (problem, plan)
}

fn solve(name: &str, placement: &str) -> RouteReport {
    let (problem, plan) = case(name);
    solve_with(&problem, &plan, &json_of(placement))
}

fn judge(name: &str, placement: &str, routes: &Json) -> Result<RouteCheckReport, String> {
    let (problem, plan) = case(name);
    judge_with(&problem, &plan, &json_of(placement), routes)
}

/// A problem with its own plan: blocks, then the other fields.
fn small(blocks: Vec<Json>, extra: Json) -> (Json, Json) {
    let ids: Vec<&str> = blocks.iter().map(|b| b["id"].as_str().unwrap()).collect();
    let plan = json!({"device_groups": ids.iter().map(|id| json!({"id": id})).collect::<Vec<_>>()});
    let mut problem = json!({
        "schema": "analog-pcell.problem/1", "dbu_nm": 1, "layout_plan": "plan.json",
        "blocks": blocks
    });
    for (key, value) in extra.as_object().unwrap() {
        problem[key.as_str()] = value.clone();
    }
    (problem, plan)
}

fn routed(report: &RouteReport) -> (&Routes, &Vec<NetReport>, &Vec<PairReport>) {
    match &report.outcome {
        RouteOutcome::Routed {
            routes,
            nets,
            pairs,
            ..
        } => (routes, nets, pairs),
        other => panic!("{other:?}"),
    }
}

fn net<'a>(routes: &'a Routes, name: &str) -> &'a Route {
    routes.nets.iter().find(|r| r.name == name).unwrap()
}

fn pair<'a>(pairs: &'a [PairReport], a: &str) -> &'a PairReport {
    pairs.iter().find(|p| p.a == a).unwrap()
}

fn ohms(nets: &[NetReport], name: &str) -> u128 {
    nets.iter()
        .find(|n| n.name == name)
        .unwrap()
        .resistance_uohm
}

/// The mirror image of a route about a vertical axis, twice position `twice`.
fn mirrored(route: &Route, twice: i64) -> Route {
    Route {
        name: String::new(),
        segments: route
            .segments
            .iter()
            .map(|s| Segment {
                layer: s.layer.clone(),
                x0: twice - s.x0.max(s.x1),
                y0: s.y0,
                x1: twice - s.x0.min(s.x1),
                y1: s.y1,
            })
            .collect(),
        vias: route
            .vias
            .iter()
            .map(|v| Point {
                x: twice - v.x,
                y: v.y,
            })
            .collect(),
    }
}

/// Resistance from the geometry alone: sheet times length over width, plus
/// the vias, in microhms.
fn resistance(problem: &Json, route: &Route) -> i128 {
    let layer = |id: &str| {
        problem["routing"]["layers"]
            .as_array()
            .unwrap()
            .iter()
            .position(|l| l["id"] == id)
            .unwrap()
    };
    route
        .segments
        .iter()
        .map(|s| {
            let l = layer(&s.layer);
            let length = (s.x1 - s.x0).abs() + (s.y1 - s.y0).abs();
            1000 * problem["routing"]["layers"][l]["sheet_resistance"]
                .as_i64()
                .unwrap() as i128
                * length as i128
                / problem["routing"]["layers"][l]["width"].as_i64().unwrap() as i128
        })
        .sum::<i128>()
        + route.vias.len() as i128
            * 1000
            * problem["routing"]["via"]["resistance"].as_i64().unwrap() as i128
}

#[test]
fn a_clear_symmetric_fixture_mirrors_exactly_with_zero_mismatch() {
    let report = solve(".", PLACED);
    assert_eq!(report.schema, ROUTE_SCHEMA);
    assert_eq!(report.max_not_routed, 256);
    assert_eq!(report.outcome.status(), RouteStatus::Routed);
    let (routes, nets, pairs) = routed(&report);
    assert_eq!(
        nets.iter().map(|n| n.name.as_str()).collect::<Vec<_>>(),
        ["dl", "dr", "sl", "sr"]
    );
    let (problem, _) = case(".");
    for (a, b) in [("dl", "dr"), ("sl", "sr")] {
        let image = mirrored(net(routes, a), 220);
        assert_eq!(net(routes, b).segments, image.segments, "{a}");
        assert_eq!(net(routes, b).vias, image.vias, "{a}");
        let p = pair(pairs, a);
        assert!(p.mirrored);
        assert_eq!((p.asymmetry, p.resistance_mismatch_uohm), (None, 0));
        let (ra, rb) = (
            nets.iter().find(|n| n.name == a).unwrap(),
            nets.iter().find(|n| n.name == b).unwrap(),
        );
        assert_eq!((ra.length.clone(), ra.vias), (rb.length.clone(), rb.vias));
        assert_eq!(
            ra.resistance_uohm,
            resistance(&problem, net(routes, a)) as u128
        );
    }
    match &report.outcome {
        RouteOutcome::Routed {
            check,
            not_routed,
            not_routed_count,
            ..
        } => {
            assert!(check.satisfied, "{check:?}");
            assert_eq!(
                (not_routed.as_slice(), *not_routed_count),
                (["gates".to_string()].as_slice(), 1)
            );
        }
        _ => unreachable!(),
    }
}

#[test]
fn the_report_bytes_are_pinned_and_repeatable() {
    let case = fixtures().join("problem.json");
    let case = case.to_str().unwrap();
    let placement = fixtures().join(PLACED);
    let placement = placement.to_str().unwrap();
    let first = route_command(case, placement, &[]);
    let second = route_command(case, placement, &[]);
    assert_eq!(first.status.code(), Some(0), "{first:?}");
    assert_eq!(first.stdout, second.stdout);
    assert_eq!(
        String::from_utf8(first.stdout).unwrap(),
        read("report.json")
    );
    assert_eq!(solve(".", PLACED), solve(".", PLACED));
}

#[test]
fn choosing_an_interior_grid_node_as_origin_preserves_the_route() {
    let (mut problem, plan) = case("resistance");
    let placement = json_of("resistance/placement.json");
    let expected = solve_with(&problem, &plan, &placement);
    // The fixture uses (10, 10) and a pitch of 20. Both origins describe
    // exactly the same lattice, including the pins at its lower edges.
    problem["routing"]["grid"]["x"] = json!(70);
    problem["routing"]["grid"]["y"] = json!(50);
    assert_eq!(solve_with(&problem, &plan, &placement), expected);

    // The pin at (110, 10) still needs room for its full width.
    problem["outline"]["x1"] = json!(110);
    let error = judge_error(&problem, &plan, "resistance/placement.json");
    assert!(
        error.contains("(110, 10), which is not a routing grid node"),
        "{error}"
    );
}

#[test]
fn resistance_matches_a_hand_calculation_with_two_layers_and_one_via() {
    let report = solve("resistance", "resistance/placement.json");
    let (routes, nets, pairs) = routed(&report);
    let n = net(routes, "n");
    let lengths: Vec<(&str, i64)> = n
        .segments
        .iter()
        .map(|s| (s.layer.as_str(), (s.x1 - s.x0).abs() + (s.y1 - s.y0).abs()))
        .collect();
    assert_eq!(lengths, vec![("m1", 20), ("m2", 20), ("m2", 100)]);
    // 20 dbu of met1 at 100 mohm over 10 dbu, one via at 1000 mohm, and
    // 120 dbu of met2 at 50 mohm over 10 dbu: 200 + 1000 + 600 mohm.
    assert_eq!((nets[0].vias, nets[0].resistance_uohm), (1, 1_800_000));
    assert_eq!(n.vias, [Point { x: 30, y: 10 }]);
    let reported: Vec<(&str, i64)> = nets[0]
        .length
        .iter()
        .map(|l| (l.layer.as_str(), l.length))
        .collect();
    assert_eq!(reported, [("m1", 20), ("m2", 120)]);
    assert!(pair(pairs, "n").mirrored);
    assert_eq!(pair(pairs, "n").resistance_mismatch_uohm, 0);
    assert_eq!(nets[1].resistance_uohm, 1_800_000);

    // 80 dbu of met2 at 50 mohm over 10 dbu, and two vias: 400 + 2000.
    let report = solve(".", PLACED);
    let (routes, nets, _) = routed(&report);
    assert_eq!(nets[0].resistance_uohm, 2_400_000);
    assert_eq!(net(routes, "dl").segments.len(), 1);
}

#[test]
fn a_one_sided_keep_out_gives_an_equal_detour() {
    let report = solve("keep_out", PLACED);
    let (routes, nets, pairs) = routed(&report);
    for (a, b) in [("dl", "dr"), ("sl", "sr")] {
        assert_eq!(
            net(routes, b).segments,
            mirrored(net(routes, a), 220).segments
        );
        assert!(pair(pairs, a).mirrored);
        assert_eq!(pair(pairs, a).resistance_mismatch_uohm, 0);
    }
    let length = |name: &str| nets.iter().find(|n| n.name == name).unwrap().length[1].length;
    assert_eq!((length("dl"), length("dr")), (120, 120));
    let plain_report = solve(".", PLACED);
    let (plain, _, _) = routed(&plain_report);
    assert_eq!(
        net(plain, "dl").segments[0].y1 - net(plain, "dl").segments[0].y0,
        80
    );
}

#[test]
fn the_union_can_block_what_one_side_allows_and_the_mismatch_is_reported() {
    let report = solve("blocked", PLACED);
    let (routes, nets, pairs) = routed(&report);
    let p = pair(pairs, "dl");
    assert!(!p.mirrored);
    assert_eq!(p.asymmetry, Some(Asymmetry::NoSymmetricRoute));
    assert_eq!(p.resistance_mismatch_uohm, 200_000);
    assert_eq!((ohms(nets, "dl"), ohms(nets, "dr")), (2_400_000, 2_600_000));
    assert_ne!(
        net(routes, "dr").segments,
        mirrored(net(routes, "dl"), 220).segments
    );
    match &report.outcome {
        RouteOutcome::Routed { check, .. } => assert!(check.satisfied, "{check:?}"),
        _ => unreachable!(),
    }
}

#[test]
fn a_pair_that_crosses_the_axis_is_routed_apart_and_flagged() {
    let report = solve("crossing", PLACED);
    let (_, nets, pairs) = routed(&report);
    assert_eq!(pairs.len(), 1);
    assert!(!pairs[0].mirrored);
    assert_eq!(pairs[0].asymmetry, Some(Asymmetry::CrossesAxis));
    assert_eq!(pairs[0].resistance_mismatch_uohm, 200_000);
    assert_eq!(
        nets.iter().map(|n| n.resistance_uohm).collect::<Vec<_>>(),
        [2_800_000, 3_000_000]
    );
}

#[test]
fn a_pair_with_equal_resistance_is_still_flagged_when_not_mirrored() {
    let report = solve("pins_differ", PLACED);
    let (routes, nets, pairs) = routed(&report);
    assert_eq!(pairs.len(), 1);
    assert!(!pairs[0].mirrored);
    assert_eq!(pairs[0].asymmetry, Some(Asymmetry::PinsDiffer));
    assert_eq!(pairs[0].resistance_mismatch_uohm, 0);
    assert_eq!(nets[0].resistance_uohm, nets[1].resistance_uohm);
    assert_ne!(
        net(routes, "sl").segments,
        mirrored(net(routes, "sd"), 220).segments
    );
}

#[test]
fn an_unroutable_net_fails_with_its_name() {
    let report = solve("unroutable", PLACED);
    assert_eq!(report.outcome.status(), RouteStatus::Failed);
    assert_eq!(
        report.outcome,
        RouteOutcome::Failed {
            cause: RouteCause::NoRoute {
                net: "dl".into(),
                after: vec![]
            }
        }
    );
    let case = fixtures().join("unroutable/problem.json");
    let placement = fixtures().join(PLACED);
    let output = route_command(case.to_str().unwrap(), placement.to_str().unwrap(), &[]);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stderr.is_empty());
}

#[test]
fn a_later_net_reports_what_was_routed_before_it() {
    let report = solve("sequence", PLACED);
    assert_eq!(
        report.outcome,
        RouteOutcome::Failed {
            cause: RouteCause::NoRoute {
                net: "sr".into(),
                after: vec!["dl".into(), "dr".into(), "sl".into()]
            }
        }
    );
}

#[test]
fn a_horizontal_axis_mirrors_top_to_bottom() {
    let (problem, plan) = small(
        vec![
            json!({"id": "a", "bbox": {"x0": 0, "y0": 0, "x1": 20, "y1": 20}, "obstructs": ["m2"], "pins": [{"name": "p", "x": 10, "y": 10, "layer": "m1"}]}),
            json!({"id": "c", "bbox": {"x0": 0, "y0": 0, "x1": 20, "y1": 20}, "obstructs": ["m2"], "pins": [{"name": "p", "x": 10, "y": 10, "layer": "m1"}]}),
            json!({"id": "b", "bbox": {"x0": 0, "y0": 0, "x1": 20, "y1": 40}, "obstructs": ["m1"], "pins": [{"name": "qT", "x": 10, "y": 0, "layer": "m2"}, {"name": "qB", "x": 10, "y": 40, "layer": "m2"}]}),
        ],
        json!({
            "symmetry_axes": [{"id": "ax", "axis": "horizontal", "pairs": [{"a": "a", "b": "c"}], "self_symmetric": ["b"]}],
            "outline": {"x0": 0, "y0": 0, "x1": 120, "y1": 100},
            "nets": [
                {"name": "n", "pins": [{"block": "a", "pin": "p"}, {"block": "b", "pin": "qT"}]},
                {"name": "n2", "pins": [{"block": "c", "pin": "p"}, {"block": "b", "pin": "qB"}]}
            ],
            "routing": {
                "layers": [{"id": "m1", "width": 10, "spacing": 5, "sheet_resistance": 100}, {"id": "m2", "width": 10, "spacing": 5, "sheet_resistance": 50}],
                "via": {"size": 10, "resistance": 1000},
                "grid": {"pitch": 20, "x": 10, "y": 10},
                "pairs": [{"a": "n", "b": "n2", "axis": "ax"}]
            }
        }),
    );
    let placement = json!({
        "schema": "analog-pcell.placement/1", "dbu_nm": 1,
        "blocks": [
            {"id": "a", "x": 0, "y": 0, "orientation": "none"},
            {"id": "c", "x": 0, "y": 100, "orientation": "mirror_y"},
            {"id": "b", "x": 40, "y": 30, "orientation": "none"}
        ],
        "axes": [{"id": "ax", "twice_position": 100}]
    });
    let report = solve_with(&problem, &plan, &placement);
    let (routes, nets, pairs) = routed(&report);
    assert!(pairs[0].mirrored);
    assert_eq!(pairs[0].resistance_mismatch_uohm, 0);
    let image = Route {
        name: String::new(),
        segments: net(routes, "n")
            .segments
            .iter()
            .map(|s| Segment {
                layer: s.layer.clone(),
                x0: s.x0,
                y0: 100 - s.y0.max(s.y1),
                x1: s.x1,
                y1: 100 - s.y0.min(s.y1),
            })
            .collect(),
        vias: net(routes, "n")
            .vias
            .iter()
            .map(|v| Point {
                x: v.x,
                y: 100 - v.y,
            })
            .collect(),
    };
    assert_eq!(net(routes, "n2").segments, image.segments);
    assert_eq!(net(routes, "n2").vias, image.vias);
    // 20 dbu of met1, one via, and 40 dbu of met2: 200 + 1000 + 200 mohm.
    assert_eq!(nets[0].resistance_uohm, 1_400_000);
    assert!(matches!(&report.outcome, RouteOutcome::Routed { check, .. } if check.satisfied));
}

#[test]
fn a_half_unit_axis_mirrors_on_a_grid_fine_enough_for_it() {
    // A 3 dbu pitch with nodes on the integers puts node i opposite 3 - i
    // about the axis at 4.5 dbu; a 2 dbu pitch has no such node.
    let (problem, plan) = small(
        vec![
            json!({"id": "a", "bbox": {"x0": 0, "y0": 0, "x1": 3, "y1": 3}, "obstructs": ["m2"], "pins": [{"name": "p", "x": 0, "y": 0, "layer": "m1"}]}),
            json!({"id": "c", "bbox": {"x0": 0, "y0": 0, "x1": 3, "y1": 3}, "obstructs": ["m2"], "pins": [{"name": "p", "x": 0, "y": 0, "layer": "m1"}]}),
            json!({"id": "b", "bbox": {"x0": 0, "y0": 0, "x1": 3, "y1": 3}, "obstructs": ["m1"], "pins": [{"name": "qL", "x": 0, "y": 3, "layer": "m2"}, {"name": "qR", "x": 3, "y": 3, "layer": "m2"}]}),
        ],
        json!({
            "symmetry_axes": [{"id": "ax", "axis": "vertical", "pairs": [{"a": "a", "b": "c"}], "self_symmetric": ["b"]}],
            "outline": {"x0": -1, "y0": -1, "x1": 10, "y1": 12},
            "nets": [
                {"name": "n", "pins": [{"block": "a", "pin": "p"}, {"block": "b", "pin": "qL"}]},
                {"name": "n2", "pins": [{"block": "c", "pin": "p"}, {"block": "b", "pin": "qR"}]}
            ],
            "routing": {
                "layers": [{"id": "m1", "width": 1, "spacing": 0, "sheet_resistance": 10}, {"id": "m2", "width": 1, "spacing": 0, "sheet_resistance": 5}],
                "via": {"size": 1, "resistance": 100},
                "grid": {"pitch": 3, "x": 0, "y": 0},
                "pairs": [{"a": "n", "b": "n2", "axis": "ax"}]
            }
        }),
    );
    let placement = json!({
        "schema": "analog-pcell.placement/1", "dbu_nm": 1,
        "blocks": [
            {"id": "a", "x": 0, "y": 0, "orientation": "none"},
            {"id": "c", "x": 9, "y": 0, "orientation": "mirror_x"},
            {"id": "b", "x": 3, "y": 6, "orientation": "none"}
        ],
        "axes": [{"id": "ax", "twice_position": 9}]
    });
    let report = solve_with(&problem, &plan, &placement);
    let (routes, nets, pairs) = routed(&report);
    assert!(pairs[0].mirrored, "{pairs:?}");
    assert_eq!(pairs[0].resistance_mismatch_uohm, 0);
    assert_eq!(
        net(routes, "n2").segments,
        mirrored(net(routes, "n"), 9).segments
    );
    assert_eq!(net(routes, "n2").vias, mirrored(net(routes, "n"), 9).vias);
    // A via beside the block would touch its edge, so the wire runs 6 dbu of
    // met1 at 10 mohm, one via at 100, and 6 dbu of met2 at 5: 190 mohm.
    assert_eq!(nets[0].resistance_uohm, 190_000);
    assert!(matches!(&report.outcome, RouteOutcome::Routed { check, .. } if check.satisfied));

    let mut coarse = problem.clone();
    coarse["routing"]["grid"] = json!({"pitch": 2, "x": 0, "y": 0});
    let (coarse, coarse_plan) = typed(&coarse, &plan);
    let error = route(&coarse, &coarse_plan, &typed_placement(&placement)).unwrap_err();
    assert_eq!(
        error.to_string(),
        "problem: routing.grid: does not mirror about axis \"ax\"; no node maps to a node"
    );
}

/// A canvas of blocks on a 20 dbu grid, all drawing on `m1` with their pins
/// on `m1`, so every route starts with a via up to `m2`. A canvas block is
/// its id, the size of its box, and its pins as `name,x,y`.
type CanvasBlock = (&'static str, (i64, i64), &'static str);

fn canvas(blocks: &[CanvasBlock], extra: Json) -> (Json, Json) {
    let blocks: Vec<Json> = blocks
        .iter()
        .map(|(id, size, pins)| {
            let pins: Vec<Json> = pins
                .split_whitespace()
                .map(|p| {
                    let mut field = p.split(',');
                    json!({
                        "name": field.next().unwrap(),
                        "x": field.next().unwrap().parse::<i64>().unwrap(),
                        "y": field.next().unwrap().parse::<i64>().unwrap(),
                        "layer": "m1"
                    })
                })
                .collect();
            json!({
                "id": id, "bbox": {"x0": 0, "y0": 0, "x1": size.0, "y1": size.1},
                "obstructs": ["m1"], "pins": pins
            })
        })
        .collect();
    small(blocks, extra)
}

const CANVAS_ROUTING: fn(&[Json]) -> Json = |pairs| {
    json!({
        "layers": [{"id": "m1", "width": 10, "spacing": 10, "sheet_resistance": 100}, {"id": "m2", "width": 10, "spacing": 10, "sheet_resistance": 50}],
        "via": {"size": 10, "resistance": 1000},
        "grid": {"pitch": 20, "x": 10, "y": 10},
        "pairs": pairs
    })
};

#[test]
fn a_pair_mirrors_after_an_earlier_pair_was_routed_apart() {
    // The first pair's nets both sit on the left and do not mirror, so they
    // are routed apart; the second pair, elsewhere, still mirrors. Its
    // blocks keep `spacing` apart, so no pin lies in a neighbour's box.
    let (problem, plan) = canvas(
        &[
            ("lt", (20, 20), "d,10,10"),
            ("rt", (20, 20), "d,10,10"),
            ("mid", (40, 20), "dL,10,10 dR,30,10"),
            ("p", (20, 20), "a,10,10"),
            ("q", (20, 20), "b,10,10"),
            ("t", (20, 20), "b,10,10"),
            ("s", (20, 20), "b,10,10"),
        ],
        json!({
            "symmetry_axes": [{"id": "diff", "axis": "vertical", "pairs": [{"a": "lt", "b": "rt"}], "self_symmetric": ["mid"]}],
            "outline": {"x0": 0, "y0": 0, "x1": 220, "y1": 240},
            "nets": [
                {"name": "u", "pins": [{"block": "p", "pin": "a"}, {"block": "q", "pin": "b"}]},
                {"name": "v", "pins": [{"block": "t", "pin": "b"}, {"block": "s", "pin": "b"}]},
                {"name": "n", "pins": [{"block": "lt", "pin": "d"}, {"block": "mid", "pin": "dL"}]},
                {"name": "n2", "pins": [{"block": "rt", "pin": "d"}, {"block": "mid", "pin": "dR"}]}
            ],
            "routing": CANVAS_ROUTING(&[json!({"a": "u", "b": "v", "axis": "diff"}), json!({"a": "n", "b": "n2", "axis": "diff"})])
        }),
    );
    let placement = json!({
        "schema": "analog-pcell.placement/1", "dbu_nm": 1,
        "blocks": [
            {"id": "lt", "x": 0, "y": 0, "orientation": "none"},
            {"id": "rt", "x": 200, "y": 0, "orientation": "mirror_x"},
            {"id": "mid", "x": 80, "y": 100, "orientation": "none"},
            {"id": "p", "x": 0, "y": 200, "orientation": "none"},
            {"id": "q", "x": 60, "y": 200, "orientation": "none"},
            {"id": "t", "x": 120, "y": 200, "orientation": "none"},
            {"id": "s", "x": 160, "y": 200, "orientation": "none"}
        ],
        "axes": [{"id": "diff", "twice_position": 200}]
    });
    let report = solve_with(&problem, &plan, &placement);
    let (routes, _, pairs) = routed(&report);
    assert_eq!(pairs.len(), 2);
    assert!(!pairs[0].mirrored);
    assert_eq!(pairs[0].asymmetry, Some(Asymmetry::PinsDiffer));
    assert!(pairs[1].mirrored, "{pairs:?}");
    assert_eq!(pairs[1].resistance_mismatch_uohm, 0);
    assert_eq!(
        net(routes, "n2").segments,
        mirrored(net(routes, "n"), 200).segments
    );
    assert!(matches!(&report.outcome, RouteOutcome::Routed { check, .. } if check.satisfied));
}

#[test]
fn pairs_about_different_axes_mirror_about_their_own() {
    // One pair about a vertical axis at x = 120 and another about a
    // horizontal axis at y = 120, in bands that do not meet, each against
    // the obstacles mirrored about its own axis.
    let (problem, plan) = canvas(
        &[
            ("lt", (20, 20), "d,10,10"),
            ("rt", (20, 20), "d,10,10"),
            ("mid", (40, 20), "dL,10,10 dR,30,10"),
            ("side", (20, 160), "pT,10,10 pB,10,150"),
            ("bottom", (20, 20), "p,10,10"),
            ("top", (20, 20), "p,10,10"),
        ],
        json!({
            "symmetry_axes": [
                {"id": "diff", "axis": "vertical", "pairs": [{"a": "lt", "b": "rt"}], "self_symmetric": ["mid"]},
                {"id": "stack", "axis": "horizontal", "pairs": [{"a": "bottom", "b": "top"}], "self_symmetric": ["side"]}
            ],
            "outline": {"x0": 0, "y0": 0, "x1": 240, "y1": 240},
            "nets": [
                {"name": "n", "pins": [{"block": "lt", "pin": "d"}, {"block": "mid", "pin": "dL"}]},
                {"name": "n2", "pins": [{"block": "rt", "pin": "d"}, {"block": "mid", "pin": "dR"}]},
                {"name": "e", "pins": [{"block": "bottom", "pin": "p"}, {"block": "side", "pin": "pT"}]},
                {"name": "e2", "pins": [{"block": "top", "pin": "p"}, {"block": "side", "pin": "pB"}]}
            ],
            "routing": CANVAS_ROUTING(&[json!({"a": "n", "b": "n2", "axis": "diff"}), json!({"a": "e", "b": "e2", "axis": "stack"})])
        }),
    );
    let placement = json!({
        "schema": "analog-pcell.placement/1", "dbu_nm": 1,
        "blocks": [
            {"id": "lt", "x": 60, "y": 0, "orientation": "none"},
            {"id": "rt", "x": 180, "y": 0, "orientation": "mirror_x"},
            {"id": "mid", "x": 100, "y": 120, "orientation": "none"},
            {"id": "side", "x": 40, "y": 40, "orientation": "none"},
            {"id": "bottom", "x": 0, "y": 60, "orientation": "none"},
            {"id": "top", "x": 0, "y": 180, "orientation": "mirror_y"}
        ],
        "axes": [{"id": "diff", "twice_position": 240}, {"id": "stack", "twice_position": 240}]
    });
    let report = solve_with(&problem, &plan, &placement);
    let (routes, nets, pairs) = routed(&report);
    assert_eq!(pairs.len(), 2);
    assert!(pairs[0].mirrored && pairs[1].mirrored, "{pairs:?}");
    assert_eq!(
        net(routes, "n2").segments,
        mirrored(net(routes, "n"), 240).segments
    );
    let image = Route {
        name: String::new(),
        segments: net(routes, "e")
            .segments
            .iter()
            .map(|s| Segment {
                layer: s.layer.clone(),
                x0: s.x0,
                y0: 240 - s.y0.max(s.y1),
                x1: s.x1,
                y1: 240 - s.y0.min(s.y1),
            })
            .collect(),
        vias: net(routes, "e")
            .vias
            .iter()
            .map(|v| Point {
                x: v.x,
                y: 240 - v.y,
            })
            .collect(),
    };
    assert_eq!(net(routes, "e2").segments, image.segments);
    assert_eq!(net(routes, "e2").vias, image.vias);
    // Eight track steps of met2 and two vias, then three steps and two vias.
    assert_eq!((ohms(nets, "n"), ohms(nets, "e")), (2_800_000, 2_300_000));
    assert!(matches!(&report.outcome, RouteOutcome::Routed { check, .. } if check.satisfied));
}

#[test]
fn a_three_pin_net_is_a_tree_and_its_resistance_is_the_whole_tree() {
    let (mut problem, plan) = case(".");
    problem["nets"] = json!([
        {"name": "dl", "pins": [{"block": "left", "pin": "D"}, {"block": "tail", "pin": "DL"}, {"block": "left", "pin": "S"}]},
        {"name": "dr", "pins": [{"block": "right", "pin": "D"}, {"block": "tail", "pin": "DR"}, {"block": "right", "pin": "S"}]}
    ]);
    problem["routing"]["pairs"] = json!([{"a": "dl", "b": "dr", "axis": "diff"}]);
    let report = solve_with(&problem, &plan, &json_of(PLACED));
    let (routes, nets, pairs) = routed(&report);
    assert!(pairs[0].mirrored);
    assert_eq!(pairs[0].resistance_mismatch_uohm, 0);
    assert_eq!(
        net(routes, "dr").segments,
        mirrored(net(routes, "dl"), 220).segments
    );
    assert_eq!(net(routes, "dl").vias.len(), 3);
    assert_eq!(
        ohms(nets, "dl") as i128,
        resistance(&problem, net(routes, "dl"))
    );
    assert!(matches!(&report.outcome, RouteOutcome::Routed { check, .. } if check.satisfied));
}

#[test]
fn collinear_branches_keep_the_gap_between_them() {
    let (mut problem, plan) = canvas(
        &[
            ("left_seed", (20, 20), "p,10,10"),
            ("right_seed", (20, 20), "p,10,10"),
            ("left_inner", (10, 10), "p,5,5"),
            ("right_inner", (10, 10), "p,5,5"),
            ("left_outer", (10, 10), "p,5,5"),
            ("right_outer", (10, 10), "p,5,5"),
            ("obstacle", (10, 10), ""),
        ],
        json!({
            "symmetry_axes": [{"id": "diff", "axis": "vertical", "pairs": [{"a": "left_seed", "b": "right_seed"}]}],
            "outline": {"x0": 0, "y0": 0, "x1": 200, "y1": 100},
            "nets": [
                {"name": "n", "pins": [{"block": "left_seed", "pin": "p"}, {"block": "left_inner", "pin": "p"}, {"block": "left_outer", "pin": "p"}]},
                {"name": "n2", "pins": [{"block": "right_seed", "pin": "p"}, {"block": "right_inner", "pin": "p"}, {"block": "right_outer", "pin": "p"}]}
            ],
            "routing": CANVAS_ROUTING(&[json!({"a": "n", "b": "n2", "axis": "diff"})])
        }),
    );
    for seed in &mut problem["blocks"].as_array_mut().unwrap()[..2] {
        seed["obstructs"] = json!([]);
        seed["pins"][0]["layer"] = json!("m2");
    }
    for terminal in &mut problem["blocks"].as_array_mut().unwrap()[2..6] {
        terminal["obstructs"] = json!(["m2"]);
    }
    problem["routing"]["via"]["resistance"] = json!(100);
    let placement = json!({
        "schema": "analog-pcell.placement/1", "dbu_nm": 1,
        "blocks": [
            {"id": "left_seed", "x": 20, "y": 40, "orientation": "none"},
            {"id": "right_seed", "x": 180, "y": 40, "orientation": "mirror_x"},
            {"id": "left_inner", "x": 85, "y": 45, "orientation": "none"},
            {"id": "right_inner", "x": 115, "y": 45, "orientation": "mirror_x"},
            {"id": "left_outer", "x": 5, "y": 45, "orientation": "none"},
            {"id": "right_outer", "x": 195, "y": 45, "orientation": "mirror_x"},
            {"id": "obstacle", "x": 45, "y": 45, "orientation": "none"}
        ],
        "axes": [{"id": "diff", "twice_position": 200}]
    });

    // The pins at x=10 and x=90 need separate M1 branches off the M2 trunk.
    let report = solve_with(&problem, &plan, &placement);
    let (routes, nets, pairs) = routed(&report);
    let left = net(routes, "n");
    let mut branches: Vec<_> = left
        .segments
        .iter()
        .filter(|segment| segment.layer == "m1")
        .map(|segment| (segment.x0, segment.y0, segment.x1, segment.y1))
        .collect();
    branches.sort_unstable();
    assert_eq!(branches, [(10, 50, 30, 50), (70, 50, 90, 50)]);
    assert_eq!(left.vias.len(), 2);
    // 40 dbu on each layer and two vias.
    assert_eq!(ohms(nets, "n"), 800_000);
    assert_eq!(ohms(nets, "n2"), 800_000);
    assert!(pairs[0].mirrored);
    assert!(matches!(&report.outcome, RouteOutcome::Routed { check, .. } if check.satisfied));
}

#[test]
fn coincident_pins_must_have_the_same_multiplicity_on_both_sides() {
    let (mut problem, plan) = canvas(
        &[
            ("left", (60, 60), "p,10,10 q,50,10 r,10,10"),
            ("right", (60, 60), "p,10,10 q,50,10 r,10,50"),
        ],
        json!({
            "symmetry_axes": [{"id": "diff", "axis": "vertical", "pairs": [{"a": "left", "b": "right"}]}],
            "outline": {"x0": 0, "y0": 0, "x1": 200, "y1": 120},
            "nets": [
                {"name": "n", "pins": [{"block": "left", "pin": "p"}, {"block": "left", "pin": "q"}, {"block": "left", "pin": "r"}]},
                {"name": "n2", "pins": [{"block": "right", "pin": "q"}, {"block": "right", "pin": "r"}, {"block": "right", "pin": "p"}]}
            ],
            "routing": CANVAS_ROUTING(&[json!({"a": "n", "b": "n2", "axis": "diff"})])
        }),
    );
    for block in problem["blocks"].as_array_mut().unwrap() {
        block["obstructs"] = json!([]);
    }
    let placement = json!({
        "schema": "analog-pcell.placement/1", "dbu_nm": 1,
        "blocks": [
            {"id": "left", "x": 0, "y": 40, "orientation": "none"},
            {"id": "right", "x": 200, "y": 40, "orientation": "mirror_x"}
        ],
        "axes": [{"id": "diff", "twice_position": 200}]
    });

    let report = solve_with(&problem, &plan, &placement);
    let (_, _, pairs) = routed(&report);
    assert!(!pairs[0].mirrored);
    assert_eq!(pairs[0].asymmetry, Some(Asymmetry::PinsDiffer));
    assert_eq!(pairs[0].resistance_mismatch_uohm, 400_000);
    assert!(matches!(&report.outcome, RouteOutcome::Routed { check, .. } if check.satisfied));

    // Matching coincident pins still mirror even when the net's pin order differs.
    problem["blocks"][1]["pins"][2]["y"] = json!(10);
    let report = solve_with(&problem, &plan, &placement);
    let (_, _, pairs) = routed(&report);
    assert!(pairs[0].mirrored);
    assert!(matches!(&report.outcome, RouteOutcome::Routed { check, .. } if check.satisfied));
}

#[test]
fn the_route_checker_reports_a_short_a_spacing_and_an_open() {
    for (file, defect) in [
        (
            "short.json",
            Defect::Short {
                nets: vec!["dl".into(), "dr".into()],
                layer: "m2".into(),
            },
        ),
        (
            "spacing.json",
            Defect::Spacing {
                nets: vec!["dl".into(), "dr".into()],
                layer: "m2".into(),
                measured: 5,
                required: 10,
            },
        ),
        (
            "open.json",
            Defect::Open {
                net: "dl".into(),
                pieces: 2,
            },
        ),
    ] {
        let report = judge(".", PLACED, &json_of(file)).unwrap();
        assert_eq!(report.schema, ROUTE_CHECK_SCHEMA);
        assert!(!report.satisfied);
        assert_eq!((report.defect_count, report.max_defects), (1, 100));
        assert_eq!(report.defects, vec![defect.clone()], "{file}");
    }

    // The router's own routes pass, and so does the spacing fixture once its
    // stub keeps the layer's spacing.
    let (problem, plan) = case(".");
    let report = solve(".", PLACED);
    let (routes, _, _) = routed(&report);
    let text = serde_json::to_value(routes).unwrap();
    let verdict = judge_with(&problem, &plan, &json_of(PLACED), &text).unwrap();
    assert!(verdict.satisfied, "{verdict:?}");
    let mut hand = json_of("spacing.json");
    hand["nets"][1]["segments"][1]["x0"] = json!(110);
    assert!(judge(".", PLACED, &hand).unwrap().satisfied);
}

#[test]
fn corner_contact_is_open_within_a_net_and_zero_gap_between_nets() {
    let (mut problem, plan) = canvas(
        &[("block", (80, 80), "p,30,30 q,70,50 r,50,40 s,10,10")],
        json!({
            "nets": [{"name": "n", "pins": [{"block": "block", "pin": "p"}, {"block": "block", "pin": "q"}]}],
            "routing": CANVAS_ROUTING(&[])
        }),
    );
    problem["blocks"][0]["obstructs"] = json!([]);
    let placement = json!({
        "schema": "analog-pcell.placement/1", "dbu_nm": 1,
        "blocks": [{"id": "block", "x": 0, "y": 0, "orientation": "none"}]
    });
    let mut routes = json!({"schema": ROUTES_SCHEMA, "dbu_nm": 1, "nets": [
        {"name": "n", "segments": [
            {"layer": "m1", "x0": 35, "y0": 40, "x1": 70, "y1": 40},
            {"layer": "m1", "x0": 70, "y0": 40, "x1": 70, "y1": 50}
        ]}
    ]});
    let check =
        |problem: &Json, routes: &Json| judge_with(problem, &plan, &placement, routes).unwrap();
    // The horizontal wire and pin p meet only at (35, 35).
    assert_eq!(
        check(&problem, &routes).defects,
        [Defect::Open {
            net: "n".into(),
            pieces: 2
        }]
    );
    routes["nets"][0]["segments"][0]["x0"] = json!(34);
    assert!(check(&problem, &routes).satisfied);

    problem["nets"][0]["pins"][0]["pin"] = json!("r");
    problem["nets"].as_array_mut().unwrap().push(json!({
        "name": "other", "pins": [{"block": "block", "pin": "p"}, {"block": "block", "pin": "s"}]
    }));
    routes["nets"][0]["segments"][0]["x0"] = json!(35);
    assert_eq!(
        check(&problem, &routes).defects,
        [Defect::Spacing {
            nets: vec!["n".into(), "other".into()],
            layer: "m1".into(),
            measured: 0,
            required: 10,
        }]
    );
    problem["routing"]["layers"][0]["spacing"] = json!(0);
    assert!(check(&problem, &routes).satisfied);
    routes["nets"][0]["segments"][0]["x0"] = json!(34);
    assert_eq!(
        check(&problem, &routes).defects,
        [Defect::Short {
            nets: vec!["n".into(), "other".into()],
            layer: "m1".into(),
        }]
    );
}

#[test]
fn the_route_checker_also_reports_obstacles_and_an_unrouted_pin() {
    let (mut problem, plan) = case(".");
    problem["keep_outs"] =
        json!([{"id": "band", "rect": {"x0": 0, "y0": 50, "x1": 220, "y1": 60}}]);
    // Along a block on the layer it draws on, through another net's pin,
    // into the keep-out, and outside the outline.
    let seg = |x0: i64, y0: i64, x1: i64, y1: i64| json!({"layer": "m2", "x0": x0, "y0": y0, "x1": x1, "y1": y1});
    let routes = json!({"schema": ROUTES_SCHEMA, "dbu_nm": 1, "nets": [
        {"name": "dl", "segments": [
            {"layer": "m1", "x0": 20, "y0": 20, "x1": 90, "y1": 20},
            seg(90, 20, 90, 55), seg(30, 55, 90, 55), seg(30, 55, 30, 165)
        ], "vias": [{"x": 90, "y": 20}]}
    ]});
    let report = judge_with(&problem, &plan, &json_of(PLACED), &routes).unwrap();
    assert_eq!(
        report.defects,
        vec![
            Defect::Short {
                nets: vec!["gates".into(), "dl".into()],
                layer: "m1".into(),
            },
            Defect::Open {
                net: "dl".into(),
                pieces: 2,
            },
            Defect::KeepOut {
                net: "dl".into(),
                keep_out: "band".into(),
                layer: "m2".into(),
            },
            Defect::Obstructed {
                net: "dl".into(),
                block: "left".into(),
                layer: "m1".into(),
            },
            Defect::Outline {
                net: "dl".into(),
                area: 10 * 5,
            },
        ]
    );
    assert_eq!(report.defect_count, 5);
}

#[test]
fn defects_are_listed_up_to_the_limit_and_counted_beyond_it() {
    let (mut problem, plan) = case(".");
    problem["keep_outs"] = json!((0..60)
        .map(|k| json!({"id": format!("k{k}"), "rect": {"x0": 10 + 20 * k, "y0": 100, "x1": 15 + 20 * k, "y1": 145}}))
        .collect::<Vec<_>>());
    let nets: Vec<Json> = [("dl", 100), ("dr", 120), ("sl", 140)]
        .iter()
        .map(|(name, y)| json!({"name": name, "segments": [{"layer": "m2", "x0": 10, "y0": y, "x1": 1290, "y1": y}], "vias": []}))
        .collect();
    let routes = json!({"schema": ROUTES_SCHEMA, "dbu_nm": 1, "nets": nets});
    let report = judge_with(&problem, &plan, &json_of(PLACED), &routes).unwrap();
    // 180 keep-out entries, after three opens; then three outlines.
    assert_eq!(report.defect_count, 186);
    assert_eq!(report.defects.len(), 100);
    assert_eq!(
        report
            .defects
            .iter()
            .filter(|d| matches!(d, Defect::KeepOut { .. }))
            .count(),
        97
    );
}

#[test]
fn unrouted_nets_are_listed_up_to_the_limit() {
    let mut pins = Vec::new();
    for k in 0..257 {
        pins.push(json!({"name": format!("u{k}a"), "x": 10, "y": 990, "layer": "m1"}));
        pins.push(json!({"name": format!("u{k}b"), "x": 30, "y": 990, "layer": "m1"}));
    }
    for (name, x, y) in [
        ("pA", 490, 10),
        ("pB", 490, 30),
        ("pC", 510, 10),
        ("pD", 510, 30),
    ] {
        pins.push(json!({"name": name, "x": x, "y": y, "layer": "m1"}));
    }
    let mut nets: Vec<Json> = (0..257)
        .map(|k| json!({"name": format!("u{k}"), "pins": [{"block": "hub", "pin": format!("u{k}a")}, {"block": "hub", "pin": format!("u{k}b")}]}))
        .collect();
    nets.push(json!({"name": "n1", "pins": [{"block": "hub", "pin": "pA"}, {"block": "hub", "pin": "pB"}]}));
    nets.push(json!({"name": "n2", "pins": [{"block": "hub", "pin": "pC"}, {"block": "hub", "pin": "pD"}]}));
    let (problem, plan) = small(
        vec![
            json!({"id": "hub", "bbox": {"x0": 0, "y0": 0, "x1": 1000, "y1": 1000}, "obstructs": ["m1"], "pins": pins}),
        ],
        json!({
            "symmetry_axes": [{"id": "diff", "axis": "vertical", "self_symmetric": ["hub"]}],
            "outline": {"x0": 0, "y0": 0, "x1": 1000, "y1": 1000},
            "nets": nets,
            "routing": {
                "layers": [{"id": "m1", "width": 10, "spacing": 10, "sheet_resistance": 100}, {"id": "m2", "width": 10, "spacing": 10, "sheet_resistance": 50}],
                "via": {"size": 10, "resistance": 1000},
                "grid": {"pitch": 20, "x": 10, "y": 10},
                "pairs": [{"a": "n1", "b": "n2", "axis": "diff"}]
            }
        }),
    );
    let placement = json!({
        "schema": "analog-pcell.placement/1", "dbu_nm": 1,
        "blocks": [{"id": "hub", "x": 0, "y": 0, "orientation": "none"}],
        "axes": [{"id": "diff", "twice_position": 1000}]
    });
    let report = solve_with(&problem, &plan, &placement);
    let (_, _, pairs) = routed(&report);
    assert!(pairs[0].mirrored);
    match &report.outcome {
        RouteOutcome::Routed {
            not_routed,
            not_routed_count,
            ..
        } => {
            assert_eq!(*not_routed_count, 257);
            assert_eq!(not_routed.len(), 256);
            assert_eq!(not_routed[0], "u0");
        }
        _ => unreachable!(),
    }
}

#[test]
fn zero_spacing_still_requires_a_gap_between_adjacent_tracks() {
    let (mut problem, plan) = case("resistance");
    let layer = &mut problem["routing"]["layers"][1];
    layer["width"] = json!(20);
    layer["spacing"] = json!(0);
    let error = judge_error(&problem, &plan, "resistance/placement.json");
    assert_eq!(
        error,
        "problem: routing.grid.pitch: must be at least 21 for layer \"m2\""
    );

    problem["routing"]["layers"][1]["width"] = json!(19);
    let report = solve_with(&problem, &plan, &json_of("resistance/placement.json"));
    assert!(matches!(report.outcome, RouteOutcome::Routed { check, .. } if check.satisfied));
}

#[test]
fn route_inputs_are_validated_by_path() {
    let (base, _) = case(".");
    let mut cases: Vec<(Json, &str)> = Vec::new();
    // Neither field means anything without routing.
    let mut plain = base.clone();
    plain.as_object_mut().unwrap().remove("routing");
    for block in plain["blocks"].as_array_mut().unwrap() {
        block.as_object_mut().unwrap().remove("obstructs");
        for pin in block["pins"].as_array_mut().unwrap() {
            pin.as_object_mut().unwrap().remove("layer");
        }
    }
    let mut stray = plain.clone();
    stray["blocks"][0]["obstructs"] = json!([]);
    cases.push((stray, "problem: blocks[0].obstructs: needs routing"));
    let mut stray = plain;
    stray["blocks"][0]["pins"][0]["layer"] = json!("m1");
    cases.push((stray, "problem: blocks[0].pins[0].layer: needs routing"));

    // The base problem with one field replaced, or removed.
    let mutations: Vec<(&[&str], Option<Json>, &str)> = vec![
        (&["nets", "0", "name"], Some(json!("")), "problem: nets[0].name: must not be empty"),
        (&["routing", "layers"], Some(json!([])), "problem: routing.layers: needs exactly two layers"),
        (&["routing", "layers", "1", "id"], Some(json!("m1")), "problem: routing.layers[1].id: duplicate \"m1\""),
        (&["routing", "layers", "0", "width"], Some(json!(0)), "problem: routing.layers[0].width: 0 is outside 1..=1073741824"),
        (&["routing", "layers", "1", "sheet_resistance"], Some(json!(-1)), "problem: routing.layers[1].sheet_resistance: -1 is outside 0..=1073741824"),
        (&["routing", "via", "size"], Some(json!(11)), "problem: routing.via.size: 11 is outside 1..=10"),
        (&["routing", "grid", "pitch"], Some(json!(15)), "problem: routing.grid.pitch: must be at least 20 for layer \"m1\""),
        (&["blocks", "0", "obstructs"], None, "problem: blocks[0].obstructs: needed when the problem routes"),
        (&["blocks", "0", "obstructs"], Some(json!(["m3"])), "problem: blocks[0].obstructs[0]: unknown routing layer \"m3\""),
        (&["blocks", "0", "pins", "0", "layer"], Some(json!("m3")), "problem: blocks[0].pins[0].layer: unknown routing layer \"m3\""),
        (&["blocks", "0", "pins", "0", "layer"], None, "problem: nets[0].pins[0]: pin \"G\" of block \"left\" has no layer"),
        (&["routing", "pairs", "0", "a"], Some(json!("zzz")), "problem: routing.pairs[0].a: unknown net \"zzz\""),
        (&["routing", "pairs", "1", "b"], Some(json!("dr")), "problem: routing.pairs[1].b: net \"dr\" is already in a pair"),
        (&["routing", "pairs", "0", "axis"], Some(json!("nope")), "problem: routing.pairs[0].axis: unknown symmetry axis \"nope\""),
        (&["routing", "pairs"], Some(json!(vec![json!({"a": "dl", "b": "dr", "axis": "diff"}); 129])), "problem: routing.pairs: at most 128 pairs"),
        (&["outline"], None, "problem: outline: needed as the routing region"),
        (&["outline"], Some(json!({"x0": 0, "y0": 0, "x1": 5, "y1": 5})), "problem: outline: holds no routing grid node"),
        (&["outline"], Some(json!({"x0": 0, "y0": 0, "x1": 1073741824, "y1": 1073741824})), "problem: routing.grid: the outline holds "),
        (&["routing", "grid", "x"], Some(json!(5)), "problem: routing.grid: does not mirror about axis \"diff\"; no node maps to a node"),
        (&["blocks", "0", "pins", "0", "x"], Some(json!(35)), "problem: nets[0].pins[0]: pin \"G\" of block \"left\" is at (35, 20), which is not a routing grid node"),
    ];
    for (path, value, expected) in mutations {
        let mut problem = base.clone();
        let pointer = path.iter().map(|k| format!("/{k}")).collect::<String>();
        match value {
            Some(value) => *problem.pointer_mut(&pointer).unwrap() = value,
            None => {
                let parent = path[..path.len() - 1]
                    .iter()
                    .map(|k| format!("/{k}"))
                    .collect::<String>();
                problem
                    .pointer_mut(&parent)
                    .unwrap()
                    .as_object_mut()
                    .unwrap()
                    .remove(path[path.len() - 1]);
            }
        }
        cases.push((problem, expected));
    }
    for (problem, expected) in &cases {
        let plan = json_of("../plan.json");
        let error = judge_error(problem, &plan, PLACED);
        assert!(
            error.contains(expected),
            "{error}\n  should contain {expected}"
        );
    }
}

/// The router's error for an inline problem and a fixture placement.
fn judge_error(problem: &Json, plan: &Json, placement: &str) -> String {
    let (problem, plan) = typed(problem, plan);
    route(&problem, &plan, &typed_placement(&json_of(placement)))
        .map_err(|e| e.to_string())
        .unwrap_err()
}

#[test]
fn routes_documents_are_validated_before_they_are_checked() {
    let (problem, plan) = case(".");
    let mut cases: Vec<(Json, &str)> = Vec::new();
    let mut routes = json_of("open.json");
    routes["schema"] = json!("analog-pcell.routes/2");
    cases.push((routes, "routes: schema: expected \"analog-pcell.routes/1\""));
    let mut routes = json_of("open.json");
    routes["dbu_nm"] = json!(2);
    cases.push((routes, "routes: dbu_nm: the problem uses 1 nm"));
    for (pointer, value, expected) in [
        (
            "/nets/0/name",
            json!("zzz"),
            "routes: nets[0].name: unknown net \"zzz\"",
        ),
        (
            "/nets/0/segments/0/layer",
            json!("m3"),
            "routes: nets[0].segments[0].layer: unknown routing layer \"m3\"",
        ),
        (
            "/nets/0/segments/0",
            json!({"layer": "m2", "x0": 90, "y0": 20, "x1": 100, "y1": 30}),
            "routes: nets[0].segments[0]: needs a horizontal or a vertical line",
        ),
        (
            "/nets/0/segments/0",
            json!({"layer": "m2", "x0": 90, "y0": 20, "x1": 90, "y1": 20}),
            "routes: nets[0].segments[0]: needs a horizontal or a vertical line",
        ),
        (
            "/nets/0/segments/0/x0",
            json!(0),
            "routes: nets[0].segments[0]: needs a horizontal or a vertical line",
        ),
    ] {
        let mut routes = json_of("open.json");
        *routes.pointer_mut(pointer).unwrap() = value;
        cases.push((routes, expected));
    }
    let mut routes = json_of("open.json");
    routes["nets"]
        .as_array_mut()
        .unwrap()
        .push(json_of("open.json")["nets"][0].clone());
    cases.push((routes, "routes: nets[1].name: duplicate \"dl\""));
    for (routes, expected) in &cases {
        let error = judge_with(&problem, &plan, &json_of(PLACED), routes).unwrap_err();
        assert!(error.contains(expected), "{error}");
    }

    let mut bare = problem.clone();
    bare.as_object_mut().unwrap().remove("routing");
    for block in bare["blocks"].as_array_mut().unwrap() {
        block.as_object_mut().unwrap().remove("obstructs");
        for pin in block["pins"].as_array_mut().unwrap() {
            pin.as_object_mut().unwrap().remove("layer");
        }
    }
    let error = judge_with(&bare, &plan, &json_of(PLACED), &json_of("open.json")).unwrap_err();
    assert_eq!(error, "problem: routing: needed to check routes");
}

#[test]
fn hand_drawn_routes_apply_the_segment_and_via_limits_per_net() {
    let (problem, plan) = case(".");
    let (problem, plan) = typed(&problem, &plan);
    let placement = typed_placement(&json_of(PLACED));
    let check = |routes: &Routes| check_routes(&problem, &plan, &placement, routes);
    // The second net keeps the document totals above the per-net limits.
    let mut routes = Routes::from_json(&read("short.json")).unwrap();
    routes.nets[0].segments = (0..MAX_SEGMENTS as i64)
        .map(|x| Segment {
            layer: "m2".into(),
            x0: x,
            x1: x + 1,
            y0: 20,
            y1: 20,
        })
        .collect();
    routes.nets[0].vias = (0..MAX_VIAS as i64).map(|x| Point { x, y: 20 }).collect();
    check(&routes).unwrap();

    let segment = routes.nets[0].segments[0].clone();
    routes.nets[0].segments.push(segment);
    assert_eq!(
        check(&routes).unwrap_err().to_string(),
        format!("routes: nets[0].segments: at most {MAX_SEGMENTS} segments")
    );
    routes.nets[0].segments.pop();
    routes.nets[0].vias.push(Point { x: 0, y: 20 });
    assert_eq!(
        check(&routes).unwrap_err().to_string(),
        format!("routes: nets[0].vias: at most {MAX_VIAS} vias")
    );
}

#[test]
fn a_routes_document_reads_back() {
    let report = solve(".", PLACED);
    let (routes, _, _) = routed(&report);
    let text = serde_json::to_string(routes).unwrap();
    assert_eq!(&Routes::from_json(&text).unwrap(), routes);
    assert!(text.contains(r#""schema":"analog-pcell.routes/1""#));
}

#[test]
fn the_command_exits_by_outcome() {
    let case = fixtures().join("problem.json");
    let case = case.to_str().unwrap();
    let placement = fixtures().join(PLACED);
    let placement = placement.to_str().unwrap();
    let output = route_command(case, placement, &[]);
    assert_eq!(output.status.code(), Some(0));
    let report: Json = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["schema"], ROUTE_SCHEMA);
    assert_eq!(report["outcome"]["status"], "routed");
    assert_eq!(report["outcome"]["check"]["schema"], ROUTE_CHECK_SCHEMA);

    let blocked = fixtures().join("sequence/problem.json");
    let output = route_command(blocked.to_str().unwrap(), placement, &[]);
    assert_eq!(output.status.code(), Some(1));
    let report: Json = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["outcome"]["status"], "failed");

    assert_eq!(
        route_command(case, "absent.json", &[]).status.code(),
        Some(2)
    );
    assert_eq!(
        route_command("absent.json", placement, &[]).status.code(),
        Some(2)
    );
    assert_eq!(
        route_command(case, placement, &["--seed", "1"])
            .status
            .code(),
        Some(2)
    );
    assert_eq!(run(&["route"]).status.code(), Some(2));
    assert_eq!(run(&["route", "--problem"]).status.code(), Some(2));
    let help = run(&["--help"]);
    assert!(String::from_utf8(help.stdout)
        .unwrap()
        .contains("route --problem <file>"));
}

#[test]
fn routing_and_its_checker_follow_the_selected_shape() {
    // `dev` is a short box with its pin near its left edge, or a long one
    // with the pin farther right: the selection moves a net's endpoint and
    // widens the obstacle.
    let pin = |name: &str, x: i64, y: i64| json!({"name": name, "x": x, "y": y, "layer": "m1"});
    let dev = json!({
        "id": "dev", "obstructs": ["m1"],
        "variants": [
            {"variant_id": "short", "bbox": {"x0": 0, "y0": 0, "x1": 20, "y1": 40},
             "pins": [pin("P", 10, 30)]},
            {"variant_id": "long", "bbox": {"x0": 0, "y0": 0, "x1": 60, "y1": 40},
             "pins": [pin("P", 50, 30)]}
        ]
    });
    let box_of = |id: &str, pins: &[Json]| {
        json!({"id": id, "bbox": {"x0": 0, "y0": 0, "x1": 20, "y1": 40},
               "obstructs": ["m1"], "pins": pins})
    };
    let (problem, plan) = small(
        vec![
            dev,
            box_of("cap", &[pin("P", 10, 10), pin("Q", 10, 30)]),
            box_of("far", &[pin("Q", 10, 10)]),
        ],
        json!({
            "outline": {"x0": 0, "y0": 0, "x1": 110, "y1": 240},
            "symmetry_axes": [{"id": "ax", "axis": "vertical", "self_symmetric": ["cap"]}],
            "nets": [
                {"name": "u", "pins": [{"block": "dev", "pin": "P"}, {"block": "cap", "pin": "P"}]},
                {"name": "v", "pins": [{"block": "cap", "pin": "Q"}, {"block": "far", "pin": "Q"}]}
            ],
            "routing": CANVAS_ROUTING(&[json!({"a": "u", "b": "v", "axis": "ax"})])
        }),
    );
    let placement = |variant: &str| {
        json!({
            "schema": "analog-pcell.placement/1", "dbu_nm": 1,
            "blocks": [{"id": "dev", "x": 0, "y": 0, "variant_id": variant},
                       {"id": "cap", "x": 80, "y": 0},
                       {"id": "far", "x": 0, "y": 200}],
            "axes": [{"id": "ax", "twice_position": 180}]
        })
    };
    let short = solve_with(&problem, &plan, &placement("short"));
    let long = solve_with(&problem, &plan, &placement("long"));
    for report in [&short, &long] {
        assert!(matches!(&report.outcome, RouteOutcome::Routed { check, .. } if check.satisfied));
    }
    // A pin on the layer its block draws on is left through a via, so each
    // route records where the selected pin is.
    let vias = |report: &RouteReport| net(routed(report).0, "u").vias.clone();
    assert!(
        vias(&short).contains(&Point { x: 10, y: 30 }),
        "{:?}",
        vias(&short)
    );
    assert!(
        vias(&long).contains(&Point { x: 50, y: 30 }),
        "{:?}",
        vias(&long)
    );
    assert_ne!(vias(&short), vias(&long));

    // The routes drawn for the short box do not serve the long one: the pin
    // has moved, and the old via now sits inside the box.
    let drawn = serde_json::to_value(routed(&short).0).unwrap();
    let verdict = judge_with(&problem, &plan, &placement("long"), &drawn).unwrap();
    assert!(!verdict.satisfied);
    let defects = &verdict.defects;
    assert!(
        defects
            .iter()
            .any(|d| matches!(d, Defect::Open { ref net, .. } if net == "u"))
            && defects.iter().any(|d| matches!(
                d,
                Defect::Obstructed { ref net, ref block, .. } if net == "u" && block == "dev"
            )),
        "{verdict:?}"
    );

    // A hand-drawn wire clear of the short box on the layer it draws on is
    // inside the long one.
    let wire = json!({"schema": ROUTES_SCHEMA, "dbu_nm": 1, "nets": [
        {"name": "v", "vias": [],
         "segments": [{"layer": "m1", "x0": 40, "y0": 30, "x1": 60, "y1": 30}]}
    ]});
    let clear = judge_with(&problem, &plan, &placement("short"), &wire).unwrap();
    let blocked = judge_with(&problem, &plan, &placement("long"), &wire).unwrap();
    assert!(
        !clear
            .defects
            .iter()
            .any(|d| matches!(d, Defect::Obstructed { .. })),
        "{clear:?}"
    );
    assert!(
        blocked.defects.iter().any(|d| matches!(
            d,
            Defect::Obstructed { ref net, ref block, .. } if net == "v" && block == "dev"
        )),
        "{blocked:?}"
    );
}
